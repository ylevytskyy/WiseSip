#!/usr/bin/env bash
# Acceptance harness for the Messenger app (specs/swift-messenger-sample/m4-app.md, "Seam").
# Usage: scripts/verify-messenger-sample.sh [stage...]
# Stages run in order: build unit live restart release shots. Prints "PASS <stage>" or "FAIL <stage>: <reason>".
# Exit 0: all stages pass. 1: a stage failed. 2: setup error (not macOS, no xcodegen, unknown stage, no simulator).
#   build  xcodegen generate, then xcodebuild build of WiseSipMessenger with warnings as errors for macOS, an iPhone
#          simulator and an iPad simulator, and the built app's bundle id is com.wisesip.messenger on each.
#            iPhone: the simulator $WS_SIM_UDID names (set by ws-sim), else the one scripts/ios-simulator.sh boots.
#            iPad:   destination 'generic/platform=iOS Simulator' (a build needs no booted device); the app's
#                    arm64 only: the Core's simulator slice has no x86_64. The app's TARGETED_DEVICE_FAMILY 1,2 is checked in the built Info.plist (UIDeviceFamily holds 1 and 2).
#   unit   xcodebuild test of MessengerKitTests on macOS, then on the iPhone simulator $WS_SIM_UDID names (needs ws-sim): the log
#          must show the #if os(iOS) tests of the data-protection keychain and the state file's file protection passed, and the
#          real Keychain test (keychainSecretsBehaveLikeMemorySecrets) passed and did not record "SKIPPED:".
#   live   the Debug macOS app as 1211 and the Debug iPhone-simulator app as 1212, both over TLS (port 5071, the root's CA)
#          with --synthetic, driven by launch options and judged from their MESSENGER lines and the PBX: each texts the
#          other a Cyrillic and emoji text (received encrypted=1 with the sender's length and hash, delivered for each id);
#          then 1211 makes a video call and 1212 answers by its script in its own IncomingCallView (call active video=1 on
#          both, video decoded of at least 30 within 20 s, the PBX holds channels of 1211 and 1212 only).
#          At its end 1211 shows the ended call (its reason) and takes it off the screen by itself.
#   restart  1212 starts again with a new data directory (a new identity): 1211 logs key-changed and banner count=1, its
#          text is refused (send-failed keyChangePending); 1211 restarts with the same data directory, still undecided, and
#          logs banner count=1 again; after accept-key its next text is delivered.
#   release  a Release build given the same options prints no MESSENGER line in 15 s and leaves no contact for 1211 (the
#          Debug build given them first, as the control that the check can fail).
#   shots  the screenshots (spec, Definition of done 7): the Debug app as 1211, started with --seed (sample chats and calls of
#          1212 to 1214), shot on the iPhone simulator (ws-sim wise-sip), the iPad simulator (ws-sim wise-sip-ipad) and the Mac, in
#          light and dark, seven screens each: chat list, conversation, incoming call, active video call, the call just ended, call
#          history, safety number. 1212 (a second macOS app) texts 1211 so the safety number exists (the CLI has no end-to-end encryption); the
#          calls are real calls from 1213 by the CLI (wisesip call, synthetic camera). Output: .logs/messenger/shots/
#          <iphone|ipad|mac>-<screen>-<light|dark>.png, 42 files, each the device's pixel size and not one colour; each
#          active-call picture holds the test pattern (platforms/expo/verify/scripts/check-test-pattern.js). iOS: simctl io
#          screenshot; Mac: the window's own drawing, and screencapture -l for the call window (it needs Screen Recording
#          permission for the terminal: without it the stage is a setup error that says so). The stage takes both simulator
#          locks itself (ws-sim wise-sip, then ws-sim wise-sip-ipad); a caller that holds wise-sip already is fine.
#   Each app gets a fresh --data-dir in a temporary directory; at exit (trap, also on failure) the apps are stopped and the
#   directories and their Keychain items (service com.wisesip.messenger.<directory name>) are deleted.
# Environment: WS_SIM_UDID (the iPhone simulator to build for and to run the iOS app in; set by ws-sim; live and restart
#   need it). WISESIP_CA_FILE (the PBX's CA, default docker/asterisk/tls/ca.pem of the root checkout). WISESIP_PBX_CONTAINER
#   (default wisesip-asterisk; the gate only reads it, it never starts or stops the PBX).
# The live, restart and release stages need the PBX up (scripts/run-pbx.sh in the root checkout) and an unlocked screen.
# Logs: .logs/messenger/<name>.log (xcodebuild) and .logs/messenger/<stage>-<account>.log (the apps' MESSENGER lines).
# shellcheck disable=SC2329  # stage_* are called indirectly
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

APP_DIR=platforms/swift/Examples/Messenger
PROJECT="$APP_DIR/Messenger.xcodeproj"
SCHEME=WiseSipMessenger
DERIVED=platforms/swift/.build/xcode-messenger
BUNDLE_ID=com.wisesip.messenger
LOG_DIR=.logs/messenger
ALL_STAGES=(build unit live restart release shots)
STAGE_REASON=""

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

# run_logged <name> <command...>: the command's output goes to .logs/messenger/<name>.log.
run_logged() {
  local name="$1" rc=0
  shift
  "$@" >"$LOG_DIR/$name.log" 2>&1 || rc=$?
  if [[ $rc -ne 0 ]]; then
    STAGE_REASON="'$*' exited $rc (log: $LOG_DIR/$name.log)"
    return 1
  fi
}

generate() {
  run_logged xcodegen bash -c "cd '$APP_DIR' && xcodegen generate --quiet"
}

# check_bundle <name> <Info.plist>: CFBundleIdentifier is com.wisesip.messenger; with a family, UIDeviceFamily holds 1 and 2.
check_bundle() {
  local name="$1" plist="$2" id family
  [[ -f "$plist" ]] || { STAGE_REASON="$name: no built Info.plist at $plist"; return 1; }
  id="$(plutil -extract CFBundleIdentifier raw -o - "$plist" 2>/dev/null || true)"
  [[ "$id" == "$BUNDLE_ID" ]] || { STAGE_REASON="$name: bundle id is '${id:-none}', want $BUNDLE_ID"; return 1; }
  if [[ "$name" == ipad ]]; then
    family="$(plutil -extract UIDeviceFamily json -o - "$plist" 2>/dev/null || true)"
    [[ "$family" == *1* && "$family" == *2* ]] \
      || { STAGE_REASON="ipad: UIDeviceFamily is '${family:-none}', want 1 and 2"; return 1; }
  fi
}

stage_build() {
  local udid
  generate || return 1
  run_logged build-macos xcodebuild build -project "$PROJECT" -scheme "$SCHEME" -destination 'platform=macOS' \
    -derivedDataPath "$DERIVED-macos" SWIFT_TREAT_WARNINGS_AS_ERRORS=YES || return 1
  check_bundle macos "$DERIVED-macos/Build/Products/Debug/$SCHEME.app/Contents/Info.plist" || return 1

  udid="${WS_SIM_UDID:-}"
  [[ -n "$udid" ]] || udid="$(scripts/ios-simulator.sh)" || setup_error "no iPhone simulator (scripts/ios-simulator.sh failed)"
  run_logged build-iphone xcodebuild build -project "$PROJECT" -scheme "$SCHEME" -destination "id=$udid" \
    -derivedDataPath "$DERIVED-iphone" CODE_SIGNING_ALLOWED=NO SWIFT_TREAT_WARNINGS_AS_ERRORS=YES || return 1
  check_bundle iphone "$DERIVED-iphone/Build/Products/Debug-iphonesimulator/$SCHEME.app/Info.plist" || return 1

  run_logged build-ipad xcodebuild build -project "$PROJECT" -scheme "$SCHEME" -destination 'generic/platform=iOS Simulator' \
    -derivedDataPath "$DERIVED-ipad" ARCHS=arm64 CODE_SIGNING_ALLOWED=NO SWIFT_TREAT_WARNINGS_AS_ERRORS=YES || return 1
  check_bundle ipad "$DERIVED-ipad/Build/Products/Debug-iphonesimulator/$SCHEME.app/Info.plist" || return 1
}

stage_unit() {
  generate || return 1
  # xcodebuild hands the test process only TEST_RUNNER_-prefixed variables: pass the live switches on (WISESIP_PBX_TLS=1).
  local name
  while IFS='=' read -r name _; do
    [[ "$name" == WISESIP_* ]] && export "TEST_RUNNER_$name=${!name}"
  done < <(env)
  run_logged unit xcodebuild test -project "$PROJECT" -scheme "$SCHEME" -destination 'platform=macOS' \
    -derivedDataPath "$DERIVED-unit" SWIFT_TREAT_WARNINGS_AS_ERRORS=YES || return 1
  if ! grep -Eq 'Executed [1-9][0-9]* tests?|Test run with [1-9][0-9]* tests? .*passed' "$LOG_DIR/unit.log"; then
    STAGE_REASON="no test ran (log: $LOG_DIR/unit.log)"
    return 1
  fi
  ios_ready
  # Signed ad hoc (no CODE_SIGNING_ALLOWED=NO): an unsigned simulator bundle has no keychain entitlement.
  run_logged unit-ios xcodebuild test -project "$PROJECT" -scheme "$SCHEME" -destination "id=$WS_SIM_UDID" \
    -derivedDataPath "$DERIVED-iphone-unit" SWIFT_TREAT_WARNINGS_AS_ERRORS=YES || return 1
  check_ios_protection_tests
}

# check_ios_protection_tests: the iOS unit log must show the tests of the #if os(iOS) branches ran and passed.
check_ios_protection_tests() {
  local log="${1:-$LOG_DIR/unit-ios.log}" name
  [[ -f "$log" ]] || { STAGE_REASON="the iOS unit run left no log ($log)"; return 1; }
  # keychainSecretsBehaveLikeMemorySecrets is the real Keychain run, the reason the tests are hosted in the app: it passes
  # without touching the Keychain when it records "SKIPPED:", so a skip fails the stage.
  for name in onlyIOSUsesTheDataProtectionKeychain theWriteIsAtomicAndOniOSProtectedUntilFirstUnlock keychainSecretsBehaveLikeMemorySecrets; do
    grep -Eq "Test $name\(\) passed" "$log" || { STAGE_REASON="iOS run: test $name did not pass (log: $log)"; return 1; }
  done
  if grep -q 'SKIPPED:' "$log"; then
    STAGE_REASON="iOS run: a test skipped itself ($(grep -m1 'SKIPPED:' "$log" | cut -c1-200)) (log: $log)"
    return 1
  fi
}


# ---------------------------------------------------------------------------------------------------------------------
# The live stages: automated runs of the Debug apps against the Docker PBX.

PBX_CONTAINER="${WISESIP_PBX_CONTAINER:-wisesip-asterisk}"
MAC_APP="$DERIVED-macos/Build/Products/Debug/$SCHEME.app"
MAC_BIN="$MAC_APP/Contents/MacOS/$SCHEME"
# The app the simulator runs is signed (ad hoc): an unsigned one has no keychain entitlement and cannot reach the Keychain.
IOS_APP="$DERIVED-iphone-run/Build/Products/Debug-iphonesimulator/$SCHEME.app"
RELEASE_APP="$DERIVED-release/Build/Products/Release/$SCHEME.app"
TLS_PORT=5071
RUN_DIR=""
APP_PIDS=()
MAC_SERVICES=()
IOS_BOOTED=0
SHOTS_RAN=0
# The simulator the next iOS launch uses (the iPhone's, or the iPad's during the shots) and extra launch options.
IOS_UDID=""
LAUNCH_EXTRA=()
RAN_APPS=0
USED_ACCOUNTS=()
LAUNCH_PID="" LAUNCH_LOG="" LAUNCH_SERVICE=""

# The PBX's CA: WISESIP_CA_FILE, else docker/asterisk/tls/ca.pem of this checkout, else of the root checkout.
ca_file() {
  local root
  if [[ -n "${WISESIP_CA_FILE:-}" ]]; then echo "$WISESIP_CA_FILE"; return; fi
  root="$(cd "$(git rev-parse --git-common-dir)/.." && pwd -P)"
  if [[ -f docker/asterisk/tls/ca.pem ]]; then echo "$PWD/docker/asterisk/tls/ca.pem"; else echo "$root/docker/asterisk/tls/ca.pem"; fi
}

pbx() { docker exec "$PBX_CONTAINER" asterisk -rx "$1" 2>&1; }

# contacts <user>: how many contacts the PBX lists for the endpoint.
contacts() { pbx 'pjsip show contacts' | grep -cE "Contact: +$1/" || true; }

# pbx_address_note: when the PBX advertises another media address than this Mac's (the Mac got a new address after the PBX
# started), no RTP reaches the apps; says so (the PBX is restarted in the root checkout, never by this script).
pbx_address_note() {
  local advertised host
  advertised="$(docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' "$PBX_CONTAINER" 2>/dev/null | sed -n 's/^EXTERNAL_IP=//p')"
  host="$(ipconfig getifaddr en0 2>/dev/null || ipconfig getifaddr en1 2>/dev/null || ipconfig getifaddr en15 2>/dev/null || true)"
  if [[ -n "$advertised" && -n "$host" && "$advertised" != "$host" ]]; then
    echo " (the PBX advertises media address $advertised but this Mac is $host: restart the PBX in the root checkout, scripts/run-pbx.sh)"
  fi
}

check_live_setup() {
  local user
  [[ "$(ioreg -n Root -d1 -a 2>/dev/null | grep -c 'CGSSessionScreenIsLocked')" == 0 ]] || setup_error "the screen is locked (the macOS app needs a window server session)"
  docker inspect "$PBX_CONTAINER" >/dev/null 2>&1 || setup_error "$PBX_CONTAINER is not running (start it in the root checkout: scripts/run-pbx.sh)"
  [[ -f "$(ca_file)" ]] || setup_error "no CA file at $(ca_file) (WISESIP_CA_FILE)"
  for user in 1211 1212 1213 1214; do
    grep -qE "Endpoint: +${user}[/ ]" <<<"$(pbx 'pjsip show endpoints')" \
      || setup_error "the PBX has no endpoint $user (the root checkout must rebuild it for slice 4.2)"
  done
  for user in 1211 1212; do
    [[ "$(contacts "$user")" == 0 ]] || setup_error "the PBX lists a contact for $user from an earlier run (stop that phone first)"
  done
}

# ios_ready: the iPhone simulator ws-sim holds.
ios_ready() {
  [[ -n "${WS_SIM_UDID:-}" ]] || setup_error "WS_SIM_UDID is not set (run: ws-sim wise-sip -- scripts/verify-messenger-sample.sh ...)"
  IOS_BOOTED=1
}

# build_debug <macos|iphone>: an incremental Debug build, so a stage can run alone.
build_debug() {
  generate || return 1
  if [[ "$1" == macos ]]; then
    run_logged build-macos xcodebuild build -project "$PROJECT" -scheme "$SCHEME" -destination 'platform=macOS' \
      -derivedDataPath "$DERIVED-macos" SWIFT_TREAT_WARNINGS_AS_ERRORS=YES
  else
    ios_ready
    run_logged build-iphone-run xcodebuild build -project "$PROJECT" -scheme "$SCHEME" -destination "id=$WS_SIM_UDID" \
      -derivedDataPath "$DERIVED-iphone-run" SWIFT_TREAT_WARNINGS_AS_ERRORS=YES
  fi
}

# --- clean-up: runs at exit, also after a failure -------------------------------------------------------------------

stop_apps() {
  local pid
  for pid in ${APP_PIDS[@]+"${APP_PIDS[@]}"}; do kill "$pid" 2>/dev/null || true; done
  for pid in ${APP_PIDS[@]+"${APP_PIDS[@]}"}; do
    for _ in $(seq 1 30); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
    kill -9 "$pid" 2>/dev/null || true
  done
  APP_PIDS=()
  if [[ $IOS_BOOTED -eq 1 && -n "${WS_SIM_UDID:-}" ]]; then
    xcrun simctl terminate "$WS_SIM_UDID" "$BUNDLE_ID" >/dev/null 2>&1 || true
  fi
  if [[ -n "${WS_SIM_UDID_IPAD:-}" && $SHOTS_RAN -eq 1 ]]; then
    xcrun simctl terminate "$WS_SIM_UDID_IPAD" "$BUNDLE_ID" >/dev/null 2>&1 || true
  fi
}

# forget_keychain: deletes the Keychain items of this run. macOS: by each service from the login keychain. The simulator: the
# simulator's keychain database keeps its items in a file, the service and account hashed, so the rows are told by the
# app's access group, which holds only this app's items (the apps are stopped by now, and ws-sim holds the simulator).
forget_keychain() {
  local service db udid
  for service in ${MAC_SERVICES[@]+"${MAC_SERVICES[@]}"}; do
    for _ in 1 2 3 4 5 6; do
      security delete-generic-password -s "$service" >/dev/null 2>&1 || break
    done
  done
  MAC_SERVICES=()
  for udid in "${WS_SIM_UDID:-none}" "${WS_SIM_UDID_IPAD:-none}"; do
    db="$HOME/Library/Developer/CoreSimulator/Devices/$udid/data/Library/Keychains/keychain-2-debug.db"
    if [[ $IOS_BOOTED -eq 1 && -f "$db" ]]; then
      sqlite3 -cmd '.timeout 5000' "$db" "delete from genp where agrp like '%.$BUNDLE_ID';" >/dev/null 2>&1 \
        || echo "NOTE: the simulator's Keychain items of $BUNDLE_ID were not deleted" >&2
    fi
  done
}

# note_account <user>: this run used the account, so the clean-up may touch what the PBX holds for it (and for no other).
note_account() {
  local user
  for user in ${USED_ACCOUNTS[@]+"${USED_ACCOUNTS[@]}"}; do [[ "$user" == "$1" ]] && return 0; done
  USED_ACCOUNTS+=("$1")
}

# hang_up_channels: hangs up the PBX channels of 1211 and 1212 when this run used them (an app that was killed sends no
# BYE, so its call stays on the PBX). Never a channel of another account.
hang_up_channels() {
  local channel user
  for user in ${USED_ACCOUNTS[@]+"${USED_ACCOUNTS[@]}"}; do
    [[ "$user" == 1211 || "$user" == 1212 ]] || continue
    for channel in $(pbx 'core show channels concise' | sed -n "s#^\(PJSIP/$user-[^!]*\)!.*#\1#p"); do
      pbx "channel request hangup $channel" >/dev/null || true
    done
  done
}

# drop_contacts: what the accounts of this run hold in the registrar and nothing else (an app that was killed never
# unregistered); never the contacts of an account the run did not use.
drop_contacts() {
  local key user
  for user in ${USED_ACCOUNTS[@]+"${USED_ACCOUNTS[@]}"}; do
    [[ "$user" =~ ^121[1-4]$ ]] || continue
    for key in $(docker exec "$PBX_CONTAINER" asterisk -rx 'database show registrar' 2>/dev/null \
      | sed -n "s#^/registrar/contact/\($user;@[0-9a-f]*\):.*#\1#p"); do
      docker exec "$PBX_CONTAINER" asterisk -rx "database del registrar/contact $key" >/dev/null 2>&1 || true
    done
  done
}

cleanup_run() {
  stop_apps
  if [[ $RAN_APPS -eq 1 ]]; then hang_up_channels; drop_contacts; RAN_APPS=0; fi
  USED_ACCOUNTS=()
  forget_keychain
  if [[ -n "$RUN_DIR" ]]; then
    cp "$RUN_DIR"/*.log "$RUN_DIR"/*.log.err "$LOG_DIR/" 2>/dev/null || true
    rm -rf "$RUN_DIR"
  fi
  RUN_DIR=""
}
trap cleanup_run EXIT
trap 'exit 130' INT TERM

begin_run() {
  cleanup_run
  # /tmp, not $TMPDIR: the simulator app wrote its store under $TMPDIR (a /var/folders path) and then printed nothing, hanging the run, one day
  # after the same paths had worked; /tmp always worked.
  RUN_DIR="$(mktemp -d "${WISESIP_GATE_TMP:-/tmp}/messenger-gate.XXXXXX")" || setup_error "no temporary directory"
  RUN_DIR="$(cd "$RUN_DIR" && pwd -P)"
  # The apps read the CA and write their output under the temporary directory: the iOS simulator's processes are denied
  # ~/Documents (a macOS privacy rule), where a checkout may live. The logs are copied to $LOG_DIR at exit.
  cp "$(ca_file)" "$RUN_DIR/ca.pem"
}

# --- starting an app -------------------------------------------------------------------------------------------------

# launch <mac|ios> <log-name> <user> <script>: a fresh data directory (and Keychain service), the app with the launch
# options. Sets LAUNCH_PID and LAUNCH_LOG. The password of 1211..1214 is test<user> (docker/asterisk/config/pjsip.conf).
# launch_in <dir> ...: the same with a data directory that already exists (a restart).
launch() { launch_in "$RUN_DIR/$2-$RANDOM$RANDOM" "$@"; }

launch_in() {
  local dir="$1" kind="$2" name="$3" user="$4" script="$5"
  LAUNCH_LOG="$RUN_DIR/$name.log"
  : >"$LAUNCH_LOG"
  LAUNCH_DIR="$dir"
  local args=(--data-dir "$dir" --account "$user:test$user@127.0.0.1:$TLS_PORT" --transport tls --ca-file "$RUN_DIR/ca.pem"
    --synthetic ${LAUNCH_EXTRA[@]+"${LAUNCH_EXTRA[@]}"} --script "$script")
  # The script is the last argument on purpose: AppKit takes a last argument that names an existing file or folder (a
  # --shots-dir) for a document to open, and then shows no window.
  LAUNCH_SERVICE="$BUNDLE_ID.$(basename "$dir")"
  if [[ "$kind" == mac ]]; then
    MAC_SERVICES+=("$LAUNCH_SERVICE")
    # Without this AppKit restores the windows the last run left (none: the app exits by its script) and opens no window at all,
    # so nothing can be captured (seen: NSApp.windows empty, the log says "has no restoredWindow").
    # NSTreatUnknownArgumentsAsOpen: AppKit reads the arguments in pairs, and one left over (the script after --synthetic) was a
    # document to open: the app ran without a window, so its call screens were never there.
    "$MAC_BIN" -ApplePersistenceIgnoreState YES -NSTreatUnknownArgumentsAsOpen NO "${args[@]}" >"$LAUNCH_LOG" 2>&1 &
    LAUNCH_PID=$!
  else
    # --console keeps simctl attached and streams the app's output (a --stdout file is never written); simctl ends with the app.
    xcrun simctl terminate "${IOS_UDID:-$WS_SIM_UDID}" "$BUNDLE_ID" >/dev/null 2>&1 || true
    xcrun simctl launch --console "${IOS_UDID:-$WS_SIM_UDID}" "$BUNDLE_ID" "${args[@]}" >"$LAUNCH_LOG" 2>&1 &
    LAUNCH_PID=$!
  fi
  APP_PIDS+=("$LAUNCH_PID")
  RAN_APPS=1
  note_account "$user"
}

# wait_line <log> <ere> <seconds>
wait_line() {
  local end=$((SECONDS + $3))
  while ((SECONDS < end)); do
    grep -Eq -- "$2" "$1" 2>/dev/null && return 0
    sleep 0.5
  done
  return 1
}

# wait_registered <log> <user> <who>: the app's runner started (a launch may be slow: a loaded simulator once took 33 s),
# then the account registered within 40 s of that. Sets STAGE_REASON to the step that failed.
wait_registered() {
  wait_line "$1" "^MESSENGER started $2\$" 90 || { STAGE_REASON="$3 did not start within 90 s (log: $1)"; return 1; }
  wait_line "$1" "^MESSENGER registered $2\$" 40 || { STAGE_REASON="$3 did not register within 40 s of starting (log: $1)"; return 1; }
}

# wait_exit <pid> <seconds>: true when the process is gone.
wait_exit() {
  local end=$((SECONDS + $2))
  while ((SECONDS < end)); do
    kill -0 "$1" 2>/dev/null || return 0
    sleep 0.5
  done
  return 1
}

# fp <text>: "len=<UTF-8 bytes> sha=<first 12 hex of SHA-256>", computed by the shell, independent of the app.
fp() { printf 'len=%s sha=%s' "$(printf %s "$1" | wc -c | tr -d ' ')" "$(printf %s "$1" | shasum -a 256 | cut -c1-12)"; }

# sent_id <log> <text>: the id on the log's "sent" line for that text.
sent_id() { sed -n "s/^MESSENGER sent \([0-9][0-9]*\) $(fp "$2")\$/\1/p" "$1" | head -n 1; }

# wait_sent <log> <text> <seconds>: prints the id once the log has the "sent" line, else nothing.
wait_sent() {
  local end=$((SECONDS + $3)) id
  while ((SECONDS < end)); do
    id="$(sent_id "$1" "$2")"
    if [[ -n "$id" ]]; then echo "$id"; return 0; fi
    sleep 0.5
  done
  return 1
}

# max_decoded <log>: the largest "video decoded=" on the log, 0 if none.
max_decoded() {
  local m
  m="$(sed -n 's/^MESSENGER video decoded=\([0-9][0-9]*\)$/\1/p' "$1" 2>/dev/null | sort -n | tail -n 1)"
  echo "${m:-0}"
}

# no_secrets <log...>: no log holds a password (the lines carry a text's length and hash only).
no_secrets() {
  local log
  for log in "$@"; do
    if grep -Eq 'test121[1-4]' "$log" "$log.err" 2>/dev/null; then STAGE_REASON="a password is in $log"; return 1; fi
  done
}

# no_plain_text <text> <log...>: no log holds the text itself (the lines carry its length and hash only).
no_plain_text() {
  local text="$1"
  shift
  local log
  for log in "$@"; do
    if grep -Fq -e "$text" "$log" "$log.err" 2>/dev/null; then STAGE_REASON="a plain text is in $log"; return 1; fi
  done
}

# logs_clean <texts, one per line> <log...>: no log holds a password or any of the texts. Every stage ends with this on all the
# logs it wrote: the apps' logs, a control run's, a helper's.
logs_clean() {
  local texts="$1" text
  shift
  no_secrets "$@" || return 1
  while IFS= read -r text; do
    [[ -z "$text" ]] || no_plain_text "$text" "$@" || return 1
  done <<<"$texts"
}

# channels_of_1211_and_1212_only <concise channel lines>: at least one channel of 1211 and one of 1212, none of another account.
# Sets CHANNELS_REASON when it fails.
channels_of_1211_and_1212_only() {
  if ! grep -Eq '^PJSIP/1211-' <<<"$1"; then CHANNELS_REASON="the PBX shows no channel of 1211 during the call"; return 1; fi
  if ! grep -Eq '^PJSIP/1212-' <<<"$1"; then CHANNELS_REASON="the PBX shows no channel of 1212 during the call"; return 1; fi
  if grep -Evq '^PJSIP/(1211|1212)-' <<<"$1"; then CHANNELS_REASON="the PBX shows a channel of another account during the call"; return 1; fi
}

# one_copy <log...>: no app log says the Objective-C runtime found a class in two images (a library linked twice).
one_copy() {
  local log
  for log in "$@"; do
    if grep -q 'is implemented in both' "$log" 2>/dev/null; then
      STAGE_REASON="a class is loaded twice, a library is linked into two images (log: $log)"
      return 1
    fi
  done
}

stage_live() {
  local mac ios mac_log ios_log t_mac t_ios id_mac id_ios end channels
  begin_run
  check_live_setup
  build_debug macos || return 1
  build_debug iphone || return 1
  run_logged install-iphone xcrun simctl install "$WS_SIM_UDID" "$IOS_APP" || return 1
  t_mac="Привіт від macOS 👋 тест"
  t_ios="Привіт від iOS 🎉 тест"

  launch ios live-1212 1212 "wait=8,text=1211:$t_ios,answer,wait=25,quit" || return 1
  ios=$LAUNCH_PID ios_log=$LAUNCH_LOG
  wait_registered "$ios_log" 1212 "1212 (iOS)" || return 1
  launch mac live-1211 1211 "wait=6,text=1212:$t_mac,wait=4,call=1212,wait=26,hang-up,wait=6,quit" || return 1
  mac=$LAUNCH_PID mac_log=$LAUNCH_LOG
  wait_registered "$mac_log" 1211 "1211 (macOS)" || return 1

  # Acceptance 1: each side received the other's text encrypted, with the sender's length and hash; each sender saw its delivery.
  wait_line "$mac_log" "^MESSENGER received from=1212 encrypted=1 $(fp "$t_ios")\$" 40 \
    || { STAGE_REASON="1211 did not receive 1212's text encrypted (log: $mac_log)"; return 1; }
  wait_line "$ios_log" "^MESSENGER received from=1211 encrypted=1 $(fp "$t_mac")\$" 40 \
    || { STAGE_REASON="1212 did not receive 1211's text encrypted (log: $ios_log)"; return 1; }
  id_mac="$(sent_id "$mac_log" "$t_mac")" id_ios="$(sent_id "$ios_log" "$t_ios")"
  [[ -n "$id_mac" && -n "$id_ios" ]] || { STAGE_REASON="a sender did not log 'sent' for its text (logs: $mac_log $ios_log)"; return 1; }
  wait_line "$mac_log" "^MESSENGER delivered $id_mac\$" 20 || { STAGE_REASON="1211's text $id_mac was not delivered (log: $mac_log)"; return 1; }
  wait_line "$ios_log" "^MESSENGER delivered $id_ios\$" 20 || { STAGE_REASON="1212's text $id_ios was not delivered (log: $ios_log)"; return 1; }

  # Acceptance 2: the video call.
  wait_line "$mac_log" '^MESSENGER call active video=1$' 40 || { STAGE_REASON="1211's call did not become active with video (log: $mac_log)"; return 1; }
  wait_line "$ios_log" '^MESSENGER screen incoming-call$' 20 || { STAGE_REASON="1212 did not show its incoming call screen (log: $ios_log)"; return 1; }
  wait_line "$ios_log" '^MESSENGER call active video=1$' 20 || { STAGE_REASON="1212 did not answer into an active video call (log: $ios_log)"; return 1; }
  end=$((SECONDS + 20))
  while ((SECONDS < end)); do
    [[ "$(max_decoded "$mac_log")" -ge 30 && "$(max_decoded "$ios_log")" -ge 30 ]] && break
    sleep 1
  done
  [[ "$(max_decoded "$mac_log")" -ge 30 && "$(max_decoded "$ios_log")" -ge 30 ]] \
    || { STAGE_REASON="video decoded under 30 within 20 s: 1211 $(max_decoded "$mac_log"), 1212 $(max_decoded "$ios_log")$(pbx_address_note)"; return 1; }
  # The incoming call screen came before the call went active on 1212 (it answers from that screen).
  [[ "$(grep -n '^MESSENGER screen incoming-call$' "$ios_log" | head -n 1 | cut -d: -f1)" -lt "$(grep -n '^MESSENGER call active video=1$' "$ios_log" | head -n 1 | cut -d: -f1)" ]] \
    || { STAGE_REASON="1212 went active before its incoming call screen showed (log: $ios_log)"; return 1; }
  channels="$(pbx 'core show channels concise' | grep '^PJSIP/' || true)"
  echo "$channels" >"$LOG_DIR/live-channels.log"
  channels_of_1211_and_1212_only "$channels" || { STAGE_REASON="$CHANNELS_REASON (log: $LOG_DIR/live-channels.log)"; return 1; }
  # At the end 1211 shows the ended call with its reason and takes it off by itself after 3 s (the script closes nothing, and quits
  # the app 6 s after the hang-up: a wait of 5 s does not take the app's exit for it).
  wait_line "$mac_log" '^MESSENGER screen ended-call$' 40 || { STAGE_REASON="1211 did not show the ended call (log: $mac_log)"; return 1; }
  end=$SECONDS
  wait_line "$mac_log" '^MESSENGER screen ended-call-gone$' 5 || { STAGE_REASON="the ended call stayed on 1211's screen (log: $mac_log)"; return 1; }
  ((SECONDS - end >= 2)) || { STAGE_REASON="the ended call left 1211's screen within $((SECONDS - end)) s, want about 3 (log: $mac_log)"; return 1; }
  wait_exit "$mac" 40 || { STAGE_REASON="the macOS app did not quit by its script (log: $mac_log)"; return 1; }
  wait_exit "$ios" 40 || { STAGE_REASON="the iOS app did not quit by its script (log: $ios_log)"; return 1; }
  logs_clean "$t_mac"$'\n'"$t_ios" "$mac_log" "$ios_log" || return 1
  one_copy "$mac_log" "$ios_log" || return 1
}

stage_restart() {
  local a b1 b2 a_log b1_log b2_log a2_log t_a t_b1 t_b2 t_blocked t_after id dir
  begin_run
  check_live_setup
  build_debug macos || return 1
  build_debug iphone || return 1
  run_logged install-iphone xcrun simctl install "$WS_SIM_UDID" "$IOS_APP" || return 1
  t_a="first from 1211" t_b1="first from 1212" t_b2="from the new 1212" t_blocked="refused until decided" t_after="after accept"

  # 1212 (iOS) first, then 1211 (macOS); they trust each other's identity after the first texts.
  launch ios restart-1212-a 1212 "wait=8,text=1211:$t_b1,wait=12,quit" || return 1
  b1=$LAUNCH_PID b1_log=$LAUNCH_LOG
  wait_registered "$b1_log" 1212 "1212" || return 1
  # 1211 stays up through the new identity of 1212 and tries a text while the change awaits a decision.
  launch mac restart-1211-a 1211 "wait=6,text=1212:$t_a,wait=62,text=1212:$t_blocked,wait=3,quit" || return 1
  a=$LAUNCH_PID a_log=$LAUNCH_LOG dir=$LAUNCH_DIR
  wait_registered "$a_log" 1211 "1211" || return 1
  wait_line "$a_log" "^MESSENGER received from=1212 encrypted=1 $(fp "$t_b1")\$" 40 || { STAGE_REASON="1211 did not receive the first text of 1212 (log: $a_log)"; return 1; }
  id="$(wait_sent "$a_log" "$t_a" 20)" || { STAGE_REASON="the first text of 1211 was not sent (log: $a_log)"; return 1; }
  wait_line "$a_log" "^MESSENGER delivered $id\$" 20 || { STAGE_REASON="the first text of 1211 was not delivered (log: $a_log)"; return 1; }
  wait_exit "$b1" 40 || { STAGE_REASON="the first 1212 did not quit (log: $b1_log)"; return 1; }

  # Acceptance 3, first part: 1212 again, with a new data directory (a new identity).
  launch ios restart-1212-b 1212 "wait=3,text=1211:$t_b2,wait=90,quit" || return 1
  b2=$LAUNCH_PID b2_log=$LAUNCH_LOG
  wait_registered "$b2_log" 1212 "the new 1212" || return 1
  wait_line "$a_log" '^MESSENGER key-changed 1212$' 45 || { STAGE_REASON="1211 did not log key-changed 1212 (log: $a_log)"; return 1; }
  wait_line "$a_log" '^MESSENGER banner 1212 count=1$' 10 || { STAGE_REASON="1211 did not log banner 1212 count=1 (log: $a_log)"; return 1; }
  wait_line "$a_log" '^MESSENGER send-failed keyChangePending$' 60 || { STAGE_REASON="1211's text was not refused with keyChangePending (log: $a_log)"; return 1; }
  wait_exit "$a" 30 || { STAGE_REASON="the first 1211 did not quit (log: $a_log)"; return 1; }

  # Second part: 1211 again with the SAME data directory, undecided: the pending change comes back.
  launch_in "$dir" mac restart-1211-b 1211 "wait=8,accept-key=1212,text=1212:$t_after,wait=8,quit" || return 1
  a=$LAUNCH_PID a2_log=$LAUNCH_LOG
  wait_registered "$a2_log" 1211 "the restarted 1211" || return 1
  wait_line "$a2_log" '^MESSENGER banner 1212 count=1$' 20 || { STAGE_REASON="the restarted 1211 did not log banner 1212 count=1 again (log: $a2_log)"; return 1; }
  id="$(wait_sent "$a2_log" "$t_after" 40)" || { STAGE_REASON="after accept-key the text of 1211 was not sent (log: $a2_log)"; return 1; }
  wait_line "$a2_log" "^MESSENGER delivered $id\$" 20 || { STAGE_REASON="after accept-key the text of 1211 was not delivered (log: $a2_log)"; return 1; }
  wait_exit "$a" 30 || { STAGE_REASON="the restarted 1211 did not quit (log: $a2_log)"; return 1; }
  wait_exit "$b2" 100 || { STAGE_REASON="the new 1212 did not quit (log: $b2_log)"; return 1; }
  logs_clean "$t_a"$'\n'"$t_b1"$'\n'"$t_b2"$'\n'"$t_blocked"$'\n'"$t_after" "$a_log" "$a2_log" "$b1_log" "$b2_log" || return 1
  one_copy "$a_log" "$a2_log" "$b1_log" "$b2_log" || return 1
}

stage_release() {
  local log control_log pid ca end t_release="plain text of the release run"
  begin_run
  check_live_setup
  ca="$RUN_DIR/ca.pem"
  # Control: the Debug build given the same options registers and prints a MESSENGER line. Without it a silent Release run
  # would prove nothing.
  build_debug macos || return 1
  control_log="$RUN_DIR/release-control.log"
  : >"$control_log"
  "$MAC_BIN" --data-dir "$RUN_DIR/control" --account "1211:test1211@127.0.0.1:$TLS_PORT" --transport tls --ca-file "$ca" --synthetic \
    --script "wait=1,quit" >"$control_log" 2>&1 &
  pid=$!
  APP_PIDS+=("$pid")
  RAN_APPS=1
  note_account 1211
  # The service of a run is the app's plus its data directory's name: the control's, and the Release run's if it ever obeyed the options.
  MAC_SERVICES+=("$BUNDLE_ID.control" "$BUNDLE_ID.release")
  wait_registered "$control_log" 1211 "control: the Debug build" || return 1
  wait_exit "$pid" 30 || { STAGE_REASON="control: the Debug build did not quit (log: $control_log)"; return 1; }
  logs_clean "" "$control_log" || return 1
  end=$((SECONDS + 15))
  while [[ "$(contacts 1211)" != 0 ]] && ((SECONDS < end)); do sleep 1; done
  [[ "$(contacts 1211)" == 0 ]] || { STAGE_REASON="control: 1211 kept a contact after the Debug run quit"; return 1; }

  run_logged build-release xcodebuild build -project "$PROJECT" -scheme "$SCHEME" -configuration Release -destination 'platform=macOS' \
    -derivedDataPath "$DERIVED-release" SWIFT_TREAT_WARNINGS_AS_ERRORS=YES || return 1
  log="$RUN_DIR/release-1211.log"
  : >"$log"
  # The Release app ignores the options, so it uses its own default data directory: keep that inside the run directory.
  mkdir -p "$RUN_DIR/home"
  HOME="$RUN_DIR/home" CFFIXED_USER_HOME="$RUN_DIR/home" "$RELEASE_APP/Contents/MacOS/$SCHEME" \
    --data-dir "$RUN_DIR/release" --account "1211:test1211@127.0.0.1:$TLS_PORT" --transport tls --ca-file "$ca" --synthetic \
    --script "wait=1,text=1212:$t_release,call=1212,wait=5,quit" >"$log" 2>&1 &
  pid=$!
  APP_PIDS+=("$pid")
  note_account 1211
  sleep 15
  kill -0 "$pid" 2>/dev/null || { STAGE_REASON="the Release app is not running after 15 s (it must stay up, ignoring the script; log: $log)"; return 1; }
  one_copy "$log" || return 1
  logs_clean "$t_release" "$control_log" "$log" || return 1
  if grep -q 'MESSENGER' "$log"; then STAGE_REASON="the Release build printed a MESSENGER line (log: $log)"; return 1; fi
  [[ "$(contacts 1211)" == 0 ]] || { STAGE_REASON="the PBX lists a contact for 1211 under the Release build"; return 1; }
  [[ ! -e "$RUN_DIR/release" ]] || { STAGE_REASON="the Release build used the --data-dir it was given"; return 1; }
}

# ---------------------------------------------------------------------------------------------------------------------
# The screenshots.

SHOTS_DIR="$LOG_DIR/shots"
SHOT_HELPER_TEXT="Good morning! See you soon."
SHOT_SCREENS=(chat-list conversation incoming-call active-call ended-call call-history safety-number)
IPAD_APP="$DERIVED-ipad-run/Build/Products/Debug-iphonesimulator/$SCHEME.app"
SHOTS_NODE_PATH=""
SHOTS_CLI=""

# shots_node_path: the node_modules that holds pngjs (check-test-pattern.js needs it): this checkout's, else the root checkout's.
shots_node_path() {
  local root
  root="$(cd "$(git rev-parse --git-common-dir)/.." && pwd -P)"
  if [[ -d platforms/expo/verify/node_modules/pngjs ]]; then echo "$PWD/platforms/expo/verify/node_modules"
  elif [[ -d "$root/platforms/expo/verify/node_modules/pngjs" ]]; then echo "$root/platforms/expo/verify/node_modules"
  fi
}

# device_size <udid>: "<width>x<height>", the simulator's main screen in pixels from its device type's capabilities.
device_size() {
  local type bundle caps w h
  type="$(xcrun simctl list -j devices | jq -r --arg u "$1" '.devices[][] | select(.udid == $u) | .deviceTypeIdentifier')"
  bundle="$(xcrun simctl list -j devicetypes | jq -r --arg t "$type" '.devicetypes[] | select(.identifier == $t) | .bundlePath')"
  caps="$bundle/Contents/Resources/capabilities.plist"
  w="$(plutil -extract capabilities.ScreenDimensionsCapability.main-screen-width raw -o - "$caps" 2>/dev/null || true)"
  h="$(plutil -extract capabilities.ScreenDimensionsCapability.main-screen-height raw -o - "$caps" 2>/dev/null || true)"
  [[ -n "$w" && -n "$h" ]] || return 1
  echo "${w}x${h}"
}

# png_info <png>: "<width>x<height> <share of pixels that are not the picture's most common colour>", read by pngjs.
png_info() {
  NODE_PATH="$SHOTS_NODE_PATH" node -e '
    const { PNG } = require("pngjs");
    const png = PNG.sync.read(require("fs").readFileSync(process.argv[1]));
    const counts = new Map();
    for (let i = 0; i < png.data.length; i += 4) {
      const colour = png.data.readUInt32LE(i);
      counts.set(colour, (counts.get(colour) || 0) + 1);
    }
    let top = 0;
    for (const n of counts.values()) if (n > top) top = n;
    console.log(png.width + "x" + png.height + " " + (1 - top / (png.width * png.height)).toFixed(4));' "$1"
}

# shot_capture <device> <screen> <mode> <udid> <window>: one picture of the screen that is up.
shot_capture() {
  local device="$1" screen="$2" mode="$3" udid="$4" window="$5" out want width
  out="$SHOTS_DIR/$device-$screen-$mode.png"
  if [[ "$device" != mac ]]; then
    xcrun simctl io "$udid" screenshot --type=png "$out" >/dev/null 2>&1 || { STAGE_REASON="simctl io screenshot failed on $device ($screen, $mode)"; return 1; }
  elif [[ "$window" -gt 0 ]]; then
    # The system's picture of the window, with its video layer in a call and its sidebar (the window's own drawing has neither
    # and ignores a dark appearance). Without Screen Recording permission screencapture cannot do this.
    # A window that is changing (a sheet coming up) may refuse a picture for a moment: ask again before calling it a permission.
    # One that the system is animating comes out scaled (seen: 1050x725 of 1100x760, all of it 95 %): take it again. A size that
    # stays wrong is kept, and the stage's size check fails on it.
    case "$screen" in *-call) want=420 ;; *) want=1100 ;; esac
    rm -f "$out"
    for _ in 1 2 3 4 5 6; do
      if screencapture -x -o -l "$window" "$out" >/dev/null 2>"$LOG_DIR/shots-screencapture.err" && [[ -s "$out" ]]; then
        width="$(sips -g pixelWidth "$out" | awk '/pixelWidth/ { print $2 }')"
        [[ "$width" == "$want" || "$width" == $((want * 2)) ]] && break
        echo "RETRY shots: mac $screen $mode came out $width wide, want $want or $((want * 2))"
      fi
      sleep 1
    done
    if [[ ! -s "$out" ]]; then
      rm -f "$out"
      # A Mac picture of this run shows that the permission is there, so it is something else.
      if compgen -G "$SHOTS_DIR/mac-*.png" >/dev/null; then
        STAGE_REASON="screencapture -l $window failed on the Mac ($screen, $mode: $(tr '\n' ' ' <"$LOG_DIR/shots-screencapture.err")), not for the Screen Recording permission: it took other pictures in this run. Is the screen locked, or the window on a Space that is not shown?"
        return 1
      fi
      setup_error "screencapture -l $window failed ($(tr '\n' ' ' <"$LOG_DIR/shots-screencapture.err")): give the terminal Screen Recording permission (System Settings > Privacy & Security), then run the stage again"
    fi
  else
    STAGE_REASON="no window to capture for $screen on the Mac"
    return 1
  fi
}

# shot_collect <log> <pid> <device> <mode> <udid>: takes each picture the app announces with a MESSENGER shot line and then
# acknowledges it (the app keeps the screen until the <name>.ack file is there), starts the call from 1213 once the safety
# number is shot, and returns when the app has quit.
shot_collect() {
  local log="$1" pid="$2" device="$3" mode="$4" udid="$5" end=$((SECONDS + 240)) done=0 total line name window
  while ((SECONDS < end)); do
    total="$(grep -c '^MESSENGER shot ' "$log" 2>/dev/null || true)"
    while ((done < total)); do
      done=$((done + 1))
      line="$(grep '^MESSENGER shot ' "$log" | sed -n "${done}p")"
      read -r _ _ name window <<<"$line"
      shot_capture "$device" "$name" "$mode" "$udid" "${window#window=}" || return 1
      : >"$RUN_DIR/shots/$name.ack"
      if [[ "$name" == safety-number ]]; then
        # The call comes from 1213 (the CLI, synthetic camera) while the app waits for it on its chat list.
        "$SHOTS_CLI" call 1211 --user 1213 --password test1213 --domain 127.0.0.1 --port "$TLS_PORT" --transport tls \
          --ca-file "$RUN_DIR/ca.pem" --video-source camera --duration 120 --cancel-after 60 >"$RUN_DIR/shot-cli-$device-$mode.log" 2>&1 &
        APP_PIDS+=("$!")
        note_account 1213
      fi
    done
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.3
  done
  wait_exit "$pid" 20 || { STAGE_REASON="the app did not quit by its script ($device, $mode; log: $log)"; return 1; }
  total="$(grep -c '^MESSENGER shot ' "$log" 2>/dev/null || true)"
  [[ "$total" == "${#SHOT_SCREENS[@]}" ]] || { STAGE_REASON="$total of ${#SHOT_SCREENS[@]} pictures announced on $device in $mode (log: $log)"; return 1; }
  # A picture announced just before the app quit would have been missed by the loop: take what is left.
  while ((done < total)); do
    done=$((done + 1))
    line="$(grep '^MESSENGER shot ' "$log" | sed -n "${done}p")"
    read -r _ _ name window <<<"$line"
    shot_capture "$device" "$name" "$mode" "$udid" "${window#window=}" || return 1
  done
}

# shot_run <iphone|ipad|mac> <light|dark>: one run of the app as 1211 with its helpers.
shot_run() {
  local device="$1" mode="$2" kind=mac udid="" script app_log app_pid helper_log screen
  begin_run
  check_live_setup
  mkdir -p "$RUN_DIR/shots"
  case "$device" in
    iphone) kind=ios udid="$WS_SIM_UDID" ;;
    ipad) kind=ios udid="$WS_SIM_UDID_IPAD" ;;
  esac
  if [[ $kind == ios ]]; then
    IOS_UDID="$udid"
    xcrun simctl ui "$udid" appearance "$mode" >/dev/null 2>&1 || { STAGE_REASON="simctl ui appearance $mode failed on $device"; return 1; }
  fi
  script="screen=chats,screenshot=chat-list,open=1212,screenshot=conversation,screen=contact,screenshot=safety-number,"
  script+="screen=chats,screenshot=incoming-call,answer,screenshot=active-call,hang-up,screenshot=ended-call,wait=3,screen=calls,screenshot=call-history,quit"
  LAUNCH_EXTRA=(--seed --appearance "$mode" --lang en --shots-dir "$RUN_DIR/shots")
  launch "$kind" "shots-$device-$mode" 1211 "$script" || return 1
  LAUNCH_EXTRA=()
  app_pid=$LAUNCH_PID app_log=$LAUNCH_LOG
  wait_registered "$app_log" 1211 "1211 ($device, $mode)" || return 1
  # 1212, a second macOS app, texts 1211: the first encrypted text gives 1211 its peer's safety number. It starts once the first
  # picture is taken: a second instance of the macOS app that starts while the first still launches leaves the first without windows.
  wait_line "$app_log" '^MESSENGER shot chat-list ' 60 || { STAGE_REASON="no chat list picture of 1211 within 60 s ($device, $mode; log: $app_log)"; return 1; }
  launch mac "shots-helper-$device-$mode" 1212 "wait=2,text=1211:$SHOT_HELPER_TEXT,wait=10,quit" || return 1
  helper_log=$LAUNCH_LOG
  wait_registered "$helper_log" 1212 "the helper 1212" || return 1
  shot_collect "$app_log" "$app_pid" "$device" "$mode" "$udid" || return 1
  if grep -q '^MESSENGER error' "$app_log"; then STAGE_REASON="the app reported an error ($(grep -m1 '^MESSENGER error' "$app_log"); log: $app_log)"; return 1; fi
  one_copy "$app_log" || return 1
  logs_clean "$SHOT_HELPER_TEXT" "$app_log" "$helper_log" || return 1
  for screen in "${SHOT_SCREENS[@]}"; do
    [[ -s "$SHOTS_DIR/$device-$screen-$mode.png" ]] || { STAGE_REASON="no picture $device-$screen-$mode.png"; return 1; }
  done
}

# shots_check: 42 files, each the device's pixel size (Mac: the window's size in points, at scale 1 or 2), none one colour, the active-call pictures hold the test pattern.
shots_check() {
  local device mode screen file info size want="" bad=0 reasons="" count=0 main_size="" call_size="" points dups
  for device in iphone ipad mac; do
    case "$device" in
      iphone) want="$(device_size "$WS_SIM_UDID")" || setup_error "no screen size for the iPhone simulator" ;;
      ipad) want="$(device_size "$WS_SIM_UDID_IPAD")" || setup_error "no screen size for the iPad simulator" ;;
    esac
    for mode in light dark; do
      for screen in "${SHOT_SCREENS[@]}"; do
        file="$SHOTS_DIR/$device-$screen-$mode.png"
        if [[ ! -s "$file" ]]; then reasons+=" missing $file;"; bad=1; continue; fi
        count=$((count + 1))
        info="$(png_info "$file" 2>&1)" || { reasons+=" unreadable $file ($info);"; bad=1; continue; }
        size="${info% *}"
        # Not one colour: at least 1 % of the pixels differ from the most common colour.
        awk -v share="${info#* }" 'BEGIN { exit !(share >= 0.01) }' || { reasons+=" $file is one colour (${info#* } of its pixels differ);"; bad=1; }
        if [[ "$device" == mac ]]; then
          # The main window is given a content size of 1100x760 points by the app and the call window opens at 420x640: each kind
          # has one size in points, the same in light and dark and on every screen of that kind. The windows open on, and follow,
          # the display in use, so with two displays the pictures of one run may have scale 1 and scale 2.
          case "$screen" in *-call) points=420 ;; *) points=1100 ;; esac
          if [[ "${size%x*}" -eq $((points * 2)) && $((${size#*x} % 2)) -eq 0 ]]; then size="${points}x$((${size#*x} / 2))"; fi
          [[ "${size%x*}" == "$points" ]] || { reasons+=" $file is ${info% *}, want $points wide, or $((points * 2)) wide and an even height;"; bad=1; continue; }
          case "$screen" in
            *-call) [[ -n "$call_size" ]] || call_size="$size"; want="$call_size" ;;
            *) [[ -n "$main_size" ]] || main_size="$size"; want="$main_size" ;;
          esac
        fi
        [[ "$size" == "$want" ]] || { reasons+=" $file is ${info% *}, want $want$([[ "$device" != mac ]] || echo " or twice that");"; bad=1; }
      done
    done
  done
  [[ $count -eq 42 ]] || { reasons+=" $count of 42 files;"; bad=1; }
  # No two pictures of one device and mode are the same file: a picture taken a moment late shows the next screen.
  local sums
  for device in iphone ipad mac; do
    for mode in light dark; do
      sums="$(for screen in "${SHOT_SCREENS[@]}"; do [[ -s "$SHOTS_DIR/$device-$screen-$mode.png" ]] && echo "$(md5 -q "$SHOTS_DIR/$device-$screen-$mode.png") $screen"; done | sort)"
      dups="$(awk '{ n[$1]++; s[$1] = s[$1] " " $2 } END { for (k in n) if (n[k] > 1) print s[k] }' <<<"$sums")"
      [[ -z "$dups" ]] || { reasons+=" $device $mode: identical pictures:$(tr '\n' ';' <<<"$dups")"; bad=1; }
    done
  done
  for device in iphone ipad mac; do
    for mode in light dark; do
      file="$SHOTS_DIR/$device-active-call-$mode.png"
      [[ -s "$file" ]] || continue
      if [[ "$device" == ipad ]]; then
        # The iPad shows the call in a sheet two thirds of the screen wide and half as high, in the middle: the check looks at
        # that part (the check takes the middle 60 % of a picture's height, which on the whole screen is mostly the page behind).
        size="$(png_info "$file")" || { reasons+=" cannot read $file;"; bad=1; continue; }
        size="${size% *}"
        sips -c "$(( ${size#*x} / 2 ))" "$(( ${size%x*} * 66 / 100 ))" "$file" --out "$LOG_DIR/shots-crop-$device-$mode.png" >/dev/null 2>&1 \
          || { reasons+=" cannot crop $file;"; bad=1; continue; }
        file="$LOG_DIR/shots-crop-$device-$mode.png"
      fi
      NODE_PATH="$SHOTS_NODE_PATH" node platforms/expo/verify/scripts/check-test-pattern.js "$file" >"$LOG_DIR/shots-pattern-$device-$mode.log" 2>&1 \
        || { reasons+=" $file shows no test pattern ($(tr '\n' ' ' <"$LOG_DIR/shots-pattern-$device-$mode.log"));"; bad=1; }
    done
  done
  [[ $bad -eq 0 ]] || { STAGE_REASON="${reasons# }"; return 1; }
}

stage_shots() {
  local device mode ipad_type
  SHOTS_RAN=1
  [[ -n "${WS_SIM_UDID:-}" && -n "${WS_SIM_UDID_IPAD:-}" ]] || setup_error "the simulators are not held (run the stage as: scripts/verify-messenger-sample.sh shots)"
  ipad_type="$(xcrun simctl list -j devices | jq -r --arg u "$WS_SIM_UDID_IPAD" '.devices[][] | select(.udid == $u) | .deviceTypeIdentifier')"
  [[ "$ipad_type" == *iPad* ]] || setup_error "ws-sim wise-sip-ipad is not an iPad ($ipad_type): create it with WS_SIM_TYPE='iPad Pro 11-inch (M5)' ws-sim wise-sip-ipad"
  command -v node >/dev/null || setup_error "node is not installed (the test-pattern check needs it)"
  command -v jq >/dev/null || setup_error "jq is not installed"
  SHOTS_NODE_PATH="$(shots_node_path)"
  [[ -n "$SHOTS_NODE_PATH" ]] || setup_error "pngjs is not installed (bun install in platforms/expo/verify of the root checkout)"
  SHOTS_CLI="${WISESIP_CLI:-$(cd "$(git rev-parse --git-common-dir)/.." && pwd -P)/target/release/wisesip}"
  [[ -x "$SHOTS_CLI" ]] || setup_error "no wisesip CLI at $SHOTS_CLI (cargo build --release -p wisesip-cli in the root checkout, or set WISESIP_CLI)"
  # WISESIP_SHOTS_CHECK_ONLY=1: only the checks, on the pictures a run left in $SHOTS_DIR.
  if [[ "${WISESIP_SHOTS_CHECK_ONLY:-}" == 1 ]]; then shots_check; return; fi
  rm -rf "$SHOTS_DIR"
  mkdir -p "$SHOTS_DIR"

  begin_run
  check_live_setup
  build_debug macos || return 1
  build_debug iphone || return 1
  run_logged build-ipad-run xcodebuild build -project "$PROJECT" -scheme "$SCHEME" -destination "id=$WS_SIM_UDID_IPAD" \
    -derivedDataPath "$DERIVED-ipad-run" SWIFT_TREAT_WARNINGS_AS_ERRORS=YES || return 1
  run_logged install-iphone xcrun simctl install "$WS_SIM_UDID" "$IOS_APP" || return 1
  run_logged install-ipad xcrun simctl install "$WS_SIM_UDID_IPAD" "$IPAD_APP" || return 1
  IOS_BOOTED=1
  for device in iphone ipad mac; do
    for mode in light dark; do
      # One retry: under a heavy load the apps are slow to start and to decode (a call that went active and decoded nothing).
      shot_run "$device" "$mode" || {
        echo "RETRY shots $device $mode: $STAGE_REASON" >&2
        shot_run "$device" "$mode" || return 1
      }
    done
  done
  cleanup_run
  shots_check
}

[[ "$(uname -s)" == "Darwin" ]] || setup_error "the Messenger app is verified on macOS only"
command -v xcodegen >/dev/null || setup_error "xcodegen is not installed (brew install xcodegen)"
mkdir -p "$LOG_DIR"
stages=("$@")
[[ ${#stages[@]} -gt 0 ]] || stages=("${ALL_STAGES[@]}")
known_stage() {
  local s
  for s in "${ALL_STAGES[@]}"; do [[ "$1" == "$s" ]] && return 0; done
  return 1
}
for stage in "${stages[@]}"; do
  known_stage "$stage" || setup_error "unknown stage: $stage (stages: ${ALL_STAGES[*]})"
done

# The shots stage holds both simulators: ws-sim wise-sip, then ws-sim wise-sip-ipad, each running this script again with the
# lock held (a caller that holds wise-sip already goes straight to the iPad). The iPhone keeps WS_SIM_UDID.
SELF="$ROOT_DIR/scripts/$(basename "${BASH_SOURCE[0]}")"
WS_SIM="${WS_SIM:-$(command -v ws-sim || echo "$HOME/Documents/Projects/.workspace/bin/ws-sim")}"
case "${stages[*]}" in *shots*) wants_shots=1 ;; *) wants_shots=0 ;; esac
if [[ $wants_shots -eq 1 && -z "${WS_SIM_UDID_IPAD:-}" ]]; then
  [[ -x "$WS_SIM" ]] || setup_error "ws-sim is not installed ($WS_SIM; set WS_SIM)"
  if [[ -z "${WS_SIM_UDID:-}" ]]; then
    exec "$WS_SIM" wise-sip -- "$SELF" "${stages[@]}"
  fi
  # WS_SIM_UDID is the iPhone's (held by the caller); hold the iPad's and run again with both.
  exec env WS_SIM_UDID_IPHONE="$WS_SIM_UDID" "$WS_SIM" wise-sip-ipad -- bash -c 'WS_SIM_UDID_IPAD=$WS_SIM_UDID WS_SIM_UDID=$WS_SIM_UDID_IPHONE exec "$0" "$@"' "$SELF" "${stages[@]}"
fi

failed=0
for stage in "${stages[@]}"; do
  STAGE_REASON=""
  if "stage_$stage"; then
    echo "PASS $stage"
  else
    # App logs live in the run's temporary directory until exit; name them where they are copied to.
    [[ -z "$RUN_DIR" ]] || STAGE_REASON="${STAGE_REASON//$RUN_DIR/$LOG_DIR}"
    echo "FAIL $stage: $STAGE_REASON"
    failed=1
  fi
done
exit "$failed"
