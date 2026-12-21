#!/usr/bin/env bash
# Acceptance gate for several accounts on the iOS simulator. Usage: ws-sim wise-sip -- scripts/verify-ios-multi-account.sh
# The Expo sample (platforms/expo/wise_sip_demo, scripts/run-expo-sample.sh --ios, launched with accounts 1151 and 1152) holds them on one Bridge
# (synthetic microphone 440 Hz, every call answered). On the Mac "wisesip call" 1153 (tone 600) calls 1151; once that is active, 1154
# (tone 800) calls 1152. The app's launch script waits for both calls, then merges after 4 s, splits 1152 off after 4 s more and hangs
# up after 4 s more; it prints the CONFERENCE lines of "wisesip conference" and EXPO_SCRIPT done at the end of the script. The far ends record what they hear and
# ma_judge (scripts/lib/multi-account-judge.sh, with MA_MIC_HZ=440) judges the recordings against those lines.
# Prints "MULTI-ACCOUNT PASS|FAIL <check>" per done-check: contacts, held-and-private, merged, split.
# Exit 0: all passed. 1: a check failed. 2: setup error (WS_SIM_UDID unset or not the simulator ws-wise-sip, no Docker, PBX not
# healthy, an account missing, channels left).
# The simulator must be ws-wise-sip, never another project's: run it as ws-sim wise-sip -- scripts/verify-ios-multi-account.sh.
# At exit only the channels of 1151 to 1154 are hung up, and only once the gate has started them; only their contacts are removed.
# Raw output goes to .logs/multi-account/ios-sim/ (app.out is the console of the app). Environment: WISESIP_PBX_HOST (default
# 127.0.0.1), MA_CALLER_SECONDS (default 40, the --duration of the far ends).
# shellcheck disable=SC2329  # cleanup is called by the EXIT trap
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

# The simulator comes first: nothing is built or started before it is known to be ours.
[[ -n "${WS_SIM_UDID:-}" ]] || setup_error "WS_SIM_UDID is not set; run it as: ws-sim wise-sip -- scripts/verify-ios-multi-account.sh"
sim_name="$(xcrun simctl list devices -j 2>/dev/null | /usr/bin/python3 -I -c '
import json, sys
udid = sys.argv[1]
for devices in json.load(sys.stdin)["devices"].values():
    for d in devices:
        if d["udid"] == udid:
            print(d["name"])
' "$WS_SIM_UDID")" || setup_error "cannot list the simulators"
[[ "$sim_name" == ws-wise-sip ]] || setup_error "WS_SIM_UDID names '${sim_name:-no simulator}', not ws-wise-sip"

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
export MA_BIN="$BIN"
LOG_DIR=".logs/multi-account/ios-sim"
ACCOUNTS="1151 1152 1153 1154"
BUNDLE_ID=org.wisesip.sample.expo
# The Expo module's synthetic microphone is 440 Hz (platforms/expo/wisesip-expo/ios/WiseSipExpoModule.swift); the judge reads this.
export MA_MIC_HZ=440
LAUNCH_QUERY="accounts=1151:test1151,1152:test1152&server=$PBX_HOST&port=$PBX_PORT&transport=udp&synthetic=1&auto-register=1&auto-answer=1&script=wait-calls=2,wait=4,merge,wait=4,split=1152,wait=4,hang-up=1151,hang-up=1152"
PIDS=()
failed=0
STARTED=0
CALLER_SECONDS="${MA_CALLER_SECONDS:-40}"

# Remove what 1151 to 1154 hold in the registrar, so a contact a killed client left cannot make the contacts check pass.
pbx_drop_contacts() {
  local key
  for key in $(docker exec "$PBX_CONTAINER" asterisk -rx 'database show registrar' 2>/dev/null \
    | sed -n 's#^/registrar/contact/\(115[1-4];@[0-9a-f]*\):.*#\1#p'); do
    docker exec "$PBX_CONTAINER" asterisk -rx "database del registrar/contact $key" >/dev/null 2>&1 || true
  done
}

# Ask the PBX to hang up the channels of 1151 to 1154 only (another endpoint's call is not ours), and wait up to 30 s.
pbx_hang_up_ours() {
  local deadline=$((SECONDS + 30)) name names left
  names="$(docker exec "$PBX_CONTAINER" asterisk -rx 'core show channels concise' 2>/dev/null | cut -d'!' -f1 \
    | grep -E '^PJSIP/115[1-4]-' || true)"
  for name in $names; do
    docker exec "$PBX_CONTAINER" asterisk -rx "channel request hangup $name" >/dev/null 2>&1 &
  done
  while (( SECONDS < deadline )); do
    left="$(docker exec "$PBX_CONTAINER" asterisk -rx 'core show channels concise' 2>/dev/null | cut -d'!' -f1 \
      | grep -cE '^PJSIP/115[1-4]-' || true)"
    [[ "${left:-0}" == 0 ]] && break
    sleep 1
  done
}

cleanup() {
  local pid
  for pid in ${PIDS[@]+"${PIDS[@]}"}; do
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  PIDS=()
  (( STARTED )) || return 0
  xcrun simctl terminate "$WS_SIM_UDID" "$BUNDLE_ID" >/dev/null 2>&1 || true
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
  local published listing missing
  published="$(docker port "$PBX_CONTAINER" | published_udp_ports)"
  [[ -n "$published" ]] || setup_error "$PBX_CONTAINER publishes no UDP port (start it: scripts/run-pbx.sh)"
  listing="$(lsof -nP -iUDP 2>/dev/null)" || setup_error "cannot list the Mac's UDP sockets (lsof -nP -iUDP failed)"
  missing="$(missing_ports "$published" <<<"$listing")" || setup_error "cannot compare the PBX's published ports with the Mac's sockets"
  [[ -z "$missing" ]] \
    || setup_error "Docker Desktop has no listener on the Mac for the PBX's published UDP ports $missing, so media sent there is lost; recreate the PBX: docker compose down && scripts/run-pbx.sh"
  pbx_drop_contacts
}

# wait_for <file> <regex> <tenths of a second> [pid]: 0 when a line of the file matches; 1 on timeout or when pid has exited.
wait_for() {
  local ticks=0
  until grep -aqE "$2" "$1" 2>/dev/null; do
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
rm -f "$LOG_DIR"/*.out "$LOG_DIR"/*.wav "$LOG_DIR"/*.err
[[ "$CALLER_SECONDS" =~ ^[0-9]+$ ]] || setup_error "MA_CALLER_SECONDS is not a number: $CALLER_SECONDS"
check_pbx
cargo build --quiet --release -p wisesip-cli --bin wisesip >"$LOG_DIR/build.log" 2>&1 \
  || setup_error "cargo build --release failed: $(tail -n 1 "$LOG_DIR/build.log")"

STARTED=1
# The app: its build is part of this command, so the wait for "registered" below is long. run-expo-sample follows the app until it
# is stopped (cleanup), so the end of the script is read from the log: EXPO_SCRIPT done. The console has CR line ends.
scripts/run-expo-sample.sh --ios --log "$LOG_DIR/app.out" -- "$LAUNCH_QUERY" >"$LOG_DIR/run.out" 2>&1 &
APP=$!
PIDS+=("$APP")
# conference.out: the CONFERENCE lines of the app, as "wisesip conference" prints them.
# The console puts a prefix before the line (" LOG  "): it is cut off.
conf_lines() { grep -a 'CONFERENCE ' "$LOG_DIR/app.out" 2>/dev/null | tr -d '\r' | sed 's/^.*\(CONFERENCE \)/\1/' >"$LOG_DIR/conference.out" || true; }
wait_conf() { # <regex> <tenths of a second> [pid]
  local ticks=0
  while :; do
    conf_lines
    grep -qE "$1" "$LOG_DIR/conference.out" && return 0
    if [[ -n "${3:-}" ]] && ! kill -0 "$3" 2>/dev/null; then conf_lines; grep -qE "$1" "$LOG_DIR/conference.out"; return; fi
    (( ticks >= $2 )) && return 1
    sleep 0.2
    ticks=$((ticks + 2))
  done
}

# Done-check 1: both accounts are registered on the PBX while the app runs (the build can take minutes).
if wait_conf 'registered 1151' 9000 "$APP" && wait_conf 'registered 1152' 100 "$APP"; then
  contacts="$(pbx_contacts)"
  if grep -qE 'Contact: +1151/' <<<"$contacts" && grep -qE 'Contact: +1152/' <<<"$contacts"; then
    pass contacts
  else
    fail contacts "pjsip show contacts does not list both 1151 and 1152: $(grep -E 'Contact:' <<<"$contacts" | tr -s ' ' | tr '\n' ';')"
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
start_call 1153 1151 600
C1=$LAST_PID
if wait_for "$LOG_DIR/1153.out" '^CALL [0-9]+ answered' 150 "$C1" && wait_conf 'call 1151 active' 50 "$APP"; then
  sleep 2.5 # a private phase of 1153 long enough to be checked before 1152's call starts
  start_call 1154 1152 800
  C2=$LAST_PID
  wait_for "$LOG_DIR/1154.out" '^CALL [0-9]+ answered' 150 "$C2" \
    && wait_conf 'call 1152 active' 50 "$APP" \
    || not_run="1154's call to 1152 was not answered: $(tail -n 1 "$LOG_DIR/1154.out")"
else
  not_run="1153's call to 1151 was not answered: $(tail -n 1 "$LOG_DIR/1153.out")"
fi

if [[ -z "$not_run" ]]; then
  # The script's hang-up is at 12 s of the calls; "EXPO_SCRIPT done" follows it.
  wait_for "$LOG_DIR/app.out" 'EXPO_SCRIPT done' 600 "$APP" || not_run="the app did not print EXPO_SCRIPT done within 60 s of the calls being answered: $(tail -n 1 "$LOG_DIR/app.out")"
fi
if [[ -z "$not_run" ]]; then
  wait_exit "$C1" 10 || not_run="1153's call was still running 10 s after the hang-up"
fi
if [[ -z "$not_run" ]]; then
  wait_exit "$C2" 10 || not_run="1154's call was still running 10 s after the hang-up"
fi
conf_lines

if [[ -n "$not_run" ]]; then
  for check in held-and-private merged split; do fail "$check" "not run: $not_run"; done
  exit 1
fi

# Done-checks 2 to 4 (held-and-private, merged, split) are judged from the app's lines and the far ends' recordings.
ma_judge "$LOG_DIR/conference.out" "$LOG_DIR" 1151 1152 1153 1154 || failed=1

exit "$failed"
