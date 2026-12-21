#!/usr/bin/env bash
# Tests of scripts/lib/pbx-ports.sh (B28): which published UDP ports of the PBX have no listener on the host.
# Usage: scripts/tests/pbx-ports.sh. Exit 0: all pass; 1: a test failed.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck disable=SC1091  # sourced by path at run time
source "$ROOT_DIR/scripts/lib/pbx-ports.sh"

failed=0
check() {  # <name> <expected> <actual>
  if [[ "$2" == "$3" ]]; then
    echo "ok   $1"
  else
    echo "FAIL $1: expected '$2', got '$3'"
    failed=1
  fi
}

# Lines as `lsof -nP -iUDP` prints them on macOS.
LSOF_ALL='COMMAND     PID USER   FD   TYPE             DEVICE SIZE/OFF NODE NAME
com.docke 34983 user  161u  IPv6 0xc4a4db0339d8f0cb      0t0  UDP *:10140
com.docke 34983 user  162u  IPv6 0xc4a4db0339d8f0cc      0t0  UDP *:10141
com.docke 34983 user  163u  IPv6 0xc4a4db0339d8f0cd      0t0  UDP *:10142
com.docke 34983 user  164u  IPv6 0xc4a4db0339d8f0ce      0t0  UDP *:5070'

check "every published port held: nothing missing" "" \
  "$(missing_ports "5070 10140 10141 10142" <<<"$LSOF_ALL")"

check "a published port without a listener is named" "10141" \
  "$(missing_ports "10140 10141 10142" <<<"$(grep -v ':10141$' <<<"$LSOF_ALL")")"

check "several missing ports are named in ascending order, once each" "10128 10176 10188" \
  "$(missing_ports "10188 10140 10176 10128 10176" <<<"$LSOF_ALL")"

check "a port held only as the remote end of a socket does not count" "10150" \
  "$(missing_ports "10150" <<<'com.docke 1 user 3u IPv4 0x1 0t0 UDP 127.0.0.1:50000->127.0.0.1:10150')"

check "a held port that is a prefix of a published one does not count" "10101" \
  "$(missing_ports "10101" <<<'com.docke 1 user 3u IPv4 0x1 0t0 UDP *:1010')"

check "no lsof output: every published port is missing" "10100 10101" \
  "$(missing_ports "10100 10101" </dev/null)"

check "a socket bound to a loopback address only does not count (Docker's listener binds every address)" "10128 10140" \
  "$(missing_ports "10128 10140" <<<'foo 1 user 3u IPv6 0x1 0t0 UDP [::1]:10128
foo 1 user 4u IPv4 0x2 0t0 UDP 127.0.0.1:10140')"

check "listeners on 0.0.0.0 and [::] count" "" \
  "$(missing_ports "10150 10151" <<<'com.docke 1 user 3u IPv4 0x1 0t0 UDP 0.0.0.0:10150
com.docke 1 user 4u IPv6 0x2 0t0 UDP [::]:10151')"

check "the published UDP ports are read from docker port's lines, TCP and duplicates left out" "5070 10100 10101" \
  "$(published_udp_ports <<<'5070/udp -> 0.0.0.0:5070
5070/udp -> [::]:5070
5070/tcp -> 0.0.0.0:5070
10101/udp -> 0.0.0.0:10101
10100/udp -> [::]:10100')"

check "the host's port is read, not the container's" "20100 20101" \
  "$(published_udp_ports <<<'10100/udp -> 0.0.0.0:20100
10101/udp -> [::]:20101')"

exit "$failed"
