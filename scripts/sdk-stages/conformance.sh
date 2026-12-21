#!/usr/bin/env bash
# Stage conformance: the reference runner against the test proxy (17 scenarios pass) and the PBX (16 pass, 1 skipped).
# Its PBX run is played from a container on the PBX's Docker network (scripts/conformance-in-network.sh, B28).
# shellcheck disable=SC2034,SC2329  # variables and stage_* are read by scripts/verify-sdks.sh
STAGE_ORDER_conformance=30
STAGE_NEEDS_PBX_conformance=1
STAGE_ACCOUNTS_conformance="1081 1082 1083 1084"
STAGE_PBX_IN_NETWORK_conformance=1

stage_conformance() {
  local proxy_log=.logs/verify-sdks-conformance-testproxy.log pbx_log=.logs/verify-sdks-conformance-pbx.log
  run_logged conformance-testproxy scripts/with-testproxy.sh \
    cargo test -p wisesip-abi --release --test conformance -- --nocapture || return 1
  run_logged conformance-pbx scripts/conformance-in-network.sh || return 1
  if ! grep -q 'CONFORMANCE TOTAL pass=17 skip=0 fail=0' "$proxy_log"; then
    STAGE_REASON="the test proxy run did not total pass=17 skip=0 fail=0 (log: $proxy_log)"
    return 1
  fi
  if ! grep -q 'CONFORMANCE TOTAL pass=16 skip=1 fail=0' "$pbx_log"; then
    STAGE_REASON="the PBX run did not total pass=16 skip=1 fail=0 (log: $pbx_log)"
    return 1
  fi
}
