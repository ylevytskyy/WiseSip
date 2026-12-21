#!/usr/bin/env bash
# Acceptance harness for the macOS sample (specs/macos-sample/spec.md, Definition of done).
# Usage: scripts/verify-macos-sample.sh [stage...]
# Stages run in order: core abi swift app multi. Prints "PASS <stage>" or "FAIL <stage>: <reason>".
# Exit 0: all stages pass. 1: a stage failed. 2: setup error (not macOS, the PBX container is not up or
# advertises another address than the host's, unknown stage).
#   core   cargo test, clippy, fmt and deny for the workspace; no new third-party crate ships
#   abi    the commands of scripts/sdk-stages/abi.sh: the C ABI tests, the header, the release library files
#   swift  swift build and swift test in platforms/swift under the test proxy (the session tests among them)
#   app    two instances of the app register, call and answer by themselves; each must decode pictures and
#          receive audio; a picture of what each one received and a screenshot of each window are kept
#   multi  one app holds accounts 1171 and 1172; 1173 and 1174 call them; the app merges the two calls. Needs both
#          accounts registered, "DEMO_CALLS count=2 1171=merged 1172=merged", and in the merged span 1173's recording
#          has 1174's 800 Hz and not its own 600 Hz, 1174's the mirror image. Keeps .logs/multi-account/demo-merged-app.png
#          (the app's own drawing of its window, must be at least 1000 px wide) and, with Screen Recording permission,
#          demo-merged-window.png (screencapture); without it a NOTE says so. Exit 2 when 1171 to 1174 are not all on the
#          PBX, or hold a contact or channel from an earlier run. Only the contacts and channels of 1171 to 1174 are
#          cleared, at the end (the app's quit may not unregister).
# Environment: WISESIP_PBX_HOST (the PBX's address, default 127.0.0.1).
# The app stage needs a logged-in session with a window server. Its screenshots (.logs/demo-window-*.png) need
# the Screen Recording permission for the terminal; without it they are skipped with a note, not failed.
# shellcheck disable=SC2329  # stage_* are called indirectly
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PBX_CONTAINER=wisesip-asterisk
PBX_HOST="${WISESIP_PBX_HOST:-127.0.0.1}"
ALL_STAGES=(core abi swift app multi)
PBX_STAGES=(app multi)
BUNDLE_ID=org.wisesip.demo
MIN_DECODED=30
MIN_AUDIO=100
STAGE_REASON=""

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

host_lan_ip() {
  local ip
  if [[ -n "${EXTERNAL_IP:-}" ]]; then echo "$EXTERNAL_IP"; return; fi
  ip="$(ipconfig getifaddr en0 2>/dev/null || ipconfig getifaddr en1 2>/dev/null \
    || ipconfig getifaddr en15 2>/dev/null || true)"
  echo "${ip:-127.0.0.1}"
}

check_pbx() {
  local container_ip host_ip stale
  docker inspect "$PBX_CONTAINER" >/dev/null 2>&1 \
    || setup_error "$PBX_CONTAINER is not running (start it: scripts/run-pbx.sh)"
  container_ip="$(docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' "$PBX_CONTAINER" \
    | sed -n 's/^EXTERNAL_IP=//p')"
  host_ip="$(host_lan_ip)"
  [[ "$container_ip" == "$host_ip" ]] \
    || setup_error "$PBX_CONTAINER has EXTERNAL_IP=${container_ip:-unset} but the host LAN address is $host_ip (restart: scripts/run-pbx.sh)"
  # A phone that was killed never unregistered, and the PBX may ring its dead contact instead of ours.
  stale="$(docker exec "$PBX_CONTAINER" asterisk -rx 'pjsip show contacts' 2>&1 | grep -cE 'Contact: +100[13]/' || true)"
  [[ "$stale" == 0 ]] \
    || setup_error "the PBX still has $stale contacts for 1001 or 1003 from an earlier run (stop those phones, or clear them: docker exec $PBX_CONTAINER asterisk -rx 'database deltree registrar/contact')"
}

# run_logged <name> <command...>: the command's output goes to .logs/verify-macos-<name>.log.
run_logged() {
  local name="$1" rc=0
  shift
  "$@" >".logs/verify-macos-$name.log" 2>&1 || rc=$?
  if [[ $rc -ne 0 ]]; then
    STAGE_REASON="'$*' exited $rc (log: .logs/verify-macos-$name.log)"
    return 1
  fi
}

stage_core() {
  run_logged core-test env -u WISESIP_H264_SETS cargo test --workspace --no-fail-fast --release || return 1
  run_logged core-clippy cargo clippy --workspace --all-targets -- -D warnings || return 1
  run_logged core-fmt cargo fmt --check || return 1
  run_logged core-deny cargo deny check || return 1
  # What ships with the C ABI: workspace crates and the crates the Core already had, nothing else.
  local shipped allowed extra
  shipped="$(set -o pipefail; cargo tree -p wisesip-abi -e normal --prefix none --format '{p}' | awk '{print $1}' | sort -u)" \
    && allowed="$(set -o pipefail; cargo tree -p wisesip-cli -e normal --prefix none --format '{p}' | awk '{print $1}' | sort -u)" \
    && [[ -n "$shipped" && -n "$allowed" ]] || { STAGE_REASON="cargo tree failed"; return 1; }
  extra="$(comm -23 <(echo "$shipped") <(echo "$allowed") | grep -v '^wisesip-' || true)"
  if [[ -n "$extra" ]]; then
    STAGE_REASON="the C ABI ships crates the CLI does not: $(echo "$extra" | tr '\n' ' ')"
    return 1
  fi
}

# stage_abi comes from scripts/sdk-stages/abi.sh (it calls run_logged above).
# shellcheck source=/dev/null
source scripts/sdk-stages/abi.sh

stage_swift() {
  run_logged swift-xcframework scripts/build-apple-xcframework.sh --macos-only || return 1
  run_logged swift-build swift build --package-path platforms/swift --build-tests || return 1
  run_logged swift-test scripts/with-testproxy.sh swift test --package-path platforms/swift || return 1
  run_logged swift-demo-test xcodebuild test -project platforms/swift/Examples/WiseSipDemo/WiseSipDemo.xcodeproj \
    -scheme WiseSipDemo -destination "platform=macOS" -derivedDataPath platforms/swift/.build/xcode-demo-test || return 1
  # The session tests with two real phones are disabled without a server: a skip is not a run.
  if ! grep -Eq 'Test dialReturnsAnActiveCallAndANoneUserCannotRegister\(\) passed' .logs/verify-macos-swift-test.log; then
    STAGE_REASON="the session tests did not run (log: .logs/verify-macos-swift-test.log)"
    return 1
  fi
}

quit_apps() {
  osascript -e "tell application id \"$BUNDLE_ID\" to quit" >/dev/null 2>&1 || true

  for _ in $(seq 1 50); do
    pgrep -f 'WiseSipDemo.app/Contents/MacOS/WiseSipDemo' >/dev/null 2>&1 || return 0
    sleep 0.1
  done
  pkill -f 'WiseSipDemo.app/Contents/MacOS/WiseSipDemo' >/dev/null 2>&1 || true
}

# last_count <log> <field>: the field's value on the log's latest DEMO_CALL line, 0 if there is none.
last_count() {
  local value
  value="$(grep -E '^(.* )?DEMO_CALL ' "$1" 2>/dev/null | tail -n 1 | sed -n "s/.* $2=\([0-9][0-9]*\).*/\1/p")"
  echo "${value:-0}"
}

stage_app() {
  local user decoded audio ok=0 window
  quit_apps
  rm -f .logs/demo-100[13].log .logs/demo-100[13].png .logs/demo-window-100[13].png
  run_logged app-build env WISESIP_PBX_HOST="$PBX_HOST" scripts/run-macos-sample.sh --pair --auto-call || return 1
  for _ in $(seq 1 60); do
    ok=1
    for user in 1001 1003; do
      decoded="$(last_count ".logs/demo-$user.log" decoded)"
      audio="$(last_count ".logs/demo-$user.log" audio_frames)"
      if [[ "$decoded" -lt $MIN_DECODED || "$audio" -lt $MIN_AUDIO ]]; then ok=0; fi
    done
    [[ $ok -eq 1 ]] && break
    sleep 0.5
  done
  # The windows as they are now, while the call runs: a screenshot of each, by the window number it logged.
  for user in 1001 1003; do
    window="$(sed -n 's/.*DEMO_WINDOW id=\([0-9][0-9]*\).*/\1/p' ".logs/demo-$user.log" 2>/dev/null | tail -n 1)"
    if [[ -n "$window" ]] && screencapture -x -o -l "$window" ".logs/demo-window-$user.png" 2>/dev/null; then
      :
    else
      echo "NOTE app: no screenshot of the window of $user (Screen Recording permission, or no window number)"
    fi
  done
  quit_apps
  if [[ $ok -ne 1 ]]; then
    STAGE_REASON="within 30 s: 1001 decoded=$(last_count .logs/demo-1001.log decoded) audio_frames=$(last_count .logs/demo-1001.log audio_frames), 1003 decoded=$(last_count .logs/demo-1003.log decoded) audio_frames=$(last_count .logs/demo-1003.log audio_frames); need $MIN_DECODED and $MIN_AUDIO (logs: .logs/demo-1001.log .logs/demo-1003.log)"
    return 1
  fi
  for user in 1001 1003; do
    if [[ ! -s ".logs/demo-$user.png" ]]; then
      STAGE_REASON="no picture of what $user received (.logs/demo-$user.png)"
      return 1
    fi
  done
}

# ---- multi: two accounts in one app, two calls, one merged conference ----

MULTI_DIR=.logs/multi-account
MULTI_ACCOUNTS="1171 1172 1173 1174"
MULTI_STARTED=0
MULTI_PIDS=()
MULTI_SKIP_MS=500
MULTI_WINDOW_MS=500

now_ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time * 1000'; }

# multi_drop_contacts: removes what 1171 to 1174 hold in the registrar and nothing else.
multi_drop_contacts() {
  local key
  for key in $(docker exec "$PBX_CONTAINER" asterisk -rx 'database show registrar' 2>/dev/null \
    | sed -n 's#^/registrar/contact/\(117[1-4];@[0-9a-f]*\):.*#\1#p'); do
    docker exec "$PBX_CONTAINER" asterisk -rx "database del registrar/contact $key" >/dev/null 2>&1 || true
  done
}

multi_channels() {
  docker exec "$PBX_CONTAINER" asterisk -rx 'core show channels concise' 2>/dev/null | cut -d'!' -f1 \
    | grep -E '^PJSIP/117[1-4]-' || true
}

# multi_hang_up: asks the PBX to hang up the channels of 1171 to 1174 (another endpoint's call is not ours), waits up to 30 s.
multi_hang_up() {
  local deadline=$((SECONDS + 30)) name
  for name in $(multi_channels); do
    docker exec "$PBX_CONTAINER" asterisk -rx "channel request hangup $name" >/dev/null 2>&1 &
  done
  while (( SECONDS < deadline )); do
    [[ -z "$(multi_channels)" ]] && break
    sleep 1
  done
}

multi_cleanup() {
  local pid
  for pid in ${MULTI_PIDS[@]+"${MULTI_PIDS[@]}"}; do
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  MULTI_PIDS=()
  # A setup error leaves the PBX as it was: nothing of ours is there to remove.
  (( MULTI_STARTED )) || return 0
  MULTI_STARTED=0
  quit_apps
  multi_drop_contacts
  multi_hang_up >/dev/null 2>&1 || true
}
trap multi_cleanup EXIT

multi_preflight() {
  local acct endpoint stale
  for acct in $MULTI_ACCOUNTS; do
    endpoint="$(docker exec "$PBX_CONTAINER" asterisk -rx "pjsip show endpoint $acct" 2>&1 || true)"
    grep -qE "Endpoint: +$acct( |/)" <<<"$endpoint" \
      || setup_error "the PBX has no account $acct (its container is older than docker/asterisk/config/pjsip.conf; recreate it: docker compose down && scripts/run-pbx.sh)"
  done
  stale="$(docker exec "$PBX_CONTAINER" asterisk -rx 'pjsip show contacts' 2>&1 | grep -E 'Contact: +117[1-4]/' | tr -s ' ' | tr '\n' ';' || true)"
  [[ -z "$stale" ]] || setup_error "the PBX still holds contacts of 1171 to 1174 from an earlier run: $stale (stop those phones; clear: docker exec $PBX_CONTAINER asterisk -rx 'database del registrar/contact <key>')"
  stale="$(multi_channels | tr '\n' ' ')"
  [[ -z "$stale" ]] || setup_error "the PBX still holds channels of 1171 to 1174 from an earlier run: $stale(hang them up: docker exec $PBX_CONTAINER asterisk -rx 'channel request hangup <name>')"
}

# multi_wait <file> <regex> <tenths of a second>: 0 when a line of the file matches, 1 on timeout.
multi_wait() {
  local ticks=0
  until grep -qE "$2" "$1" 2>/dev/null; do
    (( ticks >= $3 )) && return 1
    sleep 0.1
    ticks=$((ticks + 1))
  done
}

# multi_answered_ms <call output>: the time of "CALL <unix_ms> answered".
multi_answered_ms() { awk '/^CALL [0-9]+ answered$/ { print $2; exit }' "$1"; }

# multi_tones <wav> <answered_ms> <from unix ms> <to unix ms> <hz=mark ...>: every window of the span has each mark.
multi_tones() {
  local wav="$1" from=$(( $3 - $2 )) to=$(( $4 - $2 )) out want line n=0
  shift 4
  (( from < 0 )) && from=0
  out="$(target/release/wisesip tones "$wav" --hz 600,800,1000 --from-ms "$from" --to-ms "$to" --window-ms "$MULTI_WINDOW_MS" 2>&1)" \
    || { STAGE_REASON="wisesip tones on $wav failed: $(tail -n 1 <<<"$out")"; return 1; }
  while IFS= read -r line; do
    [[ "$line" == TONES* ]] || continue
    n=$((n + 1))
    for want in "$@"; do
      [[ " $line " == *" $want "* ]] \
        || { STAGE_REASON="$(basename "$wav") $from-$to ms: wanted $want, got: $line"; return 1; }
    done
  done <<<"$out"
  (( n > 0 )) || { STAGE_REASON="$(basename "$wav") $from-$to ms holds no whole window"; return 1; }
}

multi_run() {
  local app_log="$ROOT_DIR/$MULTI_DIR/demo.log" png="$MULTI_DIR/demo-merged-app.png" window caller user target hz t_merged width
  local pid
  rm -f "$MULTI_DIR"/demo*.log "$MULTI_DIR"/demo-merged-*.png "$MULTI_DIR"/117[34].wav "$MULTI_DIR"/117[34].out
  run_logged multi-build cargo build --quiet --release -p wisesip-cli --bin wisesip || return 1
  quit_apps
  MULTI_STARTED=1
  run_logged multi-app env WISESIP_PBX_HOST="$PBX_HOST" scripts/run-macos-sample.sh -- \
    --server "$PBX_HOST" --port 5070 --transport udp --synthetic --silent \
    --user 1171 --password test1171 --account 1172:test1172 --auto-register --auto-answer \
    --script wait-calls=2,merge,wait=3,screenshot \
    --window-png "$ROOT_DIR/$png" --log "$app_log" || return 1
  if ! multi_wait "$app_log" 'DEMO_ACCOUNT user=1171 registered=1' 300 \
    || ! multi_wait "$app_log" 'DEMO_ACCOUNT user=1172 registered=1' 300; then
    STAGE_REASON="within 30 s the app did not log both DEMO_ACCOUNT registered=1 (log: $MULTI_DIR/demo.log)"
    return 1
  fi
  local contacts
  contacts="$(docker exec "$PBX_CONTAINER" asterisk -rx 'pjsip show contacts' 2>&1 || true)"
  if ! grep -qE 'Contact: +1171/' <<<"$contacts" || ! grep -qE 'Contact: +1172/' <<<"$contacts"; then
    STAGE_REASON="pjsip show contacts does not list both 1171 and 1172: $(grep -E 'Contact:' <<<"$contacts" | tr -s ' ' | tr '\n' ';')"
    return 1
  fi
  # 1173 calls 1171; 2.5 s later 1174 calls 1172. Each far end records what it hears.
  for caller in "1173 1171 600" "1174 1172 800"; do
    read -r user target hz <<<"$caller"
    target/release/wisesip call "$target" --user "$user" --password "test$user" --domain "$PBX_HOST" --port 5070 --duration 40 \
      --audio-source "tone:$hz" --audio-sink "file:$MULTI_DIR/$user.wav" >"$MULTI_DIR/$user.out" 2>&1 &
    pid=$!
    MULTI_PIDS+=("$pid")
    [[ "$user" == 1173 ]] && sleep 2.5
  done
  if ! multi_wait "$app_log" 'DEMO_CALLS count=2 1171=merged 1172=merged' 300; then
    STAGE_REASON="within 30 s the app did not log 'DEMO_CALLS count=2 1171=merged 1172=merged' (last: $(grep DEMO_CALLS "$app_log" | tail -n 1); logs: $MULTI_DIR/demo.log 1173.out 1174.out)"
    return 1
  fi
  t_merged="$(now_ms)"
  # The window as the window server draws it, while the conference runs.
  sleep 1
  window="$(sed -n 's/.*DEMO_WINDOW id=\([0-9][0-9]*\).*/\1/p' "$app_log" | tail -n 1)"
  if [[ -n "$window" ]] && screencapture -x -o -l "$window" "$MULTI_DIR/demo-merged-window.png" 2>/dev/null; then
    :
  else
    rm -f "$MULTI_DIR/demo-merged-window.png"
    echo "NOTE multi: no screenshot of the window (Screen Recording permission, or no window number); the app's own $png stands in"
  fi
  # The script's screenshot comes 3 s after the merge.
  if ! multi_wait "$app_log" 'window written to' 100; then
    STAGE_REASON="the app did not write its window picture within 10 s (log: $MULTI_DIR/demo.log)"
    return 1
  fi
  local waited=0
  until [[ -s "$png" ]]; do
    (( waited >= 50 )) && break
    sleep 0.1
    waited=$((waited + 1))
  done
  width="$(sips -g pixelWidth "$png" 2>/dev/null | sed -n 's/.*pixelWidth: *//p')"
  if [[ ! "$width" =~ ^[0-9]+$ || "$width" -lt 1000 ]]; then
    STAGE_REASON="no window picture of at least 1000 px at $png (pixelWidth: ${width:-none})"
    return 1
  fi
  # The merged span: from half a second after the merge was seen to 2.5 s after it (the app keeps it 3 s at least).
  local a1173 a1174
  a1173="$(multi_answered_ms "$MULTI_DIR/1173.out")"
  a1174="$(multi_answered_ms "$MULTI_DIR/1174.out")"
  if [[ -z "$a1173" || -z "$a1174" ]]; then
    STAGE_REASON="a call was not answered (1173: $(tail -n 1 "$MULTI_DIR/1173.out"); 1174: $(tail -n 1 "$MULTI_DIR/1174.out"))"
    return 1
  fi
  # Hang up before the recordings are read, so the WAV files are complete.
  quit_apps
  for pid in ${MULTI_PIDS[@]+"${MULTI_PIDS[@]}"}; do
    for _ in $(seq 1 150); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
  done
  multi_tones "$MULTI_DIR/1173.wav" "$a1173" $((t_merged + MULTI_SKIP_MS)) $((t_merged + 2500)) 800=1 600=0 || return 1
  multi_tones "$MULTI_DIR/1174.wav" "$a1174" $((t_merged + MULTI_SKIP_MS)) $((t_merged + 2500)) 600=1 800=0 || return 1
}

stage_multi() {
  local rc=0
  mkdir -p "$MULTI_DIR"
  multi_preflight
  multi_run || rc=$?
  multi_cleanup
  return "$rc"
}

[[ "$(uname -s)" == "Darwin" ]] || setup_error "the macOS sample is verified on macOS only"
mkdir -p .logs
stages=("$@")
[[ ${#stages[@]} -gt 0 ]] || stages=("${ALL_STAGES[@]}")
needs_pbx=0
for stage in "${stages[@]}"; do
  [[ " ${ALL_STAGES[*]} " == *" $stage "* ]] || setup_error "unknown stage: $stage (stages: ${ALL_STAGES[*]})"
  [[ " ${PBX_STAGES[*]} " == *" $stage "* ]] && needs_pbx=1
done
[[ $needs_pbx -eq 0 ]] || check_pbx

failed=0
for stage in "${stages[@]}"; do
  STAGE_REASON=""
  if "stage_$stage"; then
    echo "PASS $stage"
  else
    echo "FAIL $stage: $STAGE_REASON"
    failed=1
  fi
done
exit "$failed"
