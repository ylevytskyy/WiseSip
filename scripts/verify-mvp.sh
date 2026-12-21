#!/usr/bin/env bash
# Acceptance harness for the MVP. Usage: scripts/verify-mvp.sh [stage...]
# Stages run in order. Prints "PASS <stage>" or "FAIL <stage>: <reason>".
# Exit 0: all stages pass (a "SKIP <stage>: <reason>" is not a failure). 1: a stage failed. 2: setup error (Docker or PBX not up, a published RTP port not
# forwarded, the container's EXTERNAL_IP is not the host's LAN address, build failed, unknown stage).
# A call stage that fails while a UDP forward is dead also exits 2: the failure was not the product's.
# Environment: WISESIP_PBX_HOST (the PBX's address, default 127.0.0.1), WISESIP_FUZZ_SECONDS (fuzz time per target,
# default 600), WISESIP_SIP_CLI (SipSdk's sip_cli, for interop), WISESIP_KEEP_LOGS (a directory for the CLIs' output).
# shellcheck disable=SC2329  # stage_* and helpers are called indirectly
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PBX_CONTAINER=wisesip-asterisk
PBX_HOST="${WISESIP_PBX_HOST:-127.0.0.1}"
# interop needs WISESIP_SIP_CLI on macOS and is skipped on Linux.
ALL_STAGES=(register h264-decode audio-call h264-encode video-call video-call-loss call-control call-refusal session-timer interop tests deps fuzz)
# Stages that talk to the PBX container. Other stages (for example h264-decode) run without Docker.
PBX_STAGES=(register audio-call video-call video-call-loss call-control call-refusal session-timer interop)
# Stages whose RTP crosses the PBX's published port range.
RTP_STAGES=(audio-call video-call video-call-loss call-control call-refusal session-timer interop)

# Knobs of call_once that the M6 stages set (specs/mvp-video-call/m6-call-control.md, Decisions, "Stages").
# Their defaults are what the M2 and M5 stages use.
CTL_LISTEN_ARGS=()      # more arguments for listen
CTL_CALL_ARGS=()        # more arguments for call
CTL_MIN_RTP=450         # rtp_received at least
CTL_MIN_DECODED=150     # video_frames_decoded at least
CTL_MIN_ACTIVE_MS=8000  # active_ms of each recording at least
CTL_LOST_BOUND=25       # rtp_lost within -bound..bound
CTL_CALL_TICKS=200      # the caller's limit, in tenths of a second
CTL_CHECK=""            # a function run with <transport> <caller's ENDED line> <listener's ENDED line>
CTL_HOLDER=caller       # who holds in call-control: caller or callee
CTL_MISSING_FIELD=video_counter_missing  # the count of missing pictures that the 5% bound is put on

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

# The host's LAN address: EXTERNAL_IP when given (scripts/verify-linux.sh passes the Mac's into its container),
# else detected as scripts/run-pbx.sh does ("127.0.0.1" when none is found).
host_lan_ip() {
  local ip
  if [[ -n "${EXTERNAL_IP:-}" ]]; then echo "$EXTERNAL_IP"; return; fi
  ip="$(ipconfig getifaddr en0 2>/dev/null || ipconfig getifaddr en1 2>/dev/null \
    || ipconfig getifaddr en15 2>/dev/null || hostname -I 2>/dev/null | awk '{print $1}' || true)"
  echo "${ip:-127.0.0.1}"
}

# The PBX advertises EXTERNAL_IP in its SDP; after a LAN change a container started earlier sends
# media to an address nobody listens on, and the stage fails for a reason that is not the product's.
check_external_ip() {
  local container_ip host_ip
  container_ip="$(docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' "$PBX_CONTAINER" \
    | sed -n 's/^EXTERNAL_IP=//p')" || setup_error "cannot read the environment of $PBX_CONTAINER"
  host_ip="$(host_lan_ip)"
  [[ "$container_ip" == "$host_ip" ]] \
    || setup_error "$PBX_CONTAINER has EXTERNAL_IP=${container_ip:-unset} but the host LAN address is $host_ip (restart: scripts/run-pbx.sh)"
}

# Docker can lose the host forward of one published UDP port; a call whose RTP lands on that
# port then receives nothing. Listen inside the container on every free port of the PBX's RTP
# range, send a datagram to each from the host, and name the ports where nothing arrived.
check_rtp_forwards() {
  local first last port dead
  read -r first last <<<"$(docker exec "$PBX_CONTAINER" sh -c \
    "sed -n 's/^rtpstart=//p; s/^rtpend=//p' /etc/asterisk/rtp.conf" | tr '\n' ' ')"
  [[ "$first" =~ ^[0-9]+$ && "$last" =~ ^[0-9]+$ ]] \
    || setup_error "cannot read the RTP port range of $PBX_CONTAINER"
  # A port a call already holds cannot be probed; it counts as reached.
  docker exec "$PBX_CONTAINER" sh -c "
    rm -rf /tmp/rtp-probe; mkdir /tmp/rtp-probe; cd /tmp/rtp-probe
    busy=\" \$(netstat -uln | sed -n 's/.*:\([0-9]*\) .*/\1/p' | tr '\n' ' ')\"
    for p in \$(seq $first $last); do
      case \"\$busy\" in *\" \$p \"*) echo busy > \$p ;; *) (timeout 8 nc -u -l -p \$p > \$p 2>/dev/null &) ;; esac
    done
    sleep 0.5" || setup_error "cannot start the RTP probe in $PBX_CONTAINER"
  for port in $(seq "$first" "$last") $(seq "$first" "$last"); do
    echo probe 2>/dev/null >"/dev/udp/$PBX_HOST/$port" || true
  done
  dead="$(docker exec "$PBX_CONTAINER" sh -c "
    cd /tmp/rtp-probe; i=0
    while [ \$i -lt 30 ]; do
      dead=''
      for p in \$(seq $first $last); do [ -s \$p ] || dead=\"\$dead \$p\"; done
      [ -z \"\$dead\" ] && break
      i=\$((i + 1)); sleep 0.1
    done
    pkill -x nc || true
    cd /; rm -rf /tmp/rtp-probe; echo \$dead")" || setup_error "cannot read the RTP probe in $PBX_CONTAINER"
  [[ -z "$dead" ]] \
    || setup_error "host UDP ports not forwarded to $PBX_CONTAINER: $dead (docker restart $PBX_CONTAINER)"
}

stage_register() {
  local out rc=0
  out="$(cargo run --quiet -p wisesip-cli --bin wisesip -- register \
    --user 1001 --password test1001 --domain "$PBX_HOST" --port 5070 2>&1)" || rc=$?
  if [[ $rc -eq 0 ]] && grep -q '^REGISTERED' <<<"$out"; then
    return 0
  fi
  STAGE_REASON="wisesip register exited $rc: $(tail -n 1 <<<"$out")"
  return 1
}

# M3: the H.264 decoder passes the conformance corpus. Not in ALL_STAGES until M3 is done (H10 adds it).
stage_h264_decode() {
  local out rc=0
  # An inherited WISESIP_H264_SETS would shrink the gate to a subset of the 40 streams and still pass.
  out="$(env -u WISESIP_H264_SETS cargo test --quiet -p wisesip-h264 --release --test conformance 2>&1)" || rc=$?
  if [[ $rc -eq 0 ]]; then
    return 0
  fi
  STAGE_REASON="conformance test exited $rc: $(grep -E '[0-9]+/[0-9]+ bit-exact' <<<"$out" | head -n 1)"
  return 1
}

# M2: two CLIs register, 1001 calls 1003, the callee auto-answers, and each side records the
# other's tone, over UDP and then TCP.
AUDIO_CALL_TMP=""
AUDIO_CALL_LISTENER=""
INTEROP_PEER=""  # sip_cli of the interop stage
audio_call_cleanup() {
  if [[ -n "$AUDIO_CALL_LISTENER" ]]; then
    kill "$AUDIO_CALL_LISTENER" 2>/dev/null || true
    wait "$AUDIO_CALL_LISTENER" 2>/dev/null || true
    AUDIO_CALL_LISTENER=""
  fi
  if [[ -n "$INTEROP_PEER" ]]; then
    kill -9 "$INTEROP_PEER" 2>/dev/null || true
    wait "$INTEROP_PEER" 2>/dev/null || true
    INTEROP_PEER=""
  fi
  # WISESIP_KEEP_LOGS=<dir> keeps what both CLIs printed (the ENDED lines), as <dir>/<transport>-<side>.out.
  if [[ -n "$AUDIO_CALL_TMP" && -n "${WISESIP_KEEP_LOGS:-}" ]]; then
    mkdir -p "$WISESIP_KEEP_LOGS"
    local out
    for out in "$AUDIO_CALL_TMP"/*/*.out; do
      [[ -e "$out" ]] || continue
      cp "$out" "$WISESIP_KEEP_LOGS/$(basename "$(dirname "$out")")-$(basename "$out")"
    done
  fi
  [[ -z "$AUDIO_CALL_TMP" ]] || rm -rf "$AUDIO_CALL_TMP"
  AUDIO_CALL_TMP=""
}
trap audio_call_cleanup EXIT

# field <name> <ENDED line>: the value of name=<n>, or -1000000 when absent. A value may be
# negative: rtp_lost is below zero when duplicates arrived (RFC 3550 section 6.4.1).
field() {
  local v
  v="$(grep -oE "(^| )$1=-?[0-9]+" <<<"$2" | head -n 1 | cut -d= -f2)"
  echo "${v:--1000000}"
}

# sfield <name> <ENDED line>: the value of name=<token> as text (the digit fields hold # and *), empty when absent.
sfield() {
  grep -oE "(^| )$1=[^ ]+" <<<"$2" | head -n 1 | cut -d= -f2 || true
}

# check_recording <who> <file.wav> <expected hz>
check_recording() {
  local out hz active
  out="$(cargo run --quiet -p wisesip-audio --example wav_tone -- "$2" 2>&1)" || {
    STAGE_REASON="$1: wav_tone failed on $(basename "$2"): $(tail -n 1 <<<"$out")"
    return 1
  }
  hz="$(field dominant_hz "$out")"
  active="$(field active_ms "$out")"
  if (( hz < $3 - 10 || hz > $3 + 10 )); then
    STAGE_REASON="$1: $(basename "$2") has dominant_hz=$hz, expected $3"
    return 1
  fi
  if (( active < CTL_MIN_ACTIVE_MS )); then
    STAGE_REASON="$1: $(basename "$2") has active_ms=$active, expected at least $CTL_MIN_ACTIVE_MS"
    return 1
  fi
}

# check_ended <who> <output>
check_ended() {
  local line
  line="$(grep '^ENDED ' <<<"$2" | tail -n 1)"
  [[ -n "$line" ]] || { STAGE_REASON="$1: no ENDED line"; return 1; }
  if (( $(field rtp_received "$line") < CTL_MIN_RTP )); then
    STAGE_REASON="$1: rtp_received below $CTL_MIN_RTP: $line"; return 1
  fi
  local lost; lost="$(field rtp_lost "$line")"
  if (( lost < -CTL_LOST_BOUND || lost > CTL_LOST_BOUND )); then
    STAGE_REASON="$1: rtp_lost not within -$CTL_LOST_BOUND..$CTL_LOST_BOUND: $line"; return 1
  fi
  if (( $(field rtcp_sent "$line") < 1 || $(field rtcp_received "$line") < 1 )); then
    STAGE_REASON="$1: no RTCP in one direction: $line"; return 1
  fi
}

# call_once <transport> <binary> <video mode: none|lossless|loss> [call duration]
# The video modes add the M5 flags and fields (specs/mvp-video-call/m5-video-call.md, Decisions).
call_once() {
  local transport="$1" bin="$2" vmode="$3" duration="${4:-10}" dir
  local listen_extra=() call_extra=()
  if [[ "$vmode" != none ]]; then
    listen_extra=(--video-source camera)
    call_extra=(--video-source camera)
  fi
  if [[ "$vmode" == loss ]]; then
    # The keyframe interval is longer than the call: only feedback can produce a recovering IDR.
    # WISESIP_LOSS_SIDE=callee|caller limits the loss to one receiver (default both).
    local loss=(--video-keyframe-interval 1000 --video-loss 5 --video-loss-from 3 --video-loss-until 8)
    case "${WISESIP_LOSS_SIDE:-both}" in
      both) listen_extra+=("${loss[@]}" --video-loss-seed 11); call_extra+=("${loss[@]}" --video-loss-seed 12) ;;
      callee) listen_extra+=("${loss[@]}" --video-loss-seed 11); call_extra+=(--video-keyframe-interval 1000) ;;
      caller) call_extra+=("${loss[@]}" --video-loss-seed 12); listen_extra+=(--video-keyframe-interval 1000) ;;
      *) setup_error "WISESIP_LOSS_SIDE must be both, callee or caller" ;;
    esac
  fi
  dir="$AUDIO_CALL_TMP/$transport"
  mkdir -p "$dir"
  "$bin" listen --user 1003 --password test1003 --domain "$PBX_HOST" --port 5070 \
    --transport "$transport" --auto-answer --max-calls 1 ${listen_extra[@]+"${listen_extra[@]}"} ${CTL_LISTEN_ARGS[@]+"${CTL_LISTEN_ARGS[@]}"} \
    --audio-source tone:880 --audio-sink "file:$dir/callee.wav" >"$dir/listen.out" 2>&1 &
  AUDIO_CALL_LISTENER=$!
  local waited=0
  until grep -q '^LISTENING' "$dir/listen.out" 2>/dev/null; do
    if ! kill -0 "$AUDIO_CALL_LISTENER" 2>/dev/null; then
      local rc=0
      wait "$AUDIO_CALL_LISTENER" || rc=$?
      AUDIO_CALL_LISTENER=""
      STAGE_REASON="$transport: wisesip listen exited $rc before LISTENING: $(tail -n 1 "$dir/listen.out")"
      return 1
    fi
    if (( waited >= 100 )); then
      STAGE_REASON="$transport: no LISTENING within 10 s"
      return 1
    fi
    sleep 0.1
    waited=$((waited + 1))
  done

  local rc=0
  "$bin" call 1003 --user 1001 --password test1001 --domain "$PBX_HOST" --port 5070 \
    --transport "$transport" --duration "$duration" ${call_extra[@]+"${call_extra[@]}"} ${CTL_CALL_ARGS[@]+"${CTL_CALL_ARGS[@]}"} \
    --audio-source tone:440 --audio-sink "file:$dir/caller.wav" >"$dir/call.out" 2>&1 &
  local caller=$! ticks=0
  while kill -0 "$caller" 2>/dev/null; do
    if (( ticks >= CTL_CALL_TICKS )); then
      kill "$caller" 2>/dev/null || true
      wait "$caller" 2>/dev/null || true
      STAGE_REASON="$transport: wisesip call did not finish within $((CTL_CALL_TICKS / 10)) s"
      return 1
    fi
    sleep 0.1
    ticks=$((ticks + 1))
  done
  wait "$caller" || rc=$?
  if [[ $rc -ne 0 ]]; then
    STAGE_REASON="$transport: wisesip call exited $rc: $(tail -n 1 "$dir/call.out")"
    return 1
  fi

  # The listener ends by itself after its one call; give it 5 s.
  ticks=0
  while kill -0 "$AUDIO_CALL_LISTENER" 2>/dev/null; do
    if (( ticks >= 50 )); then
      STAGE_REASON="$transport: wisesip listen still running 5 s after the call"
      return 1
    fi
    sleep 0.1
    ticks=$((ticks + 1))
  done
  rc=0
  wait "$AUDIO_CALL_LISTENER" || rc=$?
  AUDIO_CALL_LISTENER=""
  if [[ $rc -ne 0 ]]; then
    STAGE_REASON="$transport: wisesip listen exited $rc: $(tail -n 1 "$dir/listen.out")"
    return 1
  fi

  check_ended "$transport caller" "$(cat "$dir/call.out")" || return 1
  check_ended "$transport callee" "$(cat "$dir/listen.out")" || return 1
  check_recording "$transport caller" "$dir/caller.wav" 880 || return 1
  check_recording "$transport callee" "$dir/callee.wav" 440 || return 1
  case "$vmode" in
    lossless)
      check_video_lossless "$transport caller" "$(grep '^ENDED ' "$dir/call.out" | tail -n 1)" "$duration" || return 1
      check_video_lossless "$transport callee" "$(grep '^ENDED ' "$dir/listen.out" | tail -n 1)" "$duration" || return 1 ;;
    loss)
      local c l
      c="$(grep '^ENDED ' "$dir/call.out" | tail -n 1)"
      l="$(grep '^ENDED ' "$dir/listen.out" | tail -n 1)"
      case "${WISESIP_LOSS_SIDE:-both}" in
        both|caller) check_video_loss "$transport caller" "$c" "$l" || return 1 ;;
      esac
      case "${WISESIP_LOSS_SIDE:-both}" in
        both|callee) check_video_loss "$transport callee" "$l" "$c" || return 1 ;;
      esac ;;
  esac
  if [[ -n "$CTL_CHECK" ]]; then
    "$CTL_CHECK" "$transport" "$(grep '^ENDED ' "$dir/call.out" | tail -n 1)" "$(grep '^ENDED ' "$dir/listen.out" | tail -n 1)" || return 1
  fi
}

audio_call_once() { call_once "$1" target/debug/wisesip none; }

# check_video_lossless <who> <ENDED line> <duration>: criterion 4 and, from the bytes sent, criterion 3.
check_video_lossless() {
  local line="$2" first last missing decoded bytes
  decoded="$(field video_frames_decoded "$line")"
  first="$(field video_counter_first "$line")"
  last="$(field video_counter_last "$line")"
  missing="$(field "$CTL_MISSING_FIELD" "$line")"
  bytes="$(field video_bytes_sent "$line")"
  if (( decoded < CTL_MIN_DECODED )); then STAGE_REASON="$1: video_frames_decoded below $CTL_MIN_DECODED: $line"; return 1; fi
  if (( first < 0 || last <= first )); then STAGE_REASON="$1: video counters not advancing (first=$first last=$last): $line"; return 1; fi
  if (( missing < 0 || missing * 100 > 5 * (last - first + 1) )); then
    STAGE_REASON="$1: $CTL_MISSING_FIELD=$missing is above 5% of $((last - first + 1)): $line"; return 1
  fi
  if (( bytes <= 0 || bytes * 8 >= 1000000 * $3 )); then
    STAGE_REASON="$1: video_bytes_sent=$bytes is not under 1 Mbit/s over $3 s: $line"; return 1
  fi
}

# check_video_loss <who (the lossy receiver)> <its ENDED line> <the far sender's ENDED line>: criterion 5.
check_video_loss() {
  local line="$2" far="$3" dropped window recovery
  dropped="$(field video_loss_dropped "$line")"
  window="$(field video_loss_window "$line")"
  recovery="$(field video_recovery_ms "$line")"
  if (( dropped <= 0 || window <= 0 || dropped * 100 < 2 * window || dropped * 100 > 8 * window )); then
    STAGE_REASON="$1: video_loss_dropped=$dropped is not 2-8% of video_loss_window=$window: $line"; return 1
  fi
  if (( $(field video_pli_after_drop "$line") < 1 )); then
    STAGE_REASON="$1: no picture loss indication sent after the first drop: $line"; return 1
  fi
  if (( $(field video_pli_received "$far") + $(field video_fir_received "$far") < 1 )); then
    STAGE_REASON="$1: the far sender received no PLI or FIR: $far"; return 1
  fi
  if (( $(field video_keyframes_sent "$far") < 2 )); then
    STAGE_REASON="$1: the far sender sent fewer than 2 keyframes: $far"; return 1
  fi
  if (( recovery < 0 || recovery > 2000 )); then
    STAGE_REASON="$1: video_recovery_ms is not a number at most 2000: $line"; return 1
  fi
}

stage_audio_call() {
  AUDIO_CALL_TMP="$(mktemp -d)"
  local transport rc=0
  for transport in udp tcp; do
    audio_call_once "$transport" || { rc=1; break; }
  done
  audio_call_cleanup
  return "$rc"
}

# M5: the video stages run the release binary: a debug build cannot encode and decode 640x480 at 15 fps.
VIDEO_BIN=target/release/wisesip
require_video_cli() {
  cargo build --quiet --release -p wisesip-cli --bin wisesip || setup_error "cargo build --release failed"
  if ! "$VIDEO_BIN" call --help 2>&1 | grep -q -- '--video-source'; then
    STAGE_REASON="wisesip has no --video-source"
    return 1
  fi
}

# video_stage <mode: lossless|loss> <call duration>
video_stage() {
  require_video_cli || return 1
  AUDIO_CALL_TMP="$(mktemp -d)"
  local transport rc=0
  for transport in udp tcp; do
    call_once "$transport" "$VIDEO_BIN" "$1" "$2" || { rc=1; break; }
  done
  audio_call_cleanup
  return "$rc"
}

# M5 criteria 3 and 4: through the PBX each side decodes 150 pictures with few counter gaps, under 1 Mbit/s.
# The call lasts 12 s so that 150 pictures at 15 fps fit with margin; the stage timeout stays 20 s.
stage_video_call() { video_stage lossless 12; }

# M5 criterion 5: 5% loss on each receiver for a window, feedback answered by an IDR, recovery within 2 s.
stage_video_call_loss() { video_stage loss 12; }

# --- M6: call control (specs/mvp-video-call/m6-call-control.md) ---------------------------------
# require_flags <call|listen> <flag>...: the release CLI must list each flag in its --help.
require_flags() {
  local sub="$1" flag help
  shift
  cargo build --quiet --release -p wisesip-cli --bin wisesip || setup_error "cargo build --release failed"
  help="$("$VIDEO_BIN" "$sub" --help 2>&1)" || true
  for flag in "$@"; do
    if ! grep -q -- "$flag" <<<"$help"; then
      STAGE_REASON="wisesip has no $flag"
      return 1
    fi
  done
}

# ctl_reset: the knobs back to the defaults of the older stages.
ctl_reset() {
  CTL_LISTEN_ARGS=(); CTL_CALL_ARGS=(); CTL_MIN_RTP=450; CTL_MIN_DECODED=150; CTL_MIN_ACTIVE_MS=8000
  CTL_LOST_BOUND=25; CTL_CALL_TICKS=200; CTL_CHECK=""; CTL_HOLDER=caller
  CTL_MISSING_FIELD=video_counter_missing
}

# check_hold <who> <ENDED line> <holder|held>: criterion 6, the holding side or the held side.
check_hold() {
  local who="$1" line="$2" role="$3" n
  if [[ "$role" == holder ]]; then
    if (( $(field holds "$line") != 1 )); then STAGE_REASON="$who: holds is not 1: $line"; return 1; fi
    if (( $(field hold_ms "$line") < 3000 )); then STAGE_REASON="$who: hold_ms is below 3000: $line"; return 1; fi
    if (( $(field hold_rtp_sent "$line") != 0 )); then STAGE_REASON="$who: hold_rtp_sent is not 0: $line"; return 1; fi
  else
    if (( $(field remote_holds "$line") != 1 )); then STAGE_REASON="$who: remote_holds is not 1: $line"; return 1; fi
    if (( $(field remote_hold_rtp_sent "$line") != 0 )); then STAGE_REASON="$who: remote_hold_rtp_sent is not 0: $line"; return 1; fi
  fi
  n="$(field video_decoded_after_resume "$line")"
  if (( n < 75 )); then STAGE_REASON="$who: video_decoded_after_resume is below 75: $line"; return 1; fi
  n="$(field rtp_received_after_resume "$line")"
  if (( n < 250 )); then STAGE_REASON="$who: rtp_received_after_resume is below 250: $line"; return 1; fi
}

# check_control <transport> <caller's ENDED line> <listener's ENDED line>
check_control() {
  local t="$1" c="$2" l="$3" holder=holder held=held
  [[ "$CTL_HOLDER" == caller ]] || { holder=held; held=holder; }
  check_hold "$t caller" "$c" "$holder" || return 1
  check_hold "$t callee" "$l" "$held" || return 1
  if [[ "$(sfield dtmf_received "$l")" != '123#' ]]; then STAGE_REASON="$t callee: dtmf_received is not 123#: $l"; return 1; fi
  if [[ "$(sfield dtmf_received "$c")" != '#321' ]]; then STAGE_REASON="$t caller: dtmf_received is not #321: $c"; return 1; fi
  if [[ "$(sfield dtmf_sent "$c")" != '123#' ]]; then STAGE_REASON="$t caller: dtmf_sent is not 123#: $c"; return 1; fi
  if [[ "$(sfield dtmf_sent "$l")" != '#321' ]]; then STAGE_REASON="$t callee: dtmf_sent is not #321: $l"; return 1; fi
}

# M6 criterion 6: a 14 s video call, a hold from second 3 for 3 s, digits both ways after the resume.
# Three runs: UDP with the caller holding, TCP with the caller holding, UDP with the callee holding.
stage_call_control() {
  require_flags call --hold-at --hold-for --dtmf --dtmf-at || return 1
  require_flags listen --hold-at --hold-for --dtmf --dtmf-at || return 1
  AUDIO_CALL_TMP="$(mktemp -d)"
  local run transport holder rc=0
  for run in "udp caller" "tcp caller" "udp callee"; do
    read -r transport holder <<<"$run"
    ctl_reset
    CTL_HOLDER="$holder"
    CTL_MIN_RTP=400; CTL_MIN_DECODED=120; CTL_CHECK=check_control
    # Pictures due in the hold and in the first second after the resume are not held against the call.
    CTL_MISSING_FIELD=video_counter_missing_settled
    CTL_CALL_ARGS=(--dtmf '123#' --dtmf-at 9)
    CTL_LISTEN_ARGS=(--dtmf '#321' --dtmf-at 10)
    if [[ "$holder" == caller ]]; then
      CTL_CALL_ARGS+=(--hold-at 3 --hold-for 3)
    else
      CTL_LISTEN_ARGS+=(--hold-at 3 --hold-for 3)
    fi
    call_once "$transport" "$VIDEO_BIN" lossless 14 || rc=1
    # call_once writes to <tmp>/<transport>; keep each run apart (the third run reuses udp).
    [[ ! -d "$AUDIO_CALL_TMP/$transport" ]] || mv "$AUDIO_CALL_TMP/$transport" "$AUDIO_CALL_TMP/$transport-$holder"
    [[ $rc -eq 0 ]] || break
  done
  ctl_reset
  audio_call_cleanup
  return "$rc"
}

# pbx_idle: no channel is left on the PBX and no contact for 1003 (it waits up to 5 s for the teardown).
pbx_idle() {
  local channels="" contacts=""
  for _ in $(seq 1 50); do
    channels="$(docker exec "$PBX_CONTAINER" asterisk -rx 'core show channels count' 2>&1 | sed -n 's/^\([0-9]*\) active channel.*/\1/p')"
    contacts="$(docker exec "$PBX_CONTAINER" asterisk -rx 'pjsip show contacts' 2>&1 | grep -c '1003/' || true)"
    if [[ "$channels" == 0 && "$contacts" == 0 ]]; then return 0; fi
    sleep 0.1
  done
  STAGE_REASON="the PBX has ${channels:-?} active channels and ${contacts:-?} contacts for 1003 after the call"
  return 1
}

# refusal_case <label> <transport> <caller's exit code> <caller's line> <listener's line> <listener args...> -- <caller args...>
# One listener (one call), one caller; both CLIs' output is kept in $AUDIO_CALL_TMP/<label>.
refusal_case() {
  local label="$1" transport="$2" want_rc="$3" call_line="$4" listen_line="$5" dir rc=0 ticks=0 waited=0
  shift 5
  local largs=() cargs=()
  while [[ $# -gt 0 && "$1" != -- ]]; do largs+=("$1"); shift; done
  shift
  cargs=("$@")
  dir="$AUDIO_CALL_TMP/$label"
  mkdir -p "$dir"
  "$VIDEO_BIN" listen --user 1003 --password test1003 --domain "$PBX_HOST" --port 5070 \
    --transport "$transport" --max-calls 1 "${largs[@]}" >"$dir/listen.out" 2>&1 &
  AUDIO_CALL_LISTENER=$!
  until grep -q '^LISTENING' "$dir/listen.out" 2>/dev/null; do
    if ! kill -0 "$AUDIO_CALL_LISTENER" 2>/dev/null || (( waited >= 100 )); then
      STAGE_REASON="$label: wisesip listen did not reach LISTENING: $(tail -n 1 "$dir/listen.out")"
      return 1
    fi
    sleep 0.1
    waited=$((waited + 1))
  done
  "$VIDEO_BIN" call 1003 --user 1001 --password test1001 --domain "$PBX_HOST" --port 5070 \
    --transport "$transport" --duration 10 ${cargs[@]+"${cargs[@]}"} >"$dir/call.out" 2>&1 &
  local caller=$!
  while kill -0 "$caller" 2>/dev/null; do
    if (( ticks >= 200 )); then
      kill "$caller" 2>/dev/null || true
      wait "$caller" 2>/dev/null || true
      STAGE_REASON="$label: wisesip call did not finish within 20 s"
      return 1
    fi
    sleep 0.1
    ticks=$((ticks + 1))
  done
  wait "$caller" || rc=$?
  if [[ $rc -ne "$want_rc" ]]; then
    STAGE_REASON="$label: wisesip call exited $rc, expected $want_rc: $(tail -n 1 "$dir/call.out")"
    return 1
  fi
  ticks=0
  while kill -0 "$AUDIO_CALL_LISTENER" 2>/dev/null; do
    if (( ticks >= 50 )); then
      STAGE_REASON="$label: wisesip listen still running 5 s after the call"
      return 1
    fi
    sleep 0.1
    ticks=$((ticks + 1))
  done
  rc=0
  wait "$AUDIO_CALL_LISTENER" || rc=$?
  AUDIO_CALL_LISTENER=""
  if [[ $rc -ne 0 ]]; then
    STAGE_REASON="$label: wisesip listen exited $rc: $(tail -n 1 "$dir/listen.out")"
    return 1
  fi
  if ! grep -q "^$call_line" "$dir/call.out"; then
    STAGE_REASON="$label: the caller did not print $call_line: $(tail -n 1 "$dir/call.out")"
    return 1
  fi
  if ! grep -q "^$listen_line" "$dir/listen.out"; then
    STAGE_REASON="$label: the listener did not print $listen_line: $(tail -n 1 "$dir/listen.out")"
    return 1
  fi
  if ! pbx_idle; then STAGE_REASON="$label: $STAGE_REASON"; return 1; fi
}

# M6: a cancelled call, and calls refused with 486 and 603, over UDP then TCP.
stage_call_refusal() {
  require_flags call --cancel-after || return 1
  require_flags listen --answer-after --reject || return 1
  AUDIO_CALL_TMP="$(mktemp -d)"
  local transport rc=0
  for transport in udp tcp; do
    # The caller prints RINGING, then CANCELLED, and exits 0; the listener prints CANCELLED from= and exits 0.
    refusal_case "$transport-cancel" "$transport" 0 CANCELLED 'CANCELLED from=' \
      --auto-answer --answer-after 10 -- --cancel-after 1 || { rc=1; break; }
    if ! grep -q '^RINGING' "$AUDIO_CALL_TMP/$transport-cancel/call.out"; then
      STAGE_REASON="$transport-cancel: the caller did not print RINGING"; rc=1; break
    fi
    refusal_case "$transport-486" "$transport" 1 'FAILED 486' 'REJECTED 486' --reject 486 -- || { rc=1; break; }
    # Asterisk turns the callee's 603 into 403 for the caller (cause 21, call rejected): observed on
    # 22.9.0 and accepted by the user on 2026-11-18. The listener's own 603 is what this case holds.
    refusal_case "$transport-603" "$transport" 1 'FAILED 403' 'REJECTED 603' --reject 603 -- || { rc=1; break; }
  done
  audio_call_cleanup
  return "$rc"
}

# check_session <transport> <caller's ENDED line> <listener's ENDED line>
check_session() {
  local t="$1" c="$2" l="$3" who line want
  for who in caller callee; do
    if [[ "$who" == caller ]]; then line="$c"; want=local-bye; else line="$l"; want=remote-bye; fi
    if [[ "$(sfield reason "$line")" != "$want" ]]; then STAGE_REASON="$t $who: reason is not $want: $line"; return 1; fi
    if (( $(field session_expires "$line") != 90 )); then STAGE_REASON="$t $who: session_expires is not 90: $line"; return 1; fi
    if (( $(field session_refreshes_sent "$line") + $(field session_refreshes_received "$line") < 1 )); then
      STAGE_REASON="$t $who: no session refresh sent or received: $line"; return 1
    fi
  done
}

# M6: one 50 s audio call over UDP with a 90 s interval on both CLIs: the refresh falls at 45 s, once on each leg.
stage_session_timer() {
  require_flags call --session-expires || return 1
  require_flags listen --session-expires || return 1
  AUDIO_CALL_TMP="$(mktemp -d)"
  local rc=0
  ctl_reset
  # The M2 audio checks scaled from 10 s to 50 s.
  CTL_MIN_RTP=2250; CTL_MIN_ACTIVE_MS=40000; CTL_LOST_BOUND=125; CTL_CALL_TICKS=700; CTL_CHECK=check_session
  CTL_CALL_ARGS=(--session-expires 90)
  CTL_LISTEN_ARGS=(--session-expires 90)
  call_once udp "$VIDEO_BIN" none 50 || rc=1
  ctl_reset
  audio_call_cleanup
  return "$rc"
}

# M4: the H.264 encoder holds the 640x480 rate and quality target with all four decodes identical.
stage_h264_encode() {
  local test_file=crates/wisesip-h264/tests/encoder_rate.rs log
  if [[ ! -f "$test_file" ]]; then
    STAGE_REASON="the rate-control acceptance test $test_file does not exist yet"
    return 1
  fi
  log="$(mktemp)"
  if ! cargo test -p wisesip-h264 --release --test encoder_rate >"$log" 2>&1; then
    STAGE_REASON="cargo test --test encoder_rate failed (log: $log)"
    return 1
  fi
  rm -f "$log"
}

# --- M7: the criteria that had no stage (specs/mvp-video-call/m7-interop-release.md, Decisions) ---------

# Criterion 1: every test of the workspace, release build; a failing test does not hide the others.
stage_tests() {
  local log rc=0
  mkdir -p .logs
  log="$(mktemp .logs/tests.XXXXXX)"
  # An inherited WISESIP_H264_SETS would shrink the conformance test to a subset of the corpus and still pass.
  env -u WISESIP_H264_SETS cargo test --workspace --no-fail-fast --release >"$log" 2>&1 || rc=$?
  if [[ $rc -ne 0 ]]; then
    STAGE_REASON="cargo test exited $rc: $(grep -E '^test .* FAILED|^error' "$log" | head -n 3 | tr '\n' ';') (log: $log)"
    return 1
  fi
  rm -f "$log"
}

# deny_banned_names <deny.toml>: the crate names of the [bans] lists, one per line: `{ crate = "ring" }` and
# `{ name = "ring@0.17" }` entries, the `@version` suffix dropped. Fails, naming the numbers, when fewer names
# could be read than there are `crate =` or `name =` entries, so a form it does not read cannot go unnoticed.
deny_banned_names() {
  local section entries names read
  section="$(sed -n '/^\[bans\]/,/^\[/p' "$1" | sed 's/#.*//')"
  entries="$(grep -owE '(crate|name)[[:space:]]*=' <<<"$section" | wc -l | tr -d ' ')"
  names="$(grep -owE '(crate|name)[[:space:]]*=[[:space:]]*"[^"]+"' <<<"$section" \
    | sed 's/^[^"]*"//; s/"$//; s/@.*//' || true)"
  read="$(grep -c . <<<"$names" || true)"
  if (( read < entries )); then
    echo "deny.toml [bans] has $entries entries but $read crate names were read from them" >&2
    return 1
  fi
  printf '%s\n' "$names"
}

# Criterion 8: cargo deny, and the shipped (normal-edge) tree checked against the crate names deny.toml bans.
stage_deps() {
  local log rc=0 banned tree found
  mkdir -p .logs
  log="$(mktemp .logs/deps.XXXXXX)"
  cargo deny check >"$log" 2>&1 || rc=$?
  if [[ $rc -ne 0 ]]; then
    STAGE_REASON="cargo deny check exited $rc: $(grep -E '^error' "$log" | head -n 3 | tr '\n' ';') (log: $log)"
    return 1
  fi
  banned="$(deny_banned_names deny.toml 2>"$log")" || { STAGE_REASON="$(cat "$log")"; return 1; }
  [[ -n "$banned" ]] || { STAGE_REASON="no banned crate names read from the [bans] list of deny.toml"; return 1; }
  tree="$(cargo tree --workspace -e normal --prefix none --format '{p}' 2>"$log")" || {
    STAGE_REASON="cargo tree failed: $(tail -n 1 "$log")"
    return 1
  }
  found="$(awk '{print $1}' <<<"$tree" | sort -u | grep -Fx -f <(echo "$banned") | tr '\n' ' ' || true)"
  if [[ -n "$found" ]]; then
    STAGE_REASON="banned crate in the shipped dependency tree: $found"
    return 1
  fi
  rm -f "$log"
}

# Criterion 2: every [[bin]] of fuzz/Cargo.toml runs for WISESIP_FUZZ_SECONDS, as many at a time as there are
# CPUs and at most 4. libFuzzer prints each target's run count (-print_final_stats). A crash, an artifact, a target
# without a run count and a target of Cargo.toml that did not run all fail the stage.
stage_fuzz() {
  local seconds="${WISESIP_FUZZ_SECONDS:-600}" jobs cpus triple dir bin t i running rc runs
  [[ "$seconds" =~ ^[1-9][0-9]*$ ]] || setup_error "WISESIP_FUZZ_SECONDS must be a positive integer"
  cpus="$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 1)"
  jobs=$((cpus < 4 ? cpus : 4))
  local targets=() ran=() pids=() reasons=()
  while IFS= read -r t; do targets+=("$t"); done < <(
    sed -n '/^\[\[bin\]\]/,/^$/p' fuzz/Cargo.toml | sed -n 's/^name *= *"\([^"]*\)".*/\1/p')
  if (( ${#targets[@]} == 0 )); then STAGE_REASON="no [[bin]] target in fuzz/Cargo.toml"; return 1; fi
  triple="$(rustc +nightly -vV | sed -n 's/^host: //p')"
  dir="$(mktemp -d)"
  if ! (cd fuzz && cargo +nightly fuzz build >"$dir/build.out" 2>&1); then
    STAGE_REASON="cargo fuzz build failed: $(tail -n 1 "$dir/build.out")"
    rm -rf "$dir"
    return 1
  fi
  for t in "${targets[@]}"; do
    # Wait for a free slot.
    while :; do
      running=0
      for i in "${!pids[@]}"; do
        if [[ -n "${pids[$i]}" ]] && kill -0 "${pids[$i]}" 2>/dev/null; then running=$((running + 1)); fi
      done
      (( running < jobs )) && break
      sleep 1
    done
    bin="fuzz/target/$triple/release/$t"
    mkdir -p "fuzz/corpus/$t" "fuzz/artifacts/$t"
    if [[ -x "$bin" ]]; then
      "$bin" -max_total_time="$seconds" -print_final_stats=1 -artifact_prefix="fuzz/artifacts/$t/" \
        "fuzz/corpus/$t" >"$dir/$t.out" 2>&1 &
      pids+=($!)
    else
      echo "no binary $bin" >"$dir/$t.out"
      pids+=("")
    fi
  done
  for i in "${!targets[@]}"; do
    t="${targets[$i]}"
    rc=0
    if [[ -n "${pids[$i]}" ]]; then wait "${pids[$i]}" || rc=$?; else rc=127; fi
    runs="$(sed -n 's/^stat::number_of_executed_units: *//p' "$dir/$t.out" | tail -n 1)"
    echo "fuzz $t: ${runs:-?} runs in ${seconds}s (exit $rc)" >&2
    [[ -z "$runs" ]] || ran+=("$t")
    if [[ $rc -ne 0 ]]; then
      reasons+=("$t exited $rc: $(grep -E 'ERROR|panicked|SUMMARY|no binary' "$dir/$t.out" | head -n 1)")
    elif [[ -z "$runs" || "$runs" -eq 0 ]]; then
      reasons+=("$t never started (no run count)")
    fi
    if [[ -n "$(ls -A "fuzz/artifacts/$t" 2>/dev/null)" ]]; then
      reasons+=("$t left an artifact in fuzz/artifacts/$t")
    fi
  done
  for t in "${targets[@]}"; do
    [[ " ${ran[*]-} " == *" $t "* ]] || reasons+=("$t is in fuzz/Cargo.toml but did not run")
  done
  if (( ${#reasons[@]} > 0 )); then
    STAGE_REASON="$(printf '%s; ' "${reasons[@]}")(output: $dir)"
    return 1
  fi
  rm -rf "$dir"
  STAGE_NOTE="(${#targets[@]} targets, ${seconds} s each)"
}

# Criterion 7, through the PBX with SipSdk's sip_cli: wisesip -> sip_cli and sip_cli -> wisesip, 20 s each.
# sip_cli must print "[CLI] MEDIA_STATS: video_frames_decoded=<n> video_rtp_received=<n> audio_rtp_received=<n>"
# at hangup (M7 slice 3); until then this stage is red.
INTEROP_SECONDS=20
INTEROP_MIN_FRAMES=150
INTEROP_MIN_AUDIO=500
INTEROP_PRE=ok  # ok, skip or fail: decided before any PBX check, so a missing sip_cli needs no Docker
INTEROP_REASON=""

interop_precheck() {
  if [[ "$(uname -s)" == Linux ]]; then
    INTEROP_PRE=skip; INTEROP_REASON="sip_cli has no H.264 on Linux"
  elif [[ -z "${WISESIP_SIP_CLI:-}" ]]; then
    INTEROP_PRE=fail; INTEROP_REASON="WISESIP_SIP_CLI is not set"
  elif [[ ! -f "$WISESIP_SIP_CLI" || ! -x "$WISESIP_SIP_CLI" ]]; then
    INTEROP_PRE=fail; INTEROP_REASON="WISESIP_SIP_CLI is not set to an executable file: $WISESIP_SIP_CLI"
  fi
}

# wait_exit <pid> <limit in tenths of a second> <label>: sets WAIT_RC; past the limit the process is
# killed and the stage fails, whatever it would have exited with.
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

# pbx_has_contact <extension>: the PBX shows a registered contact for it.
pbx_has_contact() {
  docker exec "$PBX_CONTAINER" asterisk -rx 'pjsip show contacts' 2>&1 | grep -q "$1/"
}

# pbx_contacts_left: after calls whose CLIs exited cleanly, wait up to 3 s for the PBX to list no contact for
# 1001 and 1003; fail naming each extension that still has one (a CLI that leaves its registration behind).
pbx_contacts_left() {
  local ext left="" _
  for _ in $(seq 1 30); do
    left=""
    for ext in 1001 1003; do
      if pbx_has_contact "$ext"; then left+="$ext "; fi
    done
    [[ -z "$left" ]] && return 0
    sleep 0.1
  done
  STAGE_REASON=""
  for ext in $left; do
    STAGE_REASON+="${STAGE_REASON:+; }a contact for $ext is left on the PBX after the calls"
  done
  return 1
}

# pbx_drop_contacts: a killed sip_cli or wisesip leaves its contact in Asterisk, and the next INVITE can go to
# the dead one. Delete what 1001 and 1003 left in the registrar, then fail if the PBX still lists any.
pbx_drop_contacts() {
  local key
  for key in $(docker exec "$PBX_CONTAINER" asterisk -rx 'database show registrar' \
    | sed -n 's#^/registrar/contact/\(100[13];@[0-9a-f]*\):.*#\1#p'); do
    docker exec "$PBX_CONTAINER" asterisk -rx "database del registrar/contact $key" >/dev/null || true
  done
  if pbx_has_contact 1001 || pbx_has_contact 1003; then
    STAGE_REASON="the PBX still lists a contact for 1001 or 1003 after removing them"
    return 1
  fi
}

# check_cli_stats <who> <sip_cli output>: the MEDIA_STATS line and the audio decoder of sip_cli's own leg.
check_cli_stats() {
  local line decoders bad
  line="$(grep '^\[CLI\] MEDIA_STATS:' <<<"$2" | tail -n 1 || true)"
  if [[ -z "$line" ]]; then STAGE_REASON="$1: sip_cli prints no MEDIA_STATS"; return 1; fi
  if (( $(field video_frames_decoded "$line") < INTEROP_MIN_FRAMES )); then
    STAGE_REASON="$1: sip_cli video_frames_decoded below $INTEROP_MIN_FRAMES: $line"; return 1
  fi
  if (( $(field audio_rtp_received "$line") < INTEROP_MIN_AUDIO )); then
    STAGE_REASON="$1: sip_cli audio_rtp_received below $INTEROP_MIN_AUDIO: $line"; return 1
  fi
  # Asterisk would transcode and hide another codec, so sip_cli's own leg must be G.711.
  decoders="$(sed -n 's/.*Set audio decoder: *\([^ ]*\).*/\1/p' <<<"$2")"
  if [[ -z "$decoders" ]]; then STAGE_REASON="$1: sip_cli printed no Set audio decoder line"; return 1; fi
  bad="$(grep -vE '^(PCMU|PCMA)$' <<<"$decoders" | head -n 1 || true)"
  if [[ -n "$bad" ]]; then STAGE_REASON="$1: sip_cli audio decoder is $bad, not PCMU or PCMA"; return 1; fi
}

# check_wisesip_side <who> <output>: wisesip's ENDED line counts the pictures decoded and the audio packets received.
check_wisesip_side() {
  local line
  line="$(grep '^ENDED ' <<<"$2" | tail -n 1 || true)"
  [[ -n "$line" ]] || { STAGE_REASON="$1: wisesip printed no ENDED line"; return 1; }
  if (( $(field video_frames_decoded "$line") < INTEROP_MIN_FRAMES )); then
    STAGE_REASON="$1: wisesip video_frames_decoded below $INTEROP_MIN_FRAMES: $line"; return 1
  fi
  if (( $(field rtp_received "$line") < INTEROP_MIN_AUDIO )); then
    STAGE_REASON="$1: wisesip rtp_received below $INTEROP_MIN_AUDIO: $line"; return 1
  fi
}

# sip_cli_args <extension> <password> <config dir>: what every sip_cli run of the stage shares.
sip_cli_args() {
  echo --user "$1" --password "$2" --domain "$PBX_HOST" --port 5070 --video \
    --audio-driver dummy --camera synthetic --config-dir "$3"
}

# interop_call_in: wisesip (1001) calls sip_cli (1003), which auto-answers and holds past the call's length.
interop_call_in() {
  local dir="$AUDIO_CALL_TMP/in" ticks=0
  mkdir -p "$dir/sipcli-config"
  # shellcheck disable=SC2046  # the arguments hold no spaces
  "$WISESIP_SIP_CLI" $(sip_cli_args 1003 test1003 "$dir/sipcli-config") --listen --auto-answer \
    --duration $((INTEROP_SECONDS + 10)) --timeout 40 >"$dir/sipcli.out" 2>&1 &
  INTEROP_PEER=$!
  until pbx_has_contact 1003; do
    if ! kill -0 "$INTEROP_PEER" 2>/dev/null || (( ticks >= 150 )); then
      STAGE_REASON="call in: sip_cli did not register 1003 within 15 s: $(tail -n 1 "$dir/sipcli.out")"
      return 1
    fi
    sleep 0.1
    ticks=$((ticks + 1))
  done
  "$VIDEO_BIN" call 1003 --user 1001 --password test1001 --domain "$PBX_HOST" --port 5070 \
    --duration "$INTEROP_SECONDS" --video-source camera --video-keyframe-interval 30 \
    --audio-source tone:440 --audio-sink "file:$dir/caller.wav" >"$dir/call.out" 2>&1 &
  local caller=$!
  wait_exit "$caller" $(((INTEROP_SECONDS + 20) * 10)) "call in: wisesip call" || return 1
  if [[ $WAIT_RC -ne 0 ]]; then
    STAGE_REASON="call in: wisesip call exited $WAIT_RC: $(tail -n 1 "$dir/call.out")"
    return 1
  fi
  if ! wait_exit "$INTEROP_PEER" 150 "call in: sip_cli"; then
    # A sip_cli that never exits has not printed its MEDIA_STATS either.
    STAGE_REASON="call in: sip_cli prints no MEDIA_STATS (${STAGE_REASON#call in: sip_cli })"
    INTEROP_PEER=""
    return 1
  fi
  INTEROP_PEER=""
  if [[ $WAIT_RC -ne 0 ]]; then
    STAGE_REASON="call in: sip_cli exited $WAIT_RC: $(tail -n 1 "$dir/sipcli.out")"
    return 1
  fi
  check_wisesip_side "call in: wisesip caller" "$(cat "$dir/call.out")" || return 1
  check_cli_stats "call in" "$(cat "$dir/sipcli.out")" || return 1
  pbx_idle || { STAGE_REASON="call in: $STAGE_REASON"; return 1; }
}

# interop_call_out: sip_cli (1001) calls wisesip (1003), which auto-answers; sip_cli ends the call.
interop_call_out() {
  local dir="$AUDIO_CALL_TMP/out" waited=0
  mkdir -p "$dir/sipcli-config"
  "$VIDEO_BIN" listen --user 1003 --password test1003 --domain "$PBX_HOST" --port 5070 \
    --auto-answer --max-calls 1 --video-source camera --video-keyframe-interval 30 \
    --audio-source tone:880 --audio-sink "file:$dir/callee.wav" >"$dir/listen.out" 2>&1 &
  AUDIO_CALL_LISTENER=$!
  until grep -q '^LISTENING' "$dir/listen.out" 2>/dev/null; do
    if ! kill -0 "$AUDIO_CALL_LISTENER" 2>/dev/null || (( waited >= 100 )); then
      STAGE_REASON="call out: wisesip listen did not reach LISTENING: $(tail -n 1 "$dir/listen.out")"
      return 1
    fi
    sleep 0.1
    waited=$((waited + 1))
  done
  # shellcheck disable=SC2046  # the arguments hold no spaces
  "$WISESIP_SIP_CLI" $(sip_cli_args 1001 test1001 "$dir/sipcli-config") --call "sip:1003@$PBX_HOST:5070" \
    --duration "$INTEROP_SECONDS" --timeout 60 >"$dir/sipcli.out" 2>&1 &
  INTEROP_PEER=$!
  if ! wait_exit "$INTEROP_PEER" $(((INTEROP_SECONDS + 25) * 10)) "call out: sip_cli"; then
    STAGE_REASON="call out: sip_cli prints no MEDIA_STATS (${STAGE_REASON#call out: sip_cli })"
    INTEROP_PEER=""
    return 1
  fi
  INTEROP_PEER=""
  if [[ $WAIT_RC -ne 0 ]]; then
    STAGE_REASON="call out: sip_cli exited $WAIT_RC: $(tail -n 1 "$dir/sipcli.out")"
    return 1
  fi
  wait_exit "$AUDIO_CALL_LISTENER" 50 "call out: wisesip listen" || { AUDIO_CALL_LISTENER=""; return 1; }
  AUDIO_CALL_LISTENER=""
  if [[ $WAIT_RC -ne 0 ]]; then
    STAGE_REASON="call out: wisesip listen exited $WAIT_RC: $(tail -n 1 "$dir/listen.out")"
    return 1
  fi
  check_wisesip_side "call out: wisesip callee" "$(cat "$dir/listen.out")" || return 1
  check_cli_stats "call out" "$(cat "$dir/sipcli.out")" || return 1
  pbx_idle || { STAGE_REASON="call out: $STAGE_REASON"; return 1; }
}

stage_interop() {
  STAGE_REASON="$INTEROP_REASON"
  if [[ "$INTEROP_PRE" == skip ]]; then STAGE_SKIP=1; return 0; fi
  [[ "$INTEROP_PRE" == ok ]] || return 1
  require_video_cli || return 1
  pbx_drop_contacts || return 1
  AUDIO_CALL_TMP="$(mktemp -d)"
  local rc=0 reason
  interop_call_in || rc=1
  if [[ $rc -eq 0 ]]; then interop_call_out || rc=1; fi
  audio_call_cleanup
  # Both CLIs left cleanly: the final drop below must find nothing to remove.
  if [[ $rc -eq 0 ]]; then pbx_contacts_left || rc=1; fi
  reason="$STAGE_REASON"
  # Whatever the calls left behind goes, and none may remain; the calls' own failure keeps its reason.
  if pbx_drop_contacts; then STAGE_REASON="$reason"; else [[ $rc -ne 0 ]] || return 1; STAGE_REASON="$reason"; fi
  return "$rc"
}

STAGES=("$@")
[[ ${#STAGES[@]} -gt 0 ]] || STAGES=("${ALL_STAGES[@]}")

for stage in "${STAGES[@]}"; do
  declare -F "stage_${stage//-/_}" >/dev/null || setup_error "unknown stage: $stage"
done

interop_precheck
needs_pbx=0
for stage in "${STAGES[@]}"; do
  # interop without a usable sip_cli fails or skips on its own, before any PBX check.
  [[ "$stage" == interop && "$INTEROP_PRE" != ok ]] && continue
  for pbx_stage in "${PBX_STAGES[@]}"; do
    [[ "$stage" == "$pbx_stage" ]] && needs_pbx=1
  done
done
if [[ $needs_pbx -eq 1 ]]; then
  command -v docker >/dev/null 2>&1 || setup_error "docker is not installed"
  docker info >/dev/null 2>&1 || setup_error "Docker is not running"
  health="$(docker inspect --format '{{.State.Health.Status}}' "$PBX_CONTAINER" 2>/dev/null)" \
    || setup_error "container $PBX_CONTAINER does not exist (run scripts/run-pbx.sh)"
  [[ "$health" == healthy ]] || setup_error "container $PBX_CONTAINER is $health, not healthy"
  check_external_ip
  for stage in "${STAGES[@]}"; do
    for rtp_stage in "${RTP_STAGES[@]}"; do
      if [[ "$stage" == "$rtp_stage" ]]; then check_rtp_forwards; break 2; fi
    done
  done
fi
cargo build --quiet --workspace || setup_error "cargo build failed"

failed=0
for stage in "${STAGES[@]}"; do
  STAGE_REASON=""
  STAGE_NOTE=""  # an optional note a stage sets for its PASS line, e.g. "(7 targets, 600 s each)"
  STAGE_SKIP=0
  if "stage_${stage//-/_}"; then
    if [[ $STAGE_SKIP -eq 1 ]]; then echo "SKIP $stage: $STAGE_REASON"; else echo "PASS $stage${STAGE_NOTE:+ $STAGE_NOTE}"; fi
  else
    # A dead UDP forward fails a call without any fault in the product: re-probe, exit 2 if any is dead.
    for rtp_stage in "${RTP_STAGES[@]}"; do
      # interop that failed before it reached the PBX has nothing to re-probe.
      [[ "$stage" == interop && "$INTEROP_PRE" != ok ]] && break
      if [[ "$stage" == "$rtp_stage" ]]; then
        echo "$stage failed ($STAGE_REASON); re-probing the UDP forwards" >&2
        check_rtp_forwards
        break
      fi
    done
    echo "FAIL $stage: $STAGE_REASON"
    failed=1
    break
  fi
done
exit "$failed"
