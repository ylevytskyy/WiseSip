#!/usr/bin/env bash
# Stage srtp-expo-ios: the Expo Messenger on the iOS simulator makes an SDES and a DTLS call (scripts/lib/sdk-srtp.sh).
# shellcheck disable=SC2034,SC2329  # variables and functions are read by scripts/verify-sdks.sh and scripts/lib/sdk-srtp.sh
STAGE_ORDER_srtp_expo_ios=83
STAGE_NEEDS_PBX_srtp_expo_ios=1
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/sdk-srtp.sh"
STAGE_ACCOUNTS_srtp_expo_ios="$SRTP_ACCOUNTS"

srtp_expo_ios_build() {
  srtp_simulator || return 1
  run_logged xcframework scripts/build-apple-xcframework.sh || return 1
  # The marker of the script knows nothing of a new xcframework, so the app is built again.
  run_logged build env WISESIP_EXPO_REBUILD=1 LANG=en_US.UTF-8 LC_ALL=en_US.UTF-8 scripts/run-expo-messenger.sh --ios --build-only
}

srtp_expo_ios_launch() { srtp_expo ios "$@"; }

stage_srtp_expo_ios() { srtp_stage srtp_expo_ios_build srtp_expo_ios_launch; }
