# shellcheck shell=bash
# Two clients behind a router of their own each, in Docker; outside, a STUN and TURN server, our test proxy and a PBX of this
# run's own. Sourced after scripts/lib/nat-rig.sh and scripts/lib/ice-rig.sh, whose names, images and extensions it uses.
#
# A router forgets a UDP flow after 30 s of silence, as the strictest usual ones do. What comes from outside to an outer
# port without a flow is dropped without an answer: Linux would otherwise remember it as a flow of the router itself, and
# move the client's own packets to that address to another port.
#
# Docker's gateway passes packets on between its networks. The internet does not know the way to a private address, so
# nothing on the outer network has a default route. The TURN server's packets to such an address vanish without an error, as
# they do on the internet: coturn gives a relayed address up when one cannot be sent.
TURN_USER=anna
TURN_PASSWORD=rig-secret-word
# What the certificate of both servers is for; the clients know them by their hosts file.
TURN_NAME=turn.example.org
PBX_NAME=pbx.example.org
routers_rig_up() {
  local side
  docker image inspect "$PBX_IMAGE" >/dev/null || return 1
  docker build --quiet -t "$NAT_IMAGE" docker/nat >/dev/null || return 1
  for side in in in2 out; do docker network create "$NAT-$side" >/dev/null || return 1; done
  turn_certificates || return 1
  docker run -d --rm --name "$NAT-server" --network "$NAT-out" -v "$PWD/$TURN_TLS:/tls:ro" "$COTURN_IMAGE" \
    -n --lt-cred-mech -r example.org -u "$TURN_USER:$TURN_PASSWORD" --min-port=49160 --max-port=49260 --listening-port=3478 \
    --tls-listening-port=5349 --cert=/tls/server.crt --pkey=/tls/server.key -v --log-file=stdout >/dev/null || return 1
  SERVER_IP="$(nat_ip "$NAT-server" "$NAT-out")"
  [[ -n "$SERVER_IP" ]] || return 1
  linux_run -d --name "$NAT-proxy" --network "$NAT-out" "$LINUX_IMAGE" \
    /work/target/release/wisesip-testproxy --port 5060 >/dev/null || return 1
  pbx_create "$NAT-out" "$TURN_TLS" && docker start "$NAT-pbx" >/dev/null || return 1
  PBX_IP="$(nat_ip "$NAT-pbx" "$NAT-out")"
  [[ -n "$PBX_IP" ]] || return 1
  router_up "$NAT-router" "$NAT-in" && router_up "$NAT-router2" "$NAT-in2" || return 1
  client_up client "$NAT-in" "$NAT-router" && client_up other "$NAT-in2" "$NAT-router2" || return 1
  docker run --rm --init --cap-add NET_ADMIN --network "container:$NAT-server" "$NAT_IMAGE" \
    sh -c 'ip link add nowhere type dummy && ip link set nowhere up && ip route replace default dev nowhere' || return 1
  for side in router router2 proxy pbx; do
    docker run --rm --init --cap-add NET_ADMIN --network "container:$NAT-$side" "$NAT_IMAGE" \
      sh -c 'ip route del default; ip route add blackhole default' || return 1
  done
  ROUTER_OUT="$(nat_ip "$NAT-router" "$NAT-out")"
  ROUTER2_OUT="$(nat_ip "$NAT-router2" "$NAT-out")"
  PROXY_IP="$(nat_ip "$NAT-proxy" "$NAT-out")"
  CLIENT_IP="$(nat_ip "$NAT-client" "$NAT-in")"
  OTHER_IP="$(nat_ip "$NAT-other" "$NAT-in2")"
  [[ -n "$ROUTER_OUT" && -n "$ROUTER2_OUT" && -n "$PROXY_IP" ]] || return 1
  [[ -n "$CLIENT_IP" && -n "$OTHER_IP" ]] || return 1
  pbx_ready
}

# A certificate of this run's own for the TURN server and the PBX, the authority it is from (ca.crt), and another that knows nothing of it.
turn_certificates() {
  TURN_TLS=".logs/nat/tls-$NAT"
  mkdir -p "$TURN_TLS" || return 1
  docker run --rm --user "$(id -u):$(id -g)" -v "$PWD/$TURN_TLS:/tls" -w /tls --entrypoint sh "$PBX_IMAGE" -ec '
    for ca in ca other; do
      openssl req -x509 -new -newkey rsa:2048 -nodes -days 2 -subj "/CN=WiseSip NAT test $ca" \
        -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign -keyout "$ca.key" -out "$ca.crt"
    done
    openssl req -new -newkey rsa:2048 -nodes -subj "/CN=$1" -keyout server.key -out server.csr
    printf "subjectAltName=DNS:%s,DNS:%s\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n" "$1" "$2" >server.ext
    openssl x509 -req -in server.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 2 -extfile server.ext -out server.crt
    chmod 644 server.key  # coturn runs as another user' sh "$TURN_NAME" "$PBX_NAME"
}

# no_udp on|off: router 1 passes no UDP on. `no_udp counts`: how many packets it dropped, and how many left it all the same.
no_udp() {
  case "$1" in
    on) docker exec "$NAT-router" sh -ec "
      iptables -t mangle -A POSTROUTING -p udp
      iptables -I FORWARD -p udp$([[ "${WISESIP_NAT_BREAK:-}" == udp-passes ]] || echo ' -j DROP')" ;;
    off) docker exec "$NAT-router" sh -ec "
      iptables -t mangle -F POSTROUTING
      iptables -D FORWARD 1" ;;
    counts) docker exec "$NAT-router" sh -ec "
      iptables -nvxL FORWARD 1
      iptables -t mangle -nvxL POSTROUTING 1" | awk '{ print $1 }' ;;
  esac
}

# path_cut <router> on|off: that router passes no UDP on but SIP to the PBX. Prints the time.
# WISESIP_NAT_BREAK=one-way: it still passes on what comes to the client.
path_cut() {
  local flag=-I
  local from=()
  [[ "$2" == on ]] || flag=-D
  [[ "${WISESIP_NAT_BREAK:-}" != one-way ]] || from=(-s "$CLIENT_IP")
  docker exec "$NAT-$1" sh -ec "iptables $flag FORWARD ${from[*]-} -p udp -m multiport ! --ports 5070 -j DROP
    python3 -c 'import time; print(time.time())'"
}

# servers_only on|off: the routers pass UDP on to the TURN server's own port and to the proxy, and nowhere else.
servers_only() {
  local router
  for router in router router2; do
    docker exec "$NAT-$router" sh -ec "
      while iptables -D FORWARD -p udp -j SERVERS 2>/dev/null; do :; done
      iptables -N SERVERS 2>/dev/null || iptables -F SERVERS
      iptables -A SERVERS -d $SERVER_IP -p udp --dport 3478 -j RETURN
      iptables -A SERVERS -d $PROXY_IP -p udp --dport 5060 -j RETURN
      iptables -A SERVERS -s $SERVER_IP -p udp --sport 3478 -j RETURN
      iptables -A SERVERS -s $PROXY_IP -p udp --sport 5060 -j RETURN
      iptables -A SERVERS -j DROP
      [ $1 = off ] || iptables -I FORWARD -p udp -j SERVERS" || return 1
  done
}

router_up() {  # <name> <inner network>
  local ip outer
  docker run -d --rm --init --name "$1" --cap-add NET_ADMIN --sysctl net.ipv4.ip_forward=1 \
    --sysctl net.netfilter.nf_conntrack_udp_timeout=30 --sysctl net.netfilter.nf_conntrack_udp_timeout_stream=30 \
    --network "$NAT-out" "$NAT_IMAGE" sleep infinity >/dev/null && docker network connect "$2" "$1" || return 1
  ip="$(nat_ip "$1" "$NAT-out")"
  outer="$(docker exec "$1" ip -o -4 addr show | awk -v ip="$ip" 'index($4, ip "/") == 1 { print $2 }')"
  [[ -n "$outer" ]] || return 1
  docker exec "$1" sh -ec "
    iptables -P FORWARD DROP
    iptables -A FORWARD ! -i $outer -j ACCEPT
    iptables -A FORWARD -i $outer -m conntrack --ctstate ESTABLISHED,RELATED -j ACCEPT
    iptables -A INPUT -i $outer -p udp -j DROP
    iptables -t nat -A POSTROUTING -o $outer -j MASQUERADE"
}

client_up() {  # <name> <inner network> <its router>
  linux_run -d --name "$NAT-$1" --network "$2" --add-host "$TURN_NAME:$SERVER_IP" --add-host "$PBX_NAME:$PBX_IP" \
    "$LINUX_IMAGE" sleep infinity >/dev/null || return 1
  docker run --rm --init --cap-add NET_ADMIN --network "container:$NAT-$1" "$NAT_IMAGE" \
    ip route replace default via "$(nat_ip "$3" "$2")"
}

routers_rig_down() {
  local name names=()
  for name in client other router router2 server proxy pbx capture capture2 capture3 capture4; do names+=("$NAT-$name"); done
  docker rm -f -v "${names[@]}" >/dev/null 2>&1 || true
  docker network rm "$NAT-in" "$NAT-in2" "$NAT-out" >/dev/null 2>&1 || true
  rm -rf ".logs/nat/tls-$NAT"
}
