#!/usr/bin/env bash
# Stage ice-dotnet: platforms/dotnet/tests/IceCall makes a relay-only call (scripts/lib/sdk-ice.sh) from a container on the
# network of the run's PBX, and must hear the far end's tone.
# shellcheck disable=SC2034,SC2329  # variables and functions are read by scripts/verify-sdks.sh and scripts/lib/sdk-ice.sh
STAGE_ORDER_ice_dotnet=86
STAGE_NEEDS_PBX_ice_dotnet=0
STAGE_ACCOUNTS_ice_dotnet=""
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/sdk-ice.sh"

ice_dotnet_build() { run_logged build scripts/dotnet.sh build tests/IceCall -c Release; }

ice_dotnet_launch() {
  local me="$2" far="$3" log="$4"
  # Inside the container the checkout is /work.
  WISESIP_DOTNET_NETWORK="$NAT-out" scripts/dotnet.sh run --no-build --project tests/IceCall -c Release -- \
    "$me" "test$me" "$PBX_IP" 5070 "$far" "$SERVER_IP" 3478 "$TURN_USER" "$TURN_PASSWORD" "/work/$(ice_heard_wav)" >"$log" 2>&1 &
  SRTP_APP_PID=$!
}

stage_ice_dotnet() { ice_stage ice_dotnet_build ice_dotnet_launch && ice_heard; }
