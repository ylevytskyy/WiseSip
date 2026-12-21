#!/usr/bin/env bash
# Acceptance gate for end-to-end encrypted chat through the Docker Asterisk (specs/swift-messenger-sample, slice 2.7).
# Usage: scripts/verify-e2e.sh
# For each transport (udp, then tls), accounts 1201 to 1204 only, with "wisesip chat" as the client:
#   exchange      two fresh states; 1201's first text arrives at 1202 and is DELIVERED; both TRUSTED lines carry the same safety number.
#   fifty         50 texts each way (Cyrillic and emoji): every TEXT exact, every DELIVERED seen.
#   max-size      a text of exactly E2E_TEXT_MAX bytes (E2E_TEXT_MAX_UDP on udp) as the first (pre-key) message of a fresh pair, 1203 -> 1204, and again
#                 on a second fresh pair, 1204 -> 1203: TEXT exact.
#   no-plaintext  "pjsip set logger on" captured for the run: every E2E MESSAGE body in the capture is unwrapped from WSENV/1 and
#                 searched for each sent text's bytes (none found); positive control: a plain "wisesip message" text in the same
#                 capture is found.
#   crash         1201 is killed with SIGKILL right after a DELIVERED and restarted from its state file: the chat continues both
#                 ways with no new key request and no UNDECRYPTABLE.
#   key-change    1202's state is deleted and 1202 texts first: 1201 prints KEYCHANGED and no TEXT, its SEND gets ERROR until
#                 ACCEPT, then the held TEXT prints and SEND works; then the same with 1201 texting first (KEYCHANGED after
#                 1202's UNDECRYPTABLE).
# Prints "PASS <stage>" or "FAIL <stage>: <reason>" (stage names end in -udp or -tls). Exit 0: every stage passed. 1: a stage
# failed. 2: setup error (no Docker, PBX not healthy).
# Raw output of each run goes to .logs/e2e/. The PBX container keeps running; the registrar's 1201 to 1204 contacts are removed
# before each stage, so that a client killed earlier cannot make a stage pass for the wrong reason. The state keys are random,
# made per stage, given to each client in its environment only, and never printed or logged.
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
LOG_DIR=".logs/e2e"
CHAT_PIDS=()
LOGGER_ON=0
STAGE_REASON=""

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

kill_chats() {
  local pid
  for pid in ${CHAT_PIDS[@]+"${CHAT_PIDS[@]}"}; do
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  CHAT_PIDS=()
}

cleanup() {
  kill_chats
  if [[ $LOGGER_ON -eq 1 ]]; then
    docker exec "$PBX_CONTAINER" asterisk -rx 'pjsip set logger off' >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

# acct_args <transport>: the flags that put an account on the PBX over that transport.
acct_args() {
  case "$1" in
    udp) echo "--domain $PBX_HOST --port $UDP_PORT --transport udp" ;;
    tls) echo "--domain $PBX_HOST --port $TLS_PORT --transport tls --ca-file $CA_FILE" ;;
  esac
}

new_key() {
  od -An -tx1 -N32 /dev/urandom | tr -d ' \n'
}

# Each chat has a slot (a to d): its stdin is a fifo held open on fd 10 to 13, so that it never sees the end of input.
slot_fd() {
  case "$1" in a) echo 10 ;; b) echo 11 ;; c) echo 12 ;; d) echo 13 ;; esac
}

# chat_start <slot> <ext> <transport> <dir> <key>: the chat of account <ext>, its state in <dir>/<ext>.state, its lines
# appended to <dir>/<ext>.out. CHAT_PID_<slot> is set; returns once it printed a new REGISTERED line.
chat_start() {
  local slot="$1" ext="$2" transport="$3" dir="$4" key="$5" fd waited=0 fifo pid before
  fd="$(slot_fd "$slot")"
  fifo="$dir/$ext.in"
  [[ -p "$fifo" ]] || mkfifo "$fifo"
  eval "exec $fd<>\"\$fifo\""
  before="$(grep -c '^REGISTERED' "$dir/$ext.out" 2>/dev/null || true)"
  # shellcheck disable=SC2046  # acct_args is a list of flags
  WISESIP_E2E_KEY="$key" "$BIN" chat --user "$ext" --password "test$ext" $(acct_args "$transport") \
    --state "$dir/$ext.state" <&"$fd" >>"$dir/$ext.out" 2>>"$dir/$ext.err" &
  pid=$!
  CHAT_PIDS+=("$pid")
  printf -v "CHAT_PID_$slot" '%s' "$pid"
  until [[ "$(grep -c '^REGISTERED' "$dir/$ext.out" 2>/dev/null || true)" -gt "$before" ]]; do
    if ! kill -0 "$pid" 2>/dev/null || ((waited >= 150)); then
      STAGE_REASON="wisesip chat as $ext did not register: $(tail -n 1 "$dir/$ext.out" 2>/dev/null) $(tail -n 1 "$dir/$ext.err" 2>/dev/null)"
      return 1
    fi
    sleep 0.1
    waited=$((waited + 1))
  done
}

# say <slot> <command line>
say() {
  local fd
  fd="$(slot_fd "$1")"
  printf '%s\n' "$2" >&"$fd"
}

# chat_quit <slot> <pid>: QUIT and wait for the process (killed after 10 s).
chat_quit() {
  local pid="$2" waited=0
  say "$1" QUIT
  while kill -0 "$pid" 2>/dev/null; do
    if ((waited >= 100)); then
      kill "$pid" 2>/dev/null || true
      break
    fi
    sleep 0.1
    waited=$((waited + 1))
  done
  wait "$pid" 2>/dev/null || true
}

# wait_for <file> <extended regex> <tenths of a second> [count]: true once at least <count> (default 1) lines match.
wait_for() {
  local waited=0 want="${4:-1}"
  until [[ "$(grep -acE -- "$2" "$1" 2>/dev/null || true)" -ge "$want" ]]; do
    ((waited >= $3)) && return 1
    sleep 0.1
    waited=$((waited + 1))
  done
}

# json <text>: the text as the JSON string wisesip chat prints (only the characters of the test texts).
json() {
  local s="$1"
  s="${s//\\/\\\\}"
  s="${s//\"/\\\"}"
  printf '"%s"' "$s"
}

regex_escape() {
  printf '%s' "$1" | sed -e 's/[][\.*^$+?(){}|/]/\\&/g'
}

# text_line <from ext> <text>: an extended regular expression for the TEXT line of that text.
text_line() {
  printf '^TEXT from=%s@%s id=[0-9]+ %s$' "$1" "$(regex_escape "$PBX_HOST")" "$(regex_escape "$(json "$2")")"
}

# safety_of <file> <line prefix>: the safety number (everything after the peer) of the last such line.
safety_of() {
  grep -aE -- "^$2 " "$1" | tail -n 1 | cut -d' ' -f3-
}

# pbx_drop_contacts [ext]: remove the registrar's contacts of 1201 to 1204 (or of <ext>).
pbx_drop_contacts() {
  local key pattern="120[1-4]"
  [[ -n "${1:-}" ]] && pattern="$1"
  for key in $(docker exec "$PBX_CONTAINER" asterisk -rx 'database show registrar' \
    | sed -n "s#^/registrar/contact/\\($pattern;@[0-9a-f]*\\):.*#\\1#p"); do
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
  docker exec "$PBX_CONTAINER" asterisk -rx 'pjsip set logger on' >/dev/null 2>&1 \
    || setup_error "cannot turn the PJSIP logger on"
  LOGGER_ON=1
}

# stage_dir <name>: a fresh directory for the stage's files; prints its path.
stage_dir() {
  local dir="$LOG_DIR/$1"
  rm -rf "$dir"
  mkdir -p "$dir"
  echo "$dir"
}

stop_all() {
  kill_chats
  exec 10>&- 11>&- 12>&- 13>&-
}

# capture_mark: the number of lines the container has logged so far; capture_since <mark> <file> writes what came after.
capture_mark() {
  docker logs "$PBX_CONTAINER" 2>&1 | wc -l | tr -d ' '
}

capture_since() {
  docker logs "$PBX_CONTAINER" 2>&1 | tail -n +"$(($1 + 1))" | tr -d '\r' >"$2"
}

# e2e_bodies <capture>: one line per WSENV/1 body in the capture: "<inner content type> <base64 payload>".
e2e_bodies() {
  awk '
    /^WSENV\/1$/ { state = 1; next }
    state == 1 && /^Content-Type: / { type = $2; next }
    state == 1 && $0 == "" { state = 2; next }
    state == 2 { print type, $0; state = 0 }
  ' "$1"
}

stage_exchange() {
  local t="$1" dir text="Привіт, 1202! Перший текст 👋🇺🇦" na nb
  dir="$(stage_dir "exchange-$t")"
  chat_start a 1201 "$t" "$dir" "$(new_key)" || return 1
  chat_start b 1202 "$t" "$dir" "$(new_key)" || return 1
  say a "SEND 1202 $text"
  wait_for "$dir/1202.out" "$(text_line 1201 "$text")" 150 \
    || { STAGE_REASON="1202 did not print the first text exactly; saw: $(grep -a '^\(TEXT\|ERROR\|FAILED\|UNDECRYPTABLE\)' "$dir/1202.out" | tail -n 2 | tr '\n' '|')"; return 1; }
  wait_for "$dir/1201.out" '^DELIVERED [0-9]+$' 150 \
    || { STAGE_REASON="1201 saw no DELIVERED; saw: $(tail -n 3 "$dir/1201.out" | tr '\n' '|')"; return 1; }
  wait_for "$dir/1201.out" '^TRUSTED ' 50 && wait_for "$dir/1202.out" '^TRUSTED ' 50 \
    || { STAGE_REASON="a side printed no TRUSTED line"; return 1; }
  na="$(safety_of "$dir/1201.out" TRUSTED)"
  nb="$(safety_of "$dir/1202.out" TRUSTED)"
  if [[ -z "$na" || "$na" != "$nb" ]]; then
    STAGE_REASON="the safety numbers differ: '$na' and '$nb'"
    return 1
  fi
  chat_quit a "$CHAT_PID_a"
  chat_quit b "$CHAT_PID_b"
  stop_all
}

stage_fifty() {
  local t="$1" dir n a_texts=() b_texts=() want got
  dir="$(stage_dir "fifty-$t")"
  for n in $(seq 1 50); do
    a_texts+=("Привіт від 1201 №$n 👋 «$n»")
    b_texts+=("Відповідь 1202 №$n 😀🇺🇦 ($n)")
  done
  chat_start a 1201 "$t" "$dir" "$(new_key)" || return 1
  chat_start b 1202 "$t" "$dir" "$(new_key)" || return 1
  # The first text goes alone: the engine holds at most 32 texts that wait for the key exchange.
  say a "SEND 1202 ${a_texts[0]}"
  wait_for "$dir/1201.out" '^DELIVERED [0-9]+$' 150 || { STAGE_REASON="the first text was not delivered"; return 1; }
  for n in $(seq 1 49); do
    say a "SEND 1202 ${a_texts[$n]}"
  done
  for n in $(seq 0 49); do
    say b "SEND 1201 ${b_texts[$n]}"
  done
  wait_for "$dir/1202.out" '^TEXT from=1201@' 600 50 && wait_for "$dir/1201.out" '^TEXT from=1202@' 600 50 \
    || { STAGE_REASON="not every text arrived: 1202 got $(grep -ac '^TEXT ' "$dir/1202.out"), 1201 got $(grep -ac '^TEXT ' "$dir/1201.out") of 50"; return 1; }
  wait_for "$dir/1201.out" '^DELIVERED [0-9]+$' 300 50 && wait_for "$dir/1202.out" '^DELIVERED [0-9]+$' 300 50 \
    || { STAGE_REASON="not every DELIVERED came: 1201 saw $(grep -ac '^DELIVERED' "$dir/1201.out"), 1202 saw $(grep -ac '^DELIVERED' "$dir/1202.out") of 50"; return 1; }
  want="$(for n in $(seq 0 49); do json "${a_texts[$n]}"; echo; done | LC_ALL=C sort)"
  got="$(grep -a '^TEXT from=1201@' "$dir/1202.out" | sed -E 's/^TEXT from=[^ ]+ id=[0-9]+ //' | LC_ALL=C sort)"
  [[ "$got" == "$want" ]] || { STAGE_REASON="1202's texts are not exactly the 50 sent"; return 1; }
  want="$(for n in $(seq 0 49); do json "${b_texts[$n]}"; echo; done | LC_ALL=C sort)"
  got="$(grep -a '^TEXT from=1202@' "$dir/1201.out" | sed -E 's/^TEXT from=[^ ]+ id=[0-9]+ //' | LC_ALL=C sort)"
  [[ "$got" == "$want" ]] || { STAGE_REASON="1201's texts are not exactly the 50 sent"; return 1; }
  if grep -aqE '^(FAILED|ERROR|UNDECRYPTABLE)' "$dir/1201.out" "$dir/1202.out"; then
    STAGE_REASON="a side printed FAILED, ERROR or UNDECRYPTABLE: $(grep -aEh '^(FAILED|ERROR|UNDECRYPTABLE)' "$dir/1201.out" "$dir/1202.out" | head -n 1)"
    return 1
  fi
  chat_quit a "$CHAT_PID_a"
  chat_quit b "$CHAT_PID_b"
  stop_all
}

# max_text <transport>: the transport's text limit in bytes of UTF-8 (20 Cyrillic letters, then ASCII):
# E2E_TEXT_MAX_UDP on udp, E2E_TEXT_MAX on tls.
max_text() {
  local name=E2E_TEXT_MAX max cyr="" pad="" i
  [[ "$1" == udp ]] && name=E2E_TEXT_MAX_UDP
  max="$(sed -n "s/^pub const $name: usize = \([0-9]*\);.*/\1/p" crates/wisesip-core/src/e2e.rs)"
  [[ -n "$max" ]] || return 1
  for ((i = 0; i < 20; i++)); do cyr+="Ж"; done
  for ((i = 0; i < max - 40; i++)); do pad+="x"; done
  printf '%s%s' "$cyr" "$pad"
}

stage_max_size() {
  local t="$1" dir text bytes
  dir="$(stage_dir "max-size-$t")"
  text="$(max_text "$t")" || { STAGE_REASON="the text limit for $t not found in crates/wisesip-core/src/e2e.rs"; return 1; }
  bytes="$(printf '%s' "$text" | LC_ALL=C wc -c | tr -d ' ')"
  # First pair: 1203 texts first. Second, fresh pair: 1204 texts first.
  chat_start a 1203 "$t" "$dir" "$(new_key)" || return 1
  chat_start b 1204 "$t" "$dir" "$(new_key)" || return 1
  say a "SEND 1204 $text"
  wait_for "$dir/1204.out" "$(text_line 1203 "$text")" 200 \
    || { STAGE_REASON="1204 did not print the $bytes-byte first text exactly; saw: $(grep -ah '^\(ERROR\|FAILED\|UNDECRYPTABLE\)' "$dir/1203.out" "$dir/1204.out" | tail -n 2 | cut -c1-120 | tr '\n' '|')"; return 1; }
  chat_quit a "$CHAT_PID_a"
  chat_quit b "$CHAT_PID_b"
  stop_all
  mkdir -p "$dir/second"
  chat_start a 1203 "$t" "$dir/second" "$(new_key)" || return 1
  chat_start b 1204 "$t" "$dir/second" "$(new_key)" || return 1
  say b "SEND 1203 $text"
  wait_for "$dir/second/1203.out" "$(text_line 1204 "$text")" 200 \
    || { STAGE_REASON="1203 did not print the $bytes-byte first text exactly; saw: $(grep -ah '^\(ERROR\|FAILED\|UNDECRYPTABLE\)' "$dir/second/1203.out" "$dir/second/1204.out" | tail -n 2 | cut -c1-120 | tr '\n' '|')"; return 1; }
  chat_quit a "$CHAT_PID_a"
  chat_quit b "$CHAT_PID_b"
  stop_all
}

# stage_no_plaintext: what the PBX saw of a chat holds no sent text.
stage_no_plaintext() {
  local t="$1" dir mark cap n text texts=() leaked=0 bodies plain="Звичайний текст, не шифрований 📣 plain-control-$RANDOM"
  dir="$(stage_dir "no-plaintext-$t")"
  cap="$dir/capture.log"
  texts=("Секретний текст один 🔒 k1-$RANDOM" "Secret two \"quoted\" k2-$RANDOM" "Третій: нікому не показувати 🤐 k3-$RANDOM")
  mark="$(capture_mark)"
  chat_start a 1201 "$t" "$dir" "$(new_key)" || return 1
  chat_start b 1202 "$t" "$dir" "$(new_key)" || return 1
  say a "SEND 1202 ${texts[0]}"
  say b "SEND 1201 ${texts[1]}"
  say a "SEND 1202 ${texts[2]}"
  wait_for "$dir/1202.out" '^TEXT from=1201@' 200 2 && wait_for "$dir/1201.out" '^TEXT from=1202@' 200 \
    || { STAGE_REASON="the texts did not arrive"; return 1; }
  wait_for "$dir/1201.out" '^DELIVERED ' 100 2 || { STAGE_REASON="no DELIVERED"; return 1; }
  # The control: a plain text/plain message in the same capture (1203 is not in the chat, it only sends).
  # shellcheck disable=SC2046
  timeout 60 "$BIN" message --user 1203 --password test1203 $(acct_args "$t") --to 1202 --text "$plain" >"$dir/control.out" 2>&1 || true
  sleep 1
  capture_since "$mark" "$cap"
  chat_quit a "$CHAT_PID_a"
  chat_quit b "$CHAT_PID_b"
  stop_all
  bodies="$dir/bodies.txt"
  e2e_bodies "$cap" >"$bodies"
  n="$(wc -l <"$bodies" | tr -d ' ')"
  if [[ "$n" -lt 6 ]]; then
    STAGE_REASON="the capture holds only $n E2E bodies (expected the key messages, the ciphertexts and the receipts); see $cap"
    return 1
  fi
  if grep -avE '^application/vnd\.wisesip\.(keys\+json|olm) ' "$bodies" | grep -q .; then
    STAGE_REASON="an enveloped body has a type that is not an E2E type: $(grep -avE '^application/vnd\.wisesip\.(keys\+json|olm) ' "$bodies" | head -n 1 | cut -c1-80)"
    return 1
  fi
  # Every body unwrapped, and the whole capture, searched for each text.
  cut -d' ' -f2 "$bodies" | while read -r payload; do
    printf '%s' "$payload" | base64 -d 2>/dev/null || true
    echo
  done >"$dir/unwrapped.bin"
  for text in "${texts[@]}"; do
    if grep -aqF -- "$text" "$dir/unwrapped.bin" || grep -aqF -- "$text" "$cap" \
      || grep -aqF -- "$(json "$text")" "$cap"; then
      leaked=1
      STAGE_REASON="a sent text ('${text:0:12}...') is in the capture or in an unwrapped body"
    fi
  done
  [[ $leaked -eq 0 ]] || return 1
  grep -aqF -- "$plain" "$cap" \
    || { STAGE_REASON="the positive control failed: the plain text is not in the capture (see $cap)"; return 1; }
}

stage_crash() {
  local t="$1" dir mark cap key_a
  dir="$(stage_dir "crash-$t")"
  cap="$dir/capture.log"
  key_a="$(new_key)"
  chat_start a 1201 "$t" "$dir" "$key_a" || return 1
  chat_start b 1202 "$t" "$dir" "$(new_key)" || return 1
  say a "SEND 1202 before the crash"
  wait_for "$dir/1202.out" '^TEXT from=1201@.* "before the crash"$' 150 || { STAGE_REASON="the first text did not arrive"; return 1; }
  wait_for "$dir/1201.out" '^DELIVERED [0-9]+$' 150 || { STAGE_REASON="no DELIVERED before the kill"; return 1; }
  kill -9 "$CHAT_PID_a"
  wait "$CHAT_PID_a" 2>/dev/null || true
  exec 10>&-
  pbx_drop_contacts 1201
  mark="$(capture_mark)"
  chat_start a 1201 "$t" "$dir" "$key_a" || return 1
  say a "SEND 1202 after the crash, from 1201"
  say b "SEND 1201 after the crash, from 1202"
  wait_for "$dir/1202.out" '^TEXT from=1201@.* "after the crash, from 1201"$' 150 \
    || { STAGE_REASON="1202 did not get the text sent after the restart; saw: $(tail -n 3 "$dir/1202.out" | cut -c1-100 | tr '\n' '|')"; return 1; }
  wait_for "$dir/1201.out" '^TEXT from=1202@.* "after the crash, from 1202"$' 150 \
    || { STAGE_REASON="1201 did not get the text sent to it after the restart; saw: $(tail -n 3 "$dir/1201.out" | cut -c1-100 | tr '\n' '|')"; return 1; }
  wait_for "$dir/1201.out" '^DELIVERED [0-9]+$' 150 2 && wait_for "$dir/1202.out" '^DELIVERED [0-9]+$' 150 \
    || { STAGE_REASON="a DELIVERED is missing after the restart"; return 1; }
  if grep -aq '^UNDECRYPTABLE' "$dir/1201.out" "$dir/1202.out"; then
    STAGE_REASON="UNDECRYPTABLE after the restart"
    return 1
  fi
  sleep 1
  capture_since "$mark" "$cap"
  local keys
  keys="$(e2e_bodies "$cap" | grep -c '^application/vnd.wisesip.keys+json ' || true)"
  if [[ "$keys" -ne 0 ]]; then
    STAGE_REASON="$keys key message(s) went over the PBX after the restart"
    return 1
  fi
  chat_quit a "$CHAT_PID_a"
  chat_quit b "$CHAT_PID_b"
  stop_all
}

stage_key_change() {
  local t="$1" dir key_a key_b number before
  dir="$(stage_dir "key-change-$t")"
  key_a="$(new_key)"
  key_b="$(new_key)"
  chat_start a 1201 "$t" "$dir" "$key_a" || return 1
  chat_start b 1202 "$t" "$dir" "$key_b" || return 1
  say a "SEND 1202 first, before the key change"
  wait_for "$dir/1202.out" '^TEXT from=1201@.* "first, before the key change"$' 150 || { STAGE_REASON="the first text did not arrive"; return 1; }
  wait_for "$dir/1201.out" '^DELIVERED [0-9]+$' 150 || { STAGE_REASON="no first DELIVERED"; return 1; }

  # 1202 loses its state; 1202 texts first.
  chat_quit b "$CHAT_PID_b"
  rm -f "$dir/1202.state"
  chat_start b 1202 "$t" "$dir" "$key_b" || return 1
  say b "SEND 1201 held until accepted"
  wait_for "$dir/1201.out" '^KEYCHANGED 1202@' 150 \
    || { STAGE_REASON="1201 printed no KEYCHANGED; saw: $(tail -n 3 "$dir/1201.out" | cut -c1-100 | tr '\n' '|')"; return 1; }
  sleep 1
  if grep -aq '"held until accepted"' "$dir/1201.out"; then
    STAGE_REASON="1201 printed the text before ACCEPT"
    return 1
  fi
  number="$(safety_of "$dir/1201.out" KEYCHANGED)"
  say a "SEND 1202 refused while the change is pending"
  wait_for "$dir/1201.out" '^ERROR ' 100 \
    || { STAGE_REASON="1201's SEND got no ERROR while the key change was pending"; return 1; }
  say a "ACCEPT 1202 $number"
  wait_for "$dir/1201.out" '^TEXT from=1202@.* "held until accepted"$' 150 \
    || { STAGE_REASON="the held text did not print after ACCEPT; saw: $(tail -n 3 "$dir/1201.out" | cut -c1-100 | tr '\n' '|')"; return 1; }
  say a "SEND 1202 after accept one"
  wait_for "$dir/1202.out" '^TEXT from=1201@.* "after accept one"$' 150 \
    || { STAGE_REASON="1202 did not get the text sent after ACCEPT; saw: $(tail -n 3 "$dir/1202.out" | cut -c1-100 | tr '\n' '|')"; return 1; }

  # A fresh pair (the engine asks a trusted peer for its keys once a minute at most), then 1202 loses its state
  # again; this time 1201 texts first.
  chat_quit a "$CHAT_PID_a"
  chat_quit b "$CHAT_PID_b"
  rm -f "$dir/1201.state" "$dir/1202.state"
  chat_start a 1201 "$t" "$dir" "$key_a" || return 1
  chat_start b 1202 "$t" "$dir" "$key_b" || return 1
  before="$(grep -ac '^DELIVERED ' "$dir/1201.out" || true)"
  say a "SEND 1202 second round, first text"
  wait_for "$dir/1202.out" '^TEXT from=1201@.* "second round, first text"$' 150 \
    || { STAGE_REASON="the second round's first text did not arrive"; return 1; }
  wait_for "$dir/1201.out" '^DELIVERED [0-9]+$' 150 "$((before + 1))" || { STAGE_REASON="no DELIVERED in the second round"; return 1; }
  before="$(grep -ac '^KEYCHANGED ' "$dir/1201.out" || true)"
  chat_quit b "$CHAT_PID_b"
  rm -f "$dir/1202.state"
  chat_start b 1202 "$t" "$dir" "$key_b" || return 1
  say a "SEND 1202 sent to a lost session"
  wait_for "$dir/1202.out" '^UNDECRYPTABLE 1201@' 150 \
    || { STAGE_REASON="1202 printed no UNDECRYPTABLE; saw: $(tail -n 3 "$dir/1202.out" | cut -c1-100 | tr '\n' '|')"; return 1; }
  wait_for "$dir/1201.out" '^KEYCHANGED 1202@' 200 "$((before + 1))" \
    || { STAGE_REASON="1201 printed no new KEYCHANGED after 1202's UNDECRYPTABLE; saw: $(tail -n 3 "$dir/1201.out" | cut -c1-100 | tr '\n' '|')"; return 1; }
  number="$(safety_of "$dir/1201.out" KEYCHANGED)"
  say a "ACCEPT 1202 $number"
  say a "SEND 1202 after accept two"
  wait_for "$dir/1202.out" '^TEXT from=1201@.* "after accept two"$' 200 \
    || { STAGE_REASON="1202 did not get the text sent after the second ACCEPT; saw: $(tail -n 3 "$dir/1202.out" | cut -c1-100 | tr '\n' '|')"; return 1; }
  chat_quit a "$CHAT_PID_a"
  chat_quit b "$CHAT_PID_b"
  stop_all
}

mkdir -p "$LOG_DIR"
STAGES=(build pbx)
for transport in udp tls; do
  for name in exchange fifty max_size no_plaintext crash key_change; do
    STAGES+=("${name}_$transport")
  done
done

failed=0
for stage in "${STAGES[@]}"; do
  STAGE_REASON=""
  case "$stage" in
    build | pbx) fn="stage_$stage" ;;
    *_udp) fn="stage_${stage%_udp} udp" ;;
    *_tls) fn="stage_${stage%_tls} tls" ;;
  esac
  case "$stage" in build | pbx) ;; *) pbx_drop_contacts ;; esac
  if $fn; then
    echo "PASS ${stage//_/-}"
  else
    echo "FAIL ${stage//_/-}: $STAGE_REASON"
    stop_all
    failed=1
    break
  fi
done
exit "$failed"
