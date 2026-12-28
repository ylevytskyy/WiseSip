# The gateway of an IPv6-only network (scripts/lib/families-rig.sh): NAT64 with TAYGA, and the DNS that goes with it.
FROM debian:trixie-slim

RUN apt-get update -qq \
    && apt-get install -y -qq --no-install-recommends dnsmasq-base iproute2 iptables tayga >/dev/null \
    && rm -rf /var/lib/apt/lists/*
