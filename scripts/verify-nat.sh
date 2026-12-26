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
#     relay-long       relay-udp for 11 minutes, longer than an allocation, a permission and a channel last by themselves
#
# Exit 0: all passed. 1: one failed. 2: a check could not run. Logs and captures: .logs/nat/<stage>/.
# WISESIP_NAT_CLI: a Linux CLI to test instead of building one, as a path under the repository.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib/linux-cli.sh
source scripts/lib/nat-rig.sh
source scripts/lib/ice-rig.sh
source scripts/lib/routers-rig.sh

usage() { echo "usage: scripts/verify-nat.sh <stun|ice-audio|ice-audio-nomux|ice-fallback|nat-pbx|nat-direct|nat-incoming|relay-udp|relay-only|relay-long>..." >&2; exit 2; }
(( $# )) || usage
for STAGE in "$@"; do
  case "$STAGE" in stun|ice-audio|ice-audio-nomux|ice-fallback|nat-pbx|nat-direct|nat-incoming|relay-udp|relay-only|relay-long) ;; *) usage ;; esac
done
LOGS=.logs/nat
mkdir -p "$LOGS"

setup_error() { echo "SETUP ERROR: $*" >&2; exit 2; }
fail() { echo "FAIL $STAGE: $*"; exit 1; }

docker info >/dev/null 2>&1 || setup_error "Docker is not running"
RIG=""
cleanup() {
  [[ "$RIG" != ice && "$RIG" != routers ]] || docker logs "$NAT-pbx" >"$LOGS/asterisk.log" 2>&1 || true
  [[ "$RIG" != routers ]] || docker logs "$NAT-server" >"$LOGS/coturn.log" 2>&1 || true
  nat_rig_down
  ice_rig_down
  routers_rig_down
}
trap cleanup EXIT
if [[ -n "${WISESIP_NAT_CLI:-}" ]]; then
  LINUX_BIN="/work/$WISESIP_NAT_CLI"
else
  build_linux_cli >"$LOGS/build.log" 2>&1 || setup_error "the Linux build failed: $(tail -n 1 "$LOGS/build.log")"
fi

rig() {  # nat|ice|routers: have that one up, and no other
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
  python3 -I scripts/ice-capture-check.py "$1" "$LOG_DIR/$2.pcap" "$CLIENT_IP" "$line" >"$LOG_DIR/$2-check.txt" || verdict=$?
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

# record <container> <name>: everything UDP in its network, on every interface, until `recorded <name>`.
record() {
  docker run -d --rm --init --cap-add NET_ADMIN --network "container:$NAT-$1" --name "$NAT-$2" \
    -v "$PWD/$LOG_DIR:/logs" "$NAT_IMAGE" tcpdump -i any -U -s 0 -w "/logs/$2.pcap" udp >/dev/null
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

heard() {  # <wav> <hz> <who>
  local share
  share="$(python3 -I scripts/lib/tone-share.py "$1" "$2" 2>&1)" || share=0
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
  grep -q '^ANSWERED' "$LOG_DIR/1003.out" || setup_error "the call was not answered: $(tail -n 1 "$LOG_DIR/1003.out")"
  wait_for "$LOG_DIR/listener.out" "^ENDED" "the listener did not end"
}

# The TURN server says that all it had been asked for was given back, by the clients themselves.
relay_released() {
  local made back ticks=0 log="$LOG_DIR/coturn.log"
  while :; do
    docker logs "$NAT-server" 2>&1 | tail -n +"$(( $1 + 1 ))" >"$log"
    made="$(grep -c 'allocation new, ' "$log" || true)"
    back="$(grep -cE 'allocation refreshed, .* lifetime=0 ' "$log" || true)"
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
  ICE_OPTIONS=(--ice "$ice")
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
  ours="$(sed -n 's/^ICE local=\(.*\) remote=\(.*\)$/\1 \2/p' "$LOG_DIR/1003.out" | tail -n 1)"
  theirs="$(sed -n 's/^ICE local=\(.*\) remote=\(.*\)$/\2 \1/p' "$LOG_DIR/listener.out" | tail -n 1)"
  [[ -n "$ours" && "$ours" == "$theirs" ]] || fail "the pairs differ: $ours and $theirs"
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
    relay-long)
      rig routers
      servers_only on
      stage_relay any 660
      servers_only off
      echo "PASS $STAGE" ;;
  esac
done
