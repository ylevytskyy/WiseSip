# shellcheck shell=bash
# Which published UDP ports of the PBX have no listener on the host (B28).
# Docker Desktop on macOS forwards each published port through a socket of its own on the Mac; when it fails
# to open one, `docker port` still lists the port and every packet sent to it is lost.
# Sourced by scripts/verify-sdks.sh; tested by scripts/tests/pbx-ports.sh.

# published_udp_ports: reads `docker port <container>` on stdin ("10100/udp -> 0.0.0.0:10100"), prints the host's
# side of its UDP ports ascending, once each.
published_udp_ports() {
  awk '$1 ~ /\/udp$/ { n = split($NF, part, ":"); print part[n] }' | sort -n -u | paste -s -d ' ' -
}

# missing_ports "<port ...>": reads `lsof -nP -iUDP` on stdin, prints the given ports no socket listens on,
# ascending, once each. A port counts as held when a line's local address (the NAME column before any "->") is a
# socket bound to every address, as Docker Desktop's listener is: "*:<port>", "0.0.0.0:<port>" or "[::]:<port>".
missing_ports() {
  local wanted="$1"
  awk -v wanted="$wanted" '
    {
      name = $NF; sub(/->.*/, "", name)
      port = name; sub(/.*:/, "", port)
      host = substr(name, 1, length(name) - length(port) - 1)
      if (host == "*" || host == "0.0.0.0" || host == "[::]") held[port] = 1
    }
    END {
      count = split(wanted, w, " ")
      for (i = 1; i <= count; i++) if (!(w[i] in held)) print w[i]
    }' | sort -n -u | paste -s -d ' ' -
}
