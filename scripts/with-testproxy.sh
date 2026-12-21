#!/usr/bin/env bash
# Usage: scripts/with-testproxy.sh <command...>
# Builds and starts wisesip-testproxy on a free port, exports WISESIP_TEST_SERVER, WISESIP_TEST_SERVER_KIND and
# WISESIP_TEST_USERS, runs the command, stops the proxy and exits with the command's code.
# shellcheck disable=SC2329  # run_logged is called by the stages, cleanup by the trap
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
[[ $# -gt 0 ]] || { echo "usage: scripts/with-testproxy.sh <command...>" >&2; exit 2; }

mkdir -p .logs
cargo build -p wisesip-testproxy --release >.logs/with-testproxy-build.log 2>&1 \
  || { echo "with-testproxy: cargo build failed (log: .logs/with-testproxy-build.log)" >&2; exit 2; }

out="$(mktemp "$ROOT_DIR/.logs/with-testproxy.XXXXXX")"
proxy_pid=""
cleanup() {
  if [[ -n "$proxy_pid" ]]; then
    kill "$proxy_pid" >/dev/null 2>&1 || true
    wait "$proxy_pid" >/dev/null 2>&1 || true
  fi
  rm -f "$out"
}
trap cleanup EXIT

target/release/wisesip-testproxy --port 0 >"$out" 2>&1 &
proxy_pid=$!

port=""
for _ in $(seq 1 100); do
  port="$(sed -n 's/^LISTENING \([0-9][0-9]*\).*/\1/p' "$out" | head -n 1)"
  [[ -n "$port" ]] && break
  kill -0 "$proxy_pid" >/dev/null 2>&1 || break
  sleep 0.1
done
[[ -n "$port" ]] || { echo "with-testproxy: the proxy did not report a port: $(cat "$out")" >&2; exit 2; }

export WISESIP_TEST_SERVER="127.0.0.1:$port"
export WISESIP_TEST_SERVER_KIND=testproxy
export WISESIP_TEST_USERS=2001:x,2002:x,2003:x,2004:x
rc=0
"$@" || rc=$?
exit "$rc"
