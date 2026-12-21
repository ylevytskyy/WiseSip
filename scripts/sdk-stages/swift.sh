#!/usr/bin/env bash
# Stage swift: the Swift SDK (platforms/swift): the Core as an XCFramework for macOS, the build, every test under the
# test proxy (the conformance scenarios of scenarios/, bridge/ and messages/ included: 17 pass), then the conformance tests alone on the PBX
# with the accounts 1111 to 1114 (16 pass, 1 skipped), then the TLS registration test on the PBX (port 5071, the CA
# of WISESIP_CA_FILE, default: the generated one of the checkout that started the PBX; the tests ran, none skipped),
# then the macOS demo (platforms/swift/Examples/WiseSipDemo) twice (1021 calls 1023): each must log decoded >= 30 and audio_frames >= 100 within 30 s, and
# both return to no call when it ends. A screenshot of each window goes to .logs/demo-window-<user>.png
# (skipped with a note when the Screen Recording permission is missing).
# shellcheck disable=SC2034,SC2329  # variables and stage_* are read by scripts/verify-sdks.sh
STAGE_ORDER_swift=40
STAGE_NEEDS_PBX_swift=1
STAGE_ACCOUNTS_swift="1021 1023 1111 1112 1113 1114"

SWIFT_QS_MIN_DECODED=30
SWIFT_QS_MIN_AUDIO=100

# The instances this stage started carry --log <checkout>/.logs/demo-102[13].log; another WiseSipDemo (the user's) does not match.
swift_demo_pattern() { echo "WiseSipDemo.app/Contents/MacOS/WiseSipDemo .*--log $PWD/\.logs/demo-102[13]\.log"; }

# SIGTERM makes an instance unregister before it exits; each gets 5 s, then SIGKILL.
swift_demo_quit() {
  local pattern
  pattern="$(swift_demo_pattern)"
  pkill -TERM -f "$pattern" >/dev/null 2>&1 || true
  for _ in $(seq 1 50); do
    pgrep -f "$pattern" >/dev/null 2>&1 || return 0
    sleep 0.1
  done
  pkill -KILL -f "$pattern" >/dev/null 2>&1 || true
}

# swift_demo_count <user> <field>: the field of the latest DEMO_CALL line of the instance, 0 if there is none.
swift_demo_count() {
  local value
  value="$(grep -E '^(.* )?DEMO_CALL ' ".logs/demo-$1.log" 2>/dev/null | tail -n 1 | sed -n "s/.* $2=\([0-9][0-9]*\).*/\1/p")"
  echo "${value:-0}"
}

# swift_demo_idle_after_call <user>: the instance logged "DEMO_CALLS count=0" after a DEMO_CALLS line with a call.
swift_demo_idle_after_call() {
  awk '/DEMO_CALLS count=[1-9]/ {a=1} /DEMO_CALLS count=0/ && a {ok=1} END {exit !ok}' ".logs/demo-$1.log" 2>/dev/null
}

swift_quickstart_pair() {
  local user ok window app_bundle host="${WISESIP_PBX_HOST:-127.0.0.1}"
  local common=(--server "$host" --port 5070 --transport udp --synthetic --auto-register)
  swift_demo_quit
  rm -f .logs/demo-102[13].log .logs/demo-window-102[13].png
  run_logged demo-build scripts/run-macos-sample.sh --no-open || return 1
  app_bundle="$(tail -n 1 .logs/verify-sdks-swift-demo-build.log)"
  # open -n starts each as a foreground app (a window is made; one started from the shell may get none).
  open -n "$app_bundle" --args --user 1023 --password test1023 "${common[@]}" --window-x 1240 --auto-answer --log "$PWD/.logs/demo-1023.log"
  sleep 2
  # A first instance opens no window until the app is reopened (observed 2026-12-10: only a later one has one); open without -n
  # reopens the one running instance, before 1021 starts.
  open "$app_bundle"
  sleep 2
  # 1021 calls 1023 by itself and hangs up 10 s after its call is up.
  open -n "$app_bundle" --args --user 1021 --password test1021 "${common[@]}" --window-x 40 --auto-call 1023 \
    --script wait-calls=1,wait=10,hang-up --log "$PWD/.logs/demo-1021.log"
  for _ in $(seq 1 60); do
    ok=1
    for user in 1021 1023; do
      if [[ "$(swift_demo_count "$user" decoded)" -lt $SWIFT_QS_MIN_DECODED || "$(swift_demo_count "$user" audio_frames)" -lt $SWIFT_QS_MIN_AUDIO ]]; then ok=0; fi
    done
    [[ $ok -eq 1 ]] && break
    sleep 0.5
  done
  # The windows while the call runs: a screenshot of each, by the window number it logged.
  for user in 1021 1023; do
    window="$(sed -n 's/.*DEMO_WINDOW id=\([0-9][0-9]*\).*/\1/p' ".logs/demo-$user.log" 2>/dev/null | tail -n 1)"
    if [[ -n "$window" ]] && screencapture -x -o -l "$window" ".logs/demo-window-$user.png" 2>/dev/null; then
      :
    else
      echo "NOTE swift: no screenshot of the window of $user (Screen Recording permission, or no window number)"
    fi
  done
  if [[ $ok -ne 1 ]]; then
    STAGE_REASON="within 30 s: 1021 decoded=$(swift_demo_count 1021 decoded) audio_frames=$(swift_demo_count 1021 audio_frames), 1023 decoded=$(swift_demo_count 1023 decoded) audio_frames=$(swift_demo_count 1023 audio_frames); need $SWIFT_QS_MIN_DECODED and $SWIFT_QS_MIN_AUDIO (logs: .logs/demo-1021.log .logs/demo-1023.log)"
    swift_demo_quit
    return 1
  fi
  # 1021 hangs up after 10 s of talk; both instances must be back to no call.
  for _ in $(seq 1 80); do
    swift_demo_idle_after_call 1021 && swift_demo_idle_after_call 1023 && break
    sleep 0.5
  done
  swift_demo_quit
  for user in 1021 1023; do
    if ! swift_demo_idle_after_call "$user"; then
      STAGE_REASON="$user did not log 'DEMO_CALLS count=0' after the call (log: .logs/demo-$user.log)"
      return 1
    fi
  done
}

# swift_pbx_ca_file: WISESIP_CA_FILE, else the PBX's generated CA in this checkout, else in the main checkout (a worktree
# has none of its own).
swift_pbx_ca_file() {
  local main
  if [[ -n "${WISESIP_CA_FILE:-}" ]]; then echo "$WISESIP_CA_FILE"; return; fi
  if [[ -f docker/asterisk/tls/ca.pem ]]; then echo "$PWD/docker/asterisk/tls/ca.pem"; return; fi
  main="$(cd "$(git rev-parse --git-common-dir)/.." && pwd)"
  echo "$main/docker/asterisk/tls/ca.pem"
}

stage_swift() {
  local proxy_log=.logs/verify-sdks-swift-test.log pbx_log=.logs/verify-sdks-swift-conformance-pbx.log
  run_logged xcframework scripts/build-apple-xcframework.sh --macos-only || return 1
  run_logged build swift build --package-path platforms/swift --build-tests || return 1
  run_logged test scripts/with-testproxy.sh swift test --package-path platforms/swift || return 1
  # The other test targets register the PBX's accounts too, so the conformance target runs alone here.
  run_logged conformance-pbx env WISESIP_TEST_SERVER="${WISESIP_PBX_HOST:-127.0.0.1}:5070" \
    WISESIP_TEST_SERVER_KIND=pbx WISESIP_TEST_USERS=1111:test1111,1112:test1112,1113:test1113,1114:test1114 \
    swift test --package-path platforms/swift --filter WiseSipConformanceTests || return 1
  local tls_log=.logs/verify-sdks-swift-tls-pbx.log ca_file
  ca_file="$(swift_pbx_ca_file)"
  if [[ ! -f "$ca_file" ]]; then
    STAGE_REASON="the PBX's CA is not at $ca_file (set WISESIP_CA_FILE; the PBX writes it with scripts/run-pbx.sh)"
    return 1
  fi
  run_logged tls-pbx env WISESIP_PBX_TLS=1 WISESIP_CA_FILE="$ca_file" \
    swift test --package-path platforms/swift --filter TLSRegistrationTests || return 1
  if ! grep -q 'Test run with 2 tests in 1 suite passed' "$tls_log"; then
    STAGE_REASON="the TLS registration test did not run both tests (a skip counts as no run) (log: $tls_log)"
    return 1
  fi
  if ! grep -q 'CONFORMANCE TOTAL pass=17 skip=0 fail=0' "$proxy_log"; then
    STAGE_REASON="the test proxy run did not total pass=17 skip=0 fail=0 (log: $proxy_log)"
    return 1
  fi
  if ! grep -q 'CONFORMANCE TOTAL pass=16 skip=1 fail=0' "$pbx_log"; then
    STAGE_REASON="the PBX run did not total pass=16 skip=1 fail=0 (log: $pbx_log)"
    return 1
  fi
  swift_quickstart_pair || return 1
}
