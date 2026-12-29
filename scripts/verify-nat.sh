#!/usr/bin/env bash
# Checks calls through NATs and ICE, live, in Docker (scripts/lib/nat-rig.sh, scripts/lib/ice-rig.sh).
#
#   scripts/verify-nat.sh <stage>...
#     stun             `wisesip stun` prints the router's outer address, and nothing unasked gets in
#     ice-audio        a call to Asterisk takes ICE's pair while the SDP's address is dead; two of our clients connect
#     ice-audio-nomux  the first again, with RTCP on a port and a pair of its own
#     ice-fallback     a call with ICE to an extension without it is an ordinary one
#     nat-pbx          from behind a router: a call to Asterisk, which sends only where ICE or the SDP says
#     nat-direct       two clients behind a router each: the audio goes from one router to the other
#     nat-incoming     the same after 60 s of ringing, with routers that forget a flow after 30; and a STUN server that
#                      never answers holds nothing up
#     relay-udp        the same call where the routers pass UDP to the servers only: the audio goes through the TURN server
#     relay-only       with open routers and `--ice relay`: no address of the clients in the SDP and no media past the relay,
#                      between the two and with an extension without ICE
#     relay-abi        relay-only made by a program in C, on the C interface alone, which gets the right password for the TURN
#                      server only while its phone runs. Then it is told that the path is lost, that it is back, and that none is
#                      found, and a call whose path stays lost ends by itself
#     relay-long       relay-udp for 11 minutes, longer than an allocation, a permission and a channel last by themselves
#     relay-tcp        behind a router that passes no UDP at all: a call to Asterisk through the TURN server, reached over TCP.
#                      The connection is held up for 1 s in the middle, and 2 s later the sound is as late as before
#     relay-tls        the same over TLS, held up for 2.5 s, and with `--ice relay` a call to an extension without ICE
#     relay-tls-badcert  the same with a certificate that the client does not trust: the server is told and asked nothing
#     nat-dtls-video   both clients behind a router: a video call through Asterisk with DTLS keys. Both ends hear the other and
#                      decode at least 150 pictures; nothing is in the clear, and nothing leaves before ICE has a way
#     nat-sdes-video   the same with the keys in the description
#     relay-dtls-video  nat-dtls-video where the routers pass UDP to the TURN server only
#     relay-tls-video  nat-dtls-video where the caller's router passes no UDP at all, through the TURN server over TLS
#     ice-hold         20 calls with Asterisk from behind a router, half of them made by Asterisk: each is held and resumed, the
#                      re-INVITEs name ICE's pair alone, with the first credentials, Asterisk finishes ICE each time that it
#                      starts it again, and the sound is back within 2 s. One more is on hold for 90 s and goes on after it
#     ice-dtls-hold    the same with DTLS keys; the call on hold for 90 s has video too, and it goes on as well
#     path-cut         calls that nobody holds, that we hold and that the far end holds go on after a break of 2 s. When the path
#                      is gone for good, each end is told once, sends no media after 30 s and ends its call by itself. A
#                      call begun then is told that ICE found no way
#     dual-cut-v4      a call to Asterisk, both with an address of each family, where media over IPv4 gets nowhere; SIP goes over it
#     dual-cut-v6      the same with IPv6
#     v6only-relay     a client without any IPv4 address calls the IPv4-only Asterisk through the TURN server, an extension
#                      with ICE and one without; the network translates SIP to the PBX and nothing else
#     v6only-nat64     the same in a network with NAT64, without a STUN or TURN server. Then a video call with DTLS keys, which
#                      goes on after 35 s on hold
#     v6only-abi       a call to Asterisk from there by a program in C, on the C interface alone, with SIP over UDP
#     relay-v6         a client with IPv4 only calls Asterisk, whose media works over IPv6 only: through the TURN server, from its
#                      IPv6 address. Then through one that refuses to give an address of each family, with `--ice relay`
#     move-plain       ten phones on the C interface, half of them over TCP, with a call each to or from Asterisk: their device
#                      goes from one router's network to the other's and back. Each call goes on, with sound within 5 s of the
#                      signal, new credentials and new ports; every phone is registered again and takes a call after that.
#                      Then two phones lose their connection for good: one stops at once, and one that follows after 30 s
#     move-dtls-video  the same over TLS with DTLS keys and video; the phones call each other, and in the first move one
#                      of each call is told 1 s after the other
#
# Exit 0: all passed. 1: one failed. 2: a check could not run. Logs and captures: .logs/nat/<stage>/.
# WISESIP_NAT_CLI: a Linux CLI to test instead of building one, as a path under the repository.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib/linux-cli.sh
source scripts/lib/nat-rig.sh
source scripts/lib/ice-rig.sh
source scripts/lib/routers-rig.sh
source scripts/lib/families-rig.sh

usage() { echo "usage: scripts/verify-nat.sh <stun|ice-audio|ice-audio-nomux|ice-fallback|nat-pbx|nat-direct|nat-incoming|relay-udp|relay-only|relay-abi|relay-long|relay-tcp|relay-tls|relay-tls-badcert|nat-dtls-video|nat-sdes-video|relay-dtls-video|relay-tls-video|ice-hold|ice-dtls-hold|path-cut|dual-cut-v4|dual-cut-v6|v6only-relay|v6only-nat64|v6only-abi|relay-v6|move-plain|move-dtls-video>..." >&2; exit 2; }
(( $# )) || usage
for STAGE in "$@"; do
  case "$STAGE" in stun|ice-audio|ice-audio-nomux|ice-fallback|nat-pbx|nat-direct|nat-incoming|relay-udp|relay-only|relay-abi|relay-long|relay-tcp|relay-tls|relay-tls-badcert|nat-dtls-video|nat-sdes-video|relay-dtls-video|relay-tls-video|ice-hold|ice-dtls-hold|path-cut|dual-cut-v4|dual-cut-v6|v6only-relay|v6only-nat64|v6only-abi|relay-v6|move-plain|move-dtls-video) ;; *) usage ;; esac
done
LOGS=.logs/nat
mkdir -p "$LOGS"

setup_error() { echo "SETUP ERROR: $*" >&2; exit 2; }
fail() { echo "FAIL $STAGE: $*"; exit 1; }

docker info >/dev/null 2>&1 || setup_error "Docker is not running"
RIG=""
cleanup() {
  [[ -z "$RIG" || "$RIG" == nat ]] || docker logs "$NAT-pbx" >"$LOGS/asterisk.log" 2>&1 || true
  [[ "$RIG" != routers && "$RIG" != six && "$RIG" != four ]] || docker logs "$NAT-server" >"$LOGS/coturn.log" 2>&1 || true
  nat_rig_down
  ice_rig_down
  routers_rig_down
  families_rig_down
}
trap cleanup EXIT
if [[ -n "${WISESIP_NAT_CLI:-}" ]]; then
  LINUX_BIN="/work/$WISESIP_NAT_CLI"
else
  build_linux_cli >"$LOGS/build.log" 2>&1 || setup_error "the Linux build failed: $(tail -n 1 "$LOGS/build.log")"
fi
if [[ " $* " == *"-abi "* || " $* " == *" move-"* ]]; then
  build_linux_c >"$LOGS/build-c.log" 2>&1 || setup_error "the build for C failed: $(tail -n 1 "$LOGS/build-c.log")"
fi

rig() {  # nat|ice|routers|dual|six|four: have that one up, and no other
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
# STUN: more options of the client. CALL_CHECK=later: only record; `call_check` judges.
STUN=()
call() {
  local out="$LOG_DIR/$6.out"
  docker run -d --rm --init --cap-add NET_ADMIN --network "container:$NAT-client" --name "$NAT-capture" \
    -v "$PWD/$LOG_DIR:/logs" "$NAT_IMAGE" tcpdump -i any -U -s 0 -w "/logs/$6.pcap" udp >/dev/null
  docker logs -f "$NAT-capture" >"$LOG_DIR/$6-tcpdump.log" 2>&1 &
  wait_for "$LOG_DIR/$6-tcpdump.log" "listening on" "the capture did not start"
  docker exec "$NAT-client" "$LINUX_BIN" call "$6" --user "$2" --password "$3" --domain "$4" --port "$5" --ice on ${STUN[@]+"${STUN[@]}"} \
    --duration 8 --audio-source tone:440 --audio-sink "file:/work/$LOG_DIR/$6.wav" >"$out" 2>&1 \
    || fail "the call to $6: $(tail -n 1 "$out")"
  sleep 1.5  # tcpdump gets packets from the kernel in blocks, up to a second late
  docker stop -t 2 "$NAT-capture" >/dev/null
  wait_for "$LOG_DIR/$6-tcpdump.log" "dropped by kernel" "the capture did not end"
  grep -q "^0 packets dropped by kernel" "$LOG_DIR/$6-tcpdump.log" || setup_error "the capture has gaps"
  [[ "${CALL_CHECK:-}" == later ]] || call_check "$1" "$6" "${7:-440}"
}

call_check() {  # <mode> <target> <hz>
  local share line verdict=0 out="$LOG_DIR/$2.out"
  line="$(grep '^ICE ' "$out" || true)"
  python3 -I scripts/ice-capture-check.py "$1" "$LOG_DIR/$2.pcap" "$CLIENT_IP" "$line" ${NAT64:-} >"$LOG_DIR/$2-check.txt" || verdict=$?
  (( verdict != 2 )) || setup_error "$(cat "$LOG_DIR/$2-check.txt")"
  (( verdict == 0 )) || fail "$(cat "$LOG_DIR/$2-check.txt")"
  share="$(python3 -I scripts/lib/tone-share.py "$LOG_DIR/$2.wav" "$3")" || fail "the sound of $2: $share"
  (( share >= 90 )) || fail "only $share % of the sound of $2 is the tone of $3 Hz"
  echo "  $2: $(cat "$LOG_DIR/$2-check.txt"); $share % of the sound is the tone"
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

# record <container> <name> [tcp]: everything UDP, or TCP, in its network, on every interface, until `recorded <name>`.
record() {
  docker run -d --rm --init --cap-add NET_ADMIN --network "container:$NAT-$1" --name "$NAT-$2" \
    -v "$PWD/$LOG_DIR:/logs" "$NAT_IMAGE" tcpdump -i any -U -B 32768 -s 0 -w "/logs/$2.pcap" "${3:-udp}" >/dev/null
  docker logs -f "$NAT-$2" >"$LOG_DIR/$2-tcpdump.log" 2>&1 &
  wait_for "$LOG_DIR/$2-tcpdump.log" "listening on" "the capture did not start"
}

recorded() {
  sleep 1.5  # as in `call`
  docker stop -t 2 "$NAT-$1" >/dev/null
  wait_for "$LOG_DIR/$1-tcpdump.log" "dropped by kernel" "the capture did not end"
  grep -q "^0 packets dropped by kernel" "$LOG_DIR/$1-tcpdump.log" || setup_error "the capture has gaps"
}

router_check() {  # <arguments of nat-capture-check.py>
  local verdict=0 said
  said="$(python3 -I scripts/nat-capture-check.py "$@")" || verdict=$?
  (( verdict != 2 )) || setup_error "$said"
  (( verdict == 0 )) || fail "$said"
  echo "  $said"
}

heard() {  # <wav> <hz> <who> [<last> <least>], these as of tone-share.py
  local share
  share="$(python3 -I scripts/lib/tone-share.py "$1" "$2" "${@:4}" 2>&1)" || share=0
  echo "  $3: $share % of the sound is the tone of $2 Hz"
  (( share >= 90 ))
}

# plain_call <user> <password> <server> <port> <target> <hz>: the call as it was before, without ICE or STUN.
plain_call() {
  docker exec "$NAT-client" "$LINUX_BIN" call "$5" --user "$1" --password "$2" --domain "$3" --port "$4" \
    --duration 8 --audio-source tone:440 --audio-sink "file:/work/$LOG_DIR/$5.wav" >"$LOG_DIR/$5.out" 2>&1 || true
  grep -q '^ANSWERED' "$LOG_DIR/$5.out" || setup_error "the call was not answered: $(tail -n 1 "$LOG_DIR/$5.out")"
}

stage_nat_pbx() {
  local before
  if [[ "${WISESIP_NAT_BREAK:-}" == ice-off ]]; then
    plain_call 1251 test1251 "$PBX_IP" 5070 9001
    heard "$LOG_DIR/9001.wav" 440 "the echo" || fail "the caller does not hear the echo"
    return
  fi
  before="$(pbx_lines)"
  record router capture2
  STUN=(--stun "$SERVER_IP")
  call pair 1251 test1251 "$PBX_IP" 5070 9001
  recorded capture2
  pbx_completed "$before"
  router_check media "$LOG_DIR/capture2.pcap" "$CLIENT_IP" "$ROUTER_OUT" "$PBX_IP"
}

# between_routers <seconds of ringing>: the client calls the other one, through the proxy.
between_routers() {
  local ours theirs options=(--ice on --stun "$SERVER_IP") ok=0
  [[ "${WISESIP_NAT_BREAK:-}" != ice-off ]] || options=()
  record router capture2
  record router2 capture3
  docker exec "$NAT-other" "$LINUX_BIN" listen --auto-answer --answer-after "$1" --max-calls 1 --user 1003 --password none \
    --domain "$PROXY_IP" --port 5060 ${options[@]+"${options[@]}"} --audio-source tone:880 \
    --audio-sink "file:/work/$LOG_DIR/listener.wav" >"$LOG_DIR/listener.out" 2>&1 &
  wait_for "$LOG_DIR/listener.out" LISTENING "the listener did not start"
  if (( $1 > 0 )); then
    # What router 2 remembers, twice a second, each time with the time after it was read. Ends with the container.
    docker exec -d "$NAT-router2" python3 -c "import subprocess, time
with open('/tmp/table', 'w', buffering=1) as f:
    while True:
        table = subprocess.run(['conntrack', '-L', '-p', 'udp'], capture_output=True, text=True).stdout
        f.write(table + f'at {time.time()}\\n')
        time.sleep(0.5)"
  fi
  if [[ "${WISESIP_NAT_BREAK:-}" == ice-off ]]; then
    plain_call 1001 none "$PROXY_IP" 5060 1003 880
    wait_for "$LOG_DIR/listener.out" "^ENDED" "the listener did not end"
    heard "$LOG_DIR/1003.wav" 880 "the caller" || ok=1
    heard "$LOG_DIR/listener.wav" 440 "the listener" || ok=1
    (( ok == 0 )) || fail "no audio in at least one direction"
    return
  fi
  STUN=(--stun "$SERVER_IP")
  CALL_CHECK=later call pair 1001 none "$PROXY_IP" 5060 1003 880
  wait_for "$LOG_DIR/listener.out" "^ENDED" "the listener did not end"
  recorded capture2
  recorded capture3
  if (( $1 > 0 )); then
    docker exec "$NAT-router2" cat /tmp/table >"$LOG_DIR/table.txt"
    router_check kept "$LOG_DIR/capture3.pcap" "$OTHER_IP" "$ROUTER2_OUT" "$SERVER_IP" "$LOG_DIR/table.txt" "$1"
  fi
  call_check pair 1003 880
  router_check media "$LOG_DIR/capture2.pcap" "$CLIENT_IP" "$ROUTER_OUT" "$ROUTER2_OUT"
  router_check media "$LOG_DIR/capture3.pcap" "$OTHER_IP" "$ROUTER2_OUT" "$ROUTER_OUT"
  heard "$LOG_DIR/listener.wav" 440 "the listener" || fail "the listener did not hear the caller"
  ours="$(sed -n 's/^ICE local=\(.*\) remote=\(.*\)$/\1 \2/p' "$LOG_DIR/1003.out")"
  theirs="$(sed -n 's/^ICE local=\(.*\) remote=\(.*\)$/\2 \1/p' "$LOG_DIR/listener.out")"
  [[ -n "$ours" && "$ours" == "$theirs" ]] || fail "the pairs differ: $ours and $theirs"
}

# A STUN server that never answers: nothing listens on that port of the proxy, and its refusals do not get through.
stage_silent_stun() {
  local silent="$PROXY_IP:9"
  docker run --rm --init --cap-add NET_ADMIN --network "container:$NAT-proxy" "$NAT_IMAGE" \
    iptables -I INPUT -p udp --dport 9 -j DROP
  docker exec "$NAT-other" "$LINUX_BIN" listen --auto-answer --max-calls 2 --user 1004 --password none --domain "$PROXY_IP" \
    --port 5060 --ice on --stun "$silent" >"$LOG_DIR/silent-listener.out" 2>&1 &
  wait_for "$LOG_DIR/silent-listener.out" LISTENING "the second listener did not start"
  docker exec "$NAT-proxy" python3 -I /work/scripts/silent-stun-caller.py "$PROXY_IP" 1004 >"$LOG_DIR/silent-caller.txt" \
    || fail "$(tail -n 1 "$LOG_DIR/silent-caller.txt")"
  sed 's/^/  /' "$LOG_DIR/silent-caller.txt"
  record client capture4
  docker exec "$NAT-client" "$LINUX_BIN" call 404 --user 1001 --password none --domain "$PROXY_IP" --port 5060 --ice on \
    --stun "$silent" --duration 1 >"$LOG_DIR/silent-call.out" 2>&1 || true
  recorded capture4
  router_check offered "$LOG_DIR/capture4.pcap" "$CLIENT_IP" "$PROXY_IP"
}

# relayed_call <seconds>: the client calls the other one through the proxy, with $ICE_OPTIONS on both sides.
relayed_call() {
  docker exec "$NAT-other" "$LINUX_BIN" listen --auto-answer --max-calls 1 --user 1003 --password none --domain "$PROXY_IP" \
    --port 5060 "${ICE_OPTIONS[@]}" --audio-source tone:880 --audio-sink "file:/work/$LOG_DIR/listener.wav" \
    >"$LOG_DIR/listener.out" 2>&1 &
  wait_for "$LOG_DIR/listener.out" LISTENING "the listener did not start"
  docker exec "$NAT-client" "$LINUX_BIN" call 1003 --user 1001 --password none --domain "$PROXY_IP" --port 5060 \
    "${ICE_OPTIONS[@]}" --duration "$1" --audio-source tone:440 --audio-sink "file:/work/$LOG_DIR/1003.wav" \
    >"$LOG_DIR/1003.out" 2>&1 || true
  if ! grep -q '^ANSWERED' "$LOG_DIR/1003.out"; then
    [[ " ${ICE_OPTIONS[*]} " != *" --ice relay "* ]] || fail "no call by a relay alone: $(tail -n 1 "$LOG_DIR/1003.out")"
    setup_error "the call was not answered: $(tail -n 1 "$LOG_DIR/1003.out")"
  fi
  wait_for "$LOG_DIR/listener.out" "^ENDED" "the listener did not end"
}

# The TURN server says that all it had been asked for was given back, by the clients themselves.
relay_released() {
  local made back ticks=0 from="${2:-server}" log
  log="$LOG_DIR/coturn-$from.log"
  while :; do
    docker logs "$NAT-$from" 2>&1 | tail -n +"$(( $1 + 1 ))" >"$log"
    made="$(grep -c 'allocation new, ' "$log" || true)"
    back="$(grep -cE 'allocation refreshed, .* lifetime=0[ ,]' "$log" || true)"
    (( made == 0 || back < made )) || break
    (( ticks++ < 30 )) || fail "of $made allocations $back were given back"
    sleep 0.1
  done
  echo "  the TURN server's log: $made allocations, all given back"
}

server_lines() { docker logs "$NAT-server" 2>&1 | wc -l; }

both_heard() {  # [<last> <least>], as of tone-share.py
  local ok=0 share who file hz name
  for who in 1003:880:caller listener:440:listener; do
    IFS=: read -r file hz name <<<"$who"
    share="$(python3 -I scripts/lib/tone-share.py "$LOG_DIR/$file.wav" "$hz" "$@" 2>&1)" || { echo "  the $name: $share"; share=0; }
    echo "  the $name: $share % of the sound${1:+ of the last $1 s} is the tone of $hz Hz"
    (( share >= 90 )) || ok=1
  done
  (( ok == 0 )) || fail "no audio in at least one direction"
}

stage_relay() {  # <any|only> <seconds>
  local before ice=on ours theirs turn=(--turn "$SERVER_IP" --turn-user "$TURN_USER" --turn-password "$TURN_PASSWORD")
  before="$(server_lines)"
  [[ "$1" == any || "${WISESIP_NAT_BREAK:-}" == not-only ]] || ice=relay
  ICE_OPTIONS=(--ice "$ice" ${PASSWORD_LATER:+--password-later})
  [[ "${WISESIP_NAT_BREAK:-}" == no-turn ]] || ICE_OPTIONS+=("${turn[@]}")
  [[ "$1" == only ]] || ICE_OPTIONS+=(--stun "$SERVER_IP")
  if (( $2 > 60 )); then
    relayed_call "$2"
    both_heard 30 "$(( $2 - 10 ))"
    relay_released "$before"
    return
  fi
  record router capture2
  record router2 capture3
  relayed_call "$2"
  recorded capture2
  recorded capture3
  both_heard
  router_check relayed "$LOG_DIR/capture2.pcap" "$CLIENT_IP" "$ROUTER_OUT" "$SERVER_IP" "$1" "$PROXY_IP:5060"
  router_check relayed "$LOG_DIR/capture3.pcap" "$OTHER_IP" "$ROUTER2_OUT" "$SERVER_IP" "$1" "$PROXY_IP:5060"
  if [[ -z "${PASSWORD_LATER:-}" ]]; then  # the C interface does not tell the pair
    ours="$(sed -n 's/^ICE local=\(.*\) remote=\(.*\)$/\1 \2/p' "$LOG_DIR/1003.out" | tail -n 1)"
    theirs="$(sed -n 's/^ICE local=\(.*\) remote=\(.*\)$/\2 \1/p' "$LOG_DIR/listener.out" | tail -n 1)"
    [[ -n "$ours" && "$ours" == "$theirs" ]] || fail "the pairs differ: $ours and $theirs"
  fi
  relay_released "$before"
}

# An extension of Asterisk without ICE, which echoes.
stage_relay_plain() {
  local before
  before="$(server_lines)"
  record router capture4
  docker exec "$NAT-client" "$LINUX_BIN" call 9001 --user 1001 --password test1001 --domain "$PBX_IP" --port 5070 \
    "${ICE_OPTIONS[@]}" --duration 8 --audio-source tone:440 --audio-sink "file:/work/$LOG_DIR/9001.wav" \
    >"$LOG_DIR/9001.out" 2>&1 || fail "the call to 9001: $(tail -n 1 "$LOG_DIR/9001.out")"
  recorded capture4
  heard "$LOG_DIR/9001.wav" 440 "the echo without ICE" || fail "the caller does not hear the echo"
  router_check relayed "$LOG_DIR/capture4.pcap" "$CLIENT_IP" "$ROUTER_OUT" "$SERVER_IP" only "$PBX_IP:5070"
  relay_released "$before"
}

# The program in C instead of the CLI.
stage_relay_abi() {
  local LINUX_BIN=/work/target/release/relay-call PASSWORD_LATER=1 side
  [[ "${WISESIP_NAT_BREAK:-}" != not-only ]] || PASSWORD_LATER=""  # that call needs no relay
  stage_relay only 8
  for side in 1003 listener; do
    grep -qx 'NEW SERVERS ok' "$LOG_DIR/$side.out" || fail "the servers of $side were not replaced: $(cat "$LOG_DIR/$side.out")"
  done
  sed -n '1,/^NEW SERVERS/s/^/  with a wrong password: /p' "$LOG_DIR/1003.out" | sed '$d'
  sed '/^NEW SERVERS/q' "$LOG_DIR/1003.out" | grep -q '^ENDED end=12 reason=relay only: ' || fail "with a wrong password the call did not end for want of a relay"
  stage_relay_plain
  stage_abi_path
}

# What the program is told of a call whose path is gone for 20 s, and of one that begins then.
stage_abi_path() {
  local options=(call 9001 --user 1251 --password test1251 --domain "$PBX_IP" --port 5070 --ice on --stun "$SERVER_IP") cut back gone lost=0 calls=()
  stamped client cut "${options[@]}" --duration 38 --audio-source tone:440 --audio-sink "file:/work/$LOG_DIR/cut.wav" & calls+=($!)
  wait_for "$LOG_DIR/cut.out" ' ANSWERED' "the call was not answered"
  sleep 4
  cut="$(path_cut router on)"
  stamped client none "${options[@]}" --duration 17 & calls+=($!)
  sleep 20
  back="$(path_cut router off)"
  wait "${calls[@]}" || true
  stamped client gone "${options[@]}" --duration 90 & calls=($!)
  wait_for "$LOG_DIR/gone.out" ' ANSWERED' "the third call was not answered"
  sleep 4
  gone="$(path_cut router on)"
  wait "${calls[@]}" || true
  path_cut router off >/dev/null
  [[ "$(cat "$LOG_DIR"/{cut,none,gone}.out | grep -c ' ENDED ')" == 3 ]] || setup_error "a call did not end"
  python3 -I - "$cut" "$back" "$gone" "$LOG_DIR"/{cut,none,gone}.out <<'PY' || lost=1
import sys
cut, back, gone = map(float, sys.argv[1:4])
def told(path):
    lines = [line.rstrip("\n").partition(" ") for line in open(path)]
    return [(float(time), text) for time, _, text in lines if text.startswith("ICE ") or text.startswith("ENDED ")]
lost, none, ended = map(told, sys.argv[4:7])
def what(events): return [text.partition(" end=")[0] for _, text in events]
for name, events, since in (("the call whose path is gone for 20 s", lost, cut), ("the call begun then", none, cut), ("the call whose path stays gone", ended, gone)):
    print(f"  {name}: " + ", ".join(f"{text} {time - since:.1f} s after the cut" for time, text in events))
ok = what(lost) == ["ICE interrupted stream=audio", "ICE restored stream=audio", "ENDED"]
ok = ok and cut + 8 < lost[0][0] < cut + 16 and back < lost[1][0] < back + 7 and "end=1 " in lost[2][1]
ok = ok and what(none) == ["ICE failed stream=audio", "ENDED"] and cut + 14.5 < none[0][0] < cut + 18
ok = ok and what(ended) == ["ICE interrupted stream=audio", "ENDED"] and gone + 8 < ended[0][0] < gone + 16
ok = ok and "end=14 " in ended[1][1] and gone + 28 < ended[1][0] < gone + 33
sys.exit(not ok)
PY
  (( lost == 0 )) || fail "the program was not told of the path as it should"
  heard "$LOG_DIR/cut.wav" 440 "the echo after the path is back" 6 30 || fail "the sound is not back"
}

# How the client reaches the TURN server in a network without UDP: over UDP, which gets nowhere, and over TCP or TLS.
stream_options() {  # <tcp|tls|badcert>
  local ca=ca.crt
  ICE_OPTIONS=(--ice on --turn "$SERVER_IP" --turn-user "$TURN_USER" --turn-password "$TURN_PASSWORD")
  [[ "${WISESIP_NAT_BREAK:-}" != udp-only ]] || return 0
  [[ "$1" != badcert ]] || ca=other.crt
  case "$1" in
    tcp) ICE_OPTIONS+=(--turn-tcp "$SERVER_IP") ;;
    tls|badcert) ICE_OPTIONS+=(--turn-tls "$TURN_NAME" --ca-file "/work/$TURN_TLS/$ca") ;;
  esac
}

# stream_call <seconds>: the client calls the PBX's echo with $ICE_OPTIONS, over TCP, and sends a sound that tells its time.
stream_call() {
  docker exec "$NAT-client" "$LINUX_BIN" call 9001 --user 1251 --password test1251 --domain "$PBX_IP" --transport tcp --port 5070 \
    "${ICE_OPTIONS[@]}" --duration "$1" --audio-source "file:/work/$LOG_DIR/chirp.wav" \
    --audio-sink "file:/work/$LOG_DIR/9001.wav" >"$LOG_DIR/9001.out" 2>&1
}

without_udp() {  # the router says that UDP was tried, and that none of it came out
  local dropped passed
  { read -r dropped; read -r passed; } < <(no_udp counts)
  echo "  the router dropped $dropped UDP packets and passed $passed"
  (( passed == 0 )) || fail "UDP still passes: $passed packets left the router"
  (( dropped > 0 )) || setup_error "the client never tried UDP"
}

# TCP tries again 0.2, 0.6, 1.4, 3 and 6.2 s after the connection stopped, so the sound is back at one of these times. A playout
# that starts anew with each packet more than a second away is left with what is over of whole seconds: next to nothing of
# the 3 s after a stall of 2.5, and 0.4 s of the 1.4 after a stall of one.
stage_stream() {  # <tcp|tls>
  local before calling said verdict=0 seconds=18 stall=1 port=3478
  [[ "$1" == tcp ]] || { port=5349; stall=2.5; }
  before="$(server_lines)"
  stream_options "$1"
  python3 -I scripts/lib/chirp.py make "$LOG_DIR/chirp.wav" 30
  record router capture2 tcp
  no_udp on
  stream_call "$seconds" & calling=$!
  wait_for "$LOG_DIR/9001.out" "^ANSWERED" "the call was not answered"
  sleep 6
  docker exec "$NAT-router" sh -ec "
    for way in --dport --sport; do iptables -I FORWARD -p tcp \$way $port -j DROP; done
    sleep $stall
    iptables -nvxL FORWARD 1; iptables -nvxL FORWARD 2
    for way in --dport --sport; do iptables -D FORWARD -p tcp \$way $port -j DROP; done" >"$LOG_DIR/stall.txt"
  wait "$calling" || fail "the call: $(tail -n 1 "$LOG_DIR/9001.out")"
  recorded capture2
  without_udp
  said="$(python3 -I scripts/lib/chirp.py delay "$LOG_DIR/9001.wav" "$stall")" || verdict=$?
  echo "  the echo: $said"
  (( verdict == 0 )) || fail "no audio both ways, or it stays late: $said"
  relay_released "$before"
  [[ "$1" != tls ]] || stage_stream_plain
  no_udp off
}

# With `--ice relay` the same way leads to an extension without ICE.
stage_stream_plain() {
  local before
  before="$(server_lines)"
  ICE_OPTIONS+=(--ice relay)
  docker exec "$NAT-client" "$LINUX_BIN" call 9001 --user 1001 --password test1001 --domain "$PBX_IP" --transport tcp --port 5070 \
    "${ICE_OPTIONS[@]:2}" --duration 8 --audio-source tone:440 --audio-sink "file:/work/$LOG_DIR/plain.wav" \
    >"$LOG_DIR/plain.out" 2>&1 || fail "the call without ICE: $(tail -n 1 "$LOG_DIR/plain.out")"
  heard "$LOG_DIR/plain.wav" 440 "the echo of an extension without ICE" || fail "the caller does not hear the echo"
  relay_released "$before"
}

# video_client <container> <name> <hz> <listen|call> <argument>...: a client of the PBX with a camera and keys, over TLS.
video_client() {
  local where="$1" out="$LOG_DIR/$2.out" name="/work/$LOG_DIR/$2" hz="$3"
  shift 3
  docker exec -e "WISESIP_VIDEO_DUMP=$name.h264" "$NAT-$where" "$LINUX_BIN" "$@" --domain "$PBX_NAME" --port 5071 \
    --transport tls --ca-file "/work/$TURN_TLS/ca.crt" --video-source camera --audio-source "tone:$hz" \
    --audio-sink "file:$name.wav" --debug-plain-hashes "$name.hashes" >"$out" 2>&1
}

# video_side <name> <hz>: whether it heard the other and saw it.
video_side() {
  local decoded ok=0
  heard "$LOG_DIR/$1.wav" "$2" "the $1" || ok=1
  decoded="$(grep '^ENDED ' "$LOG_DIR/$1.out" | grep -oE ' video_frames_decoded=[0-9]+' | cut -d= -f2 || true)"
  echo "  the $1 decoded ${decoded:-no} pictures"
  (( ${decoded:-0} >= 150 && ok == 0 ))
}

stage_video() {  # <dtls|sdes> <direct|relayed|tls>
  local before user=1261 ok=0 listening logs keys ours=("$ROUTER_OUT" "$ROUTER2_OUT")
  local turn=(--turn "$SERVER_IP" --turn-user "$TURN_USER" --turn-password "$TURN_PASSWORD")
  local ice=(--ice on --stun "$SERVER_IP") theirs=(--ice on --stun "$SERVER_IP")
  [[ "$1" == dtls ]] || user=1263
  keys=(--media-encryption required --key-exchange "$1")
  [[ "${WISESIP_NAT_BREAK:-}" != plain ]] || keys=()
  case "$2" in
    relayed) ice+=("${turn[@]}"); theirs+=("${turn[@]}"); ours=("$SERVER_IP"); servers_only on ;;
    tls) ice+=("${turn[@]}" --turn-tls "$TURN_NAME"); ours[0]="$SERVER_IP"; no_udp on ;;
  esac
  before="$(server_lines)"
  record client capture2
  record pbx capture3
  record other capture4
  video_client other listener 880 listen --auto-answer --max-calls 1 --user "$((user + 1))" --password "test$((user + 1))" \
    "${theirs[@]}" ${keys[@]+"${keys[@]}"} & listening=$!
  wait_for "$LOG_DIR/listener.out" LISTENING "the listener did not start"
  video_client client caller 440 call "$((user + 1))" --user "$user" --password "test$user" "${ice[@]}" ${keys[@]+"${keys[@]}"} \
    --duration 12 || true
  grep -q '^ANSWERED' "$LOG_DIR/caller.out" || setup_error "the call was not answered: $(tail -n 1 "$LOG_DIR/caller.out")"
  wait_for "$LOG_DIR/listener.out" "^ENDED" "the listener did not end"
  wait "$listening" || true
  recorded capture2
  recorded capture3
  recorded capture4
  case "$2" in
    relayed) servers_only off ;;
    tls) without_udp; no_udp off ;;
  esac
  video_side caller 880 || ok=1
  video_side listener 440 || ok=1
  (( ok == 0 )) || fail "no sound or no pictures in at least one direction"
  logs=("$LOG_DIR"/{caller,listener}.hashes --video "$LOG_DIR"/{caller,listener}.h264)
  echo "  at Asterisk, both ends of the call:"
  router_check encrypted "$LOG_DIR/capture3.pcap" "$1" direct "$(IFS=,; echo "${ours[*]}")" 4 "${logs[@]}"
  if [[ "$2" == tls ]]; then
    echo "  at the caller, whose streams are all in its connections to the TURN server:"
    router_check encrypted "$LOG_DIR/capture2.pcap" "$1" relayed "$CLIENT_IP" 0 "${logs[@]}"
  else
    echo "  at the caller:"
    router_check encrypted "$LOG_DIR/capture2.pcap" "$1" "$2" "$CLIENT_IP" 2 "${logs[@]}"
  fi
  echo "  at the listener:"
  router_check encrypted "$LOG_DIR/capture4.pcap" "$1" "${2/tls/direct}" "$OTHER_IP" 2 "${logs[@]}"
  [[ "$2" == direct ]] || relay_released "$before"
}

stage_stream_badcert() {
  local before met said ticks=0 log="$LOG_DIR/coturn.log"
  before="$(server_lines)"
  stream_options badcert
  python3 -I scripts/lib/chirp.py make "$LOG_DIR/chirp.wav" 30
  record router capture2 tcp
  no_udp on
  stream_call 5 || fail "the call: $(tail -n 1 "$LOG_DIR/9001.out")"
  recorded capture2
  without_udp
  no_udp off
  # At the end of each connection the server's log says who it was for, and how many packets came inside TLS (`rp`).
  while :; do
    docker logs "$NAT-server" 2>&1 | tail -n +"$(( before + 1 ))" >"$log"
    met="$(grep -c "tcp or tls connected to: $ROUTER_OUT:" "$log" || true)"
    said="$(grep -c 'INFO usage: ' "$log" || true)"
    (( met == 0 || said < met )) || break
    (( ticks++ < 30 )) || setup_error "the server's log has $met connections of the client and the end of $said"
    sleep 0.1
  done
  ! grep -q "$TURN_USER" "$log" || fail "the server without a certificate to trust was told the user's name"
  [[ "$(grep -c 'INFO usage: .*username=<>, rp=0, rb=0, ' "$log" || true)" == "$said" ]] \
    || fail "the server without a certificate to trust was asked"
  ! grep -q 'allocation new' "$log" || fail "the server without a certificate to trust gave a relay"
  grep -q ' rtp_sent=0 rtp_received=0 ' "$LOG_DIR/9001.out" || fail "there was audio: $(tail -n 1 "$LOG_DIR/9001.out")"
  echo "  the server's log: $met connections, and not a word on them"
}

# Twenty calls from behind router 1 with Asterisk's echo, ten at a time: ten that the clients make, ten that Asterisk makes.
# Each client holds after 2 s and resumes 1 s later, and has to hear itself again within 2 s, and to the end.
stage_holds() {  # <none|dtls>
  local n user base=1270 before target side delay delays=() ok=0 running=()
  local where=(--domain "$PBX_IP" --port 5070)
  if [[ "$1" == dtls ]]; then
    base=1280
    where=(--domain "$PBX_NAME" --port 5071 --transport tls --ca-file "/work/$TURN_TLS/ca.crt" \
      --media-encryption required --key-exchange dtls)
  fi
  docker exec "$NAT-pbx" asterisk -rx 'pjsip set logger on' >/dev/null
  before="$(pbx_lines)"
  record pbx capture3
  for side in made taken; do
    running=()
    for n in {1..10}; do
      user="$(( base + n ))"
      target=(call 9001 --duration 9)
      [[ "$side" == made ]] || target=(listen --auto-answer --max-calls 1)
      stamped client "$side-$n" "${target[@]}" --user "$user" --password "test$user" "${where[@]}" \
        --ice on --stun "$SERVER_IP" --hold-at 2 --hold-for 1 --audio-source tone:440 \
        --audio-sink "file:/work/$LOG_DIR/$side-$n.wav" & running+=($!)
    done
    if [[ "$side" == taken ]]; then
      for n in {1..10}; do wait_for "$LOG_DIR/$side-$n.out" LISTENING "listener $n did not start"; done
      docker exec "$NAT-pbx" sh -c "for n in \$(seq $(( base + 1 )) $(( base + 10 ))); do
        asterisk -rx \"channel originate PJSIP/\$n extension 9001@default\"; done" >/dev/null
      sleep 9
      docker exec "$NAT-pbx" asterisk -rx 'channel request hangup all' >/dev/null
    fi
    for n in "${running[@]}"; do wait "$n" || true; done
  done
  docker logs -t "$NAT-pbx" 2>&1 | tail -n +"$(( before + 1 ))" >"$LOG_DIR/asterisk.log"
  recorded capture3
  for side in made taken; do
    for n in {1..10}; do
      if delay="$(python3 -I scripts/lib/tone-back.py "$LOG_DIR/$side-$n".wav 440 "$LOG_DIR/$side-$n.out" 2>&1)"; then
        delays+=("$delay")
      else
        echo "  $side $n: ${delay//$'\n'/, }"
        ok=1
      fi
    done
  done
  echo "  sound both ways after the hold in ${#delays[@]} of 20 calls, back after $(printf '%s\n' ${delays[@]+"${delays[@]}"} | sort -n | sed -n '1p;$p' | paste -sd- -) s"
  router_check_pbx asterisk.log 10 10 "$ROUTER_OUT" || ok=1
  long_hold "$1" "$(( base + 1 ))" 90 --stun "$SERVER_IP" "${where[@]}" || ok=1
  (( ok == 0 )) || fail "not every call went on as it should after the hold"
}

long_hold() {  # <none|dtls> <user> <seconds on hold> <where>...
  local kind="$1" user="$2" on_hold="$3" out="$LOG_DIR/long.out" name="$LOG_DIR/long" delay pictures video=() before ok=0
  shift 3
  before="$(pbx_lines)"
  [[ "$kind" == none ]] || video=(--video-source camera)
  stamped client long call 9001 --duration "$(( on_hold + 13 ))" --user "$user" --password "test$user" "$@" --ice on \
    --hold-at 3 --hold-for "$on_hold" --audio-source tone:440 --audio-sink "file:/work/$name.wav" ${video[@]+"${video[@]}"} || true
  if delay="$(python3 -I scripts/lib/tone-back.py "$name.wav" 440 "$out" 2>&1)"; then
    echo "  after $on_hold s on hold the sound is back in $delay s"
  else
    echo "  after $on_hold s on hold: ${delay//$'\n'/, }"
    ok=1
  fi
  if grep -E ' ICE (interrupted|failed|restored)' "$out" || ! grep -q ' ENDED .*reason=local-bye' "$out"; then
    echo "  the call on hold for $on_hold s did not simply go on"
    ok=1
  fi
  if [[ "$kind" != none ]]; then
    pictures="$(grep ' ENDED ' "$out" | grep -oE ' video_decoded_after_resume=[0-9]+' | cut -d= -f2 || true)"
    echo "  it decoded ${pictures:-no} pictures after that hold"
    (( ${pictures:-0} >= 50 )) || ok=1
  fi
  docker logs -t "$NAT-pbx" 2>&1 | tail -n +"$(( before + 1 ))" >"$LOG_DIR/long-asterisk.log"
  router_check_pbx long-asterisk.log 1 0 "${SEEN_AT:-$ROUTER_OUT}" "$(( 1 + ${#video[@]} / 2 ))" || ok=1
  return "$ok"
}
router_check_pbx() {  # <log> <calls we made> <calls Asterisk made> <address> [streams]
  local verdict=0 out log="$1"
  shift
  out="$(python3 -I scripts/pbx-hold-check.py "$LOG_DIR/$log" "$@")" || verdict=$?
  (( verdict != 2 )) || setup_error "$out"
  echo "  $out"
  return "$verdict"
}

# stamped <container> <name> <argument>...: the CLI there, each line of its output in <name>.out behind the time.
stamped() {
  local where="$1" out="$LOG_DIR/$2.out"
  shift 2
  docker exec "$NAT-$where" sh -c '"$@" 2>&1 | while IFS= read -r line; do echo "$(date +%s.%N) $line"; done' sh "$LINUX_BIN" "$@" >"$out"
}

# Four ends of three calls: one to the echo that nobody holds, one to it that we hold, and one between the clients that the
# called one holds, so for the caller it is the far end that does. The path is gone for 2 s, and later for good.
stage_path_cut() {
  local ice=(--ice on --stun "$SERVER_IP") hold=(--hold-at 7 --hold-for 200) long=(--duration 85) ok=0 side sides running=()
  local gone back cut pbx=(call 9001 --user 1251 --password test1251 --domain "$PBX_IP" --port 5070)
  record client capture2
  record other capture3
  stamped other called listen --auto-answer --max-calls 1 --user 1003 --password none --domain "$PROXY_IP" --port 5060 \
    "${ice[@]}" "${hold[@]}" --audio-source tone:880 & running+=($!)
  wait_for "$LOG_DIR/called.out" LISTENING "the listener did not start"
  stamped client active "${pbx[@]}" "${ice[@]}" "${long[@]}" --audio-source tone:440 & running+=($!)
  stamped client holding "${pbx[@]}" "${ice[@]}" "${long[@]}" "${hold[@]}" --audio-source tone:440 & running+=($!)
  stamped client held call 1003 --user 1001 --password none --domain "$PROXY_IP" --port 5060 \
    "${ice[@]}" "${long[@]}" --audio-source tone:440 & running+=($!)
  for side in active holding held called; do wait_for "$LOG_DIR/$side.out" 'ICE local=' "$side has no pair"; done
  sleep 2
  gone="$(path_cut router on)"
  sleep 1.7  # and what the command takes
  back="$(path_cut router off)"
  wait_for "$LOG_DIR/holding.out" ' HELD' "the call was not held"
  wait_for "$LOG_DIR/held.out" ' REMOTE-HOLD' "the other client did not hold the call"
  sleep 3
  cut="$(path_cut router on)"
  stamped client lost "${pbx[@]}" "${ice[@]}" "${long[@]}" --audio-source tone:440 & running+=($!)
  echo "  the path was gone for $(python3 -c "print(f'{$back - $gone:.1f}')") s"
  sleep 63
  docker exec "$NAT-other" pkill -INT -x wisesip || true
  for side in "${running[@]}"; do wait "$side" || true; done
  path_cut router off >/dev/null
  recorded capture2
  recorded capture3
  sides=("active 2 $CLIENT_IP 30" "holding 2 $CLIENT_IP 60" "held 2 $CLIENT_IP 60" "called 3 $OTHER_IP 60")
  for side in "${sides[@]}"; do
    set -- $side
    printf '  %-8s' "$1"
    python3 -I scripts/nat-capture-check.py cut "$LOG_DIR/capture$2.pcap" "$3" "$LOG_DIR/$1.out" "$4" "$gone" "$back" "$cut" \
      | sed '2,$s/^/          /' || ok=1
  done
  grep -E ' (ICE failed|ENDED) ' "$LOG_DIR/lost.out" | sed -E 's/^[0-9.]+ /  begun after the cut: /; s/(reason=[a-z-]+).*/\1/' || true
  [[ "$(grep -c ' ICE failed stream=audio' "$LOG_DIR/lost.out")" == 1 ]] || ok=1
  grep -q ' ENDED .*reason=media-timeout' "$LOG_DIR/lost.out" || ok=1
  (( ok == 0 )) || fail "not every end noticed the cut as it should"
}

# have_families <the client's> <the PBX's>: which addresses they have, and that these are all.
have_families() {
  local side is ok=0
  for side in client pbx; do
    is="$(families "$side")" || setup_error "the addresses of $side"
    echo "  $side has $is" | tee -a "$LOG_DIR/addresses.txt"
    [[ "${is%%:*}" == "$1" ]] || ok=1
    shift
  done
  (( ok == 0 )) || fail "not the addresses that this stage is about"
}

# The call goes over the family that is not cut, and SIP over the one that is.
stage_dual_cut() {  # <4|6>
  local at="$PBX_IP" pair='local=\[.* remote=\[' ok=0
  [[ "$1" == 4 ]] || { at="$PBX_SIX"; pair='local=[0-9.]*:.* remote=[0-9.]*:'; }
  have_families inet+inet6 inet+inet6
  family_cut "$1" on || setup_error "media over IPv$1 was not cut"
  call pair 1253 test1253 "$at" 5070 9001
  [[ "$1" != 4 ]] || rest_of_a_call "$(six_ip "$NAT-client" "$NAT-in")" || ok=1
  family_cut "$1" off || setup_error "media over IPv$1 stays cut"
  grep "^ICE " "$LOG_DIR/9001.out" | sed 's/^/  /'
  grep -q "^ICE $pair" "$LOG_DIR/9001.out" || fail "the pair is of the family that is cut"
  (( ok == 0 )) || fail "the held call did not go on as it should"
}

# rest_of_a_call <the client's address as Asterisk sees it>: DTLS keys, video, and a hold that is longer than a consent lasts.
rest_of_a_call() {
  docker exec "$NAT-pbx" asterisk -rx 'pjsip set logger on' >/dev/null
  SEEN_AT="$1" long_hold dtls 1281 35 --domain "$PBX_NAME" --port 5071 --transport tls --ca-file "/work/$TURN_TLS/ca.crt" \
    --media-encryption required --key-exchange dtls
}

# without_ice <address> <options>...: calls with an extension without ICE, one that the client makes and one that it takes. Its
# descriptions name that address, and the echo has to find its way to a client without IPv4.
without_ice() {
  local at="$1" before side ok=0 name="$LOG_DIR/without-ice"
  local client=("$LINUX_BIN" --user 1001 --password test1001 --domain "$PBX_NAME" --port 5070 --ice on "${@:2}" --audio-source tone:440)
  docker exec "$NAT-pbx" asterisk -rx 'pjsip set logger on' >/dev/null
  before="$(pbx_lines)"
  docker exec "$NAT-client" "${client[0]}" call 9001 "${client[@]:1}" --duration 8 --audio-sink "file:/work/$name-made.wav" \
    >"$name-made.out" 2>&1 || fail "the call without ICE: $(tail -n 1 "$name-made.out")"
  docker logs "$NAT-pbx" 2>&1 | tail -n +"$(( before + 1 ))" | tr -d '\r' >"$name-made.log"
  before="$(pbx_lines)"
  docker exec "$NAT-client" "${client[0]}" listen "${client[@]:1}" --auto-answer --max-calls 1 --audio-sink "file:/work/$name-taken.wav" \
    >"$name-taken.out" 2>&1 &
  wait_for "$name-taken.out" LISTENING "the listener did not start"
  docker exec "$NAT-pbx" asterisk -rx 'channel originate PJSIP/1001 extension 9001@default' >/dev/null
  wait_for "$name-taken.out" ANSWERED "Asterisk's call was not taken"
  sleep 8
  docker exec "$NAT-pbx" asterisk -rx 'channel request hangup all' >/dev/null
  wait $! || fail "the listener: $(tail -n 1 "$name-taken.out")"
  docker logs "$NAT-pbx" 2>&1 | tail -n +"$(( before + 1 ))" | tr -d '\r' >"$name-taken.log"
  for side in made taken; do
    # Only the client's descriptions say `c=` with that address.
    grep -qx "c=IN IP[46] $at" "$name-$side.log" || fail "the client's description in the call $side does not name $at"
    ! grep -q '^ICE ' "$name-$side.out" || fail "the client says that it has a pair with an extension without ICE"
    heard "$name-$side.wav" 440 "the echo without ICE, in a call $side" || ok=1
  done
  (( ok == 0 )) || fail "the client does not hear the echo of an extension without ICE"
}

stage_six_nat64() {
  local before
  have_families inet6 inet
  nat64_for all || setup_error "the gateway"
  before="$(pbx_lines)"
  NAT64="$NAT64_PREFIX" call pair 1251 test1251 "$PBX_NAME" 5070 9001
  pbx_completed "$before"
  grep "^ICE " "$LOG_DIR/9001.out" | sed 's/^/  /'
  without_ice "$CLIENT_IP"
  rest_of_a_call "$ROUTER_OUT" || fail "the held call did not go on as it should"
}

# echo_by_relay <name> <user> <PBX> <TURN server> <its address for the client> <pair> <on|relay> [<option>]...
echo_by_relay() {
  local out="$LOG_DIR/$1.out" wav="$LOG_DIR/$1.wav"
  record client capture2
  docker exec "$NAT-client" "$LINUX_BIN" call 9001 --user "$2" --password "test$2" --domain "$3" --port 5070 --ice "$7" "${@:8}" \
    --turn "$4" --turn-user "$TURN_USER" --turn-password "$TURN_PASSWORD" --duration 8 --audio-source tone:440 \
    --audio-sink "file:/work/$wav" >"$out" 2>&1 || fail "the call: $(tail -n 1 "$out")"
  recorded capture2
  mv "$LOG_DIR/capture2.pcap" "$LOG_DIR/$1.pcap"
  heard "$wav" 440 "the echo" || fail "the caller does not hear the echo"
  router_check relayed "$LOG_DIR/$1.pcap" "$CLIENT_IP" "$CLIENT_IP" "$5" any
  grep "^ICE " "$out" | sed 's/^/  /'
  grep -q "^ICE $6" "$out" || fail "the pair is not the relay's"
}

stage_six_relay() {
  local before turn=(--turn "$TURN_NAME" --turn-user "$TURN_USER" --turn-password "$TURN_PASSWORD")
  have_families inet6 inet
  nat64_for sip || setup_error "the gateway"
  before="$(server_lines)"
  echo_by_relay 9001 1251 "$PBX_NAME" "$TURN_NAME" "$SERVER_SIX" "local=$SERVER_IP:" on
  without_ice "$SERVER_IP" "${turn[@]}"
  relay_released "$before"
}

# SIP over UDP needs a socket of IPv6 there, which the phone of the C interface has to find out by itself.
stage_six_abi() {
  local before name="$LOG_DIR/9001"
  have_families inet6 inet
  nat64_for all || setup_error "the gateway"
  docker exec "$NAT-pbx" asterisk -rx 'pjsip set logger on' >/dev/null
  before="$(pbx_lines)"
  docker exec "$NAT-client" /work/target/release/relay-call call 9001 --user 1251 --password test1251 --domain "$PBX_NAME" --port 5070 \
    --ice on --duration 8 --audio-source tone:440 --audio-sink "file:/work/$name.wav" >"$name.out" 2>&1 \
    || fail "the call in C: $(tail -n 1 "$name.out")"
  pbx_completed "$before"
  tr -d '\r' <"$LOG_DIR/asterisk.log" | grep -A1 '^<--- Received SIP request .* from UDP:' | grep -q '^INVITE sip:9001@' \
    || fail "Asterisk did not get the call over UDP"
  heard "$name.wav" 440 "the echo in C" || fail "the program in C does not hear the echo"
}

# SIP goes over TCP: with an address of each family the INVITE is too long for one packet over UDP.
stage_four_relay() {
  local before
  have_families inet inet+inet6
  before="$(server_lines)"
  family_cut 4 on pbx || setup_error "media over IPv4 was not cut"
  echo_by_relay 9001 1253 "$PBX_IP" "$SERVER_IP" "$SERVER_IP" "local=\\[$SERVER_SIX\\]:.* remote=\\[$PBX_SIX\\]:" on --transport tcp
  relay_released "$before"
  family_cut 4 off pbx || setup_error "media over IPv4 stays cut"
  echo_by_relay refused 1253 "$PBX_IP" "$SERVER2_IP" "$SERVER2_IP" "local=$SERVER2_IP:" relay --transport tcp
  relay_released 0 server2
  grep -m 1 -oE 'error 508: .*' "$LOG_DIR/coturn-server2.log" | sed 's/^/  the second TURN server: /' \
    || fail "the second TURN server did not refuse to give an address of each family"
}

# move_client <from> <to> <its router>: the client's device leaves the one inner network, and 1 s later it is on the other.
# WISESIP_NAT_BREAK=stays: it does not leave the first.
move_client() {
  local on
  [[ "${WISESIP_NAT_BREAK:-}" == stays ]] || docker network disconnect "$NAT-$1" "$NAT-client"
  sleep 1
  docker network connect "$NAT-$2" "$NAT-client"
  nat_tool -- ip route replace default via "$(nat_ip "$NAT-$3" "$NAT-$2")"
  CLIENT_IP="$(nat_ip "$NAT-client" "$NAT-$2")"
  on="$(nat_tool -- ip -o -4 addr show scope global | awk '{ print $4 }' | paste -sd' ' -)"
  # Else the calls could go on over the network that they were to lose.
  [[ "${on%/*}" == "$CLIENT_IP" ]] || fail "the client is not on $NAT-$2 alone, but at $on"
  echo "  the client is on $NAT-$2 only: $on"
  [[ "${WISESIP_NAT_BREAK:-}" != no-signal ]] || return 0
  if [[ -n "${4:-}" ]]; then  # those that were called are there first, and hear nothing until the others come
    docker exec "$NAT-client" pkill -USR1 -xf '[^ ]*relay-call listen .*'
    sleep "$4"
    docker exec "$NAT-client" pkill -USR1 -xf '[^ ]*relay-call call .*'
  else
    docker exec "$NAT-client" pkill -USR1 -x relay-call
  fi
}

stage_move() {  # <plain|dtls>
  local LINUX_BIN=/work/target/release/relay-call first=1271 user options running=() ok=0 before verdict=0 said kind=audio contacts own target=9001
  [[ "$1" == plain ]] || { first=1281; kind=video; }
  docker exec "$NAT-pbx" asterisk -rx 'pjsip set logger on' >/dev/null
  before="$(pbx_lines)"
  record client capture2 "udp or tcp"
  # With video the first five call the others: Asterisk's own offer of video is none that a phone takes. Those register first.
  for user in $(seq "$(( first + 9 ))" -1 "$first"); do
    options=(--user "$user" --password "test$user" --domain "$PBX_NAME" --ice on --stun "$SERVER_IP" --audio-source tone:440
      --audio-sink "file:/work/$LOG_DIR/$user.wav" --then-answer)
    [[ "${WISESIP_NAT_BREAK:-}" == not-followed ]] || options+=(--follow-network)
    if [[ "$1" == dtls ]]; then options+=(--port 5071 --transport tls --ca-file "/work/$TURN_TLS/ca.crt" --dtls --video)
    elif (( user % 2 )); then options+=(--port 5070)
    else options+=(--port 5070 --transport tcp); fi
    if [[ "$1" == dtls ]] && (( user < first + 5 )); then
      target=$(( user + 5 )); wait_for "$LOG_DIR/$target.out" ' REGISTERED' "$target was not registered"
    fi
    if (( user < first + 5 )); then stamped client "$user" call "$target" --duration 600 "${options[@]}" & running+=($!)
    else stamped client "$user" listen "${options[@]}" & running+=($!); fi
  done
  for user in $(seq "$(( first + 5 ))" "$(( first + 9 ))"); do
    wait_for "$LOG_DIR/$user.out" ' REGISTERED' "$user was not registered"
    [[ "$1" == dtls ]] || docker exec "$NAT-pbx" asterisk -rx "channel originate PJSIP/$user extension 9001@default" >/dev/null
  done
  for user in $(seq "$first" "$(( first + 9 ))"); do wait_for "$LOG_DIR/$user.out" ' SOUND' "$user has no sound"; done
  sleep 3
  if [[ "$1" == dtls ]]; then move_client in in2 router2 1; else move_client in in2 router2; fi
  sleep 8
  move_client in2 in router
  sleep 8
  docker exec "$NAT-pbx" asterisk -rx 'pjsip show contacts' >"$LOG_DIR/contacts.txt"
  own="(${first%?}[1-9]|$(( first + 9 )))"
  contacts="$(grep -cE "^ *Contact: +$own/" "$LOG_DIR/contacts.txt" || true) $(grep -cE "^ *Contact: +$own/.*@$ROUTER_OUT:" "$LOG_DIR/contacts.txt" || true)"
  docker exec "$NAT-pbx" asterisk -rx 'channel request hangup all' >/dev/null
  sleep 1
  for user in $(seq "$first" "$(( first + 9 ))"); do
    docker exec "$NAT-pbx" asterisk -rx "channel originate PJSIP/$user application Milliwatt" >/dev/null
  done
  sleep 3
  docker exec "$NAT-pbx" asterisk -rx 'channel request hangup all' >/dev/null
  sleep 1
  docker exec "$NAT-client" pkill -x relay-call || true  # one that waits for a call that did not come
  for user in "${running[@]}"; do wait "$user" || true; done
  recorded capture2
  docker logs "$NAT-pbx" 2>&1 | tail -n +"$(( before + 1 ))" >"$LOG_DIR/asterisk.log"
  said="$(python3 -I scripts/nat-move-check.py "$LOG_DIR/capture2.pcap" "$LOG_DIR" "$LOG_DIR/asterisk.log" "$kind" "$first" "$ROUTER_OUT" "$ROUTER2_OUT" "$ROUTER_OUT")" || verdict=$?
  (( verdict != 2 )) || setup_error "$said"
  sed 's/^/  /' <<<"$said"
  [[ "$contacts" == "10 10" ]] || { ok=1; echo "  contacts at Asterisk, and those at the present address: $contacts, not 10 each"; }
  for user in $(seq "$first" "$(( first + 9 ))"); do
    said="$(python3 -I scripts/lib/tone-share.py "$LOG_DIR/$user.wav" 440 5 15 2>&1)" || { ok=1; echo "  $user: $said"; continue; }
    (( said >= 90 )) || { ok=1; echo "  $user: $said % of the last 5 s is the tone"; }
  done
  (( verdict == 0 && ok == 0 )) || fail "not every phone went on in the other network"
}

# Two phones over TCP lose their connection in the middle of a call, and nobody tells them of a network: the one that does not follow
# the device stops at once, the other after 30 s. WISESIP_NAT_BREAK=baseline: only the first, for a version that knows no other.
stage_lost() {
  local LINUX_BIN=/work/target/release/relay-call user running=() options ended stopped ok=0 users=(1271 1272)
  [[ "${WISESIP_NAT_BREAK:-}" != baseline ]] || users=(1271)
  for user in "${users[@]}"; do
    options=(); [[ "$user" == 1271 ]] || options=(--follow-network)
    stamped client "lost-$user" call 9001 --duration 5 --user "$user" --password "test$user" --domain "$PBX_NAME" --port 5070 \
      --transport tcp --ice on --stun "$SERVER_IP" --audio-source tone:440 --then-answer ${options[@]+"${options[@]}"} & running+=($!)
  done
  for user in "${users[@]}"; do wait_for "$LOG_DIR/lost-$user.out" ' SOUND' "$user has no sound"; done
  # A device closes the connections of a network that goes. Here the first message after this, the phone's BYE, gets a reset.
  nat_tool -- iptables -I OUTPUT -p tcp --dport 5070 -j REJECT --reject-with tcp-reset
  for user in "${users[@]}"; do wait_for "$LOG_DIR/lost-$user.out" ' ENDED' "the call of $user did not end"; done
  docker network disconnect "$NAT-in" "$NAT-client"
  docker network connect "$NAT-in2" "$NAT-client"
  nat_tool -- ip route replace default via "$(nat_ip "$NAT-router2" "$NAT-in2")"
  # Both lose it at the same moment, and the first tells its end of the call at once.
  ended="$(awk '/ ENDED /{ print $1; exit }' "$LOG_DIR/lost-1271.out")"
  for user in "${users[@]}"; do
    for _ in $(seq 45); do ! grep -q ' STOPPED' "$LOG_DIR/lost-$user.out" || break; sleep 1; done
    stopped="$(awk '/ STOPPED/{ print $1; exit }' "$LOG_DIR/lost-$user.out")"
    if [[ -z "$stopped" ]]; then echo "  $user did not stop"; ok=1; continue; fi
    stopped="$(awk -v a="$ended" -v b="$stopped" 'BEGIN { printf "%.1f", b - a }')"
    echo "  $user, $([[ "$user" == 1271 ]] && echo "which does not follow the device" || echo "which is told of no network"): stopped $stopped s after it lost its connection"
    if [[ "$user" == 1271 ]]; then awk -v t="$stopped" 'BEGIN { exit !(t < 3) }' || ok=1
    else awk -v t="$stopped" 'BEGIN { exit !(t > 28 && t < 33) }' || ok=1; fi
  done
  docker exec "$NAT-client" pkill -x relay-call || true
  for user in "${running[@]}"; do wait "$user" || true; done
  nat_tool -- iptables -D OUTPUT -p tcp --dport 5070 -j REJECT --reject-with tcp-reset
  docker network disconnect "$NAT-in2" "$NAT-client"
  docker network connect "$NAT-in" "$NAT-client"
  nat_tool -- ip route replace default via "$(nat_ip "$NAT-router" "$NAT-in")"
  CLIENT_IP="$(nat_ip "$NAT-client" "$NAT-in")"
  (( ok == 0 )) || fail "a phone without a connection did not stop when it had to"
}

for STAGE in "$@"; do
  LOG_DIR="$LOGS/$STAGE${WISESIP_NAT_BREAK:+-$WISESIP_NAT_BREAK}"
  rm -rf "$LOG_DIR"
  mkdir -p "$LOG_DIR"
  STUN=()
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
    nat-pbx)
      rig routers
      stage_nat_pbx
      echo "PASS $STAGE" ;;
    nat-direct)
      rig routers
      between_routers 0
      echo "PASS $STAGE" ;;
    nat-incoming)
      rig routers
      between_routers 60
      stage_silent_stun
      echo "PASS $STAGE" ;;
    relay-udp)
      rig routers
      [[ "${WISESIP_NAT_BREAK:-}" == open ]] || servers_only on
      stage_relay any 8
      servers_only off
      echo "PASS $STAGE" ;;
    relay-only)
      rig routers
      stage_relay only 8
      stage_relay_plain
      echo "PASS $STAGE" ;;
    relay-abi)
      rig routers
      stage_relay_abi
      echo "PASS $STAGE" ;;
    relay-long)
      rig routers
      servers_only on
      stage_relay any 660
      servers_only off
      echo "PASS $STAGE" ;;
    relay-tcp|relay-tls)
      rig routers
      stage_stream "${STAGE#relay-}"
      echo "PASS $STAGE" ;;
    nat-dtls-video|nat-sdes-video|relay-dtls-video|relay-tls-video)
      rig routers
      case "$STAGE" in
        nat-sdes-video) stage_video sdes direct ;;
        nat-dtls-video) stage_video dtls direct ;;
        relay-dtls-video) stage_video dtls relayed ;;
        relay-tls-video) stage_video dtls tls ;;
      esac
      echo "PASS $STAGE" ;;
    ice-hold|ice-dtls-hold)
      rig routers
      if [[ "$STAGE" == ice-hold ]]; then stage_holds none; else stage_holds dtls; fi
      echo "PASS $STAGE" ;;
    path-cut)
      rig routers
      stage_path_cut
      echo "PASS $STAGE" ;;
    dual-cut-v4|dual-cut-v6)
      rig dual
      stage_dual_cut "${STAGE#dual-cut-v}"
      echo "PASS $STAGE" ;;
    v6only-relay)
      rig six
      stage_six_relay
      echo "PASS $STAGE" ;;
    v6only-nat64)
      rig six
      stage_six_nat64
      echo "PASS $STAGE" ;;
    v6only-abi)
      rig six
      stage_six_abi
      echo "PASS $STAGE" ;;
    relay-v6)
      rig four
      stage_four_relay
      echo "PASS $STAGE" ;;
    move-plain|move-dtls-video)
      rig routers
      if [[ "$STAGE" == move-dtls-video ]]; then stage_move dtls
      else [[ "${WISESIP_NAT_BREAK:-}" == baseline ]] || stage_move plain; stage_lost; fi
      echo "PASS $STAGE" ;;
    relay-tls-badcert)
      rig routers
      stage_stream_badcert
      echo "PASS $STAGE" ;;
  esac
done
