#!/usr/bin/env bash
# Stage move-kotlin: a call of the Kotlin sample goes on when its Android emulator changes networks (followsNetworkChanges).
# The app, 1271, calls 1272, the CLI, with ICE through a PBX and a TURN server of this run's own (scripts/lib/sdk-ice.sh). The
# emulator's Wi-Fi is switched off, so that Android goes over to its mobile network, and on again 15 s later. After both changes
# each end must hear the other again within 10 s, in the same call. Then the same call with the setting off: it must end, and the
# app gets no sound on the mobile network.
# An emulator that was running already gets its Wi-Fi back at the end.
# Logs: .logs/verify-sdks-move-kotlin-<on|off>-<app|run|far>.log, and what the far end heard beside them.
# shellcheck disable=SC2034,SC2329  # variables and functions are read by scripts/verify-sdks.sh and scripts/lib/sdk-ice.sh
STAGE_ORDER_move_kotlin=89
STAGE_NEEDS_PBX_move_kotlin=0
STAGE_ACCOUNTS_move_kotlin=""
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/sdk-ice.sh"
# shellcheck disable=SC1091  # the app is built as for its encrypted calls
source "$(dirname "${BASH_SOURCE[0]}")/srtp-kotlin.sh"
MOVE_LIMIT=10

# move_transport: what Android sends an app's traffic over now, as WIFI or CELLULAR.
move_transport() {
  "$ANDROID_HOME/platform-tools/adb" shell dumpsys connectivity 2>/dev/null | tr -d '\r' | awk '
    /^Active default network: / { id = $4 }
    id && /NetworkAgentInfo/ && index($0, "network{" id "}") && match($0, /Transports: [A-Z_|]+/) { print substr($0, RSTART + 12, RLENGTH - 12); exit }'
}

# move_wifi <enable|disable> <transport to wait for>: prints the emulator's time of the switch.
move_wifi() {
  local adb="$ANDROID_HOME/platform-tools/adb" _
  "$adb" shell 'date +%s.%N' | tr -d '\r'
  "$adb" shell svc wifi "$1" >/dev/null || return 1
  for _ in $(seq 1 60); do
    [[ "$(move_transport)" != "$2" ]] || return 0
    sleep 0.5
  done
  return 1
}

# move_call <on|off>: the call, up, with the far end that waited for it.
move_call() {
  local name="$1" follow=false adb="$ANDROID_HOME/platform-tools/adb" prefix=".logs/verify-sdks-$CURRENT_STAGE-$1"
  [[ "$name" == off ]] || follow=true
  SRTP_APP_LOG="$prefix-app.log"
  rm -f "$SRTP_APP_LOG" "$prefix-far.wav" "$prefix-far.log"
  [[ "$(move_transport)" == WIFI ]] || move_wifi enable WIFI >/dev/null || { STAGE_REASON="$name: the emulator has no Wi-Fi to begin with"; return 1; }
  docker exec "$NAT-far" "$LINUX_BIN" listen --user "$ICE_FAR" --password "test$ICE_FAR" --domain "$PBX_IP" --port 5070 \
    --ice on --auto-answer --max-calls 1 --audio-source tone:880 --audio-sink "file:$prefix-far.wav" --video-source camera \
    >"$prefix-far.log" 2>&1 &
  srtp_wait "$prefix-far.log" '^LISTENING' 15 || { STAGE_REASON="$name: the far end did not register (log: $prefix-far.log)"; return 1; }
  run_logged "$name-run" scripts/run-android-quickstart.sh "user=$ICE_ME" "password=test$ICE_ME" server=10.0.2.2 "port=$ICE_SIP_PORT" \
    ice=on turn_host=10.0.2.2 "turn_port=$ICE_TURN_PORT" "turn_user=$TURN_USER" "turn_password=$TURN_PASSWORD" \
    "follow_network=$follow" synthetic=true "auto_call=$ICE_FAR" no_telecom=true || return 1
  "$adb" logcat -v epoch -s WiseSipQuickstart:V >"$SRTP_APP_LOG" 2>&1 &
  SRTP_APP_PID=$!
  srtp_wait "$SRTP_APP_LOG" 'QUICKSTART_CALL .*audio_frames=[1-9][0-9][0-9]' 40 \
    || { STAGE_REASON="$name: the app's call has no sound to begin with (log: $SRTP_APP_LOG)"; return 1; }
}

move_goes_on() {
  local prefix=".logs/verify-sdks-$CURRENT_STAGE-on" away back sound gap last
  move_call on || return 1
  away="$(move_wifi disable CELLULAR)" || { STAGE_REASON="Android did not go over to the mobile network"; return 1; }
  sleep 15
  back="$(move_wifi enable WIFI)" || { STAGE_REASON="Android did not go back to the Wi-Fi"; return 1; }
  sleep 15
  ! grep -q '^ENDED ' "$prefix-far.log" || { STAGE_REASON="the call ended by itself after the changes (log: $prefix-far.log)"; return 1; }
  android_qs_quit
  srtp_wait "$prefix-far.log" '^ENDED ' 20 || { STAGE_REASON="the call did not end with the app (log: $prefix-far.log)"; return 1; }
  sound="$(python3 -I scripts/lib/app-sound-check.py "$SRTP_APP_LOG" "$MOVE_LIMIT" "$away" "$back" 2>&1)" \
    || { STAGE_REASON="the app: $sound (log: $SRTP_APP_LOG)"; return 1; }
  gap="$(python3 -I scripts/lib/tone-gap.py "$prefix-far.wav" 440 2>&1)" || { STAGE_REASON="what the far end heard: $gap"; return 1; }
  last="$(python3 -I scripts/lib/tone-share.py "$prefix-far.wav" 440 8 30 2>&1)" || { STAGE_REASON="what the far end heard: $last"; return 1; }
  echo "NOTE $CURRENT_STAGE: from Wi-Fi to mobile and back: $sound; the far end was without the app's tone for $gap s at most, and has it in $last % of the last 8 s"
  awk -v gap="$gap" -v limit="$MOVE_LIMIT" -v last="$last" 'BEGIN { exit !(gap <= limit && last >= 80) }' \
    || { STAGE_REASON="the far end was without the app's tone for $gap s, want $MOVE_LIMIT s at most (what it heard: $prefix-far.wav)"; return 1; }
}

move_ends() {
  local prefix=".logs/verify-sdks-$CURRENT_STAGE-off" away sound
  move_call off || return 1
  away="$(move_wifi disable CELLULAR)" || { STAGE_REASON="off: Android did not go over to the mobile network"; return 1; }
  srtp_wait "$prefix-far.log" '^ENDED ' 60 || { STAGE_REASON="with the setting off the call is still up after 60 s (log: $prefix-far.log)"; return 1; }
  if sound="$(python3 -I scripts/lib/app-sound-check.py "$SRTP_APP_LOG" "$MOVE_LIMIT" "$away" 2>&1)"; then
    STAGE_REASON="with the setting off the call went on: $sound (log: $SRTP_APP_LOG)"
    return 1
  fi
  echo "NOTE $CURRENT_STAGE: with the setting off the same call ended: $(grep -oE '(^| )reason=[^ ]+' "$prefix-far.log" | tail -n 1 | tr -d ' ')"
  android_qs_quit
}

move_kotlin_cleanup() {
  [[ -z "${ANDROID_SERIAL:-}" ]] || "$ANDROID_HOME/platform-tools/adb" shell svc wifi enable >/dev/null 2>&1 || true
  ice_cleanup
}

move_kotlin_body() {
  run_logged far-build build_linux_cli || return 1
  SRTP_DIR="$(mktemp -d /tmp/wisesip-sdk-move.XXXXXX)"
  srtp_kotlin_build || return 1
  run_logged rig ice_rig || return 1
  linux_run -d --name "$NAT-far" --network "$NAT-out" "$LINUX_IMAGE" sleep 900 >/dev/null \
    || { STAGE_REASON="cannot start the far end's container"; return 1; }
  move_goes_on || return 1
  srtp_stop_app
  move_ends
}

stage_move_kotlin() {
  local rc=0
  trap move_kotlin_cleanup EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  move_kotlin_body || rc=$?
  ice_rig_logs
  move_kotlin_cleanup
  trap - EXIT INT TERM
  return "$rc"
}
