#!/usr/bin/env bash
# Stage ice-expo-android: the Expo Messenger on an Android emulator makes two relay-only calls (scripts/lib/sdk-ice.sh).
# shellcheck disable=SC2034,SC2329  # variables and functions are read by scripts/verify-sdks.sh and scripts/lib/sdk-ice.sh
STAGE_ORDER_ice_expo_android=88
STAGE_NEEDS_PBX_ice_expo_android=0
STAGE_ACCOUNTS_ice_expo_android=""
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/sdk-ice.sh"
# shellcheck disable=SC1091  # the app is built as for its encrypted calls
source "$(dirname "${BASH_SOURCE[0]}")/srtp-expo-android.sh"

# ice_expo_android <turn|turn-later> <what srtp_expo_run takes first>...
ice_expo_android() {
  srtp_expo_run android "${@:2}" "$ICE_SIP_PORT" \
    "transport=udp&ice=relayOnly&follow-network=1&$1=$(srtp_encode "$TURN_USER:$TURN_PASSWORD@10.0.2.2:$ICE_TURN_PORT")"
}

ice_expo_android_launch() { ice_expo_android turn "$@"; }
ice_expo_android_later() { ice_expo_android turn-later "$@"; }

stage_ice_expo_android() { ice_stage srtp_expo_android_build ice_expo_android_launch ice_expo_android_later; }
