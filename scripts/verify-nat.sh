#!/usr/bin/env bash
# Checks WiseSip from behind a NAT, live, in Docker (scripts/lib/nat-rig.sh).
#
#   scripts/verify-nat.sh stun    `wisesip stun` prints the router's outer address, and nothing unasked gets in
#
# Exit 0: passed. 1: failed. 2: the check could not run. Logs and the capture: .logs/nat/<stage>/.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib/linux-cli.sh
source scripts/lib/nat-rig.sh

STAGE="${1:-}"
[[ "$STAGE" == stun && $# -eq 1 ]] || { echo "usage: scripts/verify-nat.sh stun" >&2; exit 2; }
LOG_DIR=".logs/nat/$STAGE${WISESIP_NAT_BREAK:+-$WISESIP_NAT_BREAK}"
rm -rf "$LOG_DIR"
mkdir -p "$LOG_DIR"

setup_error() { echo "SETUP ERROR: $*" >&2; exit 2; }
fail() { echo "FAIL $STAGE: $*"; exit 1; }

docker info >/dev/null 2>&1 || setup_error "Docker is not running"
trap nat_rig_down EXIT
build_linux_cli >"$LOG_DIR/build.log" 2>&1 || setup_error "the Linux build failed: $(tail -n 1 "$LOG_DIR/build.log")"
nat_rig_up >"$LOG_DIR/rig.log" 2>&1 || setup_error "the rig did not start: $(tail -n 1 "$LOG_DIR/rig.log")"
echo "client $CLIENT_IP | router $ROUTER_IN, outside $ROUTER_OUT | server $SERVER_IP | stranger $STRANGER_IP"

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

stage_stun
echo "PASS $STAGE: public address $ROUTER_OUT, the client's own $CLIENT_IP; nothing unasked came in"
