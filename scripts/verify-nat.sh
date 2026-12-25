#!/usr/bin/env bash
# Checks calls through NATs and ICE, live, in Docker (scripts/lib/nat-rig.sh, scripts/lib/ice-rig.sh).
#
#   scripts/verify-nat.sh <stage>...
#     stun             `wisesip stun` prints the router's outer address, and nothing unasked gets in
#     ice-audio        a call to Asterisk takes ICE's pair while the SDP's address is dead; two of our clients connect
#     ice-audio-nomux  the first again, with RTCP on a port and a pair of its own
#     ice-fallback     a call with ICE to an extension without it is an ordinary one
#
# Exit 0: all passed. 1: one failed. 2: a check could not run. Logs and captures: .logs/nat/<stage>/.
# WISESIP_NAT_CLI: a Linux CLI to test instead of building one, as a path under the repository.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib/linux-cli.sh
source scripts/lib/nat-rig.sh
source scripts/lib/ice-rig.sh

usage() { echo "usage: scripts/verify-nat.sh <stun|ice-audio|ice-audio-nomux|ice-fallback>..." >&2; exit 2; }
(( $# )) || usage
for STAGE in "$@"; do
  case "$STAGE" in stun|ice-audio|ice-audio-nomux|ice-fallback) ;; *) usage ;; esac
done
LOGS=.logs/nat
mkdir -p "$LOGS"

setup_error() { echo "SETUP ERROR: $*" >&2; exit 2; }
fail() { echo "FAIL $STAGE: $*"; exit 1; }

docker info >/dev/null 2>&1 || setup_error "Docker is not running"
RIG=""
cleanup() {
  [[ "$RIG" != ice ]] || docker logs "$NAT-pbx" >"$LOGS/asterisk.log" 2>&1 || true
  nat_rig_down
  ice_rig_down
}
trap cleanup EXIT
if [[ -n "${WISESIP_NAT_CLI:-}" ]]; then
  LINUX_BIN="/work/$WISESIP_NAT_CLI"
else
  build_linux_cli >"$LOGS/build.log" 2>&1 || setup_error "the Linux build failed: $(tail -n 1 "$LOGS/build.log")"
fi

rig() {  # nat|ice: have that one up, and not the other
  [[ "$RIG" != "$1" ]] || return 0
  cleanup
  RIG="$1"
  "${1}_rig_up" >"$LOGS/$1-rig.log" 2>&1 || setup_error "the rig did not start: $(tail -n 1 "$LOGS/$1-rig.log")"
}

# wait_for <file> <pattern> <what>: at most 10 s.
wait_for() {
  local ticks=0
  until grep -q "$2" "$1" 2>/dev/null; do
    (( ticks++ < 100 )) || setup_error "$3: $(tail -n 1 "$1" 2>/dev/null)"
    sleep 0.1
  done
}

stage_stun() {
  local out="$LOG_DIR/stun.out" packets="$LOG_DIR/client.txt" seen peer attempts=0
  echo "client $CLIENT_IP | router $ROUTER_IN, outside $ROUTER_OUT | server $SERVER_IP | stranger $STRANGER_IP"
  # Everything UDP that the client's own interface sees.
  nat_tool -d --name "$NAT-capture" -- tcpdump -nn -l -i eth0 udp >/dev/null
  docker logs -f "$NAT-capture" >"$packets" 2>&1 &
  wait_for "$packets" "listening on" "the capture did not start"

  # An independent client, first: it also tells when the server is up.
  until docker run --rm --network "container:$NAT-client" --entrypoint turnutils_stunclient "$COTURN_IMAGE" \
      "$SERVER_IP" >"$LOG_DIR/coturn-client.out" 2>&1 && grep -q "reflexive addr" "$LOG_DIR/coturn-client.out"; do
    (( attempts++ < 5 )) || setup_error "coturn's own client got no answer: $(tail -n 1 "$LOG_DIR/coturn-client.out")"
    sleep 1
  done
  peer="$(sed -n 's/.*reflexive addr: \([0-9.]*\):.*/\1/p' "$LOG_DIR/coturn-client.out" | head -n 1)"

  docker exec "$NAT-client" "$LINUX_BIN" stun "$SERVER_IP" >"$out" 2>"$LOG_DIR/stun.err" \
    || fail "wisesip stun: $(tail -n 1 "$LOG_DIR/stun.err")"
  cat "$out"
  seen="$(sed -n 's/^public address \([0-9.]*\):[0-9]*$/\1/p' "$out")"

  # The stranger tries the client's own address: through the router, then by itself. Port 7 marks its packets.
  local send="import socket; s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
for _ in range(3): s.sendto(b'unasked', ('$CLIENT_IP', 7))"
  docker exec "$NAT-stranger" python3 -c "$send"
  docker exec "$NAT-stranger" ip route replace "$CLIENT_IP/32" via "$ROUTER_OUT"
  docker exec "$NAT-stranger" python3 -c "$send"
  # The capture is in order, so once a later packet of the client shows, all before it would have.
  docker exec "$NAT-client" python3 -c \
    "import socket; socket.socket(socket.AF_INET, socket.SOCK_DGRAM).sendto(b'end', ('$SERVER_IP', 9))"
  wait_for "$packets" "> $SERVER_IP\.9: " "the capture missed the last packet"

  [[ "$CLIENT_IP" != "$ROUTER_OUT" ]] || setup_error "the client has the router's address"
  [[ "$seen" != "$CLIENT_IP" ]] || fail "it printed the client's own address, $seen"
  [[ "$seen" == "$ROUTER_OUT" ]] || fail "it printed '$seen', and the router's outer address is $ROUTER_OUT"
  [[ "$peer" == "$seen" ]] || fail "coturn's own client says $peer, ours $seen"
  grep -q " $SERVER_IP\.3478 > $CLIENT_IP\." "$packets" || setup_error "the capture does not show the server's answer"
  (( $(nat_stranger_packets) >= 3 )) || setup_error "the stranger's packets did not reach the router"
  ! grep -q "> $CLIENT_IP\.7: " "$packets" || fail "an unasked packet from outside reached the client"
}

# call <mode of ice-capture-check.py> <user> <password> <server> <port> <target>: 8 s with a tone of 440 Hz from the
# client, which must come back or, from another client, be one of 880 Hz. Everything is recorded in $LOG_DIR.
call() {
  local mode="$1" hz="${7:-440}" out="$LOG_DIR/$6.out" share line verdict=0
  docker run -d --rm --init --cap-add NET_ADMIN --network "container:$NAT-client" --name "$NAT-capture" \
    -v "$PWD/$LOG_DIR:/logs" "$NAT_IMAGE" tcpdump -i any -U -s 0 -w "/logs/$6.pcap" udp >/dev/null
  docker logs -f "$NAT-capture" >"$LOG_DIR/$6-tcpdump.log" 2>&1 &
  wait_for "$LOG_DIR/$6-tcpdump.log" "listening on" "the capture did not start"
  docker exec "$NAT-client" "$LINUX_BIN" call "$6" --user "$2" --password "$3" --domain "$4" --port "$5" --ice on \
    --duration 8 --audio-source tone:440 --audio-sink "file:/work/$LOG_DIR/$6.wav" >"$out" 2>&1 \
    || fail "the call to $6: $(tail -n 1 "$out")"
  sleep 1.5  # tcpdump gets packets from the kernel in blocks, up to a second late
  docker stop -t 2 "$NAT-capture" >/dev/null
  wait_for "$LOG_DIR/$6-tcpdump.log" "dropped by kernel" "the capture did not end"
  grep -q "^0 packets dropped by kernel" "$LOG_DIR/$6-tcpdump.log" || setup_error "the capture has gaps"
  line="$(grep '^ICE ' "$out" || true)"
  python3 -I scripts/ice-capture-check.py "$mode" "$LOG_DIR/$6.pcap" "$CLIENT_IP" "$line" >"$LOG_DIR/$6-check.txt" || verdict=$?
  (( verdict != 2 )) || setup_error "$(cat "$LOG_DIR/$6-check.txt")"
  (( verdict == 0 )) || fail "$(cat "$LOG_DIR/$6-check.txt")"
  share="$(python3 -I scripts/lib/tone-share.py "$LOG_DIR/$6.wav" "$hz")" || fail "the sound of $6: $share"
  (( share >= 90 )) || fail "only $share % of the sound of $6 is the tone of $hz Hz"
  echo "  $6: $(cat "$LOG_DIR/$6-check.txt"); $share % of the sound is the tone"
}

pbx_completed() {  # <lines of the PBX's log before the call>: the PBX says that ICE completed
  docker logs "$NAT-pbx" 2>&1 | tail -n +"$(( $1 + 1 ))" >"$LOG_DIR/asterisk.log"
  grep -q "learning after ICE completion" "$LOG_DIR/asterisk.log" || fail "Asterisk's log does not say that ICE completed"
}

pbx_lines() { docker logs "$NAT-pbx" 2>&1 | wc -l; }

stage_ice_pbx() {  # <user>
  local before
  before="$(pbx_lines)"
  ice_block on
  call pair-elsewhere "$1" "test$1" "$PBX_IP" 5070 9001
  ice_block off
  pbx_completed "$before"
}

stage_ice_direct() {
  local ours theirs
  docker exec -d "$NAT-other" /work/target/release/wisesip-testproxy --port 5060
  sleep 1
  docker exec "$NAT-other" "$LINUX_BIN" listen --auto-answer --max-calls 1 --user 1003 --password none --domain "$OTHER_IP" \
    --port 5060 --ice on --audio-source tone:880 --audio-sink "file:/work/$LOG_DIR/listener.wav" >"$LOG_DIR/listener.out" 2>&1 &
  wait_for "$LOG_DIR/listener.out" LISTENING "the listener did not start"
  call pair 1001 none "$OTHER_IP" 5060 1003 880
  wait_for "$LOG_DIR/listener.out" "^ENDED" "the listener did not end"
  ours="$(sed -n 's/^ICE local=\(.*\) remote=\(.*\)$/\1 \2/p' "$LOG_DIR/1003.out")"
  theirs="$(sed -n 's/^ICE local=\(.*\) remote=\(.*\)$/\2 \1/p' "$LOG_DIR/listener.out")"
  [[ -n "$ours" && "$ours" == "$theirs" ]] || fail "the pairs differ: $ours and $theirs"
  (( $(python3 -I scripts/lib/tone-share.py "$LOG_DIR/listener.wav" 440) >= 90 )) || fail "the listener did not hear the caller"
}

for STAGE in "$@"; do
  LOG_DIR="$LOGS/$STAGE${WISESIP_NAT_BREAK:+-$WISESIP_NAT_BREAK}"
  rm -rf "$LOG_DIR"
  mkdir -p "$LOG_DIR"
  case "$STAGE" in
    stun)
      rig nat
      stage_stun
      echo "PASS $STAGE: public address $ROUTER_OUT, the client's own $CLIENT_IP; nothing unasked came in" ;;
    ice-audio)
      rig ice
      stage_ice_pbx 1251
      stage_ice_direct
      echo "PASS $STAGE" ;;
    ice-audio-nomux)
      rig ice
      stage_ice_pbx 1252
      echo "PASS $STAGE" ;;
    ice-fallback)
      rig ice
      call plain 1001 test1001 "$PBX_IP" 5070 9001
      ! grep -q '^ICE ' "$LOG_DIR/9001.out" || fail "the client says that it has a pair"
      echo "PASS $STAGE" ;;
  esac
done
