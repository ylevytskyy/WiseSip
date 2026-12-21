#!/usr/bin/env bash
# Acceptance gate for SIP over TLS. Usage: scripts/verify-tls.sh
# Stages: build, pbx, register-tls, wrong-ca, call (a video call 1001 -> 1003, both over TLS on port 5071,
# with the PBX's contacts checked while it is up). Prints "PASS <stage>" or "FAIL <stage>: <reason>".
# Exit 0: every stage passed. 1: a stage failed. 2: setup error (no Docker, PBX not healthy).
# Raw output of each run goes to .logs/tls/verify-tls/. The PBX container keeps running; the registrar's 1001 and
# 1003 contacts are removed first, as verify-mvp.sh does. A build without the tls feature fails at register-tls.
# Environment: WISESIP_PBX_HOST (default 127.0.0.1; the certificate covers localhost and 127.0.0.1),
# WISESIP_TLS_PORT (default 5071).
# shellcheck disable=SC2329  # stage_* and helpers are called indirectly
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PBX_CONTAINER=wisesip-asterisk
PBX_HOST="${WISESIP_PBX_HOST:-127.0.0.1}"
TLS_PORT="${WISESIP_TLS_PORT:-5071}"
CA_FILE=docker/asterisk/tls/ca.pem
BIN=target/release/wisesip
MIN_DECODED=150
LOG_DIR=".logs/tls/verify-tls"
LISTENER=""
CALLER=""

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

cleanup() {
  local pid
  for pid in "$CALLER" "$LISTENER"; do
    [[ -n "$pid" ]] || continue
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  CALLER=""
  LISTENER=""
}
trap cleanup EXIT

# field <name> <ENDED line>: the value of name=<n>, or -1000000 when absent (as scripts/verify-mvp.sh).
field() {
  local v
  v="$(grep -oE "(^| )$1=-?[0-9]+" <<<"$2" | head -n 1 | cut -d= -f2)"
  echo "${v:--1000000}"
}

pbx_contacts() {
  docker exec "$PBX_CONTAINER" asterisk -rx 'pjsip show contacts' 2>&1
}

# A contact a killed client left behind would make the contact check pass for the wrong reason: remove what
# 1001 and 1003 hold in the registrar (as scripts/verify-mvp.sh).
pbx_drop_contacts() {
  local key
  for key in $(docker exec "$PBX_CONTAINER" asterisk -rx 'database show registrar' \
    | sed -n 's#^/registrar/contact/\(100[13];@[0-9a-f]*\):.*#\1#p'); do
    docker exec "$PBX_CONTAINER" asterisk -rx "database del registrar/contact $key" >/dev/null || true
  done
}

# wait_exit <pid> <limit in tenths of a second> <label>: sets WAIT_RC; past the limit the process is killed.
WAIT_RC=0
wait_exit() {
  local pid="$1" ticks=0
  while kill -0 "$pid" 2>/dev/null; do
    if (( ticks >= $2 )); then
      kill -9 "$pid" 2>/dev/null || true
      wait "$pid" 2>/dev/null || true
      STAGE_REASON="$3 still running after $(($2 / 10)) s; killed"
      return 1
    fi
    sleep 0.1
    ticks=$((ticks + 1))
  done
  WAIT_RC=0
  wait "$pid" || WAIT_RC=$?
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
  docker exec "$PBX_CONTAINER" asterisk -rx 'pjsip show transports' 2>&1 | grep -q 'transport-tls' \
    || { STAGE_REASON="$PBX_CONTAINER has no transport-tls (recreate it: scripts/run-pbx.sh)"; return 1; }
  pbx_drop_contacts
}

stage_register_tls() {
  local out rc=0
  out="$("$BIN" register --user 1001 --password test1001 --domain "$PBX_HOST" --port "$TLS_PORT" \
    --transport tls --ca-file "$CA_FILE" 2>&1)" || rc=$?
  printf '%s\n' "$out" >"$LOG_DIR/register-tls.out"
  if [[ $rc -eq 0 ]] && grep -q '^REGISTERED' <<<"$out"; then
    return 0
  fi
  STAGE_REASON="wisesip register exited $rc: $(tail -n 1 <<<"$out")"
  return 1
}

# A CA that did not sign the PBX's certificate must be refused with the unknown-issuer sentence
# (crates/wisesip-core/src/tls.rs).
stage_wrong_ca() {
  local dir="$LOG_DIR/wrong-ca" out rc=0
  rm -rf "$dir"
  mkdir -p "$dir"
  openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj "/CN=wisesip-throwaway-ca" \
    -keyout "$dir/ca.key" -out "$dir/ca.pem" >"$dir/openssl.log" 2>&1 \
    || { STAGE_REASON="openssl could not make the throwaway CA: $(tail -n 1 "$dir/openssl.log")"; return 1; }
  out="$("$BIN" register --user 1001 --password test1001 --domain "$PBX_HOST" --port "$TLS_PORT" \
    --transport tls --ca-file "$dir/ca.pem" 2>&1)" || rc=$?
  printf '%s\n' "$out" >"$LOG_DIR/wrong-ca.out"
  rm -f "$dir/ca.key"
  if [[ $rc -eq 0 ]] || grep -q '^REGISTERED' <<<"$out"; then
    STAGE_REASON="register with a CA that did not sign the server succeeded (exit $rc)"
    return 1
  fi
  if ! grep -q 'comes from an unknown issuer' <<<"$out"; then
    STAGE_REASON="exit $rc but no unknown-issuer sentence: $(tail -n 1 <<<"$out")"
    return 1
  fi
}

# check_ended <who> <output>
check_ended() {
  local line decoded
  line="$(grep '^ENDED ' <<<"$2" | tail -n 1 || true)"
  [[ -n "$line" ]] || { STAGE_REASON="$1: no ENDED line"; return 1; }
  decoded="$(field video_frames_decoded "$line")"
  if (( decoded < MIN_DECODED )); then
    STAGE_REASON="$1: video_frames_decoded=$decoded, below $MIN_DECODED: $line"
    return 1
  fi
}

# Both clients register over TLS; while the call is up the PBX must list 1001 and 1003 with transport=tls
# (Asterisk prints it as transport=TLS).
stage_call() {
  local dir="$LOG_DIR/call" waited=0 ticks=0 seen=0 contacts="" ext line
  rm -rf "$dir"
  mkdir -p "$dir"
  "$BIN" listen --user 1003 --password test1003 --domain "$PBX_HOST" --port "$TLS_PORT" \
    --transport tls --ca-file "$CA_FILE" --auto-answer --max-calls 1 --video-source camera \
    --audio-source tone:880 --audio-sink "file:$dir/callee.wav" >"$dir/listen.out" 2>&1 &
  LISTENER=$!
  until grep -q '^LISTENING' "$dir/listen.out" 2>/dev/null; do
    if ! kill -0 "$LISTENER" 2>/dev/null || (( waited >= 100 )); then
      STAGE_REASON="wisesip listen did not reach LISTENING: $(tail -n 1 "$dir/listen.out")"
      return 1
    fi
    sleep 0.1
    waited=$((waited + 1))
  done
  "$BIN" call 1003 --user 1001 --password test1001 --domain "$PBX_HOST" --port "$TLS_PORT" \
    --transport tls --ca-file "$CA_FILE" --duration 12 --video-source camera \
    --audio-source tone:440 --audio-sink "file:$dir/caller.wav" >"$dir/call.out" 2>&1 &
  CALLER=$!
  # Wait for both contacts while the caller is still running.
  while kill -0 "$CALLER" 2>/dev/null && (( ticks < 80 )); do
    contacts="$(pbx_contacts)"
    if grep -qE 'Contact: +1001/' <<<"$contacts" && grep -qE 'Contact: +1003/' <<<"$contacts"; then
      seen=1
      break
    fi
    sleep 0.1
    ticks=$((ticks + 1))
  done
  printf '%s\n' "$contacts" >"$LOG_DIR/contacts.out"
  if [[ $seen -ne 1 ]]; then
    STAGE_REASON="the PBX did not list both 1001 and 1003 while the call was up"
  else
    for ext in 1001 1003; do
      line="$(grep -E "Contact: +$ext/" <<<"$contacts" | head -n 1)"
      if ! grep -qi 'transport=tls' <<<"$line"; then
        STAGE_REASON="contact of $ext is not transport=tls: $line"
        seen=0
        break
      fi
    done
  fi
  # The call finishes in any case, so that nothing is left running.
  wait_exit "$CALLER" 300 "wisesip call" || { CALLER=""; return 1; }
  CALLER=""
  if [[ $WAIT_RC -ne 0 ]]; then
    STAGE_REASON="wisesip call exited $WAIT_RC: $(tail -n 1 "$dir/call.out")"
    return 1
  fi
  wait_exit "$LISTENER" 100 "wisesip listen" || { LISTENER=""; return 1; }
  LISTENER=""
  if [[ $WAIT_RC -ne 0 ]]; then
    STAGE_REASON="wisesip listen exited $WAIT_RC: $(tail -n 1 "$dir/listen.out")"
    return 1
  fi
  [[ $seen -eq 1 ]] || return 1
  check_ended "caller" "$(cat "$dir/call.out")" || return 1
  check_ended "callee" "$(cat "$dir/listen.out")" || return 1
}

STAGES=(build pbx register-tls wrong-ca call)
mkdir -p "$LOG_DIR"
command -v openssl >/dev/null 2>&1 || setup_error "openssl is not installed"

failed=0
for stage in "${STAGES[@]}"; do
  STAGE_REASON=""
  if "stage_${stage//-/_}"; then
    echo "PASS $stage"
  else
    echo "FAIL $stage: $STAGE_REASON"
    failed=1
    break
  fi
done
exit "$failed"
