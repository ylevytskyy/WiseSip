#!/usr/bin/env bash
# Acceptance harness for the .NET demo (specs/dotnet-demo/spec.md, Definition of done).
# Usage: scripts/verify-dotnet-demo.sh [--allow-skip] [stage...]
# Stages run in the order given (default all): logic look mac-call secrets windows untouched.
# Prints "PASS <stage>", "FAIL <stage>: <reason>" or "SKIP <stage>: <reason>"; each stage logs to .logs/dotnet-demo/verify-<stage>.log.
# Exit 0: every stage passed. 1: a stage failed. 2: setup error (unknown stage, no dotnet).
#   logic      dotnet build of platforms/dotnet/samples/Demo.sln (warnings are errors in the projects) and dotnet test without the look, native and secrets tests
#   look       the look tests (Category=Look): every reference picture of specs/dotnet-demo/reference within 2%
#   mac-call   build the native library, the demo and the Category=Native tests (at least 4); then the demo (a GUI process: the stage wakes the display with caffeinate) registers as 1001 on the Docker Asterisk (wisesip-asterisk) and calls 1003 (the macOS demo, --auto-answer, WISESIP_MACOS_APP, default platforms/swift/.build/WiseSipDemo.app, built when missing): an idle run logs no DOTNET_CALL (negative control); launch arguments (accounts=1001:test1001) are visible in ps, as in the Expo gate: fine for the throwaway PBX accounts here, never for a real account (add those in the account editor, which keeps the password in the Keychain). The call logs "DOTNET_CALL decoded=<n> audio_frames=<m>" within 30 s with n >= 30, m >= 100, and the far end reports video_frames_decoded >= 30 and rtp_received >= 100. Setup error (exit 2): the PBX is not running, WISESIP_MACOS_APP is missing
#   secrets    build, then the Keychain tests (Category=Secrets, at least 3; macOS only, SKIP elsewhere with --allow-skip): a saved account's password is in the Keychain and not in the JSON store
#   windows    the last windows.yml run on this branch is for HEAD, succeeded, and its "Build the Demo for win-x64" step succeeded (needs gh)
#   untouched  no change under the frozen paths since the merge base with \$WISESIP_BASE_BRANCH (default origin/main)
# A stage not built yet fails (never passes); with --allow-skip it prints SKIP instead.
# shellcheck disable=SC2329  # stage_* and their helpers are called indirectly
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

LOGS=.logs/dotnet-demo
SAMPLES=platforms/dotnet/samples
SOLUTION=Demo.sln
# Look tests: 70 = 36 RendersLike (12 states x 3 regions) + 8 element pins + 26 other Category=Look tests. A filter that matches fewer
# tests fails the stage (dotnet test exits 0 on no match); raise this number when a Look test is added.
MIN_LOOK_TESTS=70
ALL_STAGES=(logic look mac-call secrets windows untouched)
BASE_BRANCH="${WISESIP_BASE_BRANCH:-origin/main}"
FROZEN=(crates platforms/swift/Sources platforms/android/wisesip platforms/expo/wise_sip_demo platforms/expo/wisesip-expo)
ALLOW_SKIP=0
STAGE_REASON=""
LOG_FILE=""

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

# run_logged <command...>: runs it from the repo root, its output goes to the stage log.
run_logged() {
  local rc=0
  echo "$ $*" >>"$LOG_FILE"
  "$@" >>"$LOG_FILE" 2>&1 || rc=$?
  if [[ $rc -ne 0 ]]; then
    STAGE_REASON="'$*' exited $rc (log: $LOG_FILE)"
    return 1
  fi
}

not_built() {
  STAGE_REASON="not built yet ($1)"
  return 3
}

# run_tests <minimum> <filter>: dotnet test in $SAMPLES (so its global.json pins the SDK); fails when it fails, or when the tests
# that ran (the sum of the "Total:" of each test assembly's summary line) are fewer than the minimum.
# in_samples <command...>: runs it from $SAMPLES, so the SDK pinned by its global.json is the one used.
in_samples() {
  ( cd "$SAMPLES" && "$@" )
}

run_tests() {
  local minimum="$1" filter="$2" start total
  start=$(wc -l <"$LOG_FILE")
  run_logged in_samples dotnet test "$SOLUTION" --no-build --filter "$filter" || return 1
  total="$(tail -n +"$((start + 1))" "$LOG_FILE" | sed -n 's/.*Total: *\([0-9][0-9]*\),.*/\1/p' | awk '{ s += $1 } END { print s + 0 }')"
  if (( total < minimum )); then
    STAGE_REASON="only $total tests ran for the filter '$filter' (at least $minimum expected; log: $LOG_FILE)"
    return 1
  fi
  echo "tests run for '$filter': $total" >>"$LOG_FILE"
}

build() {
  run_logged in_samples dotnet --version || return 1
  run_logged in_samples dotnet build "$SOLUTION" || return 1
}

stage_logic() {
  build || return 1
  run_tests 1 "Category!=Look&Category!=Native&Category!=Secrets" || return 1
}

# ---- the mac-call stage ----

PBX_CONTAINER=wisesip-asterisk
MIN_DECODED=30
MIN_AUDIO=100
MIN_FAR_VIDEO=30
MIN_FAR_AUDIO=100
MIN_NATIVE_TESTS=4
HANG_UP_S=15
CALL_WAIT_S=30
IDLE_S=10
DEFAULT_MACOS_APP="$ROOT_DIR/platforms/swift/.build/WiseSipDemo.app"
MACOS_APP="${WISESIP_MACOS_APP:-$DEFAULT_MACOS_APP}"
DEMO_DLL="$SAMPLES/Demo/bin/Debug/net10.0/Demo.dll"
FAR_PID=""
RUN_PID=""
CAFFEINATE_PID=""
LIVE_LOG=""

check_pbx() {
  local running
  running="$(docker ps --filter "name=^$PBX_CONTAINER$" --format '{{.Ports}}' 2>/dev/null || true)"
  [[ -n "$running" ]] || setup_error "the PBX container $PBX_CONTAINER is not running (127.0.0.1:5070 is down; start it: scripts/run-pbx.sh)"
  [[ "$running" == *5070* ]] || setup_error "$PBX_CONTAINER does not publish port 5070 (ports: $running)"
}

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
  stop_pid "$CAFFEINATE_PID"; CAFFEINATE_PID=""
}

ensure_macos_app() {
  [[ -x "$MACOS_APP/Contents/MacOS/WiseSipDemo" ]] && return 0
  if [[ "$MACOS_APP" != "$DEFAULT_MACOS_APP" ]]; then
    setup_error "the macOS demo is missing: WISESIP_MACOS_APP=$MACOS_APP has no Contents/MacOS/WiseSipDemo (build it: scripts/run-macos-sample.sh --no-open)"
  fi
  echo "NOTE: building the macOS demo ($MACOS_APP) with scripts/run-macos-sample.sh --no-open" | tee -a "$LOG_FILE" >&2
  run_logged scripts/run-macos-sample.sh --no-open || return 1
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

# last_counter <log> <line prefix> <name>: the value of name=<n> on the log's last line with that prefix, 0 when there is none.
last_counter() {
  local value
  value="$(grep "^$2\|[^A-Z_]$2" "$1" 2>/dev/null | tail -n 1 | sed -n "s/.*[ ]$3=\([0-9][0-9]*\).*/\1/p")"
  echo "${value:-0}"
}

# far_ended_value <far log> <name>: the value of " name=<n>" on the far end's call-ended line (the Core's report), 0 when none.
far_ended_value() {
  local value
  value="$(grep 'call ended' "$1" 2>/dev/null | tail -n 1 | sed -n "s/.* $2=\([0-9][0-9]*\).*/\1/p")"
  echo "${value:-0}"
}

# wake_display: the demo opens a window, and Avalonia.Native cannot start its render timer (error -6661) while the displays sleep
# (an unattended Mac). Wakes them and keeps them awake while this script runs.
wake_display() {
  command -v caffeinate >/dev/null || return 0
  caffeinate -u -t 2
  caffeinate -d -i -w "$$" &
  CAFFEINATE_PID=$!
  for _ in $(seq 1 20); do
    grep -q 'Display Asleep: Yes' <<<"$(system_profiler SPDisplaysDataType 2>/dev/null)" || return 0
    sleep 0.5
  done
  echo "NOTE: a display is still asleep after 10 s; the demo may fail with Avalonia.Native error -6661" >>"$LOG_FILE"
}

# start_demo <token...>: starts the demo (dotnet Demo.dll <the tokens>); its stdout and stderr go to $LIVE_LOG, RUN_PID is its pid.
# The tokens (with the password) go to the demo's argv only, never to a log of this script.
start_demo() {
  : >"$LIVE_LOG"
  dotnet "$DEMO_DLL" "$@" >>"$LIVE_LOG" 2>&1 &
  RUN_PID=$!
  sleep 3
  kill -0 "$RUN_PID" 2>/dev/null \
    || { STAGE_REASON="the demo died within 3 s of its start (it needs a GUI session with an awake display: Avalonia.Native error -6661 means the render timer could not start; tail: $(tail -n 2 "$LIVE_LOG" | cut -c1-200 | tr '\n' ' '))"; RUN_PID=""; return 1; }
}

# stage_mac-call: the work is in run_mac_call; this stops the processes it started on every path.
stage_mac-call() {
  local rc=0
  run_mac_call || rc=$?
  call_cleanup
  trap - EXIT
  prune_contacts 1001 1003 # on the failure paths too: a killed phone never unregistered
  return "$rc"
}

run_mac_call() {
  local caller=1001 callee=1003
  local app_log="$LOGS/verify-mac-call-app.log" far_log="$LOGS/verify-mac-call-far.log"
  local common=("accounts=$caller:test$caller" server=127.0.0.1 port=5070 transport=udp synthetic=1 auto-register=1)
  [[ "$(uname -s)" == "Darwin" ]] || { STAGE_REASON="the stage needs macOS"; return 3; }
  check_pbx
  ensure_macos_app || return 1
  run_logged scripts/build-dotnet-native-macos.sh || return 1
  build || return 1
  run_tests "$MIN_NATIVE_TESTS" "Category=Native" || { STAGE_REASON="the Category=Native tests failed: ${STAGE_REASON:-see $LOG_FILE}"; return 1; }
  [[ -f "$DEMO_DLL" ]] || { STAGE_REASON="the build left no $DEMO_DLL"; return 1; }
  trap call_cleanup EXIT
  wake_display
  LIVE_LOG="$LOGS/verify-mac-call-app.log"
  local live_log="$LIVE_LOG"
  prune_contacts "$caller" "$callee"

  # The far end: the macOS demo as 1003, answering by itself.
  : >"$far_log"
  "$MACOS_APP/Contents/MacOS/WiseSipDemo" --server 127.0.0.1 --port 5070 --transport udp --synthetic --silent --auto-register \
    --auto-answer --user "$callee" --password "test$callee" --window-x 1240 --log "$ROOT_DIR/$far_log" \
    >>"$LOG_FILE" 2>&1 &
  FAR_PID=$!
  wait_for "$far_log" "DEMO_ACCOUNT user=$callee registered=1" 30 \
    || { STAGE_REASON="the macOS demo did not register as $callee within 30 s (log: $far_log)"; return 1; }

  # Negative control: the same accounts and no script. Idle, the demo must not log DOTNET_CALL, or the check proves nothing.
  echo "idle run: demo $caller:*** server=127.0.0.1 port=5070 (no script), $IDLE_S s" >>"$LOG_FILE"
  start_demo "${common[@]}" || return 1
  sleep "$IDLE_S"
  if grep -q 'DOTNET_CALL' "$live_log" 2>/dev/null; then
    STAGE_REASON="the idle app logs DOTNET_CALL: the check proves nothing (log: $app_log)"
    return 1
  fi
  stop_pid "$RUN_PID"; RUN_PID=""
  cp "$live_log" "$LOGS/verify-mac-call-idle.log"
  prune_contacts "$caller"

  # The call: the demo dials after 4 s and hangs up $HANG_UP_S s after the call is up.
  echo "call run: demo $caller:*** server=127.0.0.1 port=5070 script=wait=4,call=$callee,wait-calls=1,wait=$HANG_UP_S,hang-up" >>"$LOG_FILE"
  local call_started=$SECONDS
  start_demo "${common[@]}" "script=wait=4,call=$callee,wait-calls=1,wait=$HANG_UP_S,hang-up" || return 1
  # CALL_WAIT_S counts from the demo's start, so the 3 s start_demo waits for the process are part of it.
  local call_left=$(( CALL_WAIT_S - (SECONDS - call_started) ))
  [[ "$call_left" -ge 1 ]] || call_left=1
  if ! wait_for "$live_log" 'DOTNET_CALL decoded=[0-9]+ audio_frames=[0-9]+' "$call_left"; then
    STAGE_REASON="no DOTNET_CALL line within $CALL_WAIT_S s of the launch (log: $app_log; tail: $(tail -n 2 "$live_log" | cut -c1-200 | tr '\n' ' '))"
    return 1
  fi
  local decoded audio
  decoded="$(last_counter "$live_log" DOTNET_CALL decoded)"
  audio="$(last_counter "$live_log" DOTNET_CALL audio_frames)"
  grep 'DOTNET_CALL' "$live_log" | tail -n 1 | tee -a "$LOG_FILE"
  if [[ "$decoded" -lt $MIN_DECODED || "$audio" -lt $MIN_AUDIO ]]; then
    STAGE_REASON="DOTNET_CALL decoded=$decoded audio_frames=$audio, wanted decoded>=$MIN_DECODED audio_frames>=$MIN_AUDIO"
    if [[ "$decoded" -eq 0 && "$audio" -eq 0 ]]; then
      STAGE_REASON="$STAGE_REASON; both are 0: check for a dead Docker UDP forward of the PBX media ports (B28, scripts/lib/pbx-ports.sh)"
    fi
    return 1
  fi

  # The far end: it answered, and at the hang-up it had decoded the pictures and received the audio the demo sent.
  wait_for "$far_log" 'call ended' $(( HANG_UP_S + 20 )) \
    || { STAGE_REASON="the far end saw no end of the call within $(( HANG_UP_S + 20 )) s (log: $far_log)"; return 1; }
  grep -q 'call answered' "$far_log" || { STAGE_REASON="the far end's log has no 'call answered' (log: $far_log)"; return 1; }
  local far_video far_audio
  far_video="$(far_ended_value "$far_log" video_frames_decoded)"
  far_audio="$(far_ended_value "$far_log" rtp_received)"
  grep 'call ended' "$far_log" | tail -n 1 | cut -c1-300 | tee -a "$LOG_FILE"
  if [[ "$far_video" -lt $MIN_FAR_VIDEO || "$far_audio" -lt $MIN_FAR_AUDIO ]]; then
    STAGE_REASON="the far end's report: video_frames_decoded=$far_video rtp_received=$far_audio, wanted >=$MIN_FAR_VIDEO and >=$MIN_FAR_AUDIO (log: $far_log)"
    return 1
  fi
  call_cleanup
  trap - EXIT
  prune_contacts "$caller" "$callee"
}

stage_look() {
  build || return 1
  run_tests "$MIN_LOOK_TESTS" "Category=Look" || return 1
}

stage_secrets() {
  if [[ "$(uname -s)" != "Darwin" ]]; then
    STAGE_REASON="the Keychain stage needs macOS"
    return 3
  fi
  build || return 1
  run_tests 3 "Category=Secrets" || return 1
}

# The last windows.yml run of this branch must be for HEAD, finished, successful, and its Demo win-x64 build step successful.
stage_windows() {
  local branch head run status conclusion sha step
  command -v gh >/dev/null || { STAGE_REASON="gh is not on PATH"; return 1; }
  branch="$(git rev-parse --abbrev-ref HEAD)"
  head="$(git rev-parse HEAD)"
  run="$(gh run list --workflow windows.yml --branch "$branch" --limit 1 --json databaseId,status,conclusion,headSha \
    --jq '.[0] | "\(.databaseId)|\(.status)|\(.conclusion)|\(.headSha)"' 2>>"$LOG_FILE")" || { STAGE_REASON="gh run list failed (log: $LOG_FILE)"; return 1; }
  echo "last windows.yml run on $branch: ${run:-none}" >>"$LOG_FILE"
  IFS='|' read -r run status conclusion sha <<<"$run"
  [[ -n "$run" ]] || { STAGE_REASON="no windows.yml run on $branch (push it)"; return 1; }
  [[ "$sha" == "$head" ]] || { STAGE_REASON="the last windows.yml run ($run) is for $sha, not HEAD $head (push HEAD)"; return 1; }
  [[ "$status" == "completed" ]] || { STAGE_REASON="windows.yml run $run is $status"; return 1; }
  # The demo job decides: the Core job of the same workflow tests crates/ (outside this sample's scope) and reports on its own.
  echo "whole run concluded: $conclusion" >>"$LOG_FILE"
  conclusion="$(gh run view "$run" --json jobs --jq '[.jobs[] | select(.name == "demo") | .conclusion] | join(",")' 2>>"$LOG_FILE")"
  [[ "$conclusion" == "success" ]] || { STAGE_REASON="the demo job of windows.yml run $run concluded ${conclusion:-missing}"; return 1; }
  step="$(gh run view "$run" --json jobs --jq '[.jobs[] | select(.name == "demo") | .steps[] | select(.name | startswith("Build the Demo for win-x64")) | .conclusion] | join(",")' 2>>"$LOG_FILE")"
  echo "Demo win-x64 build step: ${step:-missing}" >>"$LOG_FILE"
  [[ "$step" == "success" ]] || { STAGE_REASON="windows.yml run $run has no successful 'Build the Demo for win-x64' step (got: ${step:-none})"; return 1; }
}

stage_untouched() {
  local base changed
  base="$(git merge-base HEAD "$BASE_BRANCH" 2>>"$LOG_FILE")" || { STAGE_REASON="no merge base with $BASE_BRANCH"; return 1; }
  changed="$( { git diff --name-only "$base" -- "${FROZEN[@]}"; git ls-files --others --exclude-standard -- "${FROZEN[@]}"; } | sort -u)"
  echo "base $base; changed under frozen paths: ${changed:-none}" >>"$LOG_FILE"
  if [[ -n "$changed" ]]; then
    STAGE_REASON="changed under frozen paths: $(echo "$changed" | head -n 5 | tr '\n' ' ')"
    return 1
  fi
}

stages=()
for arg in "$@"; do
  case "$arg" in
    --allow-skip) ALLOW_SKIP=1 ;;
    -*) setup_error "unknown option $arg" ;;
    *)
      known=0
      for s in "${ALL_STAGES[@]}"; do [[ "$s" == "$arg" ]] && known=1; done
      [[ $known -eq 1 ]] || setup_error "unknown stage $arg (stages: ${ALL_STAGES[*]})"
      stages+=("$arg")
      ;;
  esac
done
[[ ${#stages[@]} -gt 0 ]] || stages=("${ALL_STAGES[@]}")
command -v dotnet >/dev/null || setup_error "dotnet is not on PATH (install the .NET 10 SDK)"

mkdir -p "$LOGS"
failed=0
for stage in "${stages[@]}"; do
  LOG_FILE="$LOGS/verify-$stage.log"
  : >"$LOG_FILE"
  STAGE_REASON=""
  rc=0
  "stage_$stage" || rc=$?
  if [[ $rc -eq 0 ]]; then
    echo "PASS $stage"
  elif [[ $rc -eq 3 && $ALLOW_SKIP -eq 1 ]]; then
    echo "SKIP $stage: $STAGE_REASON"
  else
    echo "FAIL $stage: $STAGE_REASON"
    failed=1
  fi
done
exit "$failed"
