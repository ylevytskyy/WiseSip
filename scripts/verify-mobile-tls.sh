#!/usr/bin/env bash
# Whom a phone trusts over TLS on iOS and Android (docs/tls.md, ADR 0013). Usage: scripts/verify-mobile-tls.sh [stage ...]
# Stages (all three when none is named):
#   ios-core  every test of wisesip-tls-rustls on the iOS simulator, those against public servers included
#   ios-sdk   a Swift phone on the simulator: SystemTrustTests
#   android   on an Android emulator: every test of wisesip-tls-rustls but those that need a JVM, and a Kotlin phone in
#             an app: SystemTrustInstrumentedTest
# The phones reach a public server without a CA file, and a registrar with a CA of its own (made here, on 127.0.0.1,
# which the emulator reaches as 10.0.2.2) only with one. Needs the internet, openssl and python3, and no PBX.
# The simulator is $WS_SIM_UDID when set, else scripts/ios-simulator.sh's. The emulator is ANDROID_SERIAL when set, else the
# first one attached; when none is, scripts/android-emulator.sh starts one, and it is stopped at the end.
# Raw output: .logs/mobile-tls/. Exit 0: every stage passed, with no test failed, skipped or missing.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

SDK_TESTS=4 # of SystemTrustTests and of SystemTrustInstrumentedTest
LOG_DIR=.logs/mobile-tls
mkdir -p "$LOG_DIR"
work="$(mktemp -d)"
registrar_pid=""
private_port=""
own_emulator=0

cleanup() {
  [[ -z "$registrar_pid" ]] || kill "$registrar_pid" 2>/dev/null || true
  (( ! own_emulator )) || scripts/android-emulator.sh --stop
  rm -rf "$work"
}
trap cleanup EXIT

fail() { echo "FAIL $1" >&2; exit 1; }

# start_registrar: a CA, a certificate of it for the names a phone uses here, and the registrar of the ABI's tests.
start_registrar() {
  [[ -z "$registrar_pid" ]] || return 0
  local curve=ec_paramgen_curve:prime256v1 _
  (
    cd "$work"
    openssl req -x509 -newkey ec -pkeyopt $curve -nodes -keyout ca.key -out ca.pem -subj "/CN=Mobile TLS test CA" -days 2 \
      -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign
    openssl req -newkey ec -pkeyopt $curve -nodes -keyout server.key -out server.csr -subj /CN=localhost
    printf '%s\n' subjectAltName=IP:127.0.0.1,IP:10.0.2.2,DNS:localhost basicConstraints=CA:FALSE extendedKeyUsage=serverAuth >server.ext
    openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -out server.pem -days 2 -extfile server.ext
  ) >"$LOG_DIR/openssl.log" 2>&1 || fail "openssl made no certificate (log: $LOG_DIR/openssl.log)"
  cp crates/wisesip-abi/tests/common/registrar.py "$work/"
  (cd "$work" && exec python3 -I registrar.py server.pem server.key) >"$work/port" 2>"$LOG_DIR/registrar.log" &
  registrar_pid=$!
  for _ in $(seq 1 50); do [[ ! -s "$work/port" ]] || break; sleep 0.1; done
  private_port="$(head -n 1 "$work/port")"
  [[ "$private_port" =~ ^[0-9]+$ ]] || fail "the registrar did not start (log: $LOG_DIR/registrar.log)"
}

simulator() {
  if [[ -n "${WS_SIM_UDID:-}" ]]; then echo "$WS_SIM_UDID"; else scripts/ios-simulator.sh; fi
}

stage_ios_core() {
  local udid log="$LOG_DIR/ios-core.log"
  udid="$(simulator)" || fail "ios-core: no simulator"
  CARGO_TARGET_AARCH64_APPLE_IOS_SIM_RUNNER="xcrun simctl spawn $udid" cargo test -p wisesip-tls-rustls \
    --target aarch64-apple-ios-sim --target-dir target/sim-tls -- --include-ignored >"$log" 2>&1 || fail "ios-core (log: $log)"
  grep -q '^test a_public_certificate_is_trusted_without_a_ca_file ... ok' "$log" || fail "ios-core: no public server was asked (log: $log)"
  echo "PASS ios-core: $(grep -c '^test .* ok$' "$log") tests"
}

stage_ios_sdk() {
  local udid log="$LOG_DIR/ios-sdk.log"
  udid="$(simulator)" || fail "ios-sdk: no simulator"
  start_registrar
  scripts/build-apple-xcframework.sh >"$LOG_DIR/xcframework.log" 2>&1 || fail "ios-sdk: no Core (log: $LOG_DIR/xcframework.log)"
  (
    cd platforms/swift
    TEST_RUNNER_WISESIP_PRIVATE_TLS_PORT="$private_port" TEST_RUNNER_WISESIP_PRIVATE_TLS_CA="$work/ca.pem" \
      xcodebuild test -scheme WiseSip-Package -destination "platform=iOS Simulator,id=$udid" -only-testing:WiseSipTests/SystemTrustTests
  ) >"$log" 2>&1 || fail "ios-sdk (log: $log)"
  grep -Eq "^✔ Test run with $SDK_TESTS tests in 1 suite passed" "$log" || fail "ios-sdk did not run $SDK_TESTS tests (log: $log)"
  ! grep -Eq '^[^ ]+ Test .* skipped' "$log" || fail "ios-sdk skipped a test (log: $log)"
  echo "PASS ios-sdk: $SDK_TESTS tests"
}

# android_crate_tests <adb>: the tests of wisesip-tls-rustls as a program on the emulator, which has no JVM.
android_crate_tests() {
  local adb="$1" abi triple runner="$work/on-emulator" log="$LOG_DIR/android-crate.log"
  abi="$("$adb" shell getprop ro.product.cpu.abi | tr -d '\r')"
  case "$abi" in
    arm64-v8a) triple=AARCH64_LINUX_ANDROID ;;
    x86_64) triple=X86_64_LINUX_ANDROID ;;
    *) fail "android: an emulator with the unknown ABI $abi" ;;
  esac
  cat >"$runner" <<'EOF'
#!/bin/sh
# cargo's runner: <program> [argument ...]
there="/data/local/tmp/$(basename "$1")"
"$ADB" push "$1" "$there" >/dev/null || exit 1
shift
"$ADB" shell "$there $*; code=\$?; rm $there; exit \$code"
EOF
  chmod +x "$runner"
  env ADB="$adb" "CARGO_TARGET_${triple}_RUNNER=$runner" cargo ndk -t "$abi" test -p wisesip-tls-rustls --lib --tests \
    --target-dir target/android-tls >"$log" 2>&1 || fail "android: the crate's tests (log: $log)"
  grep -q '^test a_root_that_is_switched_off_counts_from_the_next_connection ... ok' "$log" \
    || fail "android: the root that is switched off was not tested (log: $log)"
}

stage_android() {
  local adb="${ANDROID_HOME:?verify-mobile-tls: ANDROID_HOME is not set}/platform-tools/adb" log="$LOG_DIR/android.log" totals
  local prefix=-Pandroid.testInstrumentationRunnerArguments results=platforms/android/wisesip/build/outputs/androidTest-results/connected
  start_registrar
  scripts/build-android-core.sh >"$LOG_DIR/android-core.log" 2>&1 || fail "android: no Core (log: $LOG_DIR/android-core.log)"
  scripts/android-emulator.sh || fail "android: no emulator"
  [[ ! -f .logs/android-emulator.started ]] || own_emulator=1
  ANDROID_SERIAL="${ANDROID_SERIAL:-$("$adb" devices | awk 'NR > 1 && $1 ~ /^emulator-/ && $2 == "device" {print $1; exit}')}"
  [[ "$ANDROID_SERIAL" == emulator-* ]] || fail "android: no emulator is attached (a phone is not used)"
  export ANDROID_SERIAL
  android_crate_tests "$adb"
  rm -rf "$results"
  platforms/android/gradlew -p platforms/android :wisesip:connectedDebugAndroidTest \
    "$prefix.class=org.wisesip.SystemTrustInstrumentedTest" "$prefix.WISESIP_PRIVATE_TLS_PORT=$private_port" \
    "$prefix.WISESIP_PRIVATE_TLS_CA=$(base64 <"$work/ca.pem" | tr -d '\n')" >"$log" 2>&1 || fail "android (log: $log)"
  totals="$(find "$results" -name 'TEST-*.xml' -exec grep -ho '<testsuite [^>]*' {} +)"
  for want in "tests=\"$SDK_TESTS\"" 'failures="0"' 'errors="0"' 'skipped="0"'; do
    [[ "$totals" == *"$want"* ]] || fail "android: expected $want in: $totals"
  done
  echo "PASS android: $SDK_TESTS tests"
}

(( $# )) || set -- ios-core ios-sdk android
for stage in "$@"; do
  case "$stage" in
    ios-core) stage_ios_core ;;
    ios-sdk) stage_ios_sdk ;;
    android) stage_android ;;
    *) echo "verify-mobile-tls: no stage $stage (ios-core, ios-sdk, android)" >&2; exit 2 ;;
  esac
done
