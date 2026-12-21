#!/usr/bin/env bash
# Stage push: the Push Gateway. Its tests on the stand-in PBX and on the Docker Asterisk (the gateway's enrolment on the real
# PBX, and the call to a sleeping app: the push, the wait, the delivery), the push sender's tests (a Cargo workspace of
# its own, `push-sender/`, against local servers that play Apple and Google), the gateway image and its compose project
# on the Asterisk (scripts/verify-gateway-image.sh: the doctor, the HTTPS enrolment, a woken call, the real sender), and the
# dependency checks.
# shellcheck disable=SC2034,SC2329  # variables and stage_* are read by scripts/verify-sdks.sh
STAGE_ORDER_push=90
STAGE_NEEDS_PBX_push=1
STAGE_ACCOUNTS_push="1071 1073"

stage_push() {
  local pbx_log=.logs/verify-sdks-push-gateway-pbx.log
  run_logged push-gateway cargo test -p wisesip-gateway --release || return 1
  run_logged push-gateway-pbx env WISESIP_TEST_SERVER="${WISESIP_PBX_HOST:-127.0.0.1}:5070" \
    WISESIP_TEST_SERVER_KIND=pbx WISESIP_TEST_USERS=1071:test1071,1073:test1073 \
    cargo test -p wisesip-gateway --release --test enrol --test wake || return 1
  # The test that needs the real PBX prints "skipped" when it is not there: here it must have run.
  if grep -q 'skipped: this test needs the Docker Asterisk' "$pbx_log"; then
    STAGE_REASON="a test that needs the Docker Asterisk was skipped on the PBX run (log: $pbx_log)"
    return 1
  fi
  run_logged push-sender cargo test --release --manifest-path push-sender/Cargo.toml || return 1
  run_logged gateway-image scripts/verify-gateway-image.sh || return 1
  run_logged push-deny cargo deny check || return 1
  run_logged push-sender-deny bash -c 'cd push-sender && cargo deny check' || return 1
}
