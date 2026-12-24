#!/usr/bin/env bash
# Stage srtp-expo-android: the Expo Messenger on an Android emulator makes an SDES and a DTLS call (scripts/lib/sdk-srtp.sh).
# shellcheck disable=SC2034,SC2329  # variables and functions are read by scripts/verify-sdks.sh and scripts/lib/sdk-srtp.sh
STAGE_ORDER_srtp_expo_android=84
STAGE_NEEDS_PBX_srtp_expo_android=1
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/sdk-srtp.sh"
STAGE_ACCOUNTS_srtp_expo_android="$SRTP_ACCOUNTS"

srtp_expo_android_build() {
  run_logged core scripts/build-android-core.sh || return 1
  srtp_emulator || return 1
  run_logged build scripts/run-expo-messenger.sh --android --build-only
}

srtp_expo_android_launch() { srtp_expo android "$@"; }

stage_srtp_expo_android() { srtp_stage srtp_expo_android_build srtp_expo_android_launch; }
