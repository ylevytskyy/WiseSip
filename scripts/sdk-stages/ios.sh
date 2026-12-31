#!/usr/bin/env bash
# Stage ios: the Swift package on an iOS simulator (scripts/ios-simulator.sh): the Core as an XCFramework with all three
# slices, every test of the package under the test proxy (the conformance scenarios of scenarios/, bridge/ and messages/ included: 17 pass), then the
# conformance tests alone on the PBX with the accounts 1111 to 1114 (16 pass, 1 skipped). The proxy run must pass exactly IOS_EXPECTED_TESTS tests.
# xcodebuild hands a test the environment variables that carry the prefix TEST_RUNNER_ (without the prefix).
# Then the Expo sample (platforms/expo/wise_sip_demo, scripts/run-expo-sample.sh --ios) runs on the simulator against the PBX: as 1061 it
# calls 9001 (the echo), and as 1061 with auto-answer it takes a call that the macOS demo places as 1063; each console must show
# EXPO_CALL decoded >= 30 and audio_frames >= 100. The sample logs no line of its own for a ringing call: the incoming call is
# proved by those counters. (The push wake-up, M9.6, left with the iOS quickstart: specs/platform-sdks/debt.md T56.)
# The simulator is $WS_SIM_UDID when set (`ws-sim wise-sip -- scripts/verify-sdks.sh ios`), else scripts/ios-simulator.sh's.
# shellcheck disable=SC2034,SC2329,SC2016  # variables and stage_* are read by scripts/verify-sdks.sh; bash -c bodies expand in the child
STAGE_ORDER_ios=50
STAGE_NEEDS_PBX_ios=1
STAGE_ACCOUNTS_ios="1061 1063 1111 1112 1113 1114"
# The tests of the proxy run (observed 2026-11-28): WiseSipTests 56, WiseSipConformanceTests 21, WiseSipCallKitTests 10,
# WiseSipPushTests 12. Keep in step with the tests.
IOS_EXPECTED_TESTS=375

IOS_APP_BUNDLE=org.wisesip.sample.expo
IOS_PBX_CONTAINER="${PBX_CONTAINER:-wisesip-asterisk}"
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/pbx-channels.sh"
IOS_CALL_SECONDS=40
# The macOS far end is the demo: it takes --auto-register and has no --no-callkit.
IOS_MAC_DEMO_OPTIONS=(--server "${WISESIP_PBX_HOST:-127.0.0.1}" --port 5070 --synthetic --auto-register)
IOS_APP_PID=""
IOS_MAC_PID=""
IOS_UDID=""

# ios_xcodebuild_test <udid> [xcodebuild option...]: the package's tests on the simulator; the WISESIP_TEST_* values of the
# caller reach the tests as TEST_RUNNER_WISESIP_TEST_*.
ios_xcodebuild_test() {
  local udid="$1"
  shift
  (
    cd platforms/swift || exit 1
    export TEST_RUNNER_WISESIP_TEST_SERVER="$WISESIP_TEST_SERVER" TEST_RUNNER_WISESIP_TEST_SERVER_KIND="$WISESIP_TEST_SERVER_KIND" \
      TEST_RUNNER_WISESIP_TEST_USERS="$WISESIP_TEST_USERS"
    # SystemTrustTests needs the internet and a registrar of its own: scripts/verify-mobile-tls.sh runs it.
    xcodebuild test -scheme WiseSip-Package -destination "platform=iOS Simulator,id=$udid" \
      -skip-testing:WiseSipTests/SystemTrustTests "$@"
  )
}

# ios_test_totals_ok <log> <expected>: the test run in <log> passed exactly <expected> tests (summed over the test bundles),
# with the suites of the audio session and of CallKit among them, and no failed or skipped test. A suite that is deleted
# or compiled out lowers the sum (and drops its suite line), so the stage no longer passes on an exit code alone.
ios_test_totals_ok() {
  local log="$1" expected="$2" total suite
  total="$(sed -nE 's/^✔ Test run with ([0-9]+) tests? in .*/\1/p' "$log" | awk '{ sum += $1 } END { print sum + 0 }')"
  if [[ "$total" != "$expected" ]]; then
    STAGE_REASON="the iOS test run passed $total tests, expected $expected: a suite is gone or a test was added (IOS_EXPECTED_TESTS in scripts/sdk-stages/ios.sh) (log: $log)"
    return 1
  fi
  for suite in AudioSessionTests SystemCallControllerTests WakeCoordinatorTests GatewayClientTests; do
    if ! grep -q "^✔ Suite $suite passed" "$log"; then
      STAGE_REASON="the iOS test run has no passed suite $suite (log: $log)"
      return 1
    fi
  done
  if grep -Eq '^✘|^[^ ]+ Test .* skipped|Test run with .* failed' "$log"; then
    STAGE_REASON="the iOS test run has a failed or skipped test (log: $log)"
    return 1
  fi
}

# ios_thresholds_ok <log>: one EXPO_CALL line of the console has decoded >= 30 and audio_frames >= 100.
ios_thresholds_ok() {
  awk '/EXPO_CALL / {
         d = -1; a = -1
         for (i = 1; i <= NF; i++) {
           if ($i ~ /^decoded=/) { v = $i; sub(/^decoded=/, "", v); d = v + 0 }
           if ($i ~ /^audio_frames=/) { v = $i; sub(/^audio_frames=/, "", v); a = v + 0 }
         }
         if (d >= 30 && a >= 100) ok = 1
       }
       END { exit ok ? 0 : 1 }' "$1"
}

# ios_wait <log> <seconds> <ERE|thresholds> [pid]: waits until the console log has the line (or the thresholds);
# with a pid, stops waiting (fails) once that process is gone and the log still lacks it.
ios_wait() {
  local log="$1" seconds="$2" what="$3" pid="${4:-}" t=0 gone=0
  while [[ $t -lt $seconds ]]; do
    if [[ "$what" == thresholds ]]; then
      ! ios_thresholds_ok "$log" || return 0
    else
      ! grep -Eq "$what" "$log" || return 0
    fi
    # The log was read once after the process was seen gone: its last lines are not missed.
    [[ $gone -eq 0 ]] || return 1
    if [[ -n "$pid" ]] && ! kill -0 "$pid" 2>/dev/null; then gone=1; continue; fi
    sleep 1
    t=$((t + 1))
  done
  return 1
}

# ios_app_start <log> <query tail>: scripts/run-expo-sample.sh --ios in the background (it builds what is missing, installs, starts
# Metro and launches); returns once Metro has bundled the app (the build and the bundling are not part of the time the console gets).
ios_app_start() {
  local log="$1" query="accounts=1061:test1061&server=${WISESIP_PBX_HOST:-127.0.0.1}&port=5070&transport=udp&synthetic=1&auto-register=1&$2"
  : >"$log"
  scripts/run-expo-sample.sh --ios --log "$log" -- "$query" >"${log%.log}.out" 2>&1 &
  IOS_APP_PID=$!
  if ! ios_wait "$log" "${IOS_APP_START_SECONDS:-3000}" '^LAUNCHED' "$IOS_APP_PID"; then
    STAGE_REASON="scripts/run-expo-sample.sh --ios did not launch the app (log: $log); last lines: $(tail -n 5 "${log%.log}.out" | tr '\n' '|')"
    return 1
  fi
  if ! ios_wait "$log" 300 'iOS Bundled' "$IOS_APP_PID"; then
    STAGE_REASON="Metro did not bundle the Expo sample within 300 s (log: $log)"
    return 1
  fi
}

# ios_app_stop <udid>: ends the app (by bundle id) and the script's console, the macOS peer (by pid), and clears the PBX's contacts
# and calls (a peer that is stopped without a BYE leaves its call at the PBX, and the calls left use up its RTP ports: T40).
ios_app_stop() {
  local udid="$1"
  if [[ -n "$IOS_MAC_PID" ]]; then
    # First, while the iOS app still runs: SIGTERM asks the macOS app to stop its phone, which hangs up the call (a BYE the app
    # answers). It may hang when no one answers its termination, so SIGKILL follows.
    kill "$IOS_MAC_PID" 2>/dev/null || true
    for _ in $(seq 1 50); do kill -0 "$IOS_MAC_PID" 2>/dev/null || break; sleep 0.1; done
    kill -9 "$IOS_MAC_PID" 2>/dev/null || true
  fi
  xcrun simctl terminate "$udid" "$IOS_APP_BUNDLE" >/dev/null 2>&1 || true
  [[ -z "$IOS_APP_PID" ]] || { sleep 1; kill "$IOS_APP_PID" 2>/dev/null || true; wait "$IOS_APP_PID" 2>/dev/null || true; }
  [[ -z "$IOS_MAC_PID" ]] || wait "$IOS_MAC_PID" 2>/dev/null || true
  IOS_APP_PID="" IOS_MAC_PID=""
  # The calls before the contacts: a call whose contact is gone could not be hung up (T40).
  pbx_hang_up_channels "$IOS_PBX_CONTAINER" || true
  docker exec "$IOS_PBX_CONTAINER" asterisk -rx 'database deltree registrar/contact' >/dev/null 2>&1 || true
}

# ios_app_calls_echo <udid>: the sample, as 1061, dials 9001 by itself; its console reaches the thresholds; the screenshot is taken.
ios_app_calls_echo() {
  local udid="$1" log=.logs/verify-sdks-ios-expo-echo.log rc=0
  ios_app_start "$log" "script=wait=4,call=9001" || { ios_app_stop "$udid"; return 1; }
  ios_wait "$log" "$IOS_CALL_SECONDS" thresholds "$IOS_APP_PID" || rc=$?
  # --display=primary: a simulator with two screens (the iPhone Duo) refuses a screenshot without it.
  if [[ $rc -eq 0 ]]; then xcrun simctl io "$udid" screenshot --display=primary .logs/ios-expo-call.png >/dev/null 2>&1 || rc=$?; fi
  ios_app_stop "$udid"
  if [[ $rc -ne 0 ]]; then
    STAGE_REASON="the Expo sample's call to 9001 did not reach decoded>=30 and audio_frames>=100 within ${IOS_CALL_SECONDS} s, or no screenshot (log: $log)"
    return 1
  fi
  [[ -s .logs/ios-expo-call.png ]] || { STAGE_REASON="no screenshot .logs/ios-expo-call.png"; return 1; }
}

# ios_app_is_called <udid> <macos app>: the sample (no script, auto-answer) registers as 1061; the macOS demo, as 1063, calls 1061;
# the sample's console reaches the thresholds too.
ios_app_is_called() {
  local udid="$1" mac_app="$2" log=.logs/verify-sdks-ios-expo-incoming.log rc=0 t=0
  ios_app_start "$log" "auto-answer=1" || { ios_app_stop "$udid"; return 1; }
  # The sample logs no line for its registration: the PBX's contact for 1061 shows it.
  until docker exec "$IOS_PBX_CONTAINER" asterisk -rx 'database show registrar/contact' 2>/dev/null | grep -q '/registrar/contact/1061;@'; do
    t=$((t + 1))
    [[ $t -lt 30 ]] || { rc=1; break; }
    sleep 1
  done
  if [[ $rc -eq 0 ]]; then
    "$mac_app/Contents/MacOS/WiseSipDemo" --user 1063 --password test1063 "${IOS_MAC_DEMO_OPTIONS[@]}" \
      --auto-call 1061 >.logs/verify-sdks-ios-expo-macos.log 2>&1 &
    IOS_MAC_PID=$!
    ios_wait "$log" "$IOS_CALL_SECONDS" thresholds "$IOS_APP_PID" || rc=$?
  fi
  ios_app_stop "$udid"
  if [[ $rc -ne 0 ]]; then
    STAGE_REASON="the Expo sample did not register as 1061 and reach decoded>=30 and audio_frames>=100 for a call from the macOS demo (log: $log)"
    return 1
  fi
}

# ios_stage_cleanup: ends the sample app and the macOS peer a run left (on failure, or when interrupted).
ios_stage_cleanup() {
  [[ -z "$IOS_APP_PID" && -z "$IOS_MAC_PID" ]] || ios_app_stop "$IOS_UDID"
}

# stage_ios: the body below; the sample app and the macOS peer are stopped on success, on failure and when the run is
# interrupted (the trap; the same pattern as stage_android).
stage_ios() {
  local rc=0
  trap ios_stage_cleanup EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  ios_stage_body || rc=$?
  ios_stage_cleanup
  trap - EXIT INT TERM
  return "$rc"
}

ios_stage_body() {
  local proxy_log=.logs/verify-sdks-ios-test.log pbx_log=.logs/verify-sdks-ios-conformance-pbx.log udid
  local mac_app
  # The macOS demo first: its script rebuilds the XCFramework with the macOS slice alone, the full one follows.
  run_logged macos-demo-build scripts/run-macos-sample.sh --no-open || return 1
  mac_app="$(tail -n 1 .logs/verify-sdks-ios-macos-demo-build.log)"
  run_logged xcframework scripts/build-apple-xcframework.sh || return 1
  if [[ -n "${WS_SIM_UDID:-}" ]]; then
    udid="$WS_SIM_UDID"
  else
    udid="$(scripts/ios-simulator.sh 2>.logs/verify-sdks-ios-simulator.err)" || { STAGE_REASON="scripts/ios-simulator.sh failed: $(cat .logs/verify-sdks-ios-simulator.err)"; return 1; }
  fi
  IOS_UDID="$udid"
  echo "NOTE ios: simulator $udid"
  run_logged test scripts/with-testproxy.sh bash -c 'source scripts/sdk-stages/ios.sh; ios_xcodebuild_test "$1"' _ "$udid" || return 1
  # The other test targets register the PBX's accounts too, so the conformance target runs alone here.
  run_logged conformance-pbx env WISESIP_TEST_SERVER="${WISESIP_PBX_HOST:-127.0.0.1}:5070" \
    WISESIP_TEST_SERVER_KIND=pbx WISESIP_TEST_USERS=1111:test1111,1112:test1112,1113:test1113,1114:test1114 \
    bash -c 'source scripts/sdk-stages/ios.sh; ios_xcodebuild_test "$1" -only-testing:WiseSipConformanceTests' _ "$udid" || return 1
  ios_test_totals_ok "$proxy_log" "$IOS_EXPECTED_TESTS" || return 1
  if ! grep -q 'CONFORMANCE TOTAL pass=17 skip=0 fail=0' "$proxy_log"; then
    STAGE_REASON="the test proxy run did not total pass=17 skip=0 fail=0 (log: $proxy_log)"
    return 1
  fi
  if ! grep -q 'CONFORMANCE TOTAL pass=16 skip=1 fail=0' "$pbx_log"; then
    STAGE_REASON="the PBX run did not total pass=16 skip=1 fail=0 (log: $pbx_log)"
    return 1
  fi
  ios_app_calls_echo "$udid" || return 1
  ios_app_is_called "$udid" "$mac_app" || return 1
  # The macOS peer must end its call itself on SIGTERM: killed instead, its call stays at the PBX (T40).
  run_logged demo-sigterm scripts/tests/demo-sigterm.sh "$mac_app" || return 1
}
