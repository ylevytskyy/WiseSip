#!/usr/bin/env bash
# Stage python: the Python SDK's tests on the test proxy (the conformance test plays 15 scenarios of 15, four users),
# then the conformance test on the PBX (14 pass, 1 skipped; accounts 1141 to 1144; 1031 and 1033 stay in the account list).
# shellcheck disable=SC2034,SC2329  # variables and stage_* are read by scripts/verify-sdks.sh
STAGE_ORDER_python=60
STAGE_NEEDS_PBX_python=1
STAGE_ACCOUNTS_python="1031 1033 1141 1142 1143 1144"

stage_python() {
  local proxy_log=.logs/verify-sdks-python-pytest.log pbx_log=.logs/verify-sdks-python-conformance-pbx.log
  # test_abi reads target/abi-layout.txt: made here, so the stage does not depend on an earlier stage having run it.
  run_logged python-abi-layout scripts/abi-layout.sh || return 1
  run_logged python-build scripts/build-python-sdk.sh || return 1
  # -s: the runner's CONFORMANCE lines are printed, and the gate reads them. The tests start the proxy
  # themselves, so the variables of an earlier run must not leak in.
  run_logged python-pytest env -u WISESIP_TEST_SERVER -u WISESIP_TEST_SERVER_KIND -u WISESIP_TEST_USERS \
    uv run --project platforms/python pytest -s platforms/python/tests || return 1
  run_logged python-conformance-pbx env WISESIP_TEST_SERVER="${WISESIP_PBX_HOST:-127.0.0.1}:5070" \
    WISESIP_TEST_SERVER_KIND=pbx WISESIP_TEST_USERS=1141:test1141,1142:test1142,1143:test1143,1144:test1144 \
    uv run --project platforms/python pytest -s platforms/python/tests/conformance/test_conformance.py || return 1
  if ! grep -q 'CONFORMANCE TOTAL pass=15 skip=0 fail=0' "$proxy_log"; then
    STAGE_REASON="the test proxy run did not total pass=15 skip=0 fail=0 (log: $proxy_log)"
    return 1
  fi
  if ! grep -q 'CONFORMANCE TOTAL pass=14 skip=1 fail=0' "$pbx_log"; then
    STAGE_REASON="the PBX run did not total pass=14 skip=1 fail=0 (log: $pbx_log)"
    return 1
  fi
}
