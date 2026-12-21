#!/usr/bin/env bash
# Acceptance harness for the Expo sample (specs/expo-sample/spec.md, Definition of done).
# Usage: scripts/verify-expo-sample.sh [--allow-skip] [stage...]
# Stages run in the order given (default all): logic look-web ios-call android-call core-untouched.
# Prints "PASS <stage>" or "FAIL <stage>: <reason>"; each stage logs to .logs/expo-sample/verify-<stage>.log.
# Exit 0: every stage passed. 1: a stage failed. 2: setup error (unknown stage, the PBX is not up, the macOS demo is missing).
#   logic           in platforms/expo/wise_sip_demo: npm test, tsc --noEmit, npm run lint (--max-warnings 0); in platforms/expo/wisesip-expo:
#                   npm test, tsc --noEmit, and the Android JUnit tests through gradle in wise_sip_demo/android (without it the stage
#                   fails, unless --allow-skip: then it prints SKIP for that part and goes on)
#   look-web        the Playwright suite of platforms/expo/wise_sip_demo (every spec: the 2% comparison with the macOS pictures)
#   ios-call        the sample on the simulator ws-sim wise-sip registers as 1001 and calls 1003 (the macOS demo,
#                   --auto-answer, from the release .app) and hangs up after 15 s. Asserted: the app logs EXPO_CALL decoded >= 30
#                   and audio_frames >= 100 within 30 s of the launch, and EXPO_VIDEO frames >= 30 (pictures its native view drew);
#                   the far end's log shows the call answered and, at the hang-up, video_frames_decoded >= 30 and rtp_received >= 100
#                   (so the app sent media); the call screenshot shows the test pattern (check-test-pattern.js) and the idle
#                   screenshot does not (negative control). Screenshots .logs/expo-sample/ios-idle.png and ios-call.png
#   android-call    the same on an emulator (never a phone: WISESIP_ANDROID_SERIAL or ANDROID_SERIAL picks it, else the first
#                   booted one; scripts/android-emulator.sh starts one when no device is attached): 1011 at 10.0.2.2 calls 1013;
#                   android-idle.png and android-call.png
#   core-untouched  no change under crates, platforms/swift/Sources, platforms/android/wisesip since the merge base with
#                   \$WISESIP_BASE_BRANCH (default origin/main)
# Needs the PBX container (docker ps wisesip-asterisk, port 5070) for the two call stages.
# The builds are made with EXPO_PUBLIC_WISESIP_AUTOMATION=1 (exported here), so the app honours the launch query; a release build
# without it ignores it.
# Environment: WISESIP_MACOS_APP (the macOS demo's release .app, default platforms/swift/.build/WiseSipDemo.app; when the
#   default is missing it is built with scripts/run-macos-sample.sh --no-open; a path you set that is missing is an error),
#   WISESIP_BASE_BRANCH (default feat/multi-account).
# Processes it starts (the macOS demo, scripts/run-expo-sample.sh) are stopped by pid.
# shellcheck disable=SC2329  # stage_* are called indirectly
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

LOGS=.logs/expo-sample
SAMPLE=platforms/expo/wise_sip_demo
VERIFY=platforms/expo/verify
MODULE=platforms/expo/wisesip-expo
PBX_CONTAINER=wisesip-asterisk
ALL_STAGES=(logic look-web ios-call android-call core-untouched)
PBX_STAGES=(ios-call android-call)
MIN_DECODED=30
MIN_AUDIO=100
MIN_FAR_VIDEO=30
MIN_FAR_AUDIO=100
HANG_UP_S=15
ALLOW_SKIP=0
export EXPO_PUBLIC_WISESIP_AUTOMATION=1
CALL_WAIT_S=30
BUILD_WAIT_S=2400
DEFAULT_MACOS_APP="$ROOT_DIR/platforms/swift/.build/WiseSipDemo.app"
MACOS_APP="${WISESIP_MACOS_APP:-$DEFAULT_MACOS_APP}"
BASE_BRANCH="${WISESIP_BASE_BRANCH:-origin/main}"
STAGE_REASON=""
FAR_PID=""
RUN_PID=""

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

check_pbx() {
  local running
  running="$(docker ps --filter "name=^$PBX_CONTAINER$" --format '{{.Ports}}' 2>/dev/null || true)"
  [[ -n "$running" ]] || setup_error "the PBX container $PBX_CONTAINER is not running (127.0.0.1:5070 is down; start it: scripts/run-pbx.sh)"
  [[ "$running" == *5070* ]] || setup_error "$PBX_CONTAINER does not publish port 5070 (ports: $running)"
}

# run_logged <log name> <dir> <command...>: the command runs in <dir>, its output goes to $LOGS/verify-<stage>.log.
LOG_FILE=""
run_logged() {
  local dir="$1" rc=0
  shift
  { echo "$ (cd $dir && $*)"; } >>"$LOG_FILE"
  ( cd "$dir" && "$@" ) >>"$LOG_FILE" 2>&1 || rc=$?
  if [[ $rc -ne 0 ]]; then
    STAGE_REASON="'$*' in $dir exited $rc (log: $LOG_FILE)"
    return 1
  fi
}

stage_logic() {
  run_logged "$SAMPLE" npm test -- --ci || return 1
  run_logged "$SAMPLE" npx tsc --noEmit || return 1
  run_logged "$SAMPLE" npm run lint || return 1
  run_logged "$MODULE" npm test -- --ci || return 1
  run_logged "$MODULE" npx tsc --noEmit || return 1
  run_logged "$VERIFY" bun test || return 1
  if [[ -d "$SAMPLE/android" ]]; then
    run_logged "$SAMPLE/android" ./gradlew :wisesip-expo:testDebugUnitTest || return 1
  elif [[ $ALLOW_SKIP -eq 1 ]]; then
    echo "SKIP the Kotlin JUnit tests: $SAMPLE/android is missing (--allow-skip)" | tee -a "$LOG_FILE" >&2
  else
    STAGE_REASON="the Kotlin JUnit tests cannot run: $SAMPLE/android is missing (generate it: npx expo prebuild --platform android in $SAMPLE; or pass --allow-skip)"
    return 1
  fi
}

stage_look-web() {
  run_logged "$VERIFY" npx playwright test || return 1
}

# ---- the call stages ----

# prune_contacts <user>...: removes the registrations those users left on the PBX (a phone that was killed never unregistered).
prune_contacts() {
  local user key
  for user in "$@"; do
    docker exec "$PBX_CONTAINER" asterisk -rx 'database show registrar/contact' 2>/dev/null \
      | sed -n "s#^/registrar/contact/\($user;@[0-9a-f]*\):.*#\1#p" \
      | while read -r key; do
          docker exec "$PBX_CONTAINER" asterisk -rx "database del registrar/contact $key" >/dev/null 2>&1 || true
        done
  done
}

stop_pid() {
  local pid="$1"
  [[ -n "$pid" ]] || return 0
  kill "$pid" 2>/dev/null || true
  for _ in $(seq 1 50); do kill -0 "$pid" 2>/dev/null || return 0; sleep 0.1; done
  kill -9 "$pid" 2>/dev/null || true
}

call_cleanup() {
  stop_pid "$RUN_PID"; RUN_PID=""
  stop_pid "$FAR_PID"; FAR_PID=""
}

ensure_macos_app() {
  [[ -x "$MACOS_APP/Contents/MacOS/WiseSipDemo" ]] && return 0
  if [[ "$MACOS_APP" != "$DEFAULT_MACOS_APP" ]]; then
    setup_error "the macOS demo is missing: WISESIP_MACOS_APP=$MACOS_APP has no Contents/MacOS/WiseSipDemo (build it: scripts/run-macos-sample.sh --no-open)"
  fi
  echo "NOTE: building the macOS demo ($MACOS_APP) with scripts/run-macos-sample.sh --no-open" | tee -a "$LOG_FILE" >&2
  run_logged . scripts/run-macos-sample.sh --no-open || return 1
  [[ -x "$MACOS_APP/Contents/MacOS/WiseSipDemo" ]] \
    || { STAGE_REASON="the macOS demo is still missing at $MACOS_APP after scripts/run-macos-sample.sh --no-open"; return 1; }
}

# wait_for <file> <regex> <seconds>: 0 when a line of the file matches within the time.
wait_for() {
  local file="$1" pattern="$2" ticks=$(( $3 * 2 ))
  for _ in $(seq 1 "$ticks"); do
    grep -Eq "$pattern" "$file" 2>/dev/null && return 0
    sleep 0.5
  done
  return 1
}

# start_app <platform> <log> <query>: scripts/run-expo-sample.sh in the background; returns when it says LAUNCHED.
start_app() {
  local platform="$1" log="$2" query="$3" waited=0
  : >"$log"
  scripts/run-expo-sample.sh "--$platform" --log "$log" -- "$query" >"${log%.log}.out" 2>&1 &
  RUN_PID=$!
  while ! grep -q '^LAUNCHED' "$log" 2>/dev/null; do
    if ! kill -0 "$RUN_PID" 2>/dev/null; then
      STAGE_REASON="scripts/run-expo-sample.sh --$platform exited before the app launched (tail: $(tail -n 3 "${log%.log}.out" | tr '\n' ' '))"
      RUN_PID=""
      return 1
    fi
    (( waited >= BUILD_WAIT_S )) && { STAGE_REASON="the app did not launch within $BUILD_WAIT_S s"; return 1; }
    sleep 1
    waited=$((waited + 1))
  done
}

# last_counter <log> <line prefix> <name>: the value of name=<n> on the log's last line with that prefix, 0 when there is none.
last_counter() {
  local value
  value="$(grep "^$2\|[^A-Z_]$2" "$1" 2>/dev/null | tail -n 1 | sed -n "s/.*[ ]$3=\([0-9][0-9]*\).*/\1/p")"
  echo "${value:-0}"
}

# wait_counter <log> <line prefix> <name> <minimum> <seconds>: 0 when the last such line shows name >= minimum within the time.
wait_counter() {
  local ticks=$(( $5 * 2 ))
  for _ in $(seq 1 "$ticks"); do
    [[ "$(last_counter "$1" "$2" "$3")" -ge "$4" ]] && return 0
    sleep 0.5
  done
  return 1
}

# far_ended_value <far log> <name>: the value of " name=<n>" on the far end's call-ended line (the Core's report), 0 when none.
far_ended_value() {
  local value
  value="$(grep 'call ended' "$1" 2>/dev/null | tail -n 1 | sed -n "s/.* $2=\([0-9][0-9]*\).*/\1/p")"
  echo "${value:-0}"
}

# pattern_check <png>: 0 when the screenshot shows the synthetic camera's test pattern (the share is printed to the stage log).
pattern_check() {
  ( cd "$VERIFY" && node scripts/check-test-pattern.js "$ROOT_DIR/$1" ) 2>&1 | sed "s#^#$1: #" | tee -a "$LOG_FILE"
  [[ "${PIPESTATUS[0]}" -eq 0 ]]
}

# call_stage <platform> <caller> <callee> <server> <screenshot command...>
call_stage() {
  local platform="$1" caller="$2" callee="$3" server="$4" shot="$5"
  local base="$LOGS/$platform" accounts="$2:test$2" common
  local app_log="$LOGS/verify-$platform-app.log" far_log="$LOGS/verify-$platform-far.log" far_png="$LOGS/verify-$platform-far.png"
  common="accounts=$accounts&server=$server&port=5070&transport=udp&synthetic=1&auto-register=1"
  ensure_macos_app || return 1
  trap call_cleanup EXIT
  prune_contacts "$caller" "$callee"

  # The far end: the macOS demo as <callee>, answering by itself.
  : >"$far_log"
  "$MACOS_APP/Contents/MacOS/WiseSipDemo" --server 127.0.0.1 --port 5070 --transport udp --synthetic --silent --auto-register \
    --auto-answer --user "$callee" --password "test$callee" --window-x 1240 --log "$ROOT_DIR/$far_log" --snapshot "$ROOT_DIR/$far_png" \
    >>"$LOG_FILE" 2>&1 &
  FAR_PID=$!
  wait_for "$far_log" "DEMO_ACCOUNT user=$callee registered=1" 30 \
    || { STAGE_REASON="the macOS demo did not register as $callee within 30 s (log: $far_log)"; return 1; }

  # Idle: the app registers and does nothing else.
  start_app "$platform" "$app_log" "$common" || return 1
  # An iOS debug build loads its JavaScript from Metro, which bundles on the first request.
  [[ "$platform" != ios ]] || wait_for "$app_log" 'iOS Bundled' 240 || { STAGE_REASON="Metro did not bundle the app within 240 s (log: $app_log)"; return 1; }
  sleep 6
  $shot "$base-idle.png" || { STAGE_REASON="no screenshot of the idle app"; return 1; }
  stop_pid "$RUN_PID"; RUN_PID=""
  # Negative control: the idle screen must not pass the test-pattern check, or the check proves nothing.
  if pattern_check "$base-idle.png"; then
    STAGE_REASON="the idle screenshot $base-idle.png passes the test-pattern check (the check cannot tell a call from no call)"
    return 1
  fi

  # Call: the app dials after 4 s, hangs up $HANG_UP_S s after the call is up; the counters must be met.
  start_app "$platform" "$app_log" "$common&script=wait=4,call=$callee,wait-calls=1,wait=$HANG_UP_S,hang-up" || return 1
  if ! wait_for "$app_log" 'EXPO_CALL decoded=[0-9]+ audio_frames=[0-9]+' "$CALL_WAIT_S"; then
    $shot "$base-call.png" || true
    STAGE_REASON="no EXPO_CALL line within $CALL_WAIT_S s of the launch (log: $app_log, screenshot: $base-call.png)"
    return 1
  fi
  wait_counter "$app_log" EXPO_VIDEO frames "$MIN_DECODED" 10 || true
  sleep 2
  $shot "$base-call.png" || { STAGE_REASON="no screenshot of the call"; return 1; }
  local decoded audio frames
  decoded="$(last_counter "$app_log" EXPO_CALL decoded)"
  audio="$(last_counter "$app_log" EXPO_CALL audio_frames)"
  frames="$(last_counter "$app_log" EXPO_VIDEO frames)"
  grep -E 'EXPO_CALL|EXPO_VIDEO' "$app_log" | tail -n 2 | tee -a "$LOG_FILE"
  if [[ "$decoded" -lt $MIN_DECODED || "$audio" -lt $MIN_AUDIO ]]; then
    STAGE_REASON="EXPO_CALL decoded=$decoded audio_frames=$audio, wanted decoded>=$MIN_DECODED audio_frames>=$MIN_AUDIO"
    return 1
  fi
  if [[ "$frames" -lt $MIN_DECODED ]]; then
    STAGE_REASON="EXPO_VIDEO frames=$frames (the pictures the native view drew), wanted >=$MIN_DECODED (log: $app_log)"
    return 1
  fi
  pattern_check "$base-call.png" \
    || { STAGE_REASON="the call screenshot $base-call.png does not show the test pattern (log: $LOG_FILE)"; return 1; }

  # The far end: it answered, and at the hang-up it had decoded the pictures and received the audio the app sent.
  wait_for "$far_log" 'call ended' $(( HANG_UP_S + 20 )) \
    || { STAGE_REASON="the far end saw no end of the call within $(( HANG_UP_S + 20 )) s (log: $far_log)"; return 1; }
  grep -q 'call answered' "$far_log" || { STAGE_REASON="the far end's log has no 'call answered' (log: $far_log)"; return 1; }
  local far_video far_audio
  far_video="$(far_ended_value "$far_log" video_frames_decoded)"
  far_audio="$(far_ended_value "$far_log" rtp_received)"
  grep 'call ended' "$far_log" | tail -n 1 | cut -c1-400 | tee -a "$LOG_FILE"
  if [[ "$far_video" -lt $MIN_FAR_VIDEO || "$far_audio" -lt $MIN_FAR_AUDIO ]]; then
    STAGE_REASON="the far end's report: video_frames_decoded=$far_video rtp_received=$far_audio, wanted >=$MIN_FAR_VIDEO and >=$MIN_FAR_AUDIO (log: $far_log)"
    return 1
  fi
  call_cleanup
  trap - EXIT
  prune_contacts "$caller" "$callee"
}

ios_shot() {
  local udid
  udid="$("${WS_SIM:-$(command -v ws-sim || echo "$HOME/Documents/Projects/.workspace/bin/ws-sim")}" "${WS_SIM_ID:-wise-sip}")"
  xcrun simctl io "$udid" screenshot --display=primary "$1" >>"$LOG_FILE" 2>&1
}

android_shot() {
  "$ANDROID_HOME/platform-tools/adb" -s "$ANDROID_SERIAL" exec-out screencap -p >"$1" 2>>"$LOG_FILE" && [[ -s "$1" ]]
}

# emulator_serial: the serial of a booted emulator: WISESIP_ANDROID_SERIAL or ANDROID_SERIAL when it names one, else the first
# "emulator-*" device. A serial counts only when it is "emulator-*" and the device says ro.kernel.qemu=1, so a phone is never used.
emulator_serial() {
  local adb="$ANDROID_HOME/platform-tools/adb" serial
  for serial in ${WISESIP_ANDROID_SERIAL:-${ANDROID_SERIAL:-$("$adb" devices | awk 'NR > 1 && $2 == "device" {print $1}')}}; do
    [[ "$serial" == emulator-* ]] || continue
    [[ "$("$adb" -s "$serial" shell getprop ro.kernel.qemu 2>/dev/null | tr -d '\r')" == 1 ]] || continue
    [[ "$("$adb" -s "$serial" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == 1 ]] || continue
    echo "$serial"
    return 0
  done
}

# call_stage_cleaned <args>: call_stage, then stops the processes it started whether it passed or not.
call_stage_cleaned() {
  local rc=0
  call_stage "$@" || rc=$?
  call_cleanup
  trap - EXIT
  return "$rc"
}

stage_ios-call() {
  call_stage_cleaned ios 1001 1003 127.0.0.1 ios_shot
}

stage_android-call() {
  : "${ANDROID_HOME:?ANDROID_HOME is not set}"
  run_logged . scripts/android-emulator.sh || return 1
  local serial
  serial="$(emulator_serial)"
  [[ -n "$serial" ]] || { STAGE_REASON="no booted Android emulator (a phone is never used; start one, or detach the phone so one is started)"; return 1; }
  # Every adb call of the stage and of scripts/run-expo-sample.sh goes to this emulator.
  export ANDROID_SERIAL="$serial"
  call_stage_cleaned android 1011 1013 10.0.2.2 android_shot
}

stage_core-untouched() {
  local base
  base="$(git merge-base HEAD "$BASE_BRANCH")" || { STAGE_REASON="no merge base with $BASE_BRANCH"; return 1; }
  echo "merge base with $BASE_BRANCH: $base" >>"$LOG_FILE"
  if ! git diff --quiet "$base" -- crates platforms/swift/Sources platforms/android/wisesip; then
    git diff --stat "$base" -- crates platforms/swift/Sources platforms/android/wisesip >>"$LOG_FILE" 2>&1 || true
    STAGE_REASON="the Core or an SDK changed since $base (log: $LOG_FILE)"
    return 1
  fi
}

mkdir -p "$LOGS"
stages=()
for arg in "$@"; do
  case "$arg" in
    --allow-skip) ALLOW_SKIP=1 ;;
    -*) setup_error "unknown option: $arg" ;;
    *) stages+=("$arg") ;;
  esac
done
[[ ${#stages[@]} -gt 0 ]] || stages=("${ALL_STAGES[@]}")
needs_pbx=0
for stage in "${stages[@]}"; do
  [[ " ${ALL_STAGES[*]} " == *" $stage "* ]] || setup_error "unknown stage: $stage (stages: ${ALL_STAGES[*]})"
  [[ " ${PBX_STAGES[*]} " == *" $stage "* ]] && needs_pbx=1
done
[[ $needs_pbx -eq 0 ]] || check_pbx

failed=0
for stage in "${stages[@]}"; do
  LOG_FILE="$ROOT_DIR/$LOGS/verify-$stage.log"
  : >"$LOG_FILE"
  STAGE_REASON=""
  rc=0
  "stage_$stage" || rc=$?
  if [[ $rc -eq 0 ]]; then
    echo "PASS $stage"
  else
    echo "FAIL $stage: ${STAGE_REASON:-exit $rc} (log: $LOGS/verify-$stage.log)"
    failed=1
  fi
done
exit "$failed"
