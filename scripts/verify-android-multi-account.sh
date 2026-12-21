#!/usr/bin/env bash
# Acceptance gate for several accounts in the Android quickstart, on an emulator. Usage: ANDROID_SERIAL=emulator-<port> scripts/verify-android-multi-account.sh
# The sample app (module :sample) holds 1161 and 1162 on one Accounts (Bridge microphone 1000 Hz, every call answered). 1163 (tone 600)
# calls 1161; once that is answered, 1164 (tone 800) calls 1162. The app merges the calls, splits 1162 off and hangs up, at times
# counted from the moment both calls are active, and logs the lines of "wisesip conference" (tag WiseSipQuickstart); the far ends
# record what they hear, and ma_judge (scripts/lib/multi-account-judge.sh) reads both, as scripts/verify-multi-account.sh does.
# Prints "MULTI-ACCOUNT PASS|FAIL <check>" per done-check: contacts, held-and-private, merged, split.
# Exit 0: all passed. 1: a check failed. 2: setup error (ANDROID_SERIAL unset or not an emulator-* serial that is attached, no Docker,
# PBX not healthy, an account missing, channels left).
# ANDROID_SERIAL is checked before anything is built; nothing is ever installed on a device whose serial does not start with emulator-.
# The app reaches the PBX as 10.0.2.2:5070; the far ends use WISESIP_PBX_HOST (default 127.0.0.1). The emulator must already be
# running (scripts/android-emulator.sh). Raw output goes to .logs/multi-account/android-emu/ (app.out is the app's logcat with the Mac's times; app.raw as the app wrote it).
# The PBX container keeps running; only the contacts of 1161 to 1164 are removed and, at exit, their channels hung up.
# shellcheck disable=SC2329  # cleanup is called by the EXIT trap
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

case "${ANDROID_SERIAL:-}" in
  emulator-*) ;;
  *) setup_error "ANDROID_SERIAL is '${ANDROID_SERIAL:-}': set it to an emulator serial from adb devices (emulator-<port>); a phone is never used here" ;;
esac
: "${ANDROID_HOME:?SETUP ERROR: ANDROID_HOME is not set}"
ADB=("$ANDROID_HOME/platform-tools/adb" -s "$ANDROID_SERIAL")
[[ -x "$ANDROID_HOME/platform-tools/adb" ]] || setup_error "no adb at $ANDROID_HOME/platform-tools/adb"
[[ "$("${ADB[@]}" get-state 2>/dev/null || true)" == device ]] \
  || setup_error "$ANDROID_SERIAL is not attached as a device (start it with scripts/android-emulator.sh; adb devices)"

# shellcheck disable=SC1091  # sourced by path at run time
source scripts/lib/pbx-channels.sh
# shellcheck disable=SC1091
source scripts/lib/pbx-ports.sh
# shellcheck disable=SC1091
source scripts/lib/multi-account-judge.sh

PBX_CONTAINER=wisesip-asterisk
PBX_HOST="${WISESIP_PBX_HOST:-127.0.0.1}"
PBX_PORT=5070
BIN=target/release/wisesip
export MA_BIN="$BIN" # read by ma_judge
LOG_DIR=".logs/multi-account/android-emu"
ACCOUNTS="1161 1162 1163 1164"
MERGE_MS=4000
SPLIT_MS=8000
HANGUP_MS=12000
PACKAGE=org.wisesip.sample
PIDS=()
failed=0
STARTED=0
CALLER_SECONDS="${MA_CALLER_SECONDS:-40}"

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
  # The logcat reader first: a wait on its pipeline would otherwise last until adb ends.
  pkill -f "adb -s $ANDROID_SERIAL logcat" 2>/dev/null || true
  for pid in ${PIDS[@]+"${PIDS[@]}"}; do
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  PIDS=()
  # A setup error leaves the PBX and the emulator as they were: nothing of ours is there to remove.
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
rm -f "$LOG_DIR"/*.out "$LOG_DIR"/*.wav "$LOG_DIR"/*.err "$LOG_DIR"/*.log
[[ "$CALLER_SECONDS" =~ ^[0-9]+$ ]] || setup_error "MA_CALLER_SECONDS is not a number: $CALLER_SECONDS"
check_pbx
cargo build --quiet --release -p wisesip-cli --bin wisesip >"$LOG_DIR/build.log" 2>&1 \
  || setup_error "cargo build --release failed: $(tail -n 1 "$LOG_DIR/build.log")"

# The app needs the JNI library (platforms/android/wisesip/src/main/jniLibs, ignored by git); the build is incremental.
scripts/build-android-core.sh >"$LOG_DIR/core.log" 2>&1 \
  || setup_error "scripts/build-android-core.sh failed: $(tail -n 1 "$LOG_DIR/core.log") (log: $LOG_DIR/core.log)"

STARTED=1
"${ADB[@]}" shell am force-stop "$PACKAGE" >/dev/null 2>&1 || true
"${ADB[@]}" logcat -c
# The judge compares the app's times with the far ends' (the Mac's clock), and an emulator's clock is typically half a second off:
# each CONFERENCE line is stamped with the Mac's time when it arrives (the app's own time stays in app.raw).
"${ADB[@]}" logcat -v raw -s WiseSipQuickstart:I 2>&1 | tee "$LOG_DIR/app.raw" \
  | perl -MTime::HiRes=time -ne 'BEGIN { $| = 1 } s/^CONFERENCE \d+/sprintf("CONFERENCE %d", time * 1000)/e; print' >"$LOG_DIR/app.out" &
LOGCAT=$!
PIDS+=("$LOGCAT")

scripts/run-android-quickstart.sh accounts=1161:test1161,1162:test1162 server=10.0.2.2 port="$PBX_PORT" synthetic=true \
  tone_hz=1000 merge_after_ms="$MERGE_MS" split=1162 split_after_ms="$SPLIT_MS" hangup_after_ms="$HANGUP_MS" exit_when_done=true \
  >"$LOG_DIR/run.log" 2>&1 || setup_error "scripts/run-android-quickstart.sh failed: $(tail -n 1 "$LOG_DIR/run.log") (log: $LOG_DIR/run.log)"

# Done-check 1: both accounts are registered on the PBX while the app runs.
if wait_for "$LOG_DIR/app.out" 'registered 1162' 150 \
  && wait_for "$LOG_DIR/app.out" 'registered 1161' 10; then
  contacts="$(pbx_contacts)"
  if grep -qE 'Contact: +1161/' <<<"$contacts" && grep -qE 'Contact: +1162/' <<<"$contacts"; then
    pass contacts
  else
    fail contacts "pjsip show contacts does not list both 1161 and 1162: $(grep -E 'Contact:' <<<"$contacts" | tr -s ' ' | tr '\n' ';')"
  fi
else
  fail contacts "the app did not report both accounts registered: $(tail -n 1 "$LOG_DIR/app.out")"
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
