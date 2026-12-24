#!/usr/bin/env bash
# Encrypted media against the docker Asterisk (ADR 0011), proven on a capture taken at the PBX.
#
#   scripts/verify-srtp.sh <mode>
#
# One extension calls another over TLS with `--key-exchange sdes`:
#   sdes-audio           1231 calls 1232, which take SRTP only, with `--media-encryption required` and audio only
#   sdes-video           the same with a camera on both sides
#   sdes-hold            sdes-video with a hold of 2 s by the caller, which Asterisk passes on
#   optional-required    sdes-video with `--media-encryption optional`: the PBX refuses the caller's first offer
#   optional-optimistic  the same between 1233 and 1234, where the PBX takes and offers keys on RTP/AVP
#   optional-plain       the same between 1001 and 1003, where the PBX has no SRTP: a plain call
# The same with `--key-exchange dtls`:
#   dtls-audio           1241 calls 1242, which take DTLS-SRTP only, with `--media-encryption required` and audio only
#   dtls-video           the same with a camera on both sides
#   dtls-hold            dtls-video with a hold of 2 s by the caller
#   optional-dtls        dtls-video with `--media-encryption optional`: the PBX refuses the caller's first offer
#   optional-dtls-plain  optional-plain with DTLS offered
# For 1241 and 1242 both clients run in a Linux container on the PBX's network (scripts/lib/linux-cli.sh says why).
# Stages:
#   build    the release CLI
#   pbx      the container is healthy, idle, and has the endpoints and tcpdump
#   call     the call connects, and each side receives at least 90% of the expected audio frames, and decodes at
#            least as many pictures as scripts/verify-tls.sh asks for; after a hold, each side hears at least 90% (dtls-hold: 80%) of
#            the frames in the 2 s after the resume, and decodes at least 10 pictures
#   capture  every packet on the PBX's media ports is SRTP or SRTCP, after one DTLS handshake for each stream with
#            DTLS (scripts/srtp-capture-check.py); for the plain modes, none is: the call fell back
# Prints PASS or FAIL per stage. A failed build or pbx stage ends it; the capture is checked after a failed call too,
# as it says what went out. Logs: .logs/srtp/verify-srtp/<mode>/. Exit 0: all stages pass;
# 1: a stage failed; 2: the setup is missing (docker, the container). No other call may use the PBX meanwhile.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PBX_CONTAINER=wisesip-asterisk
PBX_HOST="${WISESIP_PBX_HOST:-127.0.0.1}"
TLS_PORT="${WISESIP_TLS_PORT:-5071}"
CA_FILE="${WISESIP_CA_FILE:-docker/asterisk/tls/ca.pem}"
BIN="${CARGO_TARGET_DIR:-target}/release/wisesip"
MODE="${1:-}"
DURATION=12
MIN_DECODED=150
MIN_RESUMED=90
CALLER_EXT=1231
CALLEE_EXT=1232
ENCRYPTION=required
VIDEO=(--video-source camera)
HOLD=()
KEYS=sdes
case "$MODE" in
  sdes-audio) DURATION=8; MIN_DECODED=0; VIDEO=() ;;
  sdes-video) ;;
  # The resume comes 2 s before the end. Media flows long enough before it for the reports of every stream.
  sdes-hold) MIN_DECODED=100; HOLD=(--hold-at 8 --hold-for 2) ;;
  optional-required) ENCRYPTION=optional ;;
  optional-optimistic) ENCRYPTION=optional; CALLER_EXT=1233; CALLEE_EXT=1234 ;;
  optional-plain) ENCRYPTION=optional; CALLER_EXT=1001; CALLEE_EXT=1003 ;;
  dtls-audio) DURATION=8; MIN_DECODED=0; VIDEO=() ;;
  dtls-video) ;;
  # After the resume come the ACK and a new handshake, and only then sound: up to 0.4 s of the 2 s may go by.
  dtls-hold) MIN_DECODED=100; MIN_RESUMED=80; HOLD=(--hold-at 8 --hold-for 2) ;;
  optional-dtls) ENCRYPTION=optional ;;
  optional-dtls-plain) ENCRYPTION=optional; CALLER_EXT=1001; CALLEE_EXT=1003 ;;
  *) MODE="" ;;
esac
PLAIN=""
[[ "$MODE" == *-plain ]] && PLAIN=1
[[ "$MODE" == *dtls* ]] && KEYS=dtls
CLIENTS=""
if [[ "$KEYS" == dtls && -z "$PLAIN" ]]; then
  CALLER_EXT=1241
  CALLEE_EXT=1242
  CLIENTS=wisesip-srtp-clients
  PBX_HOST="$PBX_CONTAINER"
  # shellcheck source=scripts/lib/linux-cli.sh
  source scripts/lib/linux-cli.sh
fi
[[ -n "$MODE" && $# -eq 1 ]] \
  || { echo "usage: $0 sdes-audio|sdes-video|sdes-hold|optional-required|optional-optimistic|optional-plain|dtls-audio|dtls-video|dtls-hold|optional-dtls|optional-dtls-plain" >&2; exit 2; }
MIN_RECEIVED=$(((DURATION - (${#HOLD[@]} > 0 ? 2 : 0)) * 50 * 90 / 100))
LOG_DIR=".logs/srtp/verify-srtp/$MODE"
LISTENER=""
CALLER=""
CAPTURE=""

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

stop_capture() {
  [[ -n "$CAPTURE" ]] || return 0
  docker exec "$PBX_CONTAINER" pkill -INT -x tcpdump 2>/dev/null || true
  wait "$CAPTURE" 2>/dev/null || true
  CAPTURE=""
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
  [[ -z "$CLIENTS" ]] || docker rm -f "$CLIENTS" >/dev/null 2>&1 || true
  stop_capture
}
trap cleanup EXIT

pbx() {
  docker exec "$PBX_CONTAINER" asterisk -rx "$1" 2>&1
}

# wait_for <file> <pattern> <pid> <what>: until the line is there, at most 10 s.
wait_for() {
  local ticks=0
  until grep -q "$2" "$1" 2>/dev/null; do
    if ! kill -0 "$3" 2>/dev/null || (( ticks >= 100 )); then
      STAGE_REASON="$4: $(tail -n 1 "$1" 2>/dev/null)"
      return 1
    fi
    sleep 0.1
    ticks=$((ticks + 1))
  done
}

# finish <pid> <limit in seconds> <who>: its exit code must be 0 within the limit.
finish() {
  local ticks=0 rc=0
  while kill -0 "$1" 2>/dev/null; do
    if (( ticks >= $2 * 10 )); then
      kill -9 "$1" 2>/dev/null || true
      STAGE_REASON="$3 still running after $2 s; killed"
      return 1
    fi
    sleep 0.1
    ticks=$((ticks + 1))
  done
  wait "$1" || rc=$?
  [[ $rc -eq 0 ]] || { STAGE_REASON="$3 exited $rc"; return 1; }
}

# client <received.h264> <argument>...: the CLI, here or in the clients' container.
client() {
  local dump="$1"
  shift
  if [[ -n "$CLIENTS" ]]; then
    exec docker exec -e "WISESIP_VIDEO_DUMP=$dump" "$CLIENTS" "$LINUX_BIN" "$@"
  fi
  WISESIP_VIDEO_DUMP="$dump" exec "$BIN" "$@"
}

stage_build() {
  if [[ -n "$CLIENTS" ]]; then
    docker info >/dev/null 2>&1 || setup_error "Docker is not running"
    build_linux_cli >"$LOG_DIR/build.log" 2>&1 \
      || { STAGE_REASON="the Linux build failed: $(tail -n 1 "$LOG_DIR/build.log")"; return 1; }
    return 0
  fi
  cargo build --quiet --release -p wisesip-cli --bin wisesip >"$LOG_DIR/build.log" 2>&1 \
    || { STAGE_REASON="cargo build --release failed: $(tail -n 1 "$LOG_DIR/build.log")"; return 1; }
}

stage_pbx() {
  local health ext
  docker info >/dev/null 2>&1 || setup_error "Docker is not running"
  health="$(docker inspect --format '{{.State.Health.Status}}' "$PBX_CONTAINER" 2>/dev/null)" \
    || setup_error "container $PBX_CONTAINER does not exist (run scripts/run-pbx.sh)"
  [[ "$health" == healthy ]] || setup_error "container $PBX_CONTAINER is $health, not healthy"
  [[ -f "$CA_FILE" ]] || setup_error "$CA_FILE does not exist (run scripts/run-pbx.sh)"
  docker exec "$PBX_CONTAINER" sh -c 'command -v tcpdump' >/dev/null \
    || setup_error "no tcpdump in $PBX_CONTAINER (recreate it: scripts/run-pbx.sh)"
  local wanted="$KEYS" optimistic=false network
  [[ -n "$PLAIN" ]] && wanted=no
  [[ "$MODE" == optional-optimistic ]] && optimistic=true
  for ext in "$CALLER_EXT" "$CALLEE_EXT"; do
    health="$(pbx "pjsip show endpoint $ext")"
    grep -qE "media_encryption +: $wanted" <<<"$health" && grep -qE "media_encryption_optimistic +: $optimistic" <<<"$health" \
      || setup_error "$PBX_CONTAINER has no endpoint $ext for $MODE (recreate it: scripts/run-pbx.sh)"
    echo "  endpoint $ext: $(grep -E '^ *(webrtc|ice_support|media_encryption|rtcp_mux) +:' <<<"$health" | tr -s ' ' | sed 's/^ //; s/ : /=/' | paste -sd' ' -)"
  done
  grep -q '^0 active channels' <<<"$(pbx 'core show channels count')" \
    || { STAGE_REASON="the PBX has calls of somebody else; the capture needs it idle"; return 1; }
  if [[ -n "$CLIENTS" ]]; then
    network="$(docker inspect -f '{{range $name, $net := .NetworkSettings.Networks}}{{$name}}{{"\n"}}{{end}}' "$PBX_CONTAINER" | head -n 1)"
    docker rm -f "$CLIENTS" >/dev/null 2>&1 || true
    linux_run -d --name "$CLIENTS" --network "$network" "$LINUX_IMAGE" sleep 120 >/dev/null \
      || setup_error "cannot start the clients' container"
  fi
}

# side <who> <output>: the call ended well and heard enough.
side() {
  local line received decoded after
  line="$(grep '^ENDED ' "$2" | tail -n 1 || true)"
  [[ -n "$line" ]] || { STAGE_REASON="$1: no ENDED line: $(tail -n 1 "$2")"; return 1; }
  received="$(grep -oE ' rtp_received=[0-9]+' <<<"$line" | cut -d= -f2)"
  if (( ${received:-0} < MIN_RECEIVED )); then
    STAGE_REASON="$1: rtp_received=${received:-none}, below $MIN_RECEIVED: $line"
    return 1
  fi
  decoded="$(grep -oE ' video_frames_decoded=[0-9]+' <<<"$line" | cut -d= -f2 || true)"
  if (( ${decoded:-0} < MIN_DECODED )); then
    STAGE_REASON="$1: video_frames_decoded=${decoded:-none}, below $MIN_DECODED: $line"
    return 1
  fi
  if (( ${#HOLD[@]} > 0 )); then
    after="$(grep -oE ' rtp_received_after_resume=[0-9]+' <<<"$line" | cut -d= -f2)"
    decoded="$(grep -oE ' video_decoded_after_resume=[0-9]+' <<<"$line" | cut -d= -f2)"
    if (( ${after:-0} < MIN_RESUMED || ${decoded:-0} < 10 )); then
      STAGE_REASON="$1: too little after the resume: $line"
      return 1
    fi
  fi
}

stage_call() {
  local common=(--domain "$PBX_HOST" --port "$TLS_PORT" --transport tls --ca-file "$CA_FILE"
    --media-encryption "$ENCRYPTION" --key-exchange "$KEYS" ${VIDEO[@]+"${VIDEO[@]}"})
  docker exec "$PBX_CONTAINER" tcpdump -Z root -i eth0 -s 0 -U -w - 'udp portrange 10100-10199' \
    >"$LOG_DIR/media.pcap" 2>"$LOG_DIR/tcpdump.log" &
  CAPTURE=$!
  wait_for "$LOG_DIR/tcpdump.log" 'listening on' "$CAPTURE" "tcpdump did not start" || return 1
  client "$LOG_DIR/callee.h264" listen --user "$CALLEE_EXT" --password "test$CALLEE_EXT" "${common[@]}" --auto-answer --max-calls 1 \
    --audio-source tone:880 --debug-plain-hashes "$LOG_DIR/callee.hashes" >"$LOG_DIR/listen.out" 2>&1 &
  LISTENER=$!
  wait_for "$LOG_DIR/listen.out" '^LISTENING' "$LISTENER" "wisesip listen did not start" || return 1
  client "$LOG_DIR/caller.h264" call "$CALLEE_EXT" --user "$CALLER_EXT" --password "test$CALLER_EXT" "${common[@]}" --duration "$DURATION" ${HOLD[@]+"${HOLD[@]}"} \
    --audio-source tone:440 --debug-plain-hashes "$LOG_DIR/caller.hashes" >"$LOG_DIR/call.out" 2>&1 &
  CALLER=$!
  finish "$CALLER" 30 "wisesip call" \
    || { STAGE_REASON="$STAGE_REASON: $(tail -n 1 "$LOG_DIR/call.out")"; return 1; }
  CALLER=""
  finish "$LISTENER" 10 "wisesip listen" || return 1
  LISTENER=""
  sleep 0.3
  stop_capture
  side caller "$LOG_DIR/call.out" && side callee "$LOG_DIR/listen.out"
}

stage_capture() {
  local rc=0 videos=() dtls=()
  [[ -n "$CLIENTS" ]] && dtls=(--dtls)
  # The hold is at 8 s of the call, which starts before the capture has its first packet. The caller sends two
  # re-INVITEs; the PBX sends the callee two or more, of which those that change nothing count as refreshes. Each
  # client may have one new handshake on a stream for each of its own.
  if [[ "$MODE" == dtls-hold ]]; then
    local extra
    extra="$(grep '^ENDED ' "$LOG_DIR/listen.out" | grep -oE ' session_refreshes_received=[0-9]+' | cut -d= -f2 || true)"
    dtls+=(--reinvited 7.5 "2,$((2 + ${extra:-0}))")
  fi
  if [[ -n "$PLAIN" ]]; then
    # Every media packet the PBX saw is plain, so not one was sealed or opened by a client.
    [[ ! -s "$LOG_DIR/caller.hashes" && ! -s "$LOG_DIR/callee.hashes" ]] \
      || { STAGE_REASON="a client encrypted or decrypted packets"; return 1; }
    return 0
  fi
  (( MIN_DECODED > 0 )) && videos=(--video "$LOG_DIR/caller.h264" "$LOG_DIR/callee.h264")
  python3 -I scripts/srtp-capture-check.py ${dtls[@]+"${dtls[@]}"} "$LOG_DIR/media.pcap" "$CALLER_EXT,$CALLEE_EXT" \
    "$LOG_DIR/caller.hashes" "$LOG_DIR/callee.hashes" ${videos[@]+"${videos[@]}"} >"$LOG_DIR/capture.out" 2>&1 || rc=$?
  sed 's/^/  /' "$LOG_DIR/capture.out"
  [[ $rc -eq 0 ]] || { STAGE_REASON="$(tail -n 1 "$LOG_DIR/capture.out")"; return 1; }
}

rm -rf "$LOG_DIR"
mkdir -p "$LOG_DIR"
failed=0
for stage in build pbx call capture; do
  STAGE_REASON=""
  if "stage_$stage"; then
    echo "PASS $stage"
  else
    echo "FAIL $stage: $STAGE_REASON"
    failed=1
    cleanup
    [[ "$stage" == call ]] || break
  fi
done
exit "$failed"
