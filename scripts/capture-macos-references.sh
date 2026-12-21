#!/usr/bin/env bash
# Capture reference pictures of the macOS demo into specs/expo-sample/reference/, by the demo itself
# (--window-png + --script ...,screenshot). Needs the Docker Asterisk on 127.0.0.1:5070 (1001/test1001, 1003/test1003).
# Usage: scripts/capture-macos-references.sh [--in-app] [state ...]    (no state: all)
#   default   the real on-screen window, by screencapture -l <window number the app logs as DEMO_WINDOW> (Liquid Glass and video
#             included; needs Screen Recording permission, else the script stops and says so)
#   --in-app  the app's own --window-png (cacheDisplay: no Liquid Glass, no video layer), for comparison
# Env:   RELEASE_APP  release .app (default: the multi-account worktree build, else platforms/swift/.build/WiseSipDemo.app here)
#        DEBUG_APP    debug .app for the preview tiles (default platforms/swift/.build/WiseSipDemo-debug.app, built when missing)
# Theme and language go in as NSArgumentDomain arguments (-themeMode, -appLanguage): saved preferences are never touched.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
PKG="platforms/swift"
OUT="$ROOT_DIR/specs/expo-sample/reference"
LOGS="$ROOT_DIR/.logs/expo-sample"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/wisesip-capture.XXXXXX")"
RELEASE_APP="${RELEASE_APP:-}"
if [[ -z "$RELEASE_APP" ]]; then
  RELEASE_APP="$ROOT_DIR/$PKG/.build/WiseSipDemo.app"
  if [[ ! -d "$RELEASE_APP" ]]; then
    # the multi-account worktree is a sibling of this checkout's parent: <worktrees>/WiseSip-multi-account
    RELEASE_APP="$(cd "$ROOT_DIR/.." && pwd)/WiseSip-multi-account/$PKG/.build/WiseSipDemo.app"
  fi
  if [[ ! -d "$RELEASE_APP" ]]; then
    echo "no release app: build $ROOT_DIR/$PKG/.build/WiseSipDemo.app or set RELEASE_APP=/path/to/WiseSipDemo.app" >&2
    exit 1
  fi
fi
DEBUG_APP="${DEBUG_APP:-$ROOT_DIR/$PKG/.build/WiseSipDemo-debug.app}"
MODE=real
if [[ "${1:-}" == "--in-app" ]]; then MODE=in-app; shift; fi
mkdir -p "$OUT" "$LOGS"
STAMP="$(date +%Y%m%d-%H%M%S)"
LOG="$LOGS/capture-$STAMP.log"
exec > >(tee -a "$LOG") 2>&1

PIDS=()
cleanup() {
  local p
  for p in ${PIDS[@]+"${PIDS[@]}"}; do kill "$p" 2>/dev/null || true; done
  for p in ${PIDS[@]+"${PIDS[@]}"}; do wait "$p" 2>/dev/null || true; done
  PIDS=()
}
trap 'cleanup; rm -rf "$WORK"' EXIT

nc -zu -w1 127.0.0.1 5070 >/dev/null 2>&1 || { echo "nothing answers on udp 127.0.0.1:5070" >&2; exit 1; }

build_debug_app() {
  [[ -d "$DEBUG_APP" ]] && return 0
  echo "building the debug app: $DEBUG_APP"
  scripts/build-apple-xcframework.sh --macos-only
  local derived="$PKG/.build/macos-demo-debug"
  xcodebuild build -project "$PKG/Examples/WiseSipDemo/WiseSipDemo.xcodeproj" -scheme WiseSipDemo -configuration Debug \
    -destination "platform=macOS" -derivedDataPath "$derived" -quiet
  rm -rf "$DEBUG_APP"
  mkdir -p "$(dirname "$DEBUG_APP")"
  cp -R "$derived/Build/Products/Debug/WiseSipDemo.app" "$DEBUG_APP"
  codesign --force --sign - "$DEBUG_APP"
}

COMMON=(--server 127.0.0.1 --port 5070 --transport udp --synthetic --auto-register)

# launch <app> <theme> <lang> <png> <label> [args...]: starts one instance, remembers its pid in LAST_PID.
launch() {
  local app="$1" theme="$2" lang="$3" png="$4" label="$5"; shift 5
  rm -f "$png"
  local envs=()
  [[ -n "${TILES:-}" ]] && envs=(WISESIP_DEMO_PREVIEW_TILES="$TILES")
  env ${envs[@]+"${envs[@]}"} "$app/Contents/MacOS/WiseSipDemo" -themeMode "$theme" -appLanguage "$lang" \
    "${COMMON[@]}" --window-png "$png" --log "$WORK/$label.log" "$@" >"$LOGS/capture-$STAMP-$label.out" 2>&1 &
  LAST_PID=$!
  PIDS+=("$LAST_PID")
}

wait_for() { # <file> <seconds>
  local i
  for ((i = 0; i < $2 * 10; i++)); do
    [[ -s "$1" ]] && { sleep 0.5; return 0; }
    sleep 0.1
  done
  echo "timeout: $1 was not written" >&2
  return 1
}

# finish <png> <name>: keep the 2x original as <name>@2x.png, resize to 1180x760.
finish() {
  local png="$1" name="$2" w h cw ch
  w="$(sips -g pixelWidth "$png" | awk '/pixelWidth/ {print $2}')"
  h="$(sips -g pixelHeight "$png" | awk '/pixelHeight/ {print $2}')"
  cw="$w"; ch="$h"
  if [[ "$w" -eq 2360 && "$h" -eq 1520 ]]; then
    cp "$png" "$OUT/$name@2x.png"
    sips -z 760 1180 "$png" --out "$OUT/$name.png" >/dev/null
  else
    cp "$png" "$OUT/$name.png"
  fi
  w="$(sips -g pixelWidth "$OUT/$name.png" | awk '/pixelWidth/ {print $2}')"
  h="$(sips -g pixelHeight "$OUT/$name.png" | awk '/pixelHeight/ {print $2}')"
  echo "$name.png: ${w}x${h} (captured ${cw}x${ch})"
}

# Calls killed without hanging up leave ring legs on the PBX that ring the next registration of the same user:
# wait (best effort, up to 90 s) until Asterisk has no channels.
settle_pbx() {
  command -v docker >/dev/null 2>&1 || return 0
  local i n
  for ((i = 0; i < 90; i++)); do
    n="$(docker exec wisesip-asterisk asterisk -rx 'core show channels count' 2>/dev/null | awk '/active channel/ {print $1; exit}')"
    [[ "${n:-0}" == "0" ]] && return 0
    sleep 1
  done
  echo "warning: the PBX still has ${n:-?} active channels" >&2
}

# shot <name> <theme> <lang> <app> <main-args...>   (the main instance writes the png; EXTRA_PRE starts helpers first)
shot() {
  local name="$1" theme="$2" lang="$3" app="$4"; shift 4
  local png="$WORK/$name.png"
  echo "== $name"
  settle_pbx
  if [[ -n "${HELPER:-}" ]]; then
    launch "$app" "$theme" "$lang" "$WORK/helper.png" "$name-helper" --window-x 1300 $HELPER
    sleep 3
  fi
  launch "$app" "$theme" "$lang" "$png" "$name" "$@"
  wait_for "$png" 40
  if [[ "$MODE" == "real" ]]; then
    local id real="$WORK/$name.real.png" i
    id=""
    for ((i = 0; i < 30; i++)); do
      id="$(sed -n 's/^DEMO_WINDOW id=//p' "$WORK/$name.log" | tail -1)"
      [[ -n "$id" ]] && break
      sleep 0.1
    done
    [[ -n "$id" ]] || { echo "no DEMO_WINDOW line in $WORK/$name.log" >&2; exit 3; }
    osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $LAST_PID) to true" >/dev/null 2>&1 \
      || echo "note: could not raise $name (Accessibility permission?); screencapture -l takes the window by number anyway"
    sleep 0.7
    if ! screencapture -x -o -l "$id" "$real" 2>"$WORK/sc.err" || [[ ! -s "$real" ]]; then
      echo "screencapture refused for window $id (Screen Recording permission?): $(cat "$WORK/sc.err")" >&2
      exit 4
    fi
    png="$real"
  fi
  sleep "${AFTER:-0}"
  cleanup
  finish "$png" "$name"
  sleep 1
}

state_idle()         { shot idle dark en "$RELEASE_APP" --user 1001 --password test1001 --script wait=3,screenshot,wait=40; }
state_idle_light()   { shot idle-light light en "$RELEASE_APP" --user 1001 --password test1001 --script wait=3,screenshot,wait=40; }
state_idle_uk()      { shot idle-uk dark uk "$RELEASE_APP" --user 1001 --password test1001 --script wait=3,screenshot,wait=40; }
state_audio_call()   { HELPER="--user 1003 --password test1003 --silent --auto-answer" \
  shot audio-call dark en "$RELEASE_APP" --user 1001 --password test1001 --silent --script wait=3,call-audio=1003,wait-calls=1,wait=4,screenshot,wait=40; }
state_video_call()   { HELPER="--user 1003 --password test1003 --silent --auto-answer" \
  shot video-call dark en "$RELEASE_APP" --user 1001 --password test1001 --silent --script wait=3,call=1003,wait-calls=1,wait=4,screenshot,wait=40; }
state_hold()         { HELPER="--user 1003 --password test1003 --silent --auto-answer" \
  shot hold dark en "$RELEASE_APP" --user 1001 --password test1001 --silent --script wait=3,call=1003,wait-calls=1,wait=4,hold,wait=2,screenshot,wait=40; }
state_incoming()     { AFTER=9 HELPER="--user 1003 --password test1003 --silent --script wait=6,call=1001,wait=12,hang-up" \
  shot incoming dark en "$RELEASE_APP" --user 1001 --password test1001 --silent --script wait=8,screenshot,wait=40; }
state_accounts_main(){ shot accounts-main dark en "$RELEASE_APP" --user 1001 --password test1001 --account 1003:test1003 --script wait=4,screenshot,wait=40; }
state_two_calls()    { build_debug_app; TILES=2 shot two-calls dark en "$DEBUG_APP" --user 1001 --password test1001 --silent --script wait=3,screenshot,wait=40; }
state_merged()       { build_debug_app; TILES=4 shot merged dark en "$DEBUG_APP" --user 1001 --password test1001 --silent --script wait=3,screenshot,wait=40; }

ALL=(idle idle_light idle_uk audio_call video_call hold accounts_main two_calls merged incoming)
if [[ $# -gt 0 ]]; then STATES=("$@"); else STATES=("${ALL[@]}"); fi
echo "release app: $RELEASE_APP"
for s in "${STATES[@]}"; do "state_${s//-/_}"; done
echo "done; log $LOG"
