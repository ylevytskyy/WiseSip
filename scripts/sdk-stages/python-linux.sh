#!/usr/bin/env bash
# Stage python-linux: the Python SDK's wheel built in a linux/arm64 container, installed into a fresh virtual
# environment there, and its tests run on the test proxy (15 scenarios pass) and the PBX (14 pass, 1 skipped; accounts 1141 to 1144, shared with the python stage, which never runs at the same time).
# shellcheck disable=SC2034,SC2329  # variables and stage_* are read by scripts/verify-sdks.sh
STAGE_ORDER_python_linux=61
STAGE_NEEDS_PBX_python_linux=1
STAGE_ACCOUNTS_python_linux="1035 1037 1141 1142 1143 1144"

stage_python_linux() {
  local proxy_log=.logs/verify-python-linux-pytest.log pbx_log=.logs/verify-python-linux-conformance-pbx.log
  run_logged python-linux-run scripts/verify-python-linux.sh || return 1
  if ! grep -q 'CONFORMANCE TOTAL pass=15 skip=0 fail=0' "$proxy_log"; then
    STAGE_REASON="the test proxy run did not total pass=15 skip=0 fail=0 (log: $proxy_log)"
    return 1
  fi
  if ! grep -q 'CONFORMANCE TOTAL pass=14 skip=1 fail=0' "$pbx_log"; then
    STAGE_REASON="the PBX run did not total pass=14 skip=1 fail=0 (log: $pbx_log)"
    return 1
  fi
}
