#!/usr/bin/env bash
# Stage android-jvm: the Kotlin SDK's session layer and conformance runner on this machine's JVM, against the host build of the
# JNI library: the unit tests on the test proxy (ConformanceTest passes 17: 01-13, the two Bridge scenarios and the two of messages), the unit tests of :wisesip-telecom (9: the controller,
# the notifier, the config; none failed or skipped), then ConformanceTest on the PBX with accounts 1121-1124 (16 pass, 1 skipped).
# shellcheck disable=SC2034,SC2329  # variables and stage_* are read by scripts/verify-sdks.sh
STAGE_ORDER_android_jvm=70
STAGE_NEEDS_PBX_android_jvm=1
STAGE_ACCOUNTS_android_jvm="1041 1043 1121 1122 1123 1124"
ANDROID_JVM_TELECOM_TESTS=9

stage_android_jvm() {
  local proxy_log=.logs/verify-sdks-android-jvm-testproxy.log pbx_log=.logs/verify-sdks-android-jvm-pbx.log
  local gradle=platforms/android/gradlew
  run_logged android-jvm-core scripts/build-android-core.sh || return 1
  run_logged android-jvm-testproxy scripts/with-testproxy.sh "$gradle" -p platforms/android :wisesip:testDebugUnitTest || return 1
  local telecom_results=platforms/android/wisesip-telecom/build/test-results/testDebugUnitTest tests failed skipped
  rm -rf "$telecom_results"
  run_logged android-jvm-telecom scripts/with-testproxy.sh "$gradle" -p platforms/android :wisesip-telecom:testDebugUnitTest || return 1
  # android_count is defined in scripts/sdk-stages/android.sh (sourced with this file by scripts/verify-sdks.sh).
  read -r tests failed skipped < <(android_count "$telecom_results")
  echo "NOTE android-jvm: telecom unit tests=$tests failed=$failed skipped=$skipped"
  if [[ $tests -ne $ANDROID_JVM_TELECOM_TESTS || $failed -ne 0 || $skipped -ne 0 ]]; then
    STAGE_REASON="the Telecom unit tests ran $tests (want $ANDROID_JVM_TELECOM_TESTS) with $failed failed and $skipped skipped (results: $telecom_results)"
    return 1
  fi
  run_logged android-jvm-pbx env WISESIP_TEST_SERVER="${WISESIP_PBX_HOST:-127.0.0.1}:5070" \
    WISESIP_TEST_SERVER_KIND=pbx WISESIP_TEST_USERS=1121:test1121,1122:test1122,1123:test1123,1124:test1124 \
    "$gradle" -p platforms/android :wisesip:testDebugUnitTest --tests '*ConformanceTest*' || return 1
  if ! grep -q 'CONFORMANCE TOTAL pass=17 skip=0 fail=0' "$proxy_log"; then
    STAGE_REASON="the test proxy run did not total pass=17 skip=0 fail=0 (log: $proxy_log)"
    return 1
  fi
  if ! grep -q 'CONFORMANCE TOTAL pass=16 skip=1 fail=0' "$pbx_log"; then
    STAGE_REASON="the PBX run did not total pass=16 skip=1 fail=0 (log: $pbx_log)"
    return 1
  fi
}
