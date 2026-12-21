#!/usr/bin/env bash
# Acceptance gate for SIP MESSAGE through the Docker Asterisk (specs/swift-messenger-sample, slice 1.6).
# Usage: scripts/verify-messaging.sh
# For each transport (udp, then tls), accounts 1201 to 1204 only:
#   text      1201 texts 1202 a Cyrillic + emoji line and the listener prints it exactly; 1202 replies to 1201.
#   binary    an application/octet-stream body (600 bytes, over UDP and TLS; the Core carries it in the
#             WSENV/1 envelope) to a listener that accepts the type: it prints the real type and the file's sha256.
#   refused   the same to a listener that does not accept the type: the sender still sees Asterisk's 2xx and the
#             listener prints nothing for it.
# Prints "PASS <stage>" or "FAIL <stage>: <reason>". Exit 0: every stage passed. 1: a stage failed.
# 2: setup error (no Docker, PBX not healthy).
# Raw output of each run goes to .logs/messaging/. The PBX container keeps running; the registrar's 1201 to 1204
# contacts are removed first, so that a client killed earlier cannot make a stage pass for the wrong reason.
# Environment: WISESIP_PBX_HOST (default 127.0.0.1), WISESIP_UDP_PORT (5070), WISESIP_TLS_PORT (5071),
# WISESIP_CA_FILE (default docker/asterisk/tls/ca.pem).
# shellcheck disable=SC2329  # stage_* and helpers are called indirectly
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PBX_CONTAINER=wisesip-asterisk
PBX_HOST="${WISESIP_PBX_HOST:-127.0.0.1}"
UDP_PORT="${WISESIP_UDP_PORT:-5070}"
TLS_PORT="${WISESIP_TLS_PORT:-5071}"
CA_FILE="${WISESIP_CA_FILE:-docker/asterisk/tls/ca.pem}"
BIN=target/release/wisesip
LOG_DIR=".logs/messaging"
TEXT_A='Привіт, 1202! Як справи? 👋🇺🇦'
TEXT_B='Добре, дякую, 1201 😀 "quoted" and \ slash'
LISTENERS=()

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

cleanup() {
  local pid
  for pid in ${LISTENERS[@]+"${LISTENERS[@]}"}; do
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  LISTENERS=()
}
trap cleanup EXIT

# acct_args <transport>: the flags that put an account on the PBX over that transport.
acct_args() {
  case "$1" in
    udp) echo "--domain $PBX_HOST --port $UDP_PORT --transport udp" ;;
    tls) echo "--domain $PBX_HOST --port $TLS_PORT --transport tls --ca-file $CA_FILE" ;;
  esac
}

# start_listener <transport> <ext> <out file> <accept flags...>: LISTENER_PID is set once it says LISTENING.
LISTENER_PID=""
start_listener() {
  local transport="$1" ext="$2" out="$3" waited=0
  shift 3
  # shellcheck disable=SC2046  # acct_args is a list of flags
  "$BIN" listen --user "$ext" --password "test$ext" $(acct_args "$transport") --reject 603 "$@" >"$out" 2>&1 &
  LISTENER_PID=$!
  LISTENERS+=("$LISTENER_PID")
  until grep -q '^LISTENING' "$out" 2>/dev/null; do
    if ! kill -0 "$LISTENER_PID" 2>/dev/null || ((waited >= 100)); then
      STAGE_REASON="wisesip listen as $ext did not reach LISTENING: $(tail -n 1 "$out")"
      return 1
    fi
    sleep 0.1
    waited=$((waited + 1))
  done
}

stop_listener() {
  kill "$1" 2>/dev/null || true
  wait "$1" 2>/dev/null || true
}

# send <transport> <from ext> <out file> <message flags...>: SEND_RC is the exit code, the output is in the file.
SEND_RC=0
send() {
  local transport="$1" ext="$2" out="$3"
  shift 3
  SEND_RC=0
  # shellcheck disable=SC2046
  timeout 60 "$BIN" message --user "$ext" --password "test$ext" $(acct_args "$transport") "$@" >"$out" 2>&1 || SEND_RC=$?
}

# wait_line <file> <fixed text> <tenths of a second>: true once a line of the file equals the text.
wait_line() {
  local waited=0
  until grep -qxF -- "$2" "$1" 2>/dev/null; do
    ((waited >= $3)) && return 1
    sleep 0.1
    waited=$((waited + 1))
  done
}

pbx_drop_contacts() {
  local key
  for key in $(docker exec "$PBX_CONTAINER" asterisk -rx 'database show registrar' \
    | sed -n 's#^/registrar/contact/\(120[1-4];@[0-9a-f]*\):.*#\1#p'); do
    docker exec "$PBX_CONTAINER" asterisk -rx "database del registrar/contact $key" >/dev/null || true
  done
}

stage_build() {
  cargo build --quiet --release -p wisesip-cli --bin wisesip >"$LOG_DIR/build.log" 2>&1 \
    || { STAGE_REASON="cargo build --release failed: $(tail -n 1 "$LOG_DIR/build.log")"; return 1; }
}

stage_pbx() {
  command -v docker >/dev/null 2>&1 || setup_error "docker is not installed"
  docker info >/dev/null 2>&1 || setup_error "Docker is not running"
  local health
  health="$(docker inspect --format '{{.State.Health.Status}}' "$PBX_CONTAINER" 2>/dev/null)" \
    || setup_error "container $PBX_CONTAINER does not exist (run scripts/run-pbx.sh)"
  [[ "$health" == healthy ]] || setup_error "container $PBX_CONTAINER is $health, not healthy"
  [[ -f "$CA_FILE" ]] || { STAGE_REASON="$CA_FILE does not exist (run scripts/run-pbx.sh)"; return 1; }
  local dialplan
  dialplan="$(docker exec "$PBX_CONTAINER" asterisk -rx 'dialplan show messages' 2>&1)"
  grep -q 'MessageSend' <<<"$dialplan" \
    || { STAGE_REASON="$PBX_CONTAINER has no [messages] dialplan (rebuild it: scripts/run-pbx.sh)"; return 1; }
  pbx_drop_contacts
}

# json <text>: the text as the JSON string wisesip listen prints (only the characters of the test texts).
json() {
  local s="$1"
  s="${s//\\/\\\\}"
  s="${s//\"/\\\"}"
  printf '"%s"' "$s"
}

# stage_text <transport>: 1201 texts 1202, 1202 replies. The listener's TEXT line is the JSON string of the text.
stage_text() {
  local transport="$1" dir="$LOG_DIR/text-$1" pid_b pid_a
  rm -rf "$dir"
  mkdir -p "$dir"
  start_listener "$transport" 1202 "$dir/listen-1202.out" --accept text/plain || return 1
  pid_b="$LISTENER_PID"
  send "$transport" 1201 "$dir/send-1201.out" --to 1202 --text "$TEXT_A"
  if [[ $SEND_RC -ne 0 ]] || ! grep -q '^MESSAGE sent 2' "$dir/send-1201.out"; then
    STAGE_REASON="1201 -> 1202: exit $SEND_RC: $(tail -n 1 "$dir/send-1201.out")"
    return 1
  fi
  wait_line "$dir/listen-1202.out" "TEXT $(json "$TEXT_A")" 50 \
    || { STAGE_REASON="1202 did not print the text exactly; saw: $(grep -a '^\(MESSAGE\|TEXT\)' "$dir/listen-1202.out" | tail -n 2 | tr '\n' '|')"; return 1; }
  grep -q '^MESSAGE from=sip:1201@' "$dir/listen-1202.out" \
    || { STAGE_REASON="1202 has no MESSAGE line from sip:1201@"; return 1; }
  start_listener "$transport" 1201 "$dir/listen-1201.out" --accept text/plain || return 1
  pid_a="$LISTENER_PID"
  send "$transport" 1202 "$dir/send-1202.out" --to 1201 --text "$TEXT_B"
  if [[ $SEND_RC -ne 0 ]] || ! grep -q '^MESSAGE sent 2' "$dir/send-1202.out"; then
    STAGE_REASON="1202 -> 1201: exit $SEND_RC: $(tail -n 1 "$dir/send-1202.out")"
    return 1
  fi
  wait_line "$dir/listen-1201.out" "TEXT $(json "$TEXT_B")" 50 \
    || { STAGE_REASON="1201 did not print the reply exactly; saw: $(grep -a '^\(MESSAGE\|TEXT\)' "$dir/listen-1201.out" | tail -n 2 | tr '\n' '|')"; return 1; }
  stop_listener "$pid_a"
  stop_listener "$pid_b"
}

# make_body <bytes>: a file of random bytes; prints its path.
make_body() {
  local file="$LOG_DIR/body-$1.bin"
  head -c "$1" /dev/urandom >"$file"
  echo "$file"
}

# binary_size <transport>: the body size of the binary stages. The plan's 900 (UDP) and 2048 (TLS) bytes do not pass this
# Asterisk: MessageSend forwards a body of at most 1024 bytes and sends an empty one for a longer one (the envelope
# makes 600 bytes into about 870), and over UDP a request with the Authorization header of the retry must also stay
# under the 1500-byte MTU of the Docker Desktop path (700 bytes of body already time out).
binary_size() {
  echo 600
}

# stage_binary_accepted <transport>: an application/octet-stream body, carried in the envelope by the Core, to a
# listener that accepts the type: it prints the real type and the sha256 of the file.
stage_binary_accepted() {
  local transport="$1" dir="$LOG_DIR/binary-accepted-$1" size body sum pid
  rm -rf "$dir"
  mkdir -p "$dir"
  size="$(binary_size "$transport")"
  body="$(make_body "$size")"
  sum="$(shasum -a 256 "$body" | cut -d' ' -f1)"
  start_listener "$transport" 1203 "$dir/listen-1203.out" --accept application/octet-stream || return 1
  pid="$LISTENER_PID"
  send "$transport" 1201 "$dir/send-1201.out" --to 1203 --file "$body" --type application/octet-stream
  if [[ $SEND_RC -ne 0 ]] || ! grep -q '^MESSAGE sent 2' "$dir/send-1201.out"; then
    STAGE_REASON="1201 -> 1203: exit $SEND_RC: $(tail -n 1 "$dir/send-1201.out")"
    return 1
  fi
  wait_line "$dir/listen-1203.out" \
    "MESSAGE from=sip:1201@$PBX_HOST type=application/octet-stream bytes=$size sha256=$sum" 50 \
    || { STAGE_REASON="1203 did not print bytes=$size sha256=$sum; saw: $(grep -a '^MESSAGE' "$dir/listen-1203.out" | tail -n 1)"; return 1; }
  stop_listener "$pid"
}

# stage_binary_refused <transport>: the same kind of body to a listener that takes text/plain only: the sender still
# sees Asterisk's 2xx (it answers for the listener), and the listener prints nothing for it. A text message sent
# after it proves the listener was alive and receiving.
stage_binary_refused() {
  local transport="$1" dir="$LOG_DIR/binary-refused-$1" size body pid
  rm -rf "$dir"
  mkdir -p "$dir"
  size="$(binary_size "$transport")"
  body="$(make_body "$size")"
  start_listener "$transport" 1204 "$dir/listen-1204.out" --accept text/plain || return 1
  pid="$LISTENER_PID"
  send "$transport" 1201 "$dir/send-1201.out" --to 1204 --file "$body" --type application/octet-stream
  if [[ $SEND_RC -ne 0 ]] || ! grep -q '^MESSAGE sent 2' "$dir/send-1201.out"; then
    STAGE_REASON="1201 -> 1204: exit $SEND_RC: $(tail -n 1 "$dir/send-1201.out")"
    return 1
  fi
  send "$transport" 1201 "$dir/send-text.out" --to 1204 --text "marker"
  wait_line "$dir/listen-1204.out" 'TEXT "marker"' 50 \
    || { STAGE_REASON="1204 did not print the marker text after the binary message"; return 1; }
  if [[ "$(grep -c '^MESSAGE from=' "$dir/listen-1204.out")" -ne 1 ]]; then
    STAGE_REASON="1204 printed a message besides the marker: $(grep -a '^MESSAGE' "$dir/listen-1204.out" | tr '\n' '|')"
    return 1
  fi
  stop_listener "$pid"
}

STAGES=(build pbx text_udp text_tls binary_accepted_udp binary_accepted_tls binary_refused_udp binary_refused_tls)
mkdir -p "$LOG_DIR"

failed=0
for stage in "${STAGES[@]}"; do
  STAGE_REASON=""
  case "$stage" in
    text_udp) fn="stage_text udp" ;;
    text_tls) fn="stage_text tls" ;;
    binary_accepted_udp) fn="stage_binary_accepted udp" ;;
    binary_accepted_tls) fn="stage_binary_accepted tls" ;;
    binary_refused_udp) fn="stage_binary_refused udp" ;;
    binary_refused_tls) fn="stage_binary_refused tls" ;;
    *) fn="stage_$stage" ;;
  esac
  if $fn; then
    echo "PASS ${stage//_/-}"
  else
    echo "FAIL ${stage//_/-}: $STAGE_REASON"
    failed=1
    break
  fi
done
exit "$failed"
