# shellcheck shell=bash
# The relay-only calls of the SDKs: what the ice-* stages of scripts/verify-sdks.sh share. Sourced by them.
#
# Each stage makes one call from a sample app (.NET and Python: from a small program) whose account has ICE set to Relay only and a TURN server over UDP: the app is
# 1271 and calls 1272, the CLI, with SIP over UDP and ICE too: of an extension that has ICE and a phone that answers without it,
# this Asterisk drops the sound. The PBX and the TURN server are this run's own (scripts/lib/ice-rig.sh); the
# app gets to them by ports that Docker forwards from 127.0.0.1, which an emulator knows as 10.0.2.2; the .NET program runs in a
# container on their network.
# What the app sends is seen at the PBX and at the TURN server: its descriptions may name the relay alone, all of its media
# goes in the TURN server's messages, and the server says that the app gave its relay back. Both ends must decode
# SRTP_MIN_PICTURES pictures of the other's camera, and the far end must hear the app's tone. The app must get the far end's tone
# through the relay (as captured there), and count its packets (the messengers, .NET and Python) or its blocks that are not silent
# (the Kotlin sample). The .NET and Python programs also write what they hear to a file, which must be the far end's tone.
# The messengers' accounts also follow network changes, which the Expo module refuses when its native part cannot.
# The Expo apps make a second call, named "later": their account has no TURN server, and gets it when it runs already.
# Logs: .logs/verify-sdks-<stage>[-later]-<app|run|far|...>.log, the captures and what the far end heard beside them.
# shellcheck disable=SC2034  # STAGE_REASON is read by scripts/verify-sdks.sh
# shellcheck source=scripts/lib/sdk-srtp.sh
source scripts/lib/sdk-srtp.sh
# shellcheck source=scripts/lib/nat-rig.sh
source scripts/lib/nat-rig.sh
# shellcheck source=scripts/lib/ice-rig.sh
source scripts/lib/ice-rig.sh
# shellcheck source=scripts/lib/routers-rig.sh
source scripts/lib/routers-rig.sh
ICE_ME=1271
ICE_FAR=1272
ICE_SIP_PORT=""
ICE_TURN_PORT=""

# ice_port <container> <port>: the port of 127.0.0.1 that Docker forwards to it.
ice_port() { docker port "$1" "$2/udp" | sed -n 's/^127\.0\.0\.1:\([0-9]*\)$/\1/p' | head -n 1; }

ice_rig() {
  local name
  docker image inspect "$PBX_IMAGE" >/dev/null || return 1
  docker build --quiet -t "$NAT_IMAGE" docker/nat >/dev/null || return 1
  docker network create "$NAT-out" >/dev/null || return 1
  # Without an IPv6 address of its own: it would give ::1 for one, which a phone believes of a server on 127.0.0.1.
  docker run -d --name "$NAT-server" --network "$NAT-out" -p 127.0.0.1::3478/udp \
    --sysctl net.ipv6.conf.all.disable_ipv6=1 --sysctl net.ipv6.conf.lo.disable_ipv6=1 "$COTURN_IMAGE" \
    -n --lt-cred-mech -r example.org -u "$TURN_USER:$TURN_PASSWORD" --min-port=49160 --max-port=49260 --listening-port=3478 \
    --no-tls -v --log-file=stdout >/dev/null || return 1
  local PBX_OPTIONS=(-p 127.0.0.1::5070/udp)
  pbx_create "$NAT-out" && docker start "$NAT-pbx" >/dev/null || return 1
  SERVER_IP="$(nat_ip "$NAT-server" "$NAT-out")"
  PBX_IP="$(nat_ip "$NAT-pbx" "$NAT-out")"
  ICE_SIP_PORT="$(ice_port "$NAT-pbx" 5070)"
  ICE_TURN_PORT="$(ice_port "$NAT-server" 3478)"
  [[ -n "$SERVER_IP" && -n "$PBX_IP" && -n "$ICE_SIP_PORT" && -n "$ICE_TURN_PORT" ]] || return 1
  pbx_ready || return 1
  for name in pbx server; do
    docker run -d --init --cap-add NET_ADMIN --name "$NAT-$name-capture" --network "container:$NAT-$name" -v "$PWD/.logs:/logs" \
      "$NAT_IMAGE" tcpdump -i any -U -s 0 -w "/logs/verify-sdks-$CURRENT_STAGE-$name.pcap" udp >/dev/null || return 1
  done
}

ice_rig_logs() {
  local name
  for name in pbx server pbx-capture server-capture; do
    docker logs "$NAT-$name" >".logs/verify-sdks-$CURRENT_STAGE-$name.log" 2>&1 || true
  done
}

ice_cleanup() {
  srtp_stop_app
  docker rm -f -v "$NAT-far" "$NAT-pbx-capture" "$NAT-server-capture" "$NAT-pbx" "$NAT-server" >/dev/null 2>&1 || true
  docker network rm "$NAT-out" >/dev/null 2>&1 || true
  srtp_clean_devices
}

# ice_stage <build function> <launch function> [<launch function of the later call>]: the calls, with everything stopped on
# success, on failure and on an interrupt.
ice_stage() {
  local rc=0
  trap ice_cleanup EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  ice_stage_body "$@" || rc=$?
  ice_rig_logs
  ice_cleanup
  trap - EXIT INT TERM
  return "$rc"
}

ice_stage_body() {
  run_logged far-build build_linux_cli || return 1
  SRTP_DIR="$(mktemp -d /tmp/wisesip-sdk-ice.XXXXXX)"
  "$1" || return 1
  run_logged rig ice_rig || return 1
  ice_call "$2" || return 1
  [[ -z "${3:-}" ]] || ice_later_call "$3"
}

# How many relays the TURN server has taken back.
ice_given_back() { docker logs "$NAT-server" 2>&1 | grep -cE 'allocation refreshed, .* lifetime=0[ ,]' || true; }

# ice_one_call <name> <launch function> <prefix of the logs>: the far end waits, and the app calls it, hangs up and gives its relay
# back. The launch function starts the app in the background, given the name of the call, the app's extension, the number to
# call and the file for the app's lines; it sets SRTP_APP_PID, or fails with a STAGE_REASON.
ice_one_call() {
  local prefix="$3" before ticks=0
  SRTP_APP_LOG="$prefix-app.log"
  rm -f "$SRTP_APP_LOG" "$prefix-far.wav" "$(ice_heard_wav)"
  before="$(ice_given_back)"
  docker exec "$NAT-far" "$LINUX_BIN" listen --user "$ICE_FAR" --password "test$ICE_FAR" --domain "$PBX_IP" --port 5070 \
    --ice on --auto-answer --max-calls 1 --audio-source tone:880 --audio-sink "file:$prefix-far.wav" --video-source camera \
    >"$prefix-far.log" 2>&1 &
  srtp_wait "$prefix-far.log" '^LISTENING' 15 || { STAGE_REASON="the far end did not register (log: $prefix-far.log)"; return 1; }
  "$2" "$1" "$ICE_ME" "$ICE_FAR" "$SRTP_APP_LOG" || return 1
  srtp_wait "$prefix-far.log" '^ENDED ' "${SRTP_CALL_SECONDS:-90}" "$SRTP_APP_PID" \
    || { STAGE_REASON="no call of the app reached the far end and ended (logs: $SRTP_APP_LOG $prefix-far.log)"; return 1; }
  # The app gives its relay back when its call ends.
  until (( $(ice_given_back) > before )); do
    (( ticks++ < 30 )) || { STAGE_REASON="the app did not give its relay back (log: .logs/verify-sdks-$CURRENT_STAGE-server.log)"; return 1; }
    sleep 0.1
  done
}

# ice_media <prefix of the logs>: what each end got of the other in that call.
ice_media() {
  local ended shown pictures got heard what="packets of sound"
  [[ "$CURRENT_STAGE" != ice-kotlin ]] || what="blocks of sound that are not silent"
  ended="$(grep '^ENDED ' "$1-far.log" | tail -n 1)"
  pictures="$(grep -oE ' video_frames_decoded=[0-9]+' <<<"$ended" | cut -d= -f2)"
  shown="$(srtp_count "$SRTP_APP_LOG" decoded)"
  heard="$(python3 -I scripts/lib/tone-share.py "$1-far.wav" 440 2>&1)" || { STAGE_REASON="what the far end heard: $heard"; return 1; }
  got="$(ice_app_audio "$SRTP_APP_LOG")"
  echo "NOTE $CURRENT_STAGE: the app decoded $shown pictures and got $got $what; the far end decoded ${pictures:-0} pictures, and $heard % of its sound is the app's tone"
  if (( shown < SRTP_MIN_PICTURES || ${pictures:-0} < SRTP_MIN_PICTURES || got < SRTP_MIN_AUDIO || heard < 90 )); then
    STAGE_REASON="too little media, want $SRTP_MIN_PICTURES pictures, $SRTP_MIN_AUDIO $what and 90 % (logs: $SRTP_APP_LOG $1-far.log)"
    return 1
  fi
}

# ice_later_call <launch function>: with Relay only there is no call at all until the phone has the server.
ice_later_call() {
  srtp_stop_app
  ice_one_call later "$1" ".logs/verify-sdks-$CURRENT_STAGE-later" || { STAGE_REASON="with a TURN server given later: $STAGE_REASON"; return 1; }
  echo "NOTE $CURRENT_STAGE: a second call, by a TURN server that the running phone was given:"
  ice_media ".logs/verify-sdks-$CURRENT_STAGE-later"
}

# ice_call <launch function>: the call that is captured at the PBX and at the TURN server.
ice_call() {
  local prefix=".logs/verify-sdks-$CURRENT_STAGE" name tone
  for name in pbx server; do
    docker logs -f "$NAT-$name-capture" >"$prefix-$name-capture.log" 2>&1 &
    srtp_wait "$prefix-$name-capture.log" 'listening on' 15 || { STAGE_REASON="the capture at the $name did not start"; return 1; }
  done
  linux_run -d --name "$NAT-far" --network "$NAT-out" "$LINUX_IMAGE" sleep 900 >/dev/null \
    || { STAGE_REASON="cannot start the far end's container"; return 1; }
  ice_one_call ice "$1" "$prefix" || return 1
  sleep 1.5  # tcpdump gets packets from the kernel in blocks, up to a second late
  docker stop "$NAT-pbx-capture" "$NAT-server-capture" >/dev/null
  for name in pbx server; do
    srtp_wait "$prefix-$name-capture.log" '^0 packets dropped by kernel' 10 || { STAGE_REASON="the capture at the $name has gaps"; return 1; }
  done
  run_logged capture python3 -I scripts/nat-capture-check.py app "$prefix-pbx.pcap" "$prefix-server.pcap" "$PBX_IP" "$SERVER_IP" \
    "$(nat_ip "$NAT-far" "$NAT-out")" "$prefix-to-app.wav" || { STAGE_REASON="$(tail -n 1 "$prefix-capture.log")"; return 1; }
  tone="$(python3 -I scripts/lib/tone-share.py "$prefix-to-app.wav" 880 2>&1)" || { STAGE_REASON="what the app was sent: $tone"; return 1; }
  echo "NOTE $CURRENT_STAGE: $(tail -n 1 "$prefix-capture.log"), of which $tone % is the far end's tone"
  (( tone >= 90 )) || { STAGE_REASON="the app was not sent the far end's tone (what it was sent: $prefix-to-app.wav)"; return 1; }
  ice_media "$prefix"
}

# ice_heard_wav: where the .NET and Python programs write what they hear. ice_heard: whether that is the far end's tone.
ice_heard_wav() { echo ".logs/verify-sdks-$CURRENT_STAGE-heard.wav"; }
ice_heard() {
  local share
  share="$(python3 -I scripts/lib/tone-share.py "$(ice_heard_wav)" 880 2>&1)" || { STAGE_REASON="what the app heard: $share"; return 1; }
  echo "NOTE $CURRENT_STAGE: $share % of what the app heard is the far end's tone"
  (( share >= 90 )) || { STAGE_REASON="the app did not hear the far end's tone: $share %, want 90 % (what it heard: $(ice_heard_wav))"; return 1; }
}

# What the app got of the far end's sound: RTP packets in the lines of the messengers and of the .NET and Python programs, blocks that
# are not silent in those of the Kotlin sample.
ice_app_audio() {
  { sed -n 's/^STATS .* audio=\([0-9]*\).*/\1/p' "$1"; sed -n 's/.*MESSENGER audio stats .* rtp-received=\([0-9]*\).*/\1/p' "$1"; sed -n 's/.*QUICKSTART_CALL .* audio_frames=\([0-9]*\).*/\1/p' "$1"; } \
    | sort -n | tail -n 1 | grep . || echo 0
}
