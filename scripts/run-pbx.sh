#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

echo "==> Detecting host network IP for NAT traversal..."
HOST_IP="$(ipconfig getifaddr en0 2>/dev/null || ipconfig getifaddr en1 2>/dev/null || ipconfig getifaddr en15 2>/dev/null || hostname -I 2>/dev/null | awk '{print $1}' || true)"
if [[ -z "$HOST_IP" ]]; then
  HOST_IP="127.0.0.1"
  echo "    Warning: Could not detect LAN IP on en0/en1. Defaulting to $HOST_IP"
else
  echo "    Detected LAN IP: $HOST_IP"
fi

export EXTERNAL_IP="$HOST_IP"

echo "==> Starting Asterisk PBX container (docker compose up -d --build)..."
docker compose up -d --build

echo "==> Waiting for Asterisk PBX healthcheck..."
HEALTHY=0
for _ in {1..60}; do
  STATUS="$(docker inspect --format='{{json .State.Health.Status}}' wisesip-asterisk 2>/dev/null || echo '"starting"')"
  if [[ "$STATUS" == '"healthy"' ]]; then
    echo "    Asterisk PBX is healthy and ready!"
    HEALTHY=1
    break
  fi
  sleep 1
done
if [[ "$HEALTHY" -ne 1 ]]; then
  echo "wisesip-asterisk did not become healthy; see: docker logs wisesip-asterisk" >&2
  exit 1
fi

# docker compose recreates the container when EXTERNAL_IP changed; confirm that the running one carries it
# (scripts/verify-mvp.sh refuses a PBX whose address differs from the host's).
RUNNING_IP="$(docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' wisesip-asterisk | sed -n 's/^EXTERNAL_IP=//p')"
if [[ "$RUNNING_IP" != "$HOST_IP" ]]; then
  echo "wisesip-asterisk runs with EXTERNAL_IP=${RUNNING_IP:-unset}, expected $HOST_IP" >&2
  exit 1
fi

echo ""
echo "WiseSip test PBX (wisesip-asterisk) is running."
echo "  Host LAN IP (EXTERNAL_IP): $HOST_IP"
echo "  SIP UDP/TCP:               5070"
echo "  SIP TLS:                   5071 (CA: docker/asterisk/tls/ca.pem)"
echo "  RTP:                       10100-10199/udp"
echo "  Extensions:                1001-1005, and the gate accounts 1011-1174 (scripts/verify-sdks.sh, scripts/verify-multi-account.sh, the device and macOS gates); password test<ext>"
echo "  Logs:                      docker logs -f wisesip-asterisk"
echo "  Stop:                      docker compose down"
