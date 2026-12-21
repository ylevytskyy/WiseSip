#!/usr/bin/env bash
# The macOS demo ends its call and exits on SIGTERM (T40). With a call on screen it used to stay alive (NSApp.terminate(nil)
# does nothing under the call's sheet), so a script had to SIGKILL it and the call stayed at the PBX, where it holds RTP ports
# and, left long enough, wedges the PBX. Needs the PBX (scripts/run-pbx.sh) with the account 1063.
# Usage: scripts/tests/demo-sigterm.sh <WiseSipDemo.app>. Exit 0: it exited within 5 s and no call is left; 1: not.
set -euo pipefail

app="${1:?usage: demo-sigterm.sh <WiseSipDemo.app>}"
container="${PBX_CONTAINER:-wisesip-asterisk}"
host="${WISESIP_PBX_HOST:-127.0.0.1}"
log="$(mktemp)"
pid=""
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/pbx-channels.sh"
# Whatever the outcome, the test leaves no call and no contact of 1063 at the PBX (a failed run is the case that leaves them).
cleanup() {
  [[ -z "$pid" ]] || kill -9 "$pid" 2>/dev/null || true
  pbx_hang_up_channels "$container" || true
  docker exec "$container" asterisk -rx 'database deltree registrar/contact' >/dev/null 2>&1 || true
  rm -f "$log"
}
trap cleanup EXIT

# pbx_active_channels answers 0 when the PBX cannot be asked; the test must not pass on that.
docker exec "$container" asterisk -rx 'core show channels count' >/dev/null 2>&1 \
  || { echo "FAIL: cannot ask $container (docker exec asterisk -rx failed)" >&2; exit 1; }
pbx_require_no_channels "$container"

# A call to the echo (9001): decoded pictures prove it is on screen.
"$app/Contents/MacOS/WiseSipDemo" --user 1063 --password test1063 --server "$host" --port 5070 --synthetic --auto-register \
  --auto-call 9001 --log "$log" >/dev/null 2>&1 &
pid=$!
for _ in $(seq 1 60); do grep -q 'DEMO_CALL ' "$log" && break; sleep 0.5; done
grep -q 'DEMO_CALL ' "$log" || { echo "FAIL: the call never became active (log: $(tail -n 3 "$log" | tr '\n' '|'))" >&2; exit 1; }
sleep 3

kill -TERM "$pid"
for _ in $(seq 1 50); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
if kill -0 "$pid" 2>/dev/null; then
  echo "FAIL: the demo was still running 5 s after SIGTERM" >&2
  exit 1
fi
pid=""
for _ in $(seq 1 30); do [[ "$(pbx_active_channels "$container")" == 0 ]] && break; sleep 0.1; done
n="$(pbx_active_channels "$container")"
if [[ "$n" != 0 ]]; then
  echo "FAIL: the demo exited but $n channel(s) stay at the PBX (no BYE)" >&2
  exit 1
fi
echo "PASS: the demo exited on SIGTERM and left no call"
