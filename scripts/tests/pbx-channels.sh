#!/usr/bin/env bash
# Tests of scripts/lib/pbx-channels.sh and of the iOS stage's use of it (T40): calls left on the PBX hold its 100 RTP ports,
# and a PBX that has none free refuses the next call's media. Docker is a stub that keeps the channel count in a file.
# Usage: scripts/tests/pbx-channels.sh. Exit 0: all pass; 1: a test failed.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/bin"

# The stub: `docker exec <container> asterisk -rx <command>`. State in $WORK: channels (count), clears (polls after a hangup
# request before the count drops to 0; "never" keeps the channels), log (the commands it was given).
cat >"$WORK/bin/docker" <<'STUB'
#!/usr/bin/env bash
[[ "$1" == exec ]] || exit 1
cmd="${@: -1}"
echo "$cmd" >>"$STUB_DIR/log"
case "$cmd" in
  "core show channels count")
    n="$(cat "$STUB_DIR/channels")"; req="$(sort -u "$STUB_DIR/requested" | wc -l | tr -d ' ')"
    if (( req >= n )) && [[ "$(cat "$STUB_DIR/clears")" != never ]]; then
      left="$(cat "$STUB_DIR/polls")"
      if (( left <= 0 )); then n=0; echo 0 >"$STUB_DIR/channels"; else echo $((left - 1)) >"$STUB_DIR/polls"; fi
    fi
    printf '%s active channels\n%s active calls\n1759 calls processed\n' "$n" "$n" ;;
  "core show channels concise")
    for ((i = 1; i <= $(cat "$STUB_DIR/channels"); i++)); do echo "PJSIP/1061-0000$i!default!s!1!Up!Echo!!!!3!9!!1"; done ;;
  "channel request hangup all") ;;  # as the real PBX does: it leaves old channels in place
  "channel request hangup PJSIP/"*) echo "${cmd#channel request hangup }" >>"$STUB_DIR/requested" ;;
esac
STUB
chmod +x "$WORK/bin/docker"
# xcrun stub: notes whether the macOS peer (pid in $WORK/macpid) still ran when the simulator's app was terminated.
cat >"$WORK/bin/xcrun" <<'STUB'
#!/usr/bin/env bash
if [[ "$2" == terminate ]]; then
  if kill -0 "$(cat "$STUB_DIR/macpid")" 2>/dev/null; then echo peer-alive >>"$STUB_DIR/order"; else echo peer-gone >>"$STUB_DIR/order"; fi
fi
exit 0
STUB
chmod +x "$WORK/bin/xcrun"
export STUB_DIR="$WORK" PATH="$WORK/bin:$PATH"

# shellcheck disable=SC1091  # sourced by path at run time
source "$ROOT_DIR/scripts/lib/pbx-channels.sh"
# shellcheck disable=SC1091
source "$ROOT_DIR/scripts/sdk-stages/ios.sh"

failed=0
check() {  # <name> <expected> <actual>
  if [[ "$2" == "$3" ]]; then echo "ok   $1"; else echo "FAIL $1: expected '$2', got '$3'"; failed=1; fi
}
reset() {  # <channels> <polls until the hangup shows>
  echo "$1" >"$WORK/channels"; echo "$2" >"$WORK/clears"; echo "$2" >"$WORK/polls"; rm -f "$WORK/requested" "$WORK/log"; touch "$WORK/requested" "$WORK/log"
}

reset 12 0
check "the active channels are read from the count line" "12" "$(pbx_active_channels c)"

reset 0 0
check "an idle PBX reads 0" "0" "$(pbx_active_channels c)"

reset 12 2
code=0; pbx_hang_up_channels c 10 || code=$?
check "leftover channels are hung up, waiting until the count is 0" "0 0" "$code $(pbx_active_channels c)"
check "the hang-up named each channel, one request per channel" "12" "$(grep -c '^channel request hangup PJSIP/' "$WORK/log")"

reset 0 0
pbx_hang_up_channels c 10 || true
check "an idle PBX is not asked to hang up anything" "0" "$(grep -c '^channel request hangup' "$WORK/log")"

reset 5 never
code=0; pbx_hang_up_channels c 2 || code=$?
check "channels that do not go away fail the hang-up after the timeout" "1" "$code"

reset 0 0
code=0; pbx_require_no_channels c >/dev/null 2>&1 || code=$?
check "an idle PBX passes the check" "0" "$code"

reset 7 0
code=0; msg="$(pbx_require_no_channels c 2>&1)" || code=$?
check "a PBX with calls left refuses, naming the count and how to clear them" "1 yes yes" \
  "$code $(grep -q '7 active channel' <<<"$msg" && echo yes || echo no) $(grep -q pbx_hang_up_channels <<<"$msg" && echo yes || echo no)"

reset 9 1
rm -f "$WORK/order"; sleep 60 & echo $! >"$WORK/macpid"
# shellcheck disable=SC2034  # read by ios_app_stop (sourced above)
IOS_PBX_CONTAINER=c IOS_APP_PID="" IOS_MAC_PID="$!"
ios_app_stop SIM >/dev/null 2>&1 || true
check "stopping the iOS app leaves no channel on the PBX" "0" "$(pbx_active_channels c)"
check "the macOS peer is stopped (it hangs up) while the app still runs, so the PBX sees a BYE, not a vanished phone" "peer-gone" "$(cat "$WORK/order")"
hangup_at="$(grep -n '^channel request hangup PJSIP/' "$WORK/log" | head -n 1 | cut -d: -f1)"
deltree_at="$(grep -n 'database deltree' "$WORK/log" | head -n 1 | cut -d: -f1)"
check "the PBX's calls are hung up before its contacts are deleted (a call whose contact is gone could not be hung up)" "yes" \
  "$([[ -n "$hangup_at" && -n "$deltree_at" && "$hangup_at" -lt "$deltree_at" ]] && echo yes || echo no)"

exit "$failed"
