#!/usr/bin/env bash
# Stage srtp-python: the Python SDK on this machine makes an SDES and a DTLS call (scripts/lib/sdk-srtp.sh), each after what must be
# refused: a registration while the CA of the PBX is not trusted, a plain call, and a call with the other key exchange.
# shellcheck disable=SC2034,SC2329  # variables and functions are read by scripts/verify-sdks.sh and scripts/lib/sdk-srtp.sh
STAGE_ORDER_srtp_python=85
STAGE_NEEDS_PBX_srtp_python=1
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/sdk-srtp.sh"
STAGE_ACCOUNTS_srtp_python="$SRTP_ACCOUNTS"

srtp_python_build() { run_logged python-build scripts/build-python-sdk.sh; }

srtp_python_launch() {
  local keys="$1" me="$2" far="$3" log="$4"
  uv run --project platforms/python python scripts/lib/srtp-python-call.py "$keys" "$me" "$far" "$SRTP_TLS_PORT" "$SRTP_DIR/ca.pem" \
    >"$log" 2>&1 &
  SRTP_APP_PID=$!
}

stage_srtp_python() {
  local keys log
  srtp_stage srtp_python_build srtp_python_launch || return 1
  for keys in sdes dtls; do
    log=".logs/verify-sdks-srtp-python-$keys-app.log"
    if [[ "$(grep -c '^REFUSED ' "$log")" != 3 ]] || ! grep -q '^ENDED local_hangup' "$log"; then
      STAGE_REASON="$keys: the program did not see three refusals and the end of its call (log: $log)"
      return 1
    fi
  done
}
