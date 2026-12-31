#!/usr/bin/env bash
# Stage ice-expo-ios: the Expo Messenger on the iOS simulator makes two relay-only calls (scripts/lib/sdk-ice.sh).
# shellcheck disable=SC2034,SC2329  # variables and functions are read by scripts/verify-sdks.sh and scripts/lib/sdk-ice.sh
STAGE_ORDER_ice_expo_ios=87
STAGE_NEEDS_PBX_ice_expo_ios=0
STAGE_ACCOUNTS_ice_expo_ios=""
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/sdk-ice.sh"
# shellcheck disable=SC1091  # the app is built as for its encrypted calls
source "$(dirname "${BASH_SOURCE[0]}")/srtp-expo-ios.sh"

# ice_expo_ios <turn|turn-later> <what srtp_expo_run takes first>...
ice_expo_ios() {
  srtp_expo_run ios "${@:2}" "$ICE_SIP_PORT" "transport=udp&ice=relayOnly&follow-network=1&$1=$TURN_USER:$TURN_PASSWORD@127.0.0.1:$ICE_TURN_PORT"
}
ice_expo_ios_launch() { ice_expo_ios turn "$@"; }
ice_expo_ios_later() { ice_expo_ios turn-later "$@"; }

stage_ice_expo_ios() { ice_stage srtp_expo_ios_build ice_expo_ios_launch ice_expo_ios_later; }
