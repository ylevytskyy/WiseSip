#!/usr/bin/env bash
# Device gate for several accounts in the Android quickstart, on the Redmi Note 7. Usage:
#   ANDROID_SERIAL=<serial> WISESIP_PBX_HOST=<Mac LAN IP> scripts/verify-android-device.sh [--probe]
# --probe: prints the phone's model, device name, Android release, API level and ABIs and exits 0 (or 2 when the phone is not the
# expected one). It only reads (adb devices, getprop): nothing is installed or changed, no PBX or build is needed.
# Without --probe: the phone must be unlocked, on the Mac's Wi-Fi; it pings WISESIP_PBX_HOST, stays awake while it charges (restored at exit),
# gets the sample app (install -r -g, RECORD_AUDIO granted by pm grant if -g did not; the audio path is MediaOptions.Automatic, the
# phone's own: no "synthetic" extra, MainActivity.kt:117), and runs the same scenario as
# scripts/verify-android-multi-account.sh: the app holds 1161 and 1162; 1163 (tone 600) calls 1161, then 1164 (tone 800) calls 1162;
# the app merges, splits 1162 off and hangs up; ma_judge (scripts/lib/multi-account-judge.sh) judges the app's lines and the far ends' WAVs.
# Environment: ANDROID_SERIAL (required), WISESIP_PBX_HOST (required: the Mac's LAN IP, equal to the PBX's EXTERNAL_IP; not loopback),
# The phone is fixed to model "Redmi Note 7", device "lavender" (scripts/lib/android-device.sh); no variable changes that.
# MA_REGISTER_SECONDS (default 40): how long the app has to register 1161 and 1162; MA_CALLER_SECONDS: as in the emulator gate.
# Prints "MULTI-ACCOUNT PASS|FAIL <check>" per done-check: contacts, held-and-private, merged, split. No call starts before
# contacts passes; when it fails the other three print "not run" and the exit is 1. The phone's log buffers are not cleared (logcat -T from now).
# Exit 0: all passed. 1: a check failed. 2: setup error (wrong or unauthorized phone, API level < 26, no arm64-v8a, phone cannot ping
# the host, screen off or locked, PBX not healthy or with another EXTERNAL_IP, an account missing, channels left, a build failed). Every refusal about the
# phone comes before anything is built or installed (the screen is checked again before the install). Logs: .logs/multi-account/android-device/ (app.out has the Mac's times; app.raw the app's own).
# shellcheck disable=SC2329  # cleanup is called by the EXIT trap
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

PROBE=0
for arg in "$@"; do
  case "$arg" in
    --probe) PROBE=1 ;;
    *) setup_error "unknown argument '$arg' (only --probe)" ;;
  esac
done

# shellcheck disable=SC1091  # sourced by path at run time
source scripts/lib/android-device.sh
android_device_require # prints the five values; exits 2 on any mismatch
if (( PROBE )); then
  echo "probe: this is the expected phone; nothing was installed or changed"
  exit 0
fi

PBX_HOST="${WISESIP_PBX_HOST:-}"
[[ -n "$PBX_HOST" ]] || setup_error "WISESIP_PBX_HOST is not set: give the Mac's LAN IP (the PBX's EXTERNAL_IP, see scripts/run-pbx.sh)"
case "$PBX_HOST" in
  127.* | localhost | 0.0.0.0 | 10.0.2.2) setup_error "WISESIP_PBX_HOST is $PBX_HOST: the phone cannot reach that; give the Mac's LAN IP" ;;
esac
[[ "$PBX_HOST" =~ ^[0-9A-Za-z.:-]+$ ]] || setup_error "WISESIP_PBX_HOST '$PBX_HOST' is not a host name or address"

android_device_require_unlocked

# The phone must reach the Mac before anything is installed (still read-only).
ping_out="$("${ADB[@]}" shell ping -c 1 -W 3 "$PBX_HOST" 2>&1)" && ping_rc=0 || ping_rc=$?
if (( ping_rc != 0 )) || ! grep -qE '[1-9][0-9]* (packets )?received' <<<"$ping_out"; then
  setup_error "the phone cannot ping $PBX_HOST ($(tail -n 1 <<<"$ping_out")): check the LAN (phone and Mac on the same Wi-Fi and subnet, router client isolation, wrong network, Mac firewall)"
fi

# shellcheck disable=SC1091
source scripts/lib/pbx-channels.sh
# shellcheck disable=SC1091
source scripts/lib/pbx-ports.sh
# shellcheck disable=SC1091
source scripts/lib/multi-account-judge.sh

PBX_CONTAINER=wisesip-asterisk
PBX_PORT=5070
BIN=target/release/wisesip
export MA_BIN="$BIN" # read by ma_judge
LOG_DIR=".logs/multi-account/android-device"
ACCOUNTS="1161 1162 1163 1164"
MERGE_MS=4000
SPLIT_MS=8000
HANGUP_MS=12000
PACKAGE=org.wisesip.sample
PIDS=()
failed=0
STARTED=0
STAYON_OLD=""
CALLER_SECONDS="${MA_CALLER_SECONDS:-40}"
REGISTER_SECONDS="${MA_REGISTER_SECONDS:-40}"
LOGCAT=""

# Remove what 1161 to 1164 hold in the registrar, so a contact a killed client left cannot make the contacts check pass.
pbx_drop_contacts() {
  local key
  for key in $(docker exec "$PBX_CONTAINER" asterisk -rx 'database show registrar' 2>/dev/null \
    | sed -n 's#^/registrar/contact/\(116[1-4];@[0-9a-f]*\):.*#\1#p'); do
    docker exec "$PBX_CONTAINER" asterisk -rx "database del registrar/contact $key" >/dev/null 2>&1 || true
  done
}

# Ask the PBX to hang up the channels of 1161 to 1164 only (another endpoint's call is not ours), and wait up to 30 s.
pbx_hang_up_ours() {
  local deadline=$((SECONDS + 30)) name names left
  names="$(docker exec "$PBX_CONTAINER" asterisk -rx 'core show channels concise' 2>/dev/null | cut -d'!' -f1 \
    | grep -E '^PJSIP/116[1-4]-' || true)"
  for name in $names; do
    docker exec "$PBX_CONTAINER" asterisk -rx "channel request hangup $name" >/dev/null 2>&1 &
  done
  while (( SECONDS < deadline )); do
    left="$(docker exec "$PBX_CONTAINER" asterisk -rx 'core show channels concise' 2>/dev/null | cut -d'!' -f1 \
      | grep -cE '^PJSIP/116[1-4]-' || true)"
    [[ "${left:-0}" == 0 ]] && break
    sleep 1
  done
}

cleanup() {
  local pid
  # Our own logcat first (its pid is the adb process itself; another adb logcat of this serial is not ours to stop).
  if [[ -n "$LOGCAT" ]]; then
    kill "$LOGCAT" 2>/dev/null || true
    wait "$LOGCAT" 2>/dev/null || true
  fi
  for pid in ${PIDS[@]+"${PIDS[@]}"}; do
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  PIDS=()
  # Give the phone back as it was: the screen-on setting (it is restored even when the run failed).
  if [[ -n "$STAYON_OLD" ]]; then
    "${ADB[@]}" shell settings put global stay_on_while_plugged_in "$STAYON_OLD" >/dev/null 2>&1 || true
  fi
  # A setup error leaves the PBX as it was: nothing of ours is there to remove.
  (( STARTED )) || return 0
  "${ADB[@]}" shell am force-stop "$PACKAGE" >/dev/null 2>&1 || true
  pbx_drop_contacts
  pbx_hang_up_ours >/dev/null 2>&1 || true
}
trap cleanup EXIT

pass() { echo "MULTI-ACCOUNT PASS $1"; }
fail() {
  echo "MULTI-ACCOUNT FAIL $1: $2"
  failed=1
}

pbx_contacts() {
  docker exec "$PBX_CONTAINER" asterisk -rx 'pjsip show contacts' 2>&1 || true
}

check_pbx() {
  local health acct endpoint waited=0
  command -v docker >/dev/null 2>&1 || setup_error "docker is not installed"
  docker info >/dev/null 2>&1 || setup_error "Docker is not running"
  health="$(docker inspect --format '{{.State.Health.Status}}' "$PBX_CONTAINER" 2>/dev/null)" \
    || setup_error "container $PBX_CONTAINER does not exist (run scripts/run-pbx.sh)"
  [[ "$health" == healthy ]] || setup_error "container $PBX_CONTAINER is $health, not healthy"
  for acct in $ACCOUNTS; do
    endpoint="$(docker exec "$PBX_CONTAINER" asterisk -rx "pjsip show endpoint $acct" 2>&1 || true)"
    grep -qE "Endpoint: +$acct( |/)" <<<"$endpoint" \
      || setup_error "the PBX has no account $acct (its container is older than docker/asterisk/config/pjsip.conf; recreate it: docker compose down && scripts/run-pbx.sh)"
  done
  # A call that has just ended leaves its channel for a moment: give the PBX 15 s.
  while ! pbx_require_no_channels "$PBX_CONTAINER" 2>"$LOG_DIR/channels.err"; do
    (( waited >= 15 )) && setup_error "$(cat "$LOG_DIR/channels.err")"
    sleep 1
    waited=$((waited + 1))
  done
  if [[ "$(uname -s)" == Darwin ]]; then
    local published listing missing
    published="$(docker port "$PBX_CONTAINER" | published_udp_ports)"
    [[ -n "$published" ]] || setup_error "$PBX_CONTAINER publishes no UDP port (start it: scripts/run-pbx.sh)"
    listing="$(lsof -nP -iUDP 2>/dev/null)" || setup_error "cannot list the Mac's UDP sockets (lsof -nP -iUDP failed)"
    missing="$(missing_ports "$published" <<<"$listing")" || setup_error "cannot compare the PBX's published ports with the Mac's sockets"
    [[ -z "$missing" ]] \
      || setup_error "Docker Desktop has no listener on the Mac for the PBX's published UDP ports $missing, so media sent there is lost; recreate the PBX: docker compose down && scripts/run-pbx.sh"
  fi
  pbx_drop_contacts
}

# wait_for <file> <regex> <tenths of a second> [pid]: 0 when a line of the file matches; 1 on timeout or when pid has exited.
wait_for() {
  local ticks=0
  until grep -qE "$2" "$1" 2>/dev/null; do
    if [[ -n "${4:-}" ]] && ! kill -0 "$4" 2>/dev/null; then return 1; fi
    (( ticks >= $3 )) && return 1
    sleep 0.1
    ticks=$((ticks + 1))
  done
}

# wait_exit <pid> <seconds>: 0 when the process has ended; else it is killed and 1.
wait_exit() {
  local ticks=0
  while kill -0 "$1" 2>/dev/null; do
    if (( ticks >= $2 * 10 )); then
      kill -9 "$1" 2>/dev/null || true
      wait "$1" 2>/dev/null || true
      return 1
    fi
    sleep 0.1
    ticks=$((ticks + 1))
  done
  wait "$1" 2>/dev/null || true
}

mkdir -p "$LOG_DIR"
rm -f "$LOG_DIR"/*.out "$LOG_DIR"/*.wav "$LOG_DIR"/*.err "$LOG_DIR"/*.log "$LOG_DIR"/app.raw
[[ "$CALLER_SECONDS" =~ ^[0-9]+$ ]] || setup_error "MA_CALLER_SECONDS is not a number: $CALLER_SECONDS"
[[ "$REGISTER_SECONDS" =~ ^[0-9]+$ ]] || setup_error "MA_REGISTER_SECONDS is not a number: $REGISTER_SECONDS"
check_pbx
# The PBX must advertise the address the phone was told to use.
pbx_ip="$(docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' "$PBX_CONTAINER" 2>/dev/null | sed -n 's/^EXTERNAL_IP=//p')"
[[ "$pbx_ip" == "$PBX_HOST" ]] \
  || setup_error "$PBX_CONTAINER runs with EXTERNAL_IP=${pbx_ip:-unset} but WISESIP_PBX_HOST=$PBX_HOST; recreate it on this network: docker compose down && scripts/run-pbx.sh"
cargo build --quiet --release -p wisesip-cli --bin wisesip >"$LOG_DIR/build.log" 2>&1 \
  || setup_error "cargo build --release failed: $(tail -n 1 "$LOG_DIR/build.log")"
scripts/build-android-core.sh >"$LOG_DIR/core.log" 2>&1 \
  || setup_error "scripts/build-android-core.sh failed: $(tail -n 1 "$LOG_DIR/core.log") (log: $LOG_DIR/core.log)"
platforms/android/sample/gradlew -p platforms/android/sample assembleDebug >"$LOG_DIR/gradle.log" 2>&1 \
  || setup_error "gradle assembleDebug failed: $(tail -n 1 "$LOG_DIR/gradle.log") (log: $LOG_DIR/gradle.log)"
APK=platforms/android/sample/build/outputs/apk/debug/sample-debug.apk
[[ -f "$APK" ]] || setup_error "no $APK after the build"

android_device_require_unlocked # the build took a while

# From here the phone is changed: install, permission, screen-on. Restored or removed at exit (the app stays installed).
STARTED=1
stayon_raw="$("${ADB[@]}" shell settings get global stay_on_while_plugged_in 2>/dev/null | tr -d '\r' || true)"
if [[ "$stayon_raw" =~ ^[0-9]+$ ]]; then
  STAYON_OLD="$stayon_raw"
  "${ADB[@]}" shell svc power stayon true >/dev/null 2>&1 || setup_error "adb shell svc power stayon true failed"
else
  echo "the stay-awake setting (stay_on_while_plugged_in) could not be read (got '$stayon_raw'): it is left alone, svc power stayon is skipped; keep the phone unlocked during the run"
fi
"${ADB[@]}" shell am force-stop "$PACKAGE" >/dev/null 2>&1 || true
"${ADB[@]}" install -r -g "$APK" >"$LOG_DIR/install.log" 2>&1 \
  || setup_error "adb install failed: $(tail -n 1 "$LOG_DIR/install.log") (MIUI: turn on Install via USB; log: $LOG_DIR/install.log)"
record_audio_granted() { "${ADB[@]}" shell dumpsys package "$PACKAGE" 2>/dev/null | grep -q 'android.permission.RECORD_AUDIO: granted=true'; }
if ! record_audio_granted; then
  echo "RECORD_AUDIO not granted by install -g (MIUI may ignore -g): granting it with pm grant"
  "${ADB[@]}" shell pm grant "$PACKAGE" android.permission.RECORD_AUDIO >"$LOG_DIR/grant.log" 2>&1 || true
  record_audio_granted || setup_error "RECORD_AUDIO is not granted and pm grant did not help: $(tail -n 1 "$LOG_DIR/grant.log") (grant it by hand in the app's permissions, then run again)"
fi

# The phone's log buffers are not cleared: the log starts at the phone's time now (adb logcat quotes its own arguments).
device_now="$("${ADB[@]}" shell "date '+%m-%d %H:%M:%S.000'" 2>/dev/null | tr -d '\r' || true)"
[[ "$device_now" =~ ^[0-9]{2}-[0-9]{2}\ [0-9:.]+$ ]] || setup_error "cannot read the phone's time (got '$device_now')"
# The judge compares the app's times with the far ends' (the Mac's clock), and a phone's clock is typically off by some hundred
# milliseconds or more: each CONFERENCE line is stamped with the Mac's time when it arrives (the app's own time stays in app.raw).
# adb logcat is the background job itself (so LOGCAT is its pid and cleanup stops only it); the readers are a process substitution.
"${ADB[@]}" logcat -v raw -T "$device_now" -s WiseSipQuickstart:I > >(tee "$LOG_DIR/app.raw" \
  | perl -MTime::HiRes=time -ne 'BEGIN { $| = 1 } s/^CONFERENCE \d+/sprintf("CONFERENCE %d", time * 1000)/e; print' >"$LOG_DIR/app.out") 2>&1 &
LOGCAT=$!
sleep 1
kill -0 "$LOGCAT" 2>/dev/null || setup_error "adb logcat stopped at once: $(tail -n 1 "$LOG_DIR/app.raw")"

extras=("accounts=1161:test1161,1162:test1162" server="$PBX_HOST" port="$PBX_PORT" tone_hz=1000 merge_after_ms="$MERGE_MS"
  split=1162 split_after_ms="$SPLIT_MS" hangup_after_ms="$HANGUP_MS" exit_when_done=true)
am_args=()
for pair in "${extras[@]}"; do am_args+=(--es "${pair%%=*}" "${pair#*=}"); done
"${ADB[@]}" shell am start -n "$PACKAGE/.MainActivity" "${am_args[@]}" >"$LOG_DIR/run.log" 2>&1 \
  || setup_error "am start failed: $(tail -n 1 "$LOG_DIR/run.log") (log: $LOG_DIR/run.log)"

# Done-check 1: both accounts are registered on the PBX while the app runs. No call starts before it passes.
if wait_for "$LOG_DIR/app.out" 'registered 1162' $((REGISTER_SECONDS * 10)) \
  && wait_for "$LOG_DIR/app.out" 'registered 1161' 10; then
  contacts="$(pbx_contacts)"
  if grep -qE 'Contact: +1161/' <<<"$contacts" && grep -qE 'Contact: +1162/' <<<"$contacts"; then
    pass contacts
  else
    fail contacts "pjsip show contacts does not list both 1161 and 1162 (wrong host or port in WISESIP_PBX_HOST, Mac firewall, Wi-Fi, or MIUI battery saver / Autostart stopped the app): $(grep -E 'Contact:' <<<"$contacts" | tr -s ' ' | tr '\n' ';')"
  fi
else
  fail contacts "the app did not report both accounts registered within $REGISTER_SECONDS s (the phone is off the Mac's Wi-Fi or the host is wrong, the Mac firewall blocks UDP 5070, or MIUI battery saver / Autostart stopped the app): $(tail -n 1 "$LOG_DIR/app.out" 2>/dev/null)"
fi
if (( failed )); then
  for check in held-and-private merged split; do fail "$check" "not run: the accounts are not registered, so no call was started"; done
  exit 1
fi

LAST_PID=""
start_call() { # <caller> <target> <hz>
  "$BIN" call "$2" --user "$1" --password "test$1" --domain "$PBX_HOST" --port "$PBX_PORT" --duration "$CALLER_SECONDS" \
    --audio-source "tone:$3" --audio-sink "file:$LOG_DIR/$1.wav" >"$LOG_DIR/$1.out" 2>&1 &
  LAST_PID=$!
  PIDS+=("$LAST_PID")
}
not_run=""
start_call 1163 1161 600
C1=$LAST_PID
if wait_for "$LOG_DIR/1163.out" '^CALL [0-9]+ answered' 150 "$C1" \
  && wait_for "$LOG_DIR/app.out" 'call 1161 active' 50; then
  sleep 2.5 # a private phase of 1163 long enough to be checked before 1162's call starts
  start_call 1164 1162 800
  C2=$LAST_PID
  wait_for "$LOG_DIR/1164.out" '^CALL [0-9]+ answered' 150 "$C2" \
    && wait_for "$LOG_DIR/app.out" 'call 1162 active' 50 \
    || not_run="1164's call to 1162 was not answered: $(tail -n 1 "$LOG_DIR/1164.out")"
else
  not_run="1163's call to 1161 was not answered: $(tail -n 1 "$LOG_DIR/1163.out")"
fi

if [[ -z "$not_run" ]]; then
  wait_for "$LOG_DIR/app.out" 'QUICKSTART_MULTI done' 400 \
    || not_run="the app did not log QUICKSTART_MULTI done within 40 s after the calls were answered"
  grep -q 'ended-early' "$LOG_DIR/app.out" && not_run="a call ended early: $(grep -m1 'ended-early' "$LOG_DIR/app.out")"
fi
if [[ -z "$not_run" ]]; then
  wait_exit "$C1" 10 || not_run="1163's call was still running 10 s after the hang-up"
fi
if [[ -z "$not_run" ]]; then
  wait_exit "$C2" 10 || not_run="1164's call was still running 10 s after the hang-up"
fi

if [[ -n "$not_run" ]]; then
  for check in held-and-private merged split; do fail "$check" "not run: $not_run"; done
  exit 1
fi

# Done-checks 2 to 4 (held-and-private, merged, split) are judged from the app's lines and the far ends' recordings.
ma_judge "$LOG_DIR/app.out" "$LOG_DIR" 1161 1162 1163 1164 || failed=1

exit "$failed"