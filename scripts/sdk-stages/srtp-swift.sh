#!/usr/bin/env bash
# Stage srtp-swift: the Swift Messenger sample on the iOS simulator makes an SDES and a DTLS call (scripts/lib/sdk-srtp.sh).
# shellcheck disable=SC2034,SC2329  # variables and functions are read by scripts/verify-sdks.sh and scripts/lib/sdk-srtp.sh
STAGE_ORDER_srtp_swift=81
STAGE_NEEDS_PBX_srtp_swift=1
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/sdk-srtp.sh"
STAGE_ACCOUNTS_srtp_swift="$SRTP_ACCOUNTS"

srtp_swift_build() {
  local app=platforms/swift/Examples/Messenger derived=platforms/swift/.build/xcode-messenger-iphone-run
  srtp_simulator || return 1
  run_logged xcframework scripts/build-apple-xcframework.sh || return 1
  run_logged generate bash -c "cd '$app' && xcodegen generate --quiet" || return 1
  run_logged build xcodebuild build -project "$app/Messenger.xcodeproj" -scheme WiseSipMessenger -destination "id=$SRTP_UDID" \
    -derivedDataPath "$derived" SWIFT_TREAT_WARNINGS_AS_ERRORS=YES || return 1
  run_logged install xcrun simctl install "$SRTP_UDID" "$derived/Build/Products/Debug-iphonesimulator/WiseSipMessenger.app"
}

srtp_swift_launch() {
  local keys="$1" me="$2" far="$3" log="$4"
  xcrun simctl terminate "$SRTP_UDID" com.wisesip.messenger >/dev/null 2>&1 || true
  # simctl ends with the app, which ends itself after its script.
  xcrun simctl launch --console "$SRTP_UDID" com.wisesip.messenger --data-dir "$SRTP_DIR/swift-$keys" \
    --account "$me:test$me@127.0.0.1:$SRTP_TLS_PORT" --transport tls --ca-file "$SRTP_DIR/ca.pem" --media-encryption required \
    --key-exchange "$keys" --synthetic --script "$(srtp_script "$far")" >"$log" 2>&1 &
  SRTP_APP_PID=$!
}

stage_srtp_swift() { srtp_stage srtp_swift_build srtp_swift_launch; }
