#!/usr/bin/env bash
# Stage ice-python: the Python SDK on this machine makes a relay-only call (scripts/lib/sdk-ice.sh), and must hear the far end's tone.
# shellcheck disable=SC2034,SC2329  # variables and functions are read by scripts/verify-sdks.sh and scripts/lib/sdk-ice.sh
STAGE_ORDER_ice_python=86
STAGE_NEEDS_PBX_ice_python=0
STAGE_ACCOUNTS_ice_python=""
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/sdk-ice.sh"

ice_python_build() { run_logged python-build scripts/build-python-sdk.sh; }

ice_python_launch() {
  uv run --project platforms/python python scripts/lib/ice-python-call.py "$2" "$3" "$ICE_SIP_PORT" "$ICE_TURN_PORT" \
    "$TURN_USER" "$TURN_PASSWORD" "$(ice_heard_wav)" >"$4" 2>&1 &
  SRTP_APP_PID=$!
}

stage_ice_python() { ice_stage ice_python_build ice_python_launch && ice_heard; }
