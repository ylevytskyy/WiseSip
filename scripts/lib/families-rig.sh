# shellcheck shell=bash
# Calls over IPv4 and IPv6, in Docker, with a PBX of this run's own. Sourced after scripts/lib/nat-rig.sh,
# scripts/lib/ice-rig.sh and scripts/lib/routers-rig.sh, whose names, images and extensions it uses.
#
# dual  The client and the PBX are on one network, with an address of each family.
# six   The client's network has IPv6 only, and the PBX's has IPv4 only. A gateway between them translates (NAT64), and is
#       the DNS server of the client's network. The TURN server is on both.
# four  The client's network has IPv4 only. The PBX is on it for SIP, and on one with IPv6 only. The TURN server is on both. A
#       second one has `--external-ip`, with which coturn refuses to give an address of each family.
NAT64_IMAGE=wisesip-nat64:latest
NAT64_PREFIX=2001:db8:64::

six_ip() {  # <container> <network>: its IPv6 address there
  docker inspect -f "{{(index .NetworkSettings.Networks \"$2\").GlobalIPv6Address}}" "$1"
}

dual_rig_up() {
  docker image inspect "$PBX_IMAGE" >/dev/null || return 1
  docker build --quiet -t "$NAT_IMAGE" docker/nat >/dev/null || return 1
  docker network create --ipv6 "$NAT-in" >/dev/null || return 1
  turn_certificates || return 1
  pbx_create "$NAT-in" "$TURN_TLS" both && docker start "$NAT-pbx" >/dev/null || return 1
  linux_run -d --name "$NAT-client" --network "$NAT-in" "$LINUX_IMAGE" sleep infinity >/dev/null || return 1
  PBX_IP="$(nat_ip "$NAT-pbx" "$NAT-in")"
  PBX_SIX="$(six_ip "$NAT-pbx" "$NAT-in")"
  CLIENT_IP="$(nat_ip "$NAT-client" "$NAT-in"),$(six_ip "$NAT-client" "$NAT-in")"
  [[ -n "$PBX_IP" && -n "$PBX_SIX" && "$CLIENT_IP" == ?*,?* ]] || return 1
  docker exec --user 0 "$NAT-client" sh -c "echo '$PBX_IP $PBX_NAME' >>/etc/hosts" || return 1
  pbx_ready
}

# family_cut <4|6> on|off [<side>...]: no UDP of that family but SIP gets to the client or to the PBX, or to that side alone.
# Dropped on arrival, as in `ice_block`.
family_cut() {
  local flag=-I tables=iptables side sides=("${@:3}")
  [[ "$2" == on ]] || flag=-D
  [[ "$1" == 4 ]] || tables=ip6tables
  (( ${#sides[@]} )) || sides=(client pbx)
  for side in "${sides[@]}"; do
    docker run --rm --init --cap-add NET_ADMIN --network "container:$NAT-$side" "$NAT_IMAGE" \
      "$tables" $flag INPUT -p udp -m multiport ! --ports 5070 -j DROP || return 1
  done
}

# turn_on_both <name> [<option of coturn>]...: a TURN server on both networks.
turn_on_both() {
  docker create --rm --name "$NAT-$1" --network "$NAT-out" "$COTURN_IMAGE" \
    -n --lt-cred-mech -r example.org -u "$TURN_USER:$TURN_PASSWORD" --min-port=49160 --max-port=49260 --listening-port=3478 \
    --no-tls -v --log-file=stdout "${@:2}" >/dev/null \
    && docker network connect "$NAT-in" "$NAT-$1" && docker start "$NAT-$1" >/dev/null
}

# WISESIP_NAT_BREAK=refusing: the first TURN server refuses to give an address of each family too.
four_rig_up() {
  # Its own address of IPv4, which the image's entry point fills in.
  local refusing=("--external-ip=\$(hostname -i | tr ' ' '\n' | grep -m 1 -F .)")
  local first=()
  docker image inspect "$PBX_IMAGE" >/dev/null || return 1
  docker build --quiet -t "$NAT_IMAGE" docker/nat >/dev/null || return 1
  # Docker's own choice is a private one (fd00::/8), and coturn relays to none of those.
  docker network create --ipv6 --ipv4=false --subnet "$(printf '2001:db8:%x::/64' $(( 256 + $$ % 65000 )))" "$NAT-in" >/dev/null \
    && docker network create "$NAT-out" >/dev/null || return 1
  turn_certificates || return 1
  pbx_create "$NAT-out" "$TURN_TLS" both && docker network connect "$NAT-in" "$NAT-pbx" && docker start "$NAT-pbx" >/dev/null || return 1
  [[ "${WISESIP_NAT_BREAK:-}" != refusing ]] || first=("${refusing[@]}")
  turn_on_both server ${first[@]+"${first[@]}"} && turn_on_both server2 "${refusing[@]}" || return 1
  linux_run -d --name "$NAT-client" --network "$NAT-out" "$LINUX_IMAGE" sleep infinity >/dev/null || return 1
  PBX_IP="$(nat_ip "$NAT-pbx" "$NAT-out")"
  PBX_SIX="$(six_ip "$NAT-pbx" "$NAT-in")"
  SERVER_IP="$(nat_ip "$NAT-server" "$NAT-out")"
  SERVER_SIX="$(six_ip "$NAT-server" "$NAT-in")"
  SERVER2_IP="$(nat_ip "$NAT-server2" "$NAT-out")"
  CLIENT_IP="$(nat_ip "$NAT-client" "$NAT-out")"
  [[ -n "$PBX_IP" && -n "$PBX_SIX" && -n "$SERVER_IP" && -n "$SERVER_SIX" && -n "$SERVER2_IP" && -n "$CLIENT_IP" ]] || return 1
  pbx_ready
}

# WISESIP_NAT_BREAK=client-ipv4: the client gets an IPv4 address after all.
six_rig_up() {
  docker image inspect "$PBX_IMAGE" >/dev/null || return 1
  docker build --quiet -t "$NAT_IMAGE" docker/nat >/dev/null || return 1
  docker build --quiet -t "$NAT64_IMAGE" docker/nat64 >/dev/null || return 1
  docker network create --ipv6 --ipv4=false "$NAT-in" >/dev/null && docker network create "$NAT-out" >/dev/null || return 1
  turn_certificates || return 1
  pbx_create "$NAT-out" "$TURN_TLS" && docker start "$NAT-pbx" >/dev/null || return 1
  turn_on_both server || return 1
  docker run -d --rm --init --name "$NAT-router" --cap-add NET_ADMIN --device /dev/net/tun --sysctl net.ipv4.ip_forward=1 \
    --sysctl net.ipv6.conf.all.forwarding=1 --network "$NAT-out" "$NAT64_IMAGE" sleep infinity >/dev/null \
    && docker network connect "$NAT-in" "$NAT-router" || return 1
  linux_run -d --name "$NAT-client" --network "$NAT-in" "$LINUX_IMAGE" sleep infinity >/dev/null || return 1
  PBX_IP="$(nat_ip "$NAT-pbx" "$NAT-out")"
  SERVER_IP="$(nat_ip "$NAT-server" "$NAT-out")"
  SERVER_SIX="$(six_ip "$NAT-server" "$NAT-in")"
  CLIENT_IP="$(six_ip "$NAT-client" "$NAT-in")"
  ROUTER_IN="$(six_ip "$NAT-router" "$NAT-in")"
  ROUTER_OUT="$(nat_ip "$NAT-router" "$NAT-out")"
  [[ -n "$PBX_IP" && -n "$SERVER_IP" && -n "$SERVER_SIX" && -n "$CLIENT_IP" && -n "$ROUTER_IN" && -n "$ROUTER_OUT" ]] || return 1
  nat64_up || return 1
  # Before what Docker would set again.
  [[ "${WISESIP_NAT_BREAK:-}" != client-ipv4 ]] || docker network connect "$NAT-out" "$NAT-client" || return 1
  nat_tool -- ip -6 route replace default via "$ROUTER_IN" || return 1
  # Not Docker's own DNS server, which the client would reach over IPv4.
  docker exec --user 0 "$NAT-client" sh -c "echo 'nameserver $ROUTER_IN' >/etc/resolv.conf" || return 1
  pbx_ready
}

nat64_up() {
  docker exec "$NAT-router" sh -ec "
    mkdir -p /run/tayga
    printf '%s\n' 'tun-device nat64' 'ipv4-addr 192.168.255.1' 'prefix $NAT64_PREFIX/96' 'dynamic-pool 192.168.255.0/24' \
      'data-dir /run/tayga' >/etc/tayga.conf
    tayga --mktun
    ip link set nat64 up
    ip addr add 192.168.255.254/32 dev nat64
    ip route add 192.168.255.0/24 dev nat64
    ip -6 route add $NAT64_PREFIX/96 dev nat64
    iptables -t nat -A POSTROUTING -s 192.168.255.0/24 -j MASQUERADE
    tayga"
}

# nat64_for <sip|all>: what the network has for its phones. With `sip` it translates SIP to the PBX and nothing else, and the
# DNS does not say that there is a NAT64: as if only the PBX had an address of each family.
nat64_for() {
  local known="192.0.0.170,${NAT64_PREFIX}192.0.0.170"
  [[ "$1" == all ]] || known=192.0.0.170
  docker exec "$NAT-router" sh -ec "
    ip6tables -F FORWARD
    [ $1 = all ] || ip6tables -A FORWARD -o nat64 -p udp ! --dport 5070 -j DROP
    # Not root any more, it leaves its file there when it ends.
    if [ -f /run/dns.pid ]; then
      dns=\$(cat /run/dns.pid) ticks=0
      kill \$dns
      while kill -0 \$dns 2>/dev/null; do
        [ \$ticks -lt 50 ] || exit 1
        ticks=\$((ticks + 1))
        sleep 0.1
      done
      rm /run/dns.pid
    fi
    dnsmasq --no-resolv --no-hosts --pid-file=/run/dns.pid --log-queries --log-facility=/run/dns.log \
      --host-record=ipv4only.arpa,$known --host-record=$PBX_NAME,$PBX_IP,$NAT64_PREFIX$PBX_IP \
      --host-record=$TURN_NAME,$SERVER_IP,$SERVER_SIX"
}

# families <container>: the families of its addresses, and the addresses themselves, but for those of its own loopback.
families() {
  local all
  all="$(docker run --rm --init --network "container:$NAT-$1" "$NAT_IMAGE" ip -o addr show \
    | awk '$2 != "lo" && $4 !~ /^fe80:/ { print $3, $4 }')" || return 1
  printf '%s:' "$(awk '{ print $1 }' <<<"$all" | sort -u | paste -sd+ -)"
  awk '{ printf " %s", $2 } END { print "" }' <<<"$all"
}

families_rig_down() {
  local name names=()
  for name in client router server server2 pbx capture capture2; do names+=("$NAT-$name"); done
  docker rm -f -v "${names[@]}" >/dev/null 2>&1 || true
  docker network rm "$NAT-in" "$NAT-out" >/dev/null 2>&1 || true
  rm -rf ".logs/nat/tls-$NAT"
}
