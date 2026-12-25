# shellcheck shell=bash
# A client behind a NAT, in Docker: an inner and an outer network with a masquerading router between them, a STUN
# server and a stranger outside. Sourced, after scripts/lib/linux-cli.sh.
#
# The router does what a home router does: it gives what comes from inside its own outer address, and lets in only what
# belongs to a flow that began inside. The inner network is an ordinary one: with `--internal`, Docker drops what the
# router sends back in. Every name carries this run's process id, so runs do not meet, and only our own are removed.
NAT_IMAGE=wisesip-nat:latest
COTURN_IMAGE="${WISESIP_COTURN_IMAGE:-coturn/coturn:4.18.0}"
NAT="wisesip-nat-$$"

nat_ip() {  # <container> <network>: its IPv4 address there
  docker inspect -f "{{(index .NetworkSettings.Networks \"$2\").IPAddress}}" "$1"
}

nat_tool() {  # <docker run option>... -- <command>...: in the client's own network, with the tools its image lacks
  local options=()
  while [[ "$1" != -- ]]; do options+=("$1"); shift; done
  shift
  docker run --rm --init --cap-add NET_ADMIN --network "container:$NAT-client" ${options[@]+"${options[@]}"} "$NAT_IMAGE" "$@"
}

# WISESIP_NAT_BREAK, to prove that the checks can fail: `client-outside` puts the client on the outer network,
# `open-router` lets the router pass everything in.
nat_rig_up() {
  local break="${WISESIP_NAT_BREAK:-}" inner outer policy=DROP
  docker build --quiet -t "$NAT_IMAGE" docker/nat >/dev/null || return 1
  docker network create "$NAT-in" >/dev/null && docker network create "$NAT-out" >/dev/null || return 1
  docker run -d --rm --init --name "$NAT-router" --cap-add NET_ADMIN --sysctl net.ipv4.ip_forward=1 \
    --network "$NAT-out" "$NAT_IMAGE" sleep infinity >/dev/null \
    && docker network connect "$NAT-in" "$NAT-router" || return 1
  docker run -d --rm --init --name "$NAT-stranger" --cap-add NET_ADMIN --network "$NAT-out" "$NAT_IMAGE" \
    sleep infinity >/dev/null || return 1
  docker run -d --rm --name "$NAT-server" --network "$NAT-out" "$COTURN_IMAGE" \
    -n --stun-only --listening-port=3478 --no-tls --log-file=stdout >/dev/null || return 1
  inner="$NAT-in"
  [[ "$break" != client-outside ]] || inner="$NAT-out"
  linux_run -d --name "$NAT-client" --network "$inner" "$LINUX_IMAGE" sleep infinity >/dev/null || return 1

  ROUTER_OUT="$(nat_ip "$NAT-router" "$NAT-out")"
  ROUTER_IN="$(nat_ip "$NAT-router" "$NAT-in")"
  SERVER_IP="$(nat_ip "$NAT-server" "$NAT-out")"
  STRANGER_IP="$(nat_ip "$NAT-stranger" "$NAT-out")"
  CLIENT_IP="$(nat_ip "$NAT-client" "$inner")"
  outer="$(docker exec "$NAT-router" ip -o -4 addr show | awk -v ip="$ROUTER_OUT" 'index($4, ip "/") == 1 { print $2 }')"
  [[ -n "$outer" && -n "$ROUTER_IN" && -n "$SERVER_IP" && -n "$STRANGER_IP" && -n "$CLIENT_IP" ]] || return 1
  [[ "$break" != open-router ]] || policy=ACCEPT
  docker exec "$NAT-router" sh -ec "
    iptables -P FORWARD $policy
    iptables -A FORWARD -s $STRANGER_IP
    iptables -A FORWARD ! -i $outer -j ACCEPT
    iptables -A FORWARD -i $outer -m conntrack --ctstate ESTABLISHED,RELATED -j ACCEPT
    iptables -t nat -A POSTROUTING -o $outer -j MASQUERADE" || return 1
  [[ "$break" == client-outside ]] || nat_tool -- ip route replace default via "$ROUTER_IN"
}

# How many of the stranger's packets reached the router to be passed on (its first rule only counts them).
nat_stranger_packets() {
  docker exec "$NAT-router" iptables -nvxL FORWARD 1 | awk '{ print $1 }'
}

nat_rig_down() {
  # -v: coturn's image declares a volume.
  docker rm -f -v "$NAT-client" "$NAT-server" "$NAT-stranger" "$NAT-router" "$NAT-capture" >/dev/null 2>&1 || true
  docker network rm "$NAT-in" "$NAT-out" >/dev/null 2>&1 || true
}
