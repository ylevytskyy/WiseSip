#!/usr/bin/env bash
# Stage ice-kotlin: the Kotlin sample on an Android emulator makes a relay-only call (scripts/lib/sdk-ice.sh).
# shellcheck disable=SC2034,SC2329  # variables and functions are read by scripts/verify-sdks.sh and scripts/lib/sdk-ice.sh
STAGE_ORDER_ice_kotlin=86
STAGE_NEEDS_PBX_ice_kotlin=0
STAGE_ACCOUNTS_ice_kotlin=""
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/sdk-ice.sh"
# shellcheck disable=SC1091  # the app is built as for its encrypted calls
source "$(dirname "${BASH_SOURCE[0]}")/srtp-kotlin.sh"

ice_kotlin_launch() {
  srtp_kotlin_run "$1" "$2" "$3" "$4" "port=$ICE_SIP_PORT" ice=relayOnly turn_host=10.0.2.2 "turn_port=$ICE_TURN_PORT" \
    "turn_user=$TURN_USER" "turn_password=$TURN_PASSWORD"
}

stage_ice_kotlin() { ice_stage srtp_kotlin_build ice_kotlin_launch; }
