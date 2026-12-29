# shellcheck shell=bash
# The encrypted calls of the SDKs: what the srtp-* stages of scripts/verify-sdks.sh share. Sourced by them.
#
# Each stage makes two calls from an app (a sample, or a small Python program), with media encryption Required over TLS, through the docker Asterisk:
#   SDES  the app is 1231 and calls 1232
#   DTLS  the app is 1243 and calls 1242
# These extensions take encrypted media only, so an app that lost the setting gets no call. The far end is the CLI, also
# Required, in a container on the PBX's network (scripts/lib/linux-cli.sh). Both ends must decode SRTP_MIN_PICTURES
# pictures of the other's camera, and the far end must hear SRTP_MIN_AUDIO packets of the app's microphone tone.
# For the DTLS call scripts/lib/dtls-reflector.py runs beside Asterisk: a simulator and an emulator are behind Docker's port
# forwarding, where Asterisk's side of a handshake does not get by itself.
# A stage may set SRTP_FAR_WAV=1: what the far end hears is kept in .logs/verify-sdks-<stage>-<sdes|dtls>-far.wav.
# Logs: .logs/verify-sdks-<stage>-<sdes|dtls>-<app|run|far|reflector>.log.
# shellcheck disable=SC2034  # STAGE_REASON is read by scripts/verify-sdks.sh
# shellcheck source=scripts/lib/linux-cli.sh
source scripts/lib/linux-cli.sh
SRTP_ACCOUNTS="1231 1232 1242 1243"
SRTP_TLS_PORT="${WISESIP_TLS_PORT:-5071}"
SRTP_CA="${WISESIP_CA_FILE:-docker/asterisk/tls/ca.pem}"
SRTP_MIN_PICTURES=30
SRTP_MIN_AUDIO=200
SRTP_FAR=wisesip-sdk-srtp-far
SRTP_REFLECTOR=wisesip-sdk-srtp-reflector
SRTP_DIR=""
SRTP_APP_PID=""
SRTP_APP_LOG=""
SRTP_UDID=""
SRTP_EMULATOR=""

# srtp_wait <file> <ERE> <seconds> [pid]: until the line is there; with a pid, not longer than that process lives.
srtp_wait() {
  local end=$((SECONDS + $3)) gone=0
  while ! grep -Eq "$2" "$1" 2>/dev/null; do
    (( gone == 0 && SECONDS < end )) || return 1
    [[ -z "${4:-}" ]] || kill -0 "$4" 2>/dev/null || gone=1
    sleep 0.3
  done
}

# srtp_count <file> <field>: the largest <field>=<n> of the file, 0 if there is none.
srtp_count() {
  grep -oE "(^| )$2=[0-9]+" "$1" 2>/dev/null | cut -d= -f2 | sort -n | tail -n 1 | grep . || echo 0
}

srtp_stop_app() {
  if [[ -n "$SRTP_APP_PID" ]]; then
    kill "$SRTP_APP_PID" 2>/dev/null || true
    wait "$SRTP_APP_PID" 2>/dev/null || true
  fi
  SRTP_APP_PID=""
}

# srtp_stop_call: the app, the far end and the helper, and what they leave at the PBX.
srtp_stop_call() {
  local ext key
  srtp_stop_app
  docker rm -f "$SRTP_FAR" "$SRTP_REFLECTOR" >/dev/null 2>&1 || true
  pbx_hang_up_channels "$PBX_CONTAINER" >/dev/null 2>&1 || true
  for ext in $SRTP_ACCOUNTS; do
    for key in $(docker exec "$PBX_CONTAINER" asterisk -rx 'database show registrar/contact' 2>/dev/null \
      | grep -oE "/registrar/contact/$ext;@[0-9a-f]+"); do
      docker exec "$PBX_CONTAINER" asterisk -rx "database del registrar/contact ${key#/registrar/contact/}" >/dev/null 2>&1 || true
    done
  done
}

srtp_cleanup() {
  srtp_stop_call
  srtp_clean_devices
}

# What the calls leave on the simulator and the emulator, and this run's directory.
srtp_clean_devices() {
  # The Expo and Swift messengers keep the test accounts' passwords in the simulator's Keychain, by their access group.
  local db="$HOME/Library/Developer/CoreSimulator/Devices/${SRTP_UDID:-none}/data/Library/Keychains/keychain-2-debug.db"
  if [[ -n "$SRTP_UDID" && -f "$db" ]]; then
    sqlite3 -cmd '.timeout 5000' "$db" "delete from genp where agrp like '%.com.wisesip.messenger' or agrp like '%.org.wisesip.messenger.expo';" \
      >/dev/null 2>&1 || true
  fi
  # The note that this run started the emulator goes with each later call of scripts/android-emulator.sh, and
  # scripts/run-expo-messenger.sh makes one: without it the emulator would stay.
  if [[ -n "$SRTP_EMULATOR" ]]; then
    [[ "$SRTP_EMULATOR" == starting ]] || printf '%s\n' "$SRTP_EMULATOR" >.logs/android-emulator.started
    android_emulator_stop
    SRTP_EMULATOR=""
  fi
  [[ -z "$SRTP_DIR" ]] || rm -rf "$SRTP_DIR"
  SRTP_DIR=""
}

# srtp_call <sdes|dtls> <launch function>: one call. The function starts the app in the background, given the exchange, the app's
# extension, the number to call and the file for the app's lines: it sets SRTP_APP_PID, or fails with a STAGE_REASON.
srtp_call() {
  local keys="$1" launch="$2" me=1231 far=1232 sink=null network prefix ended pictures heard shown
  [[ "$keys" == sdes ]] || { me=1243; far=1242; }
  prefix=".logs/verify-sdks-$CURRENT_STAGE-$keys"
  SRTP_APP_LOG="$prefix-app.log"
  rm -f "$prefix"-*.log "$prefix-far.wav"
  [[ "${SRTP_FAR_WAV:-0}" == 0 ]] || sink="file:$prefix-far.wav"
  network="$(docker inspect -f '{{range $name, $net := .NetworkSettings.Networks}}{{$name}}{{"\n"}}{{end}}' "$PBX_CONTAINER" | head -n 1)"
  docker rm -f "$SRTP_FAR" "$SRTP_REFLECTOR" >/dev/null 2>&1 || true
  if [[ "$keys" == dtls ]]; then
    docker run -d --name "$SRTP_REFLECTOR" --network "container:$PBX_CONTAINER" --user 0 -v "$PWD/scripts/lib:/lib-scripts:ro" \
      "$LINUX_IMAGE" python3 -I /lib-scripts/dtls-reflector.py 10100 10199 >/dev/null \
      || { STAGE_REASON="cannot start the DTLS helper's container"; return 1; }
  fi
  linux_run -d --name "$SRTP_FAR" --network "$network" "$LINUX_IMAGE" sleep 900 >/dev/null \
    || { STAGE_REASON="cannot start the far end's container"; return 1; }
  docker exec "$SRTP_FAR" "$LINUX_BIN" listen --user "$far" --password "test$far" --domain "$PBX_CONTAINER" --port "$SRTP_TLS_PORT" \
    --transport tls --ca-file "$SRTP_CA" --media-encryption required --key-exchange "$keys" --auto-answer --max-calls 1 \
    --audio-source tone:880 --audio-sink "$sink" --video-source camera >"$prefix-far.log" 2>&1 &
  srtp_wait "$prefix-far.log" '^LISTENING' 15 || { STAGE_REASON="$keys: the far end did not register (log: $prefix-far.log)"; return 1; }
  "$launch" "$keys" "$me" "$far" "$SRTP_APP_LOG" || return 1
  if ! srtp_wait "$prefix-far.log" '^ENDED ' "${SRTP_CALL_SECONDS:-90}" "$SRTP_APP_PID"; then
    STAGE_REASON="$keys: no call of the app reached the far end and ended (logs: $SRTP_APP_LOG $prefix-far.log)"
    return 1
  fi
  sleep 1
  [[ "$keys" == sdes ]] || docker logs "$SRTP_REFLECTOR" >"$prefix-reflector.log" 2>&1 || true
  ended="$(grep '^ENDED ' "$prefix-far.log" | tail -n 1)"
  heard="$(grep -oE ' rtp_received=[0-9]+' <<<"$ended" | cut -d= -f2)"
  pictures="$(grep -oE ' video_frames_decoded=[0-9]+' <<<"$ended" | cut -d= -f2)"
  shown="$(srtp_count "$SRTP_APP_LOG" decoded)"
  echo "NOTE $CURRENT_STAGE: $keys $me -> $far: the app decoded $shown pictures; the far end decoded ${pictures:-0} and heard ${heard:-0} audio packets"
  if (( shown < SRTP_MIN_PICTURES || ${pictures:-0} < SRTP_MIN_PICTURES || ${heard:-0} < SRTP_MIN_AUDIO )); then
    STAGE_REASON="$keys: too little media: the app decoded $shown pictures, the far end ${pictures:-0} (want $SRTP_MIN_PICTURES), and it heard ${heard:-0} audio packets (want $SRTP_MIN_AUDIO) (logs: $SRTP_APP_LOG $prefix-far.log)"
    return 1
  fi
  srtp_stop_call
}

# srtp_stage <build function> <launch function>: both calls, with everything stopped on success, on failure and on an interrupt.
srtp_stage() {
  local rc=0
  trap srtp_cleanup EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  srtp_stage_body "$@" || rc=$?
  srtp_cleanup
  trap - EXIT INT TERM
  return "$rc"
}

srtp_stage_body() {
  run_logged far-build build_linux_cli || return 1
  # /tmp: a simulator's process may not read ~/Documents, where a checkout may live.
  SRTP_DIR="$(mktemp -d /tmp/wisesip-sdk-srtp.XXXXXX)"
  cp "$SRTP_CA" "$SRTP_DIR/ca.pem" || { STAGE_REASON="no CA at $SRTP_CA (scripts/run-pbx.sh makes it)"; return 1; }
  "$1" || return 1
  srtp_call sdes "$2" && srtp_call dtls "$2"
}

# srtp_simulator: SRTP_UDID, the simulator of $WS_SIM_UDID when set, else this project's own (ws-sim wise-sip).
srtp_simulator() {
  local ws_sim="${WS_SIM:-$(command -v ws-sim || echo "$HOME/Documents/Projects/.workspace/bin/ws-sim")}"
  SRTP_UDID="${WS_SIM_UDID:-$("$ws_sim" "${WS_SIM_ID:-wise-sip}")}" && [[ -n "$SRTP_UDID" ]] \
    || { STAGE_REASON="no iPhone simulator (ws-sim ${WS_SIM_ID:-wise-sip})"; return 1; }
}

# srtp_emulator: ANDROID_SERIAL, an emulator that is up or started here, its screen on (behind the lock screen an app is paused).
srtp_emulator() {
  local adb="$ANDROID_HOME/platform-tools/adb"
  # Until the note is read, a boot that fails or is interrupted leaves it where the clean-up finds it.
  SRTP_EMULATOR=starting
  run_logged emulator scripts/android-emulator.sh || return 1
  SRTP_EMULATOR="$(cat .logs/android-emulator.started 2>/dev/null || true)"
  android_pick_emulator || return 1
  "$adb" shell input keyevent KEYCODE_WAKEUP >/dev/null 2>&1 || true
  "$adb" shell wm dismiss-keyguard >/dev/null 2>&1 || true
}

srtp_encode() { python3 -I -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1], safe=""))' "$1"; }

# What the messenger samples do by themselves: the call, 8 s of it, the hang-up. Its options are those of LaunchOptions.
srtp_script() { echo "wait=1,call=$1,wait=9,hang-up,wait=2,quit"; }

# srtp_expo <ios|android> <sdes|dtls> <me> <far> <log>: the Expo app with encryption over TLS.
srtp_expo() {
  local options="transport=tls&media-encryption=required&key-exchange=$2"
  if [[ "$1" == ios ]]; then
    options+="&ca-file=$SRTP_DIR/ca.pem"
  else
    options+="&ca-pem=$(srtp_encode "$(base64 <"$SRTP_DIR/ca.pem" | tr -d '\n')")"
  fi
  srtp_expo_run "$1" "$2" "$3" "$4" "$5" "$SRTP_TLS_PORT" "$options"
}

# srtp_expo_run <ios|android> <name of the call> <me> <far> <log> <port> <options>: scripts/run-expo-messenger.sh in the
# background, the app launched and registered.
srtp_expo_run() {
  local platform="$1" keys="$2" me="$3" far="$4" log="$5" query host=127.0.0.1
  if [[ "$platform" == ios ]]; then
    # Launch arguments: the values go as they are.
    query="data-dir=$SRTP_DIR/expo-$keys&script=$(srtp_script "$far")"
  else
    host=10.0.2.2
    query="script=$(srtp_encode "$(srtp_script "$far")")"
    "$ANDROID_HOME/platform-tools/adb" shell pm clear org.wisesip.messenger.expo >/dev/null 2>&1 || true
  fi
  query="account=$me:test$me@$host:$6&$7&synthetic=1&$query"
  : >"$log"
  scripts/run-expo-messenger.sh "--$platform" --log "$log" -- "$query" >"${log%-app.log}-run.log" 2>&1 &
  SRTP_APP_PID=$!
  srtp_wait "$log" '^LAUNCHED' 180 "$SRTP_APP_PID" \
    || { STAGE_REASON="$keys: the Expo app did not launch (log: ${log%-app.log}-run.log)"; return 1; }
  # The first launch bundles the JavaScript (iOS): not part of the time a call gets.
  srtp_wait "$log" 'MESSENGER registered' 180 "$SRTP_APP_PID" \
    || { STAGE_REASON="$keys: the Expo app did not register as $me (log: $log)"; return 1; }
}
