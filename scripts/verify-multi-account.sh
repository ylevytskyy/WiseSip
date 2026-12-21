#!/usr/bin/env bash
# Acceptance gate for several accounts and the local conference, through the CLI. Usage: scripts/verify-multi-account.sh
# One "wisesip conference" holds 1101 and 1102 on one Bridge (microphone 1000 Hz, auto-answer). 1103 (tone 600) calls 1101;
# once that is answered, 1104 (tone 800) calls 1102. The conference merges the calls, splits 1102 off and hangs up, at times
# counted from the moment both calls are active. Each caller records what it hears; each CONFERENCE time is turned into an
# offset in each WAV from that caller's "CALL <unix_ms> answered", and "wisesip tones" reports the tones of each phase
# (the first 300 ms after a transition are skipped).
# Prints "MULTI-ACCOUNT PASS|FAIL <check>" per done-check: contacts, held-and-private, merged, split.
# Exit 0: all passed. 1: a check failed. 2: setup error (no Docker, PBX not healthy, an account missing, channels left).
# Every phase must be covered by the recordings up to one window before its end, and a call that ends before the hang-up fails.
# At exit only the channels of 1101 to 1104 are hung up, and only once the gate has started them.
# Environment: MA_CALLER_SECONDS (default 40) is the --duration of the two callers; a small value makes them hang up early.
# Raw output of each run goes to .logs/multi-account/verify-multi-account/. The PBX container keeps running; only the
# contacts of 1101 to 1104 are removed. Environment: WISESIP_PBX_HOST (default 127.0.0.1).
# shellcheck disable=SC2329  # cleanup is called by the EXIT trap
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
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
MA_BIN="$BIN"
LOG_DIR=".logs/multi-account/verify-multi-account"
ACCOUNTS="1101 1102 1103 1104"
MERGE_MS=4000
SPLIT_MS=8000
HANGUP_MS=12000
PIDS=()
failed=0
STARTED=0
CALLER_SECONDS="${MA_CALLER_SECONDS:-40}"

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

# Remove what 1101 to 1104 hold in the registrar, so a contact a killed client left cannot make the contacts check pass.
pbx_drop_contacts() {
  local key
  for key in $(docker exec "$PBX_CONTAINER" asterisk -rx 'database show registrar' 2>/dev/null \
    | sed -n 's#^/registrar/contact/\(110[1-4];@[0-9a-f]*\):.*#\1#p'); do
    docker exec "$PBX_CONTAINER" asterisk -rx "database del registrar/contact $key" >/dev/null 2>&1 || true
  done
}

# Ask the PBX to hang up the channels of 1101 to 1104 only (another endpoint's call is not ours), and wait up to 30 s.
pbx_hang_up_ours() {
  local deadline=$((SECONDS + 30)) name names left
  names="$(docker exec "$PBX_CONTAINER" asterisk -rx 'core show channels concise' 2>/dev/null | cut -d'!' -f1 \
    | grep -E '^PJSIP/110[1-4]-' || true)"
  for name in $names; do
    docker exec "$PBX_CONTAINER" asterisk -rx "channel request hangup $name" >/dev/null 2>&1 &
  done
  while (( SECONDS < deadline )); do
    left="$(docker exec "$PBX_CONTAINER" asterisk -rx 'core show channels concise' 2>/dev/null | cut -d'!' -f1 \
      | grep -cE '^PJSIP/110[1-4]-' || true)"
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
  # A setup error leaves the PBX as it was: nothing of ours is there to remove.
  (( STARTED )) || return 0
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
    # Read whole before grep -q: under pipefail, grep leaving early can fail docker exec with SIGPIPE.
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

# wait_exit <pid> <seconds>: 0 when the process has ended (its status in WAIT_RC); else it is killed and 1.
WAIT_RC=0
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
  WAIT_RC=0
  wait "$1" || WAIT_RC=$?
}

mkdir -p "$LOG_DIR"
rm -f "$LOG_DIR"/*.out "$LOG_DIR"/*.wav "$LOG_DIR"/*.err
[[ "$CALLER_SECONDS" =~ ^[0-9]+$ ]] || setup_error "MA_CALLER_SECONDS is not a number: $CALLER_SECONDS"
check_pbx
cargo build --quiet --release -p wisesip-cli --bin wisesip >"$LOG_DIR/build.log" 2>&1 \
  || setup_error "cargo build --release failed: $(tail -n 1 "$LOG_DIR/build.log")"

STARTED=1
"$BIN" conference --account "1101:test1101@$PBX_HOST:$PBX_PORT" --account "1102:test1102@$PBX_HOST:$PBX_PORT" \
  --tone 1000 --merge-after-ms "$MERGE_MS" --split 1102 --split-after-ms "$SPLIT_MS" --hangup-after-ms "$HANGUP_MS" \
  >"$LOG_DIR/conference.out" 2>&1 &
CONF=$!
PIDS+=("$CONF")

# Done-check 1: both accounts are registered on the PBX while the conference runs.
if wait_for "$LOG_DIR/conference.out" 'registered 1102' 100 "$CONF" \
  && wait_for "$LOG_DIR/conference.out" 'registered 1101' 10 "$CONF"; then
  contacts="$(pbx_contacts)"
  if grep -qE 'Contact: +1101/' <<<"$contacts" && grep -qE 'Contact: +1102/' <<<"$contacts"; then
    pass contacts
  else
    fail contacts "pjsip show contacts does not list both 1101 and 1102: $(grep -E 'Contact:' <<<"$contacts" | tr -s ' ' | tr '\n' ';')"
  fi
else
  fail contacts "the conference did not report both accounts registered: $(tail -n 1 "$LOG_DIR/conference.out")"
fi

LAST_PID=""
start_call() { # <caller> <target> <hz>
  "$BIN" call "$2" --user "$1" --password "test$1" --domain "$PBX_HOST" --port "$PBX_PORT" --duration "$CALLER_SECONDS" \
    --audio-source "tone:$3" --audio-sink "file:$LOG_DIR/$1.wav" >"$LOG_DIR/$1.out" 2>&1 &
  LAST_PID=$!
  PIDS+=("$LAST_PID")
}
not_run=""
start_call 1103 1101 600
C1=$LAST_PID
if wait_for "$LOG_DIR/1103.out" '^CALL [0-9]+ answered' 150 "$C1" \
  && wait_for "$LOG_DIR/conference.out" 'call 1101 active' 50 "$CONF"; then
  sleep 2.5 # a private phase of 1103 long enough to be checked before 1102's call starts
  start_call 1104 1102 800
  C2=$LAST_PID
  wait_for "$LOG_DIR/1104.out" '^CALL [0-9]+ answered' 150 "$C2" \
    && wait_for "$LOG_DIR/conference.out" 'call 1102 active' 50 "$CONF" \
    || not_run="1104's call to 1102 was not answered: $(tail -n 1 "$LOG_DIR/1104.out")"
else
  not_run="1103's call to 1101 was not answered: $(tail -n 1 "$LOG_DIR/1103.out")"
fi

if [[ -z "$not_run" ]]; then
  wait_exit "$CONF" 40 || not_run="the conference was still running 40 s after the calls were answered"
  [[ -n "$not_run" || "$WAIT_RC" == 0 ]] || not_run="wisesip conference exited $WAIT_RC: $(grep -E 'ended-early' "$LOG_DIR/conference.out" | head -n 1 || true) $(tail -n 1 "$LOG_DIR/conference.out")"
fi
if [[ -z "$not_run" ]]; then
  wait_exit "$C1" 10 || not_run="1103's call was still running 10 s after the hang-up"
fi
if [[ -z "$not_run" ]]; then
  wait_exit "$C2" 10 || not_run="1104's call was still running 10 s after the hang-up"
fi

if [[ -n "$not_run" ]]; then
  for check in held-and-private merged split; do fail "$check" "not run: $not_run"; done
  exit 1
fi

# Done-checks 2 to 4 (held-and-private, merged, split) are judged from the conference's lines and the far ends' recordings.
ma_judge "$LOG_DIR/conference.out" "$LOG_DIR" 1101 1102 1103 1104 || failed=1

exit "$failed"
