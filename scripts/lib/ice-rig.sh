# shellcheck shell=bash
# ICE calls in Docker: a PBX of this run's own, made from the test PBX's image, and two clients, all three on the same
# two networks. Sourced after scripts/lib/nat-rig.sh, whose names and image it uses.
#
# Clients find the PBX on the first network, and so that address is the one in its SDP. While `ice_block` is on, no
# media gets through there: a call has sound only over the second candidate, the PBX's address on the other network.
PBX_IMAGE="${WISESIP_PBX_IMAGE:-wisesip-asterisk:latest}"

# pbx_create <network> [<ca.crt, server.crt and server.key for SIP over TLS>] [both]: the PBX, not started yet. With `both` it
# takes SIP over IPv6 too, and 1253 and 1281 to 1290 have media of both families. PBX_OPTIONS: more options for its container.
pbx_create() {
  local name conf
  conf="$(mktemp -d)"
  cp docker/asterisk/config/pjsip.conf "$conf/"
  for name in 1251:yes 1252:no; do
    ice_endpoint "${name%:*}" "${name#*:}" >>"$conf/pjsip.conf"
  done
  for name in 1261:dtls 1262:dtls 1263:sdes 1264:sdes; do
    secure_endpoint "${name%:*}" "${name#*:}" >>"$conf/pjsip.conf"
  done
  for name in {1..10}; do
    secure_endpoint "$(( 1270 + name ))" none >>"$conf/pjsip.conf"
    secure_endpoint "$(( 1280 + name ))" dtls >>"$conf/pjsip.conf"
  done
  if [[ "${3:-}" == both ]]; then
    ice_endpoint 1253 yes | awk '{ print } /^type=endpoint$/ { print "rtp_ipv6=yes" }' >>"$conf/pjsip.conf"
    awk '{ print } /^\[128[0-9]*\]$/ { ours = 1 } ours && /^type=endpoint$/ { print "rtp_ipv6=yes" } /^$/ { ours = 0 }' \
      "$conf/pjsip.conf" >"$conf/six" && mv "$conf/six" "$conf/pjsip.conf"
    printf '\n[transport-udp6]\ntype=transport\nprotocol=udp\nbind=[::]:5070\n' >>"$conf/pjsip.conf"
  fi
  if [[ -n "${2:-}" ]]; then
    mkdir "$conf/tls"
    cp "$2/ca.crt" "$conf/tls/ca.pem"
    cp "$2/server.crt" "$2/server.key" "$conf/tls/"
    cat "$2/server.crt" "$2/server.key" >"$conf/tls/server.pem"
  fi
  printf '[general]\n[logfiles]\nconsole => notice,warning,error,debug,verbose\n' >"$conf/logger.conf"
  docker create --name "$NAT-pbx" --network "$1" ${PBX_OPTIONS[@]+"${PBX_OPTIONS[@]}"} "$PBX_IMAGE" >/dev/null \
    && docker cp -q "$conf/pjsip.conf" "$NAT-pbx:/etc/asterisk/" \
    && docker cp -q "$conf/logger.conf" "$NAT-pbx:/etc/asterisk/" || return 1
  [[ ! -d "$conf/tls" ]] || docker cp -q "$conf/tls" "$NAT-pbx:/etc/asterisk/" || return 1
  rm -rf "$conf"
}

pbx_ready() {
  for _ in $(seq 60); do
    if docker exec "$NAT-pbx" asterisk -rx 'pjsip show endpoint 1252' 2>/dev/null | grep -q 'Endpoint: *1252'; then
      docker exec "$NAT-pbx" asterisk -rx 'core set debug 5 res_rtp_asterisk.so' && return 0
    fi
    sleep 0.5
  done
  return 1
}

ice_rig_up() {
  local name
  docker image inspect "$PBX_IMAGE" >/dev/null || return 1
  docker build --quiet -t "$NAT_IMAGE" docker/nat >/dev/null || return 1
  docker network create "$NAT-in" >/dev/null && docker network create "$NAT-out" >/dev/null || return 1
  pbx_create "$NAT-in" && docker network connect "$NAT-out" "$NAT-pbx" && docker start "$NAT-pbx" >/dev/null || return 1
  for name in client other; do
    linux_run -d --name "$NAT-$name" --network "$NAT-in" "$LINUX_IMAGE" sleep infinity >/dev/null \
      && docker network connect "$NAT-out" "$NAT-$name" || return 1
  done
  PBX_IP="$(nat_ip "$NAT-pbx" "$NAT-in")"
  PBX_SECOND="$(nat_ip "$NAT-pbx" "$NAT-out")"
  CLIENT_IP="$(nat_ip "$NAT-client" "$NAT-in")"
  OTHER_IP="$(nat_ip "$NAT-other" "$NAT-in")"
  [[ -n "$PBX_IP" && -n "$PBX_SECOND" && -n "$CLIENT_IP" && -n "$OTHER_IP" ]] || return 1
  pbx_ready
}

ice_endpoint() {  # <user> <rtcp_mux yes|no>: rtp_symmetric is off, so that the PBX does not follow our packets by itself
  cat <<X

[$1]
type=endpoint
context=default
disallow=all
allow=ulaw
auth=$1-auth
aors=$1
ice_support=yes
rtcp_mux=$2
direct_media=no
rtp_symmetric=no
[$1-auth]
type=auth
auth_type=userpass
username=$1
password=test$1
[$1]
type=aor
max_contacts=5
X
}

# An account with video and keys, for a client behind a router: the PBX calls it by the connection it registered over.
# WISESIP_NAT_BREAK=plain: without the keys.
secure_endpoint() {  # <user> <dtls|sdes|none>
  ice_endpoint "$1" yes | sed 's/^allow=ulaw$/allow=ulaw,h264/' | awk -v keys="$2" -v plain="${WISESIP_NAT_BREAK:-}" '
    { print }
    /^type=endpoint$/ {
      print "max_audio_streams=1\nmax_video_streams=1\nforce_rport=yes\nrewrite_contact=yes"
      if (plain == "plain" || keys == "none") next
      print "media_encryption=" keys
      if (keys == "dtls") print "dtls_verify=fingerprint\ndtls_cert_file=/etc/asterisk/keys/asterisk.pem\ndtls_setup=actpass"
    }
    /^type=aor$/ { print "remove_existing=yes" }'
}

# Drop all UDP but SIP to and from the PBX's first address, each on arrival, so that the client's capture still shows it.
# Dropped where it is sent, Asterisk would get an error for it, and gives a call no sound then if that address is the
# second of its candidates; which one is first differs from one start to the next.
ice_block() {  # on|off
  local flag=-I
  [[ "$1" == on ]] || flag=-D
  docker run --rm --init --cap-add NET_ADMIN --network "container:$NAT-pbx" "$NAT_IMAGE" \
    iptables $flag INPUT -d "$PBX_IP" -p udp ! --dport 5070 -j DROP \
    && nat_tool -- iptables $flag INPUT -s "$PBX_IP" -p udp ! --sport 5070 -j DROP
}

ice_rig_down() {
  docker rm -f -v "$NAT-client" "$NAT-other" "$NAT-pbx" "$NAT-capture" >/dev/null 2>&1 || true
  docker network rm "$NAT-in" "$NAT-out" >/dev/null 2>&1 || true
}
