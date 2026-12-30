#!/usr/bin/env bash
# Stage ice-swift: the Swift Messenger sample on the iOS simulator makes a relay-only call (scripts/lib/sdk-ice.sh).
# shellcheck disable=SC2034,SC2329  # variables and functions are read by scripts/verify-sdks.sh and scripts/lib/sdk-ice.sh
STAGE_ORDER_ice_swift=85
STAGE_NEEDS_PBX_ice_swift=0
STAGE_ACCOUNTS_ice_swift=""
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/sdk-ice.sh"
# shellcheck disable=SC1091  # the app is built as for its encrypted calls
source "$(dirname "${BASH_SOURCE[0]}")/srtp-swift.sh"

ice_swift_launch() {
  local name="$1" me="$2" far="$3" log="$4"
  xcrun simctl terminate "$SRTP_UDID" com.wisesip.messenger >/dev/null 2>&1 || true
  # simctl ends with the app, which ends itself after its script.
  xcrun simctl launch --console "$SRTP_UDID" com.wisesip.messenger --data-dir "$SRTP_DIR/swift-$name" \
    --account "$me:test$me@127.0.0.1:$ICE_SIP_PORT" --transport udp --ice relayOnly --follow-network \
    --turn "$TURN_USER:$TURN_PASSWORD@127.0.0.1:$ICE_TURN_PORT" --synthetic --script "$(srtp_script "$far")" >"$log" 2>&1 &
  SRTP_APP_PID=$!
}

stage_ice_swift() { ice_stage srtp_swift_build ice_swift_launch; }
