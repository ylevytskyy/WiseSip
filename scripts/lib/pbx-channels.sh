# shellcheck shell=bash
# Calls left on the test PBX (T40). Each one holds RTP ports of the PBX's pool of 100 (docker/asterisk/config/rtp.conf), and a
# peer that is killed instead of hanging up leaves its call there for good. With the pool used up the PBX refuses a new call's
# media ("couldn't allocate a port for RTP"), and the gate fails at random. Sourced; no side effects.

# pbx_active_channels <container>: the number of channels the PBX holds; 0 when it cannot be asked.
pbx_active_channels() {
  local out n
  out="$(docker exec "$1" asterisk -rx 'core show channels count' 2>/dev/null || true)"
  n="$(sed -n 's/^\([0-9][0-9]*\) active channel.*/\1/p' <<<"$out" | head -n 1)"
  echo "${n:-0}"
}

# pbx_hang_up_channels <container> [seconds]: asks the PBX to hang up each channel and waits (default 30 s) until none is left.
# Exit 1 when some remain. The PBX ends them slowly, so the count is polled. Each channel is named: `channel request hangup all`
# left the channels that were hours old in place when tried on the PBX (Asterisk 22.9).
pbx_hang_up_channels() {
  local container="$1" deadline=$((SECONDS + ${2:-30})) pids=() name
  [[ "$(pbx_active_channels "$container")" != 0 ]] || return 0
  # Each request runs in the background: on a wedged channel the PBX's CLI does not answer for minutes (seen: 10 min).
  for name in $(docker exec "$container" asterisk -rx 'core show channels concise' 2>/dev/null | cut -d'!' -f1 | grep '^PJSIP/' || true); do
    docker exec "$container" asterisk -rx "channel request hangup $name" >/dev/null 2>&1 &
    pids+=("$!")
  done
  while [[ "$(pbx_active_channels "$container")" != 0 ]]; do
    if (( SECONDS >= deadline )); then
      kill ${pids[@]+"${pids[@]}"} 2>/dev/null || true
      return 1
    fi
    sleep 1
  done
}

# pbx_require_no_channels <container>: exit 1, with the count and the command that clears them, when the PBX holds channels.
pbx_require_no_channels() {
  local n
  n="$(pbx_active_channels "$1")"
  [[ "$n" == 0 ]] && return 0
  echo "the PBX still holds $n active channel(s) from an earlier run; they use up its RTP ports (hang them up: source scripts/lib/pbx-channels.sh; pbx_hang_up_channels $1 120; if the PBX cannot end them: docker restart $1)" >&2
  return 1
}
