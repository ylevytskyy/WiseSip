#!/usr/bin/env bash
# Acceptance gate of the Expo Messenger (specs/expo-messenger-sample/plan.md, Seam).
# Usage: scripts/verify-expo-messenger.sh [stage...]
# Stages run in the order given (default all): logic look-web live-ios live-android restart release shots.
# Prints "PASS <stage>" or "FAIL <stage>: <reason>"; each stage logs to .logs/expo-messenger/verify-<stage>.log.
# Exit 0: every stage passed. 1: a stage failed. 2: setup error (unknown stage or option, the app's node_modules missing).
#   logic   in platforms/expo/messenger: npm test (--ci), tsc --noEmit, npm run lint (expo lint with --max-warnings 0),
#           and node scripts/strings-to-ts.mjs --check (src/l10n equals the Swift Messenger's string tables)
#   look-web  in platforms/expo/verify: npx playwright test -c playwright.messenger.config.ts (the messenger's web export,
#           seeded, at 390x844 and 1180x760, light and dark; the far end is the simulated phone). Pictures:
#           .logs/expo-messenger/shots/web-*.png
#   live-ios  the Expo app's debug build on the iPhone simulator (ws-sim wise-sip; the stage takes it itself when WS_SIM_UDID is
#           unset) as 1221 and the Swift Messenger's Debug macOS app as 1222, both over TLS to the Docker PBX (127.0.0.1:5071,
#           the root checkout's CA) with synthetic media, driven by launch options and judged from their MESSENGER lines and the
#           PBX: each texts the other a Cyrillic and emoji text (received encrypted=1 with the sender's length and hash,
#           delivered for its own id); 1221 makes a video call that 1222 answers from its incoming call screen (call active
#           video=1 on both, video decoded of at least 30 within 20 s on both, the PBX holds channels of 1221 and 1222 only);
#           1221 hangs up and shows the ended call, which leaves its screen by itself after 2 s or more (screen ended-call,
#           then screen ended-call-gone); no log holds a password or a text. Needs the PBX up (scripts/run-pbx.sh in the root
#           checkout), an unlocked screen, xcodegen. The Expo app is built by scripts/run-expo-messenger.sh --ios (its
#           JavaScript comes from Metro: the app's lines are read from Metro's output). Logs: .logs/expo-messenger/
#           live-ios-1221.log (the app's MESSENGER lines), live-ios-1221.raw.log (Metro and the simulator console),
#           live-ios-1222.log (the macOS app), live-ios-build-macos.log, live-ios-channels.log. At the end, also on failure,
#           the apps are stopped, the PBX's channels and contacts of 1221 and 1222 dropped, and this run's Keychain items, E2E
#           state files and the Expo app's chat store deleted.
#   live-android  the same pair and checks with the Expo app's release APK (scripts/run-expo-messenger.sh --android
#           --build-only: the automation flag set) on an Android emulator as 1223 and the Swift macOS app as 1224. The
#           emulator is one already booted: WISESIP_ANDROID_SERIAL, else the first "emulator-*" device whose
#           ro.kernel.qemu is 1 (none: setup error); a phone is never installed to, launched or cleared, and every adb call
#           names the emulator. The app is installed with adb install -r, its data cleared (pm clear) and launched by the deep
#           link wisesip-messenger://launch?<query> (values percent-encoded): server 10.0.2.2:5071 over TLS, the CA as
#           ca-pem (base64: the emulator cannot read the Mac's files), its data-dir in the app's files. Its lines are the
#           logcat of the app's process. Logs: .logs/expo-messenger/live-android-1223.log (MESSENGER lines),
#           live-android-1223.raw.log (logcat of the app's process), live-android-1224.log, live-android-build-android.log,
#           live-android-install.log, live-android-channels.log. At the end, also on failure: the apps stopped, the app's
#           data on the emulator cleared, the PBX's channels and contacts of 1223 and 1224 dropped, the Keychain items deleted.
#   restart  on iOS (the Expo app as 1221, the Swift macOS app as 1222) and then on Android (1223, 1224): the Expo app and the
#           first peer text each other (received encrypted, delivered); the peer starts again with a new data directory (a new
#           identity) and texts: the Expo app logs key-changed, banner count=1, and its next text is refused (send-failed
#           keyChangePending); its quit prints "chats count=<n>" (n >= 1). The Expo app is then relaunched with the SAME
#           data-dir: its first "chats count=" equals n (the SQLite store), banner count=1 comes again before any text (the
#           E2E state), and after accept-key its text is delivered. Logs: restart-<platform>-<user>-<a|b>.log (the first launch
#           and the relaunch), restart-<platform>-<peer>-<a|b>.log (the peer, old and new identity).
#   release  on iOS and on Android: the control first (the automation build given the options registers, prints its lines,
#           quits and unregisters), then a build without EXPO_PUBLIC_WISESIP_AUTOMATION given the same options (with a text and
#           a call): after 15 s no MESSENGER line, no PBX contact of the account, the app still up; on iOS also its data-dir
#           never made. iOS: a Release configuration (xcodebuild into platforms/expo/messenger/ios/build/gate-release; React
#           Native forwards no console.log there, so the data-dir and the PBX are the proof), installed over the debug build,
#           which is put back afterwards. Android: the release APK built again with the flag unset (bundle outputs removed so
#           Gradle bundles again, before and after). Logs: release-<platform>-control.log, release-<platform>-<user>.log.
#   shots   the 7 Swift screens (chat-list, conversation, safety-number, incoming-call, active-call, ended-call,
#           call-history) on the iPhone simulator (ws-sim wise-sip), the iPad simulator (ws-sim wise-sip-ipad; the stage takes
#           both locks) and the Android emulator, light and dark: the Expo app seeded (seed, appearance, lang en, shots-dir) as
#           A, the Swift macOS app as B texting A (the safety number), the CLI (target/release/wisesip of the root checkout, or
#           WISESIP_CLI) as C calling A with its synthetic camera; iOS A/B/C = 1221/1222/1223, Android 1223/1224/1221. The app
#           announces each screen (MESSENGER shot <name>), the gate takes the screen (simctl io screenshot, adb exec-out
#           screencap) and acknowledges it with the link wisesip-messenger://ack?shot=<name>. Output:
#           .logs/expo-messenger/shots/<iphone|ipad|android>-<screen>-<light|dark>.png, 42 files, each the device's pixel
#           size, not one colour, no two alike per device and mode; each active-call picture passes
#           platforms/expo/verify/scripts/check-test-pattern.js (pngjs from platforms/expo/verify/node_modules, this
#           checkout's or the root's). WISESIP_SHOTS_CHECK_ONLY=1 only checks the pictures a run left.
#   The stages that use the emulator (live-android, restart, release, shots) take it as live-android does; those on iOS take
#   the simulators through ws-sim themselves.
# shellcheck disable=SC2329  # stage_* are called indirectly
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

LOGS=.logs/expo-messenger
APP=platforms/expo/messenger
VERIFY=platforms/expo/verify
ALL_STAGES=(logic look-web live-ios live-android restart release shots)
export EXPO_PUBLIC_WISESIP_AUTOMATION=1
STAGE_REASON=""

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

# run_logged <dir> <command...>: the command runs in <dir>, its output goes to the stage's log.
LOG_FILE=""
run_logged() {
  local dir="$1" rc=0
  shift
  { echo "$ (cd $dir && $*)"; } >>"$LOG_FILE"
  ( cd "$dir" && "$@" ) >>"$LOG_FILE" 2>&1 || rc=$?
  if [[ $rc -ne 0 ]]; then
    STAGE_REASON="'$*' in $dir exited $rc"
    return 1
  fi
}

stage_logic() {
  [[ -d "$APP/node_modules" ]] || setup_error "$APP/node_modules is missing (run: cd $APP && npm ci)"
  run_logged "$APP" npm test -- --ci || return 1
  run_logged "$APP" npx tsc --noEmit || return 1
  run_logged "$APP" npm run lint || return 1
  run_logged "$APP" node scripts/strings-to-ts.mjs --check || return 1
}

stage_look-web() {
  [[ -d "$APP/node_modules" ]] || setup_error "$APP/node_modules is missing (run: cd $APP && npm ci)"
  [[ -d "$VERIFY/node_modules" ]] || setup_error "$VERIFY/node_modules is missing (run: cd $VERIFY && bun install --frozen-lockfile)"
  run_logged "$VERIFY" npx playwright test -c playwright.messenger.config.ts || return 1
}

# ---------------------------------------------------------------------------------------------------------------------
# live-ios and live-android. The Mac half (build, launch, Keychain clean-up, the PBX checks and the MESSENGER line checks)
# follows scripts/verify-messenger-sample.sh stage live; copied, not sourced (that script runs its stages when it is read).
# Both stages run one pair: the Expo app as one account, the Swift Mac Messenger as its peer, judged by live_judge.

PBX_CONTAINER="${WISESIP_PBX_CONTAINER:-wisesip-asterisk}"
TLS_PORT=5071
SWIFT_APP_DIR=platforms/swift/Examples/Messenger
SWIFT_SCHEME=WiseSipMessenger
SWIFT_DERIVED=platforms/swift/.build/xcode-messenger-macos
MAC_BIN="$SWIFT_DERIVED/Build/Products/Debug/$SWIFT_SCHEME.app/Contents/MacOS/$SWIFT_SCHEME"
MAC_BUNDLE=com.wisesip.messenger
IOS_BUNDLE=org.wisesip.messenger.expo
ANDROID_PACKAGE=org.wisesip.messenger.expo
ANDROID_APK="$APP/android/app/build/outputs/apk/release/app-release.apk"
# The emulator reaches the Mac's loopback at 10.0.2.2 (the PBX certificate names it: plan 0.2).
ANDROID_HOST=10.0.2.2
WS_SIM="${WS_SIM:-$(command -v ws-sim || echo "$HOME/Documents/Projects/.workspace/bin/ws-sim")}"
BUILD_WAIT_S=2400
LIVE_RUN_DIR=""
LIVE_PIDS=()
LIVE_MAC_SERVICES=()
LIVE_IOS_NAMESPACES=()
# The simulators besides the iPhone's that this run launched the Expo app on (the iPad's during the shots).
LIVE_IOS_UDIDS=()
LIVE_RAN=0
# The running live stage: its name (the prefix of its logs), its platform and its two PBX users (Expo, Mac).
LIVE_PREFIX=live-ios
LIVE_PLATFORM=""
LIVE_USERS=()
# The emulator the Android stage uses (never a phone: see emulator_serial) and its adb.
EMU_SERIAL=""
ADB=""

# ca_file: the PBX's CA: WISESIP_CA_FILE, else docker/asterisk/tls/ca.pem of this checkout, else of the root checkout (git-ignored).
ca_file() {
  local root
  if [[ -n "${WISESIP_CA_FILE:-}" ]]; then echo "$WISESIP_CA_FILE"; return; fi
  root="$(cd "$(git rev-parse --git-common-dir)/.." && pwd -P)"
  if [[ -f docker/asterisk/tls/ca.pem ]]; then echo "$PWD/docker/asterisk/tls/ca.pem"; else echo "$root/docker/asterisk/tls/ca.pem"; fi
}

pbx() { docker exec "$PBX_CONTAINER" asterisk -rx "$1" 2>&1; }

# contacts <user>: how many contacts the PBX lists for the endpoint.
contacts() { pbx 'pjsip show contacts' | grep -cE "Contact: +$1/" || true; }

# pbx_address_note: when the PBX advertises another media address than this Mac's, no RTP reaches the apps; says so.
pbx_address_note() {
  local advertised host
  advertised="$(docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' "$PBX_CONTAINER" 2>/dev/null | sed -n 's/^EXTERNAL_IP=//p')"
  host="$(ipconfig getifaddr en0 2>/dev/null || ipconfig getifaddr en1 2>/dev/null || ipconfig getifaddr en15 2>/dev/null || true)"
  if [[ -n "$advertised" && -n "$host" && "$advertised" != "$host" ]]; then
    echo " (the PBX advertises media address $advertised but this Mac is $host: restart the PBX in the root checkout, scripts/run-pbx.sh)"
  fi
}

# Set by the release stage, which runs no macOS app.
LIVE_NO_MAC=0

# check_live_setup <platform> <user...>: what both live stages need (macOS, the PBX with the users' endpoints and no contact
# of them, the CA, xcodegen, the app's node_modules) and, for ios, the simulator.
check_live_setup() {
  local platform="$1" user endpoints
  shift
  [[ "$(uname -s)" == Darwin ]] || setup_error "live-$platform runs on macOS only"
  # The macOS app needs a window server session (not the release stage, which runs none).
  if [[ "$LIVE_NO_MAC" != 1 ]]; then
    [[ "$(ioreg -n Root -d1 -a 2>/dev/null | grep -c 'CGSSessionScreenIsLocked')" == 0 ]] || setup_error "the screen is locked (the macOS app needs a window server session)"
    command -v xcodegen >/dev/null || setup_error "xcodegen is not installed (brew install xcodegen)"
  fi
  if [[ "$platform" == ios ]]; then
    [[ -n "${WS_SIM_UDID:-}" ]] || setup_error "WS_SIM_UDID is not set (run: ws-sim wise-sip -- scripts/verify-expo-messenger.sh live-ios)"
  fi
  [[ -d "$APP/node_modules" ]] || setup_error "$APP/node_modules is missing (run: cd $APP && npm ci)"
  docker inspect "$PBX_CONTAINER" >/dev/null 2>&1 || setup_error "$PBX_CONTAINER is not running (start it in the root checkout: scripts/run-pbx.sh)"
  [[ -f "$(ca_file)" ]] || setup_error "no CA file at $(ca_file) (WISESIP_CA_FILE)"
  endpoints="$(pbx 'pjsip show endpoints')"
  for user in "$@"; do
    grep -qE "Endpoint: +${user}[/ ]" <<<"$endpoints" || setup_error "the PBX has no endpoint $user (the root checkout must rebuild it: slice 0.1)"
    [[ "$(contacts "$user")" == 0 ]] || setup_error "the PBX lists a contact for $user from an earlier run (stop that phone first)"
  done
}

# build_to <name> <command...>: the command's output goes to $LOGS/<stage>-<name>.log (named in the stage log).
build_to() {
  local name="$1" rc=0
  shift
  echo "$ $* (log: $LOGS/$LIVE_PREFIX-$name.log)" >>"$LOG_FILE"
  "$@" >"$LOGS/$LIVE_PREFIX-$name.log" 2>&1 || rc=$?
  if [[ $rc -ne 0 ]]; then
    STAGE_REASON="'$*' exited $rc (log: $LOGS/$LIVE_PREFIX-$name.log)"
    return 1
  fi
}

# build_mac: the Swift Messenger's Debug macOS app (and first the Core's xcframework when it has no macOS slice: a fresh
# checkout; the Swift package names it as a binary target).
build_mac() {
  if [[ ! -d platforms/swift/WiseSipCore.xcframework/macos-arm64 ]]; then
    build_to xcframework scripts/build-apple-xcframework.sh || return 1
  fi
  build_to xcodegen bash -c "cd '$SWIFT_APP_DIR' && xcodegen generate --quiet" || return 1
  build_to build-macos xcodebuild build -project "$SWIFT_APP_DIR/Messenger.xcodeproj" -scheme "$SWIFT_SCHEME" \
    -destination 'platform=macOS' -derivedDataPath "$SWIFT_DERIVED" SWIFT_TREAT_WARNINGS_AS_ERRORS=YES
}

# launch_mac <user> <host> <script> <log>: the macOS app as <user> over TLS with synthetic media, in the background (its pid
# in MAC_PID and LIVE_PIDS); its Keychain service is forgotten at the end.
MAC_PID=""
launch_mac() {
  local mac_dir="$LIVE_RUN_DIR/$1-$RANDOM$RANDOM"
  LIVE_MAC_SERVICES+=("$MAC_BUNDLE.$(basename "$mac_dir")")
  "$MAC_BIN" -ApplePersistenceIgnoreState YES -NSTreatUnknownArgumentsAsOpen NO --data-dir "$mac_dir" \
    --account "$1:test$1@$2:$TLS_PORT" --transport tls --ca-file "$LIVE_RUN_DIR/ca.pem" --synthetic \
    --script "$3" >"$4" 2>&1 &
  MAC_PID=$!
  LIVE_PIDS+=("$MAC_PID")
}

# ios_container [udid]: the Expo app's data container on the simulator (default the iPhone's; empty when it is not installed).
ios_container() { xcrun simctl get_app_container "${1:-$WS_SIM_UDID}" "$IOS_BUNDLE" data 2>/dev/null || true; }

# ios_udids: the simulators this run used (the iPhone's, and the iPad's during the shots).
ios_udids() {
  local udid
  for udid in "${WS_SIM_UDID:-}" ${LIVE_IOS_UDIDS[@]+"${LIVE_IOS_UDIDS[@]}"}; do [[ -z "$udid" ]] || echo "$udid"; done | sort -u
}

# forget_ios_store: this run's E2E state directories in the Expo app's container on each simulator it used. (The chat store
# is messenger.db in the run's own data-dir under $LIVE_RUN_DIR, which goes with it.) The app is stopped first.
forget_ios_store() {
  local container namespace udid
  for udid in $(ios_udids); do
    container="$(ios_container "$udid")"
    [[ -n "$container" ]] || continue
    for namespace in ${LIVE_IOS_NAMESPACES[@]+"${LIVE_IOS_NAMESPACES[@]}"}; do
      rm -rf "${container:?}/Library/Application Support/$namespace"
    done
  done
}

# forget_keychain: the macOS app's items by service; on the simulator the Expo app's rows (told by its access group: the
# simulator's keychain database hashes service and account, and holds only this app's items under that group).
forget_keychain() {
  local service db udid
  for service in ${LIVE_MAC_SERVICES[@]+"${LIVE_MAC_SERVICES[@]}"}; do
    for _ in 1 2 3 4 5 6; do security delete-generic-password -s "$service" >/dev/null 2>&1 || break; done
  done
  LIVE_MAC_SERVICES=()
  [[ ${#LIVE_IOS_NAMESPACES[@]} -gt 0 ]] || return 0
  for udid in $(ios_udids); do
    db="$HOME/Library/Developer/CoreSimulator/Devices/$udid/data/Library/Keychains/keychain-2-debug.db"
    if [[ -f "$db" ]]; then
      sqlite3 -cmd '.timeout 5000' "$db" "delete from genp where agrp like '%.$IOS_BUNDLE';" >/dev/null 2>&1 \
        || echo "NOTE: the Keychain items of $IOS_BUNDLE on simulator $udid were not deleted" >&2
    fi
  done
}

# hang_up_and_drop: the PBX's channels and registrar contacts of the stage's users (a killed app sends no BYE and never
# unregisters); never another account's.
hang_up_and_drop() {
  local user channel key
  for user in ${LIVE_USERS[@]+"${LIVE_USERS[@]}"}; do
    for channel in $(pbx 'core show channels concise' | sed -n "s#^\(PJSIP/$user-[^!]*\)!.*#\1#p"); do
      pbx "channel request hangup $channel" >/dev/null || true
    done
    for key in $(pbx 'database show registrar' | sed -n "s#^/registrar/contact/\($user;@[0-9a-f]*\):.*#\1#p"); do
      pbx "database del registrar/contact $key" >/dev/null || true
    done
  done
}

live_cleanup() {
  local pid udid
  for pid in ${LIVE_PIDS[@]+"${LIVE_PIDS[@]}"}; do kill "$pid" 2>/dev/null || true; done
  for pid in ${LIVE_PIDS[@]+"${LIVE_PIDS[@]}"}; do
    for _ in $(seq 1 50); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
    kill -9 "$pid" 2>/dev/null || true
  done
  LIVE_PIDS=()
  if [[ "$LIVE_PLATFORM" == ios ]]; then
    for udid in $(ios_udids); do xcrun simctl terminate "$udid" "$IOS_BUNDLE" >/dev/null 2>&1 || true; done
  fi
  # The emulator's app: stopped and its data cleared (chat store, E2E files, secure store and its Keystore keys).
  if [[ "$LIVE_PLATFORM" == android && -n "$EMU_SERIAL" && $LIVE_RAN -eq 1 ]]; then
    "$ADB" -s "$EMU_SERIAL" shell am force-stop "$ANDROID_PACKAGE" >/dev/null 2>&1 || true
    "$ADB" -s "$EMU_SERIAL" shell pm clear "$ANDROID_PACKAGE" >/dev/null 2>&1 \
      || echo "NOTE: the data of $ANDROID_PACKAGE on $EMU_SERIAL was not cleared" >&2
  fi
  if [[ $LIVE_RAN -eq 1 ]]; then
    hang_up_and_drop
    [[ "$LIVE_PLATFORM" != ios ]] || forget_ios_store
    forget_keychain
    LIVE_RAN=0
  fi
  LIVE_IOS_NAMESPACES=()
  LIVE_IOS_UDIDS=()
  if [[ -n "$LIVE_RUN_DIR" ]]; then
    cp "$LIVE_RUN_DIR"/*.log "$LOGS/" 2>/dev/null || true
    rm -rf "$LIVE_RUN_DIR"
  fi
  LIVE_RUN_DIR=""
}

# wait_line <log> <ere> <seconds>; wait_fixed <log> <whole line> <seconds>. The Expo app's log is refreshed from its raw log.
wait_line() {
  local end=$((SECONDS + $3))
  while ((SECONDS < end)); do
    refresh_app_log
    grep -Eq -- "$2" "$1" 2>/dev/null && return 0
    sleep 0.5
  done
  return 1
}
wait_fixed() {
  local end=$((SECONDS + $3))
  while ((SECONDS < end)); do
    refresh_app_log
    grep -Fxq -- "$2" "$1" 2>/dev/null && return 0
    sleep 0.5
  done
  return 1
}

# The Expo app's lines reach the gate through its raw log: on iOS Metro's output (" LOG  MESSENGER ...", maybe coloured)
# and the simulator console; on Android the logcat of the app's process. Its log is the MESSENGER lines of the raw log, in
# order, each line as the app printed it.
APP_RAW="" APP_LOG=""
refresh_app_log() {
  [[ -n "$APP_RAW" && -f "$APP_RAW" ]] || return 0
  sed -E $'s/\x1b\\[[0-9;]*m//g' "$APP_RAW" | sed -n 's/^.*\(MESSENGER .*\)$/\1/p' | sed -E 's/[[:space:]]+$//' >"$APP_LOG.tmp"
  mv "$APP_LOG.tmp" "$APP_LOG"
}

# wait_registered <log> <user> <who> <start seconds>: the app's runner started, then the account registered within 40 s.
wait_registered() {
  wait_line "$1" "^MESSENGER started $2\$" "$4" || { STAGE_REASON="$3 did not start within $4 s (log: $1)"; return 1; }
  wait_line "$1" "^MESSENGER registered $2\$" 40 || { STAGE_REASON="$3 did not register within 40 s of starting (log: $1)"; return 1; }
}

wait_exit() {
  local end=$((SECONDS + $2))
  while ((SECONDS < end)); do
    kill -0 "$1" 2>/dev/null || return 0
    sleep 0.5
  done
  return 1
}

# fp <text>: "len=<UTF-8 bytes> sha=<first 12 hex of SHA-256>", computed by the shell, independent of the apps.
fp() { printf 'len=%s sha=%s' "$(printf %s "$1" | wc -c | tr -d ' ')" "$(printf %s "$1" | shasum -a 256 | cut -c1-12)"; }

# sent_id <log> <text>: the id on the log's "sent" line for that text (the Expo app's ids are "<phone>/<core id>").
sent_id() { refresh_app_log; sed -n "s#^MESSENGER sent \([^ ][^ ]*\) $(fp "$2")\$#\1#p" "$1" | head -n 1; }

# max_decoded <log>: the largest "video decoded=" on the log, 0 if none.
max_decoded() {
  local m
  refresh_app_log
  m="$(sed -n 's/^MESSENGER video decoded=\([0-9][0-9]*\)$/\1/p' "$1" 2>/dev/null | sort -n | tail -n 1)"
  echo "${m:-0}"
}

# logs_clean <texts, one per line> <log...>: no log holds a password of 1221..1224 or any of the texts.
logs_clean() {
  local texts="$1" text log
  shift
  for log in "$@"; do
    if grep -Eq 'test122[1-4]' "$log" 2>/dev/null; then STAGE_REASON="a password is in $log"; return 1; fi
    while IFS= read -r text; do
      [[ -z "$text" ]] || ! grep -Fq -e "$text" "$log" 2>/dev/null || { STAGE_REASON="a plain text is in $log"; return 1; }
    done <<<"$texts"
  done
}

# line_no <log> <whole line>: the number of the line's first occurrence, empty when none.
line_no() { grep -nFx -- "$2" "$1" | head -n 1 | cut -d: -f1; }

# live_judge <expo user> <mac user> <expo text> <mac text> <mac log> <mac pid> <more logs to check...>: the
# pair's acceptance once both apps run their scripts (the Expo app's log is $APP_LOG): each side received the other's
# text encrypted and saw its own delivered; the Expo side's video call is answered from the Mac's incoming call screen,
# both decode video, the PBX holds only the pair's channels; the Expo side's ended call leaves by itself after 2 s or
# more; the Mac app quits by its script and the Expo account unregisters; no error line, no password or text in a log.
live_judge() {
  local me="$1" peer="$2" t_me="$3" t_peer="$4" mac_log="$5" mac="$6" id_me id_peer end channels gone ended
  local me_log="$LOGS/$LIVE_PREFIX-$me.log" peer_log="$LOGS/$LIVE_PREFIX-$peer.log"
  shift 6
  # Each side received the other's text encrypted, with the sender's length and hash; each sender saw its own delivery.
  wait_line "$APP_LOG" "^MESSENGER received from=$peer encrypted=1 $(fp "$t_peer")\$" 40 \
    || { STAGE_REASON="$me did not receive $peer's text encrypted (log: $me_log)"; return 1; }
  wait_line "$mac_log" "^MESSENGER received from=$me encrypted=1 $(fp "$t_me")\$" 40 \
    || { STAGE_REASON="$peer did not receive $me's text encrypted (log: $peer_log)"; return 1; }
  id_me="$(sent_id "$APP_LOG" "$t_me")" id_peer="$(sent_id "$mac_log" "$t_peer")"
  [[ -n "$id_me" ]] || { STAGE_REASON="$me did not log 'sent' for its text (log: $me_log)"; return 1; }
  [[ -n "$id_peer" ]] || { STAGE_REASON="$peer did not log 'sent' for its text (log: $peer_log)"; return 1; }
  wait_fixed "$APP_LOG" "MESSENGER delivered $id_me" 20 || { STAGE_REASON="$me's text $id_me was not delivered (log: $me_log)"; return 1; }
  wait_fixed "$mac_log" "MESSENGER delivered $id_peer" 20 || { STAGE_REASON="$peer's text $id_peer was not delivered (log: $peer_log)"; return 1; }

  # The video call: the Expo side calls, the Mac answers from its incoming call screen.
  wait_line "$APP_LOG" '^MESSENGER call active video=1$' 40 || { STAGE_REASON="$me's call did not become active with video (log: $me_log)"; return 1; }
  wait_line "$mac_log" '^MESSENGER screen incoming-call$' 20 || { STAGE_REASON="$peer did not show its incoming call screen (log: $peer_log)"; return 1; }
  wait_line "$mac_log" '^MESSENGER call active video=1$' 20 || { STAGE_REASON="$peer did not answer into an active video call (log: $peer_log)"; return 1; }
  [[ "$(line_no "$mac_log" 'MESSENGER screen incoming-call')" -lt "$(line_no "$mac_log" 'MESSENGER call active video=1')" ]] \
    || { STAGE_REASON="$peer went active before its incoming call screen showed (log: $peer_log)"; return 1; }
  end=$((SECONDS + 20))
  while ((SECONDS < end)); do
    [[ "$(max_decoded "$APP_LOG")" -ge 30 && "$(max_decoded "$mac_log")" -ge 30 ]] && break
    sleep 1
  done
  [[ "$(max_decoded "$APP_LOG")" -ge 30 && "$(max_decoded "$mac_log")" -ge 30 ]] \
    || { STAGE_REASON="video decoded under 30 within 20 s: $me $(max_decoded "$APP_LOG"), $peer $(max_decoded "$mac_log")$(pbx_address_note)"; return 1; }
  channels="$(pbx 'core show channels concise' | grep '^PJSIP/' || true)"
  echo "$channels" >"$LOGS/$LIVE_PREFIX-channels.log"
  grep -Eq "^PJSIP/$me-" <<<"$channels" || { STAGE_REASON="the PBX shows no channel of $me during the call (log: $LOGS/$LIVE_PREFIX-channels.log)"; return 1; }
  grep -Eq "^PJSIP/$peer-" <<<"$channels" || { STAGE_REASON="the PBX shows no channel of $peer during the call (log: $LOGS/$LIVE_PREFIX-channels.log)"; return 1; }
  ! grep -Evq "^PJSIP/($me|$peer)-" <<<"$channels" \
    || { STAGE_REASON="the PBX shows a channel of another account during the call (log: $LOGS/$LIVE_PREFIX-channels.log)"; return 1; }

  # The Expo side hangs up: its ended call shows, then leaves the screen by itself after about 3 s (the script closes nothing).
  wait_line "$APP_LOG" '^MESSENGER screen ended-call$' 40 || { STAGE_REASON="$me did not show the ended call (log: $me_log)"; return 1; }
  ended=$SECONDS
  wait_line "$APP_LOG" '^MESSENGER screen ended-call-gone$' 8 || { STAGE_REASON="the ended call stayed on $me's screen (log: $me_log)"; return 1; }
  gone=$((SECONDS - ended))
  ((gone >= 2)) || { STAGE_REASON="the ended call left $me's screen within $gone s, want about 3 (log: $me_log)"; return 1; }
  echo "$me: ended call left the screen after ${gone} s" >>"$LOG_FILE"
  wait_exit "$mac" 60 || { STAGE_REASON="the macOS app did not quit by its script (log: $peer_log)"; return 1; }
  # The Expo side's quit stops its account: the PBX drops its contact.
  end=$((SECONDS + 30))
  while [[ "$(contacts "$me")" != 0 ]] && ((SECONDS < end)); do sleep 1; done
  [[ "$(contacts "$me")" == 0 ]] || { STAGE_REASON="$me still has a contact after its script's quit (log: $me_log)"; return 1; }
  refresh_app_log
  if grep -q '^MESSENGER error' "$APP_LOG" "$mac_log"; then
    STAGE_REASON="an app reported an error ($(grep -h -m1 '^MESSENGER error' "$APP_LOG" "$mac_log" | head -n 1))"
    return 1
  fi
  logs_clean "$t_peer"$'\n'"$t_me" "$APP_RAW" "$APP_LOG" "$mac_log" "$@" || return 1
  {
    grep -h -E '^MESSENGER (sent|received|delivered|call active|screen|registered)' "$APP_LOG" | sed "s/^/$me: /"
    echo "$me: video decoded max $(max_decoded "$APP_LOG")"
    grep -h -E '^MESSENGER (sent|received|delivered|call active|screen|registered)' "$mac_log" | sed "s/^/$peer: /"
    echo "$peer: video decoded max $(max_decoded "$mac_log")"
  } >>"$LOG_FILE"
}

# begin_live <prefix> <platform> <expo user> <mac user>: the stage's names and its run directory with the CA. The apps read
# the CA and write their data under /tmp: the simulator's processes are denied ~/Documents, where a checkout may live
# (scripts/verify-messenger-sample.sh, begin_run).
begin_live() {
  LIVE_PREFIX="$1" LIVE_PLATFORM="$2" LIVE_USERS=("$3" "$4")
  LIVE_RUN_DIR="$(mktemp -d /tmp/expo-messenger-gate.XXXXXX)" || setup_error "no temporary directory"
  LIVE_RUN_DIR="$(cd "$LIVE_RUN_DIR" && pwd -P)"
  cp "$(ca_file)" "$LIVE_RUN_DIR/ca.pem"
}

# ---------------------------------------------------------------------------------------------------------------------
# Launching the Expo app, for every stage that runs it on a device. The launch options are a query: on iOS
# scripts/run-expo-messenger.sh makes each pair a launch argument (the debug build reads its JavaScript from Metro, whose
# output holds the app's lines); on Android the deep link wisesip-messenger://launch?<query> with each value percent-encoded
# (the app's lines are the logcat of its process).

# The simulator the next iOS launch uses: wise-sip (the iPhone) or wise-sip-ipad (the shots stage).
IOS_SIM_ID=wise-sip
IOS_RUN_PID=""
ANDROID_LOGCAT_PID=""
EMU_SDK=""
METRO_PORT="${WISESIP_METRO_PORT:-8192}"
APP_DIR=""

# ios_udid: the simulator of IOS_SIM_ID.
ios_udid() { if [[ "$IOS_SIM_ID" == wise-sip-ipad ]]; then echo "${WS_SIM_UDID_IPAD:-}"; else echo "${WS_SIM_UDID:-}"; fi; }

# app_data_dir <user>: sets APP_DIR to a fresh data-dir for the Expo app: on iOS under the run directory (its E2E namespace,
# which the app derives from the directory's name, is noted for the clean-up); on Android in the app's own files.
app_data_dir() {
  local name="$1-$RANDOM$RANDOM"
  if [[ "$LIVE_PLATFORM" == ios ]]; then
    LIVE_IOS_NAMESPACES+=("$IOS_BUNDLE.$name")
    APP_DIR="$LIVE_RUN_DIR/$name"
  else
    APP_DIR="/data/user/0/$ANDROID_PACKAGE/files/gate-$name"
  fi
}

# app_query <user> <data-dir> <script> [name=value...]: the launch query of the Expo app as <user> over TLS with synthetic
# media (iOS: the Mac's loopback and the CA's path; Android: 10.0.2.2 and the CA as base64, every value encoded).
app_query() {
  local user="$1" dir="$2" script="$3" query extra
  shift 3
  if [[ "$LIVE_PLATFORM" == ios ]]; then
    query="data-dir=$dir&account=$user:test$user@127.0.0.1:$TLS_PORT&transport=tls&ca-file=$LIVE_RUN_DIR/ca.pem&synthetic=1"
    for extra in "$@"; do query+="&$extra"; done
    query+="&script=$script"
  else
    query="data-dir=$(url_encode "$dir")&account=$(url_encode "$user:test$user@$ANDROID_HOST:$TLS_PORT")&transport=tls"
    query+="&ca-pem=$(url_encode "$(base64 <"$LIVE_RUN_DIR/ca.pem" | tr -d '\n')")&synthetic=1"
    for extra in "$@"; do query+="&${extra%%=*}=$(url_encode "${extra#*=}")"; done
    query+="&script=$(url_encode "$script")"
  fi
  echo "$query"
}

# ios_launch <query> <run log>: the Expo app's debug build on IOS_SIM_ID's simulator with Metro, by
# scripts/run-expo-messenger.sh (its pid in IOS_RUN_PID); returns once the app is launched. Its lines go to APP_RAW.
ios_launch() {
  local query="$1" run_log="$2" end
  : >"$APP_RAW"; : >"$APP_LOG"
  # A Metro of the previous launch may still hold the port for a moment.
  end=$((SECONDS + 30))
  while lsof -nP -iTCP:"$METRO_PORT" -sTCP:LISTEN >/dev/null 2>&1 && ((SECONDS < end)); do sleep 0.5; done
  WS_SIM_ID="$IOS_SIM_ID" scripts/run-expo-messenger.sh --ios --log "$APP_RAW" -- "$query" >"$run_log" 2>&1 &
  IOS_RUN_PID=$!
  LIVE_PIDS+=("$IOS_RUN_PID")
  end=$((SECONDS + BUILD_WAIT_S))
  until grep -q '^LAUNCHED ios' "$APP_RAW" 2>/dev/null; do
    kill -0 "$IOS_RUN_PID" 2>/dev/null \
      || { STAGE_REASON="scripts/run-expo-messenger.sh --ios exited before the app launched (log: $LOGS/$(basename "$run_log"))"; return 1; }
    ((SECONDS < end)) || { STAGE_REASON="the Expo app did not launch within $BUILD_WAIT_S s (log: $LOGS/$(basename "$run_log"))"; return 1; }
    sleep 1
  done
}

# ios_stop: the launch's run script stopped (it terminates the app and stops its Metro).
ios_stop() {
  if [[ -n "$IOS_RUN_PID" ]]; then
    kill "$IOS_RUN_PID" 2>/dev/null || true
    wait_exit "$IOS_RUN_PID" 30 || kill -9 "$IOS_RUN_PID" 2>/dev/null || true
  fi
  IOS_RUN_PID=""
  xcrun simctl terminate "$(ios_udid)" "$IOS_BUNDLE" >/dev/null 2>&1 || true
}

# android_ready: adb and the stage's emulator (EMU_SERIAL, never a phone; EMU_SDK its API level), else a setup error.
android_ready() {
  [[ -n "${ANDROID_HOME:-}" ]] || setup_error "ANDROID_HOME is not set"
  ADB="$ANDROID_HOME/platform-tools/adb"
  [[ -x "$ADB" ]] || setup_error "no adb at $ADB"
  command -v python3 >/dev/null || setup_error "python3 is not installed (the deep link's values are encoded with it)"
  EMU_SERIAL="$(emulator_serial)"
  [[ -n "$EMU_SERIAL" ]] || setup_error "no booted Android emulator (start one: \$ANDROID_HOME/emulator/emulator -avd <avd> -no-window; a phone is never used)"
  EMU_SDK="$(emu shell getprop ro.build.version.sdk | tr -d '\r')"
  [[ "$EMU_SDK" -ge 26 ]] || setup_error "the emulator $EMU_SERIAL runs API $EMU_SDK; the app needs 26 or later"
}

# build_android_app: the release APK with the automation flag (no device involved: --build-only), installed on the emulator
# alone, with its data cleared.
build_android_app() {
  build_to build-android env ANDROID_SERIAL="$EMU_SERIAL" scripts/run-expo-messenger.sh --android --build-only || return 1
  [[ -f "$ANDROID_APK" ]] || { STAGE_REASON="no APK at $ANDROID_APK after the build"; return 1; }
  LIVE_RAN=1
  build_to install "$ADB" -s "$EMU_SERIAL" install -r "$ANDROID_APK" || return 1
  emu shell am force-stop "$ANDROID_PACKAGE" >/dev/null
  emu shell pm clear "$ANDROID_PACKAGE" >/dev/null || { STAGE_REASON="pm clear $ANDROID_PACKAGE failed on $EMU_SERIAL"; return 1; }
}

# build_ios_app: the Expo app's debug build installed on IOS_SIM_ID's simulator.
build_ios_app() {
  build_to "build-$([[ "$IOS_SIM_ID" == wise-sip-ipad ]] && echo ipad || echo ios)" env WS_SIM_ID="$IOS_SIM_ID" LANG=en_US.UTF-8 LC_ALL=en_US.UTF-8 scripts/run-expo-messenger.sh --ios --build-only || return 1
  [[ -n "$(ios_container "$(ios_udid)")" ]] || { STAGE_REASON="the Expo app $IOS_BUNDLE is not installed on $(ios_udid) after the build"; return 1; }
  LIVE_RAN=1
}

# android_wake: the screen on and the lock screen gone: behind it the app is paused, and React Native holds its JavaScript
# timers then (a script's waits would never end).
android_wake() {
  local end
  emu shell input keyevent KEYCODE_WAKEUP >/dev/null 2>&1 || true
  emu shell wm dismiss-keyguard >/dev/null 2>&1 || true
  end=$((SECONDS + 10))
  while grep -q 'isStatusBarKeyguard=true' <<<"$(emu shell dumpsys window policy 2>/dev/null)"; do
    ((SECONDS < end)) || setup_error "the lock screen of $EMU_SERIAL does not go (wm dismiss-keyguard; a PIN or pattern is set?)"
    sleep 0.5
  done
}

# android_open <link> <run log>: am start of the link in the app. am echoes the intent with its data (a password, a text,
# decoded): only its other lines are kept. (The system's own log, ActivityManager's START line, holds the link too; the gate
# reads only the app's process.) Without -W: on API 26 it may never return.
android_open() {
  local out
  out="$(emu shell "am start -a android.intent.action.VIEW -d '$1' $ANDROID_PACKAGE" 2>&1)" \
    || { STAGE_REASON="am start of $ANDROID_PACKAGE failed on $EMU_SERIAL"; return 1; }
  grep -v '^Starting: ' <<<"$out" >>"$2" || true
  ! grep -q '^Error' "$2" || { STAGE_REASON="am start of $ANDROID_PACKAGE failed on $EMU_SERIAL (log: $LOGS/$(basename "$2"))"; return 1; }
}

# android_launch <query> <run log>: the installed app launched by its deep link; its process's logcat goes to APP_RAW.
android_launch() {
  local query="$1" run_log="$2" end pid=""
  : >"$APP_RAW"; : >"$APP_LOG"; : >"$run_log"
  android_wake
  # The buffer since the clear (a failed clear leaves earlier lines, which the app's pid filters out).
  emu logcat -c >/dev/null 2>&1 || true
  android_open "wisesip-messenger://launch?$query" "$run_log" || return 1
  end=$((SECONDS + 30))
  while [[ -z "$pid" ]] && ((SECONDS < end)); do
    pid="$(emu shell pidof "$ANDROID_PACKAGE" 2>/dev/null | tr -d '\r' || true)"
    [[ -n "$pid" ]] || sleep 0.5
  done
  [[ -n "$pid" ]] || { STAGE_REASON="$ANDROID_PACKAGE did not start on $EMU_SERIAL (log: $LOGS/$(basename "$run_log"))"; return 1; }
  echo "app pid on $EMU_SERIAL: $pid" >>"$LOG_FILE"
  # The app's own process, every tag (its JavaScript logs as ReactNativeJS); the buffer since the clear comes first.
  # adb itself in the background (not the emu function's subshell), so the pid killed at the stop is adb's.
  "$ADB" -s "$EMU_SERIAL" logcat -v time --pid="$pid" >"$APP_RAW" 2>&1 &
  ANDROID_LOGCAT_PID=$!
  LIVE_PIDS+=("$ANDROID_LOGCAT_PID")
}

# android_stop: the app stopped (its data kept) and its logcat ended.
android_stop() {
  emu shell am force-stop "$ANDROID_PACKAGE" >/dev/null 2>&1 || true
  [[ -z "$ANDROID_LOGCAT_PID" ]] || kill "$ANDROID_LOGCAT_PID" 2>/dev/null || true
  ANDROID_LOGCAT_PID=""
}

app_launch() { if [[ "$LIVE_PLATFORM" == ios ]]; then ios_launch "$@"; else android_launch "$@"; fi; }
app_stop() { if [[ "$LIVE_PLATFORM" == ios ]]; then ios_stop; else android_stop; fi; }
build_app() { if [[ "$LIVE_PLATFORM" == ios ]]; then build_ios_app; else build_android_app; fi; }

# wait_sent <log> <text> <seconds>: prints the id once the log has the text's "sent" line; false when it does not come.
wait_sent() {
  local end=$((SECONDS + $3)) id
  while ((SECONDS < end)); do
    id="$(sent_id "$1" "$2")"
    if [[ -n "$id" ]]; then echo "$id"; return 0; fi
    sleep 0.5
  done
  return 1
}

# wait_no_contact <user> <seconds>: the PBX lists no contact of the user (an account that stopped unregisters).
wait_no_contact() {
  local end=$((SECONDS + $2))
  while [[ "$(contacts "$1")" != 0 ]] && ((SECONDS < end)); do sleep 1; done
  [[ "$(contacts "$1")" == 0 ]]
}

# chats_counts <log>: the numbers of the log's "chats count=" lines, in order.
chats_counts() { refresh_app_log; sed -n 's/^MESSENGER chats count=\([0-9][0-9]*\)$/\1/p' "$1"; }

# no_error <log...>: no log holds a "MESSENGER error" line.
no_error() {
  local line
  line="$(grep -h -m1 '^MESSENGER error' "$@" 2>/dev/null | head -n 1 || true)"
  [[ -z "$line" ]] || { STAGE_REASON="an app reported an error ($line)"; return 1; }
}

stage_live-ios() {
  local rc=0
  trap live_cleanup EXIT
  live_ios || rc=$?
  live_cleanup
  trap - EXIT
  return "$rc"
}

live_ios() {
  local mac_log t_mac t_ios
  IOS_SIM_ID=wise-sip
  check_live_setup ios 1221 1222
  begin_live live-ios ios 1221 1222

  build_mac || return 1
  # The Expo app: built (and installed) once per simulator and Metro port, again when the native module changed.
  build_ios_app || return 1
  forget_ios_store

  t_mac="Привіт від macOS 👋 тест"
  t_ios="Привіт від Expo iOS 🎉 тест"
  APP_RAW="$LIVE_RUN_DIR/live-ios-1221.raw.log" APP_LOG="$LIVE_RUN_DIR/live-ios-1221.log"
  mac_log="$LIVE_RUN_DIR/live-ios-1222.log"
  : >"$APP_RAW"; : >"$APP_LOG"; : >"$mac_log"

  # 1221, the Expo app: texts 1222 once both are up, calls it with video, hangs up after 26 s and keeps the ended call's
  # screen until it leaves by itself. Its quit stops the account; the app itself stays up (a mobile app does not exit).
  app_data_dir 1221
  ios_launch "$(app_query 1221 "$APP_DIR" "wait=12,text=1222:$t_ios,wait=6,call=1222,wait=26,hang-up,wait=8,quit")" \
    "$LIVE_RUN_DIR/live-ios-run.log" || return 1
  # A debug build loads its JavaScript from Metro, which bundles on the first request.
  wait_registered "$APP_LOG" 1221 "1221 (Expo, iOS)" 300 || return 1

  # 1222, the Swift macOS app: texts 1221, answers the call from its incoming call screen, quits after 1221 hung up.
  launch_mac 1222 127.0.0.1 "wait=6,text=1221:$t_mac,answer,wait=40,quit" "$mac_log"
  wait_registered "$mac_log" 1222 "1222 (macOS)" 90 || return 1

  live_judge 1221 1222 "$t_ios" "$t_mac" "$mac_log" "$MAC_PID" "$LIVE_RUN_DIR/live-ios-run.log"
}

# emulator_serial: the serial of a booted emulator: WISESIP_ANDROID_SERIAL when it names one, else the first "emulator-*"
# device. A serial counts only when it is "emulator-*" and the device says ro.kernel.qemu=1, so a phone is never used.
emulator_serial() {
  local serial
  for serial in ${WISESIP_ANDROID_SERIAL:-$("$ADB" devices | awk 'NR > 1 && $2 == "device" {print $1}')}; do
    [[ "$serial" == emulator-* ]] || continue
    [[ "$("$ADB" -s "$serial" shell getprop ro.kernel.qemu 2>/dev/null | tr -d '\r')" == 1 ]] || continue
    [[ "$("$ADB" -s "$serial" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == 1 ]] || continue
    echo "$serial"
    return 0
  done
}

# emu <adb arguments...>: adb on the stage's emulator only.
emu() { "$ADB" -s "$EMU_SERIAL" "$@"; }

# url_encode <text>: every byte but the unreserved ones as %XX (the deep link's values: a text, a path, base64).
url_encode() { python3 -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1], safe=""))' "$1"; }

stage_live-android() {
  local rc=0
  trap live_cleanup EXIT
  trap 'exit 130' INT TERM
  live_android || rc=$?
  live_cleanup
  trap - EXIT INT TERM
  return "$rc"
}

live_android() {
  local mac_log t_mac t_android
  android_ready
  check_live_setup android 1223 1224
  begin_live live-android android 1223 1224
  echo "emulator: $EMU_SERIAL (API $EMU_SDK)" >>"$LOG_FILE"

  build_mac || return 1
  build_android_app || return 1

  t_mac="Привіт від macOS 👋 тест"
  t_android="Привіт від Expo Android 🤖 тест"
  APP_RAW="$LIVE_RUN_DIR/live-android-1223.raw.log" APP_LOG="$LIVE_RUN_DIR/live-android-1223.log"
  mac_log="$LIVE_RUN_DIR/live-android-1224.log"
  : >"$APP_RAW"; : >"$APP_LOG"; : >"$mac_log"

  # 1223, the Expo app, by its deep link: over TLS to the Mac's PBX at 10.0.2.2 with the CA as base64 (the emulator cannot
  # read the Mac's files); its data in the app's own files. Texts 1224 once both are up, calls it with video, hangs up after
  # 26 s and keeps the ended call's screen until it leaves by itself; its quit stops the account (the app stays up).
  app_data_dir 1223
  android_launch "$(app_query 1223 "$APP_DIR" "wait=12,text=1224:$t_android,wait=6,call=1224,wait=26,hang-up,wait=8,quit")" \
    "$LIVE_RUN_DIR/live-android-run.log" || return 1
  wait_registered "$APP_LOG" 1223 "1223 (Expo, Android)" 60 || return 1

  # 1224, the Swift macOS app: texts 1223, answers the call from its incoming call screen, quits after 1223 hung up.
  launch_mac 1224 127.0.0.1 "wait=6,text=1223:$t_mac,answer,wait=40,quit" "$mac_log"
  wait_registered "$mac_log" 1224 "1224 (macOS)" 90 || return 1

  live_judge 1223 1224 "$t_android" "$t_mac" "$mac_log" "$MAC_PID" "$LIVE_RUN_DIR/live-android-run.log"
}

# ---------------------------------------------------------------------------------------------------------------------
# restart: the chat store and the E2E state outlive a relaunch (scripts/verify-messenger-sample.sh stage restart, with the
# Expo app as the account that restarts). Run on iOS (1221, peer 1222) and then on Android (1223, peer 1224).

stage_restart() {
  local rc=0
  trap live_cleanup EXIT
  trap 'exit 130' INT TERM
  restart_on ios 1221 1222 || { rc=$?; STAGE_REASON="ios: $STAGE_REASON"; }
  live_cleanup
  if [[ $rc -eq 0 ]]; then
    restart_on android 1223 1224 || { rc=$?; STAGE_REASON="android: $STAGE_REASON"; }
    live_cleanup
  fi
  trap - EXIT INT TERM
  return "$rc"
}

# restart_on <platform> <expo user> <mac user>
restart_on() {
  local platform="$1" me="$2" peer="$3" dir b1 b1_log b2_log run_a run_b log_a raw_a id before after banner_at sent_at
  local t_a t_b1 t_b2 t_blocked t_after
  IOS_SIM_ID=wise-sip
  [[ "$platform" == ios ]] || android_ready
  check_live_setup "$platform" "$me" "$peer"
  begin_live "restart-$platform" "$platform" "$me" "$peer"
  [[ "$platform" == ios ]] || echo "emulator: $EMU_SERIAL (API $EMU_SDK)" >>"$LOG_FILE"
  build_mac || return 1
  build_app || return 1
  t_a="перший від $me" t_b1="перший від $peer" t_b2="від нового $peer" t_blocked="чекає на рішення" t_after="після прийняття ключа"
  run_a="$LIVE_RUN_DIR/restart-$platform-run-a.log" run_b="$LIVE_RUN_DIR/restart-$platform-run-b.log"
  b1_log="$LIVE_RUN_DIR/restart-$platform-$peer-a.log" b2_log="$LIVE_RUN_DIR/restart-$platform-$peer-b.log"
  : >"$b1_log"; : >"$b2_log"

  # The Expo app with its data-dir: texts the first peer, stays up through the peer's new identity and tries a text while
  # the change awaits a decision; its quit prints the chats it holds and stops the account (the app itself stays up).
  app_data_dir "$me"
  dir="$APP_DIR"
  APP_RAW="$LIVE_RUN_DIR/restart-$platform-$me-a.raw.log" APP_LOG="$LIVE_RUN_DIR/restart-$platform-$me-a.log"
  app_launch "$(app_query "$me" "$dir" "wait=12,text=$peer:$t_a,wait=90,text=$peer:$t_blocked,wait=3,quit")" "$run_a" || return 1
  wait_registered "$APP_LOG" "$me" "$me (Expo, $platform)" 300 || return 1
  launch_mac "$peer" 127.0.0.1 "wait=6,text=$me:$t_b1,wait=20,quit" "$b1_log"
  b1=$MAC_PID
  wait_registered "$b1_log" "$peer" "$peer (macOS)" 90 || return 1
  wait_line "$APP_LOG" "^MESSENGER received from=$peer encrypted=1 $(fp "$t_b1")\$" 40 \
    || { STAGE_REASON="$me did not receive the first text of $peer encrypted (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  id="$(wait_sent "$APP_LOG" "$t_a" 30)" || { STAGE_REASON="the first text of $me was not sent (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  wait_fixed "$APP_LOG" "MESSENGER delivered $id" 20 || { STAGE_REASON="the first text of $me was not delivered (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  wait_exit "$b1" 60 || { STAGE_REASON="the first $peer did not quit (log: $LOGS/$(basename "$b1_log"))"; return 1; }

  # The peer again with a new data directory: a new identity.
  launch_mac "$peer" 127.0.0.1 "wait=3,text=$me:$t_b2,wait=400,quit" "$b2_log"
  wait_registered "$b2_log" "$peer" "the new $peer (macOS)" 90 || return 1
  wait_fixed "$APP_LOG" "MESSENGER key-changed $peer" 45 || { STAGE_REASON="$me did not log key-changed $peer (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  wait_fixed "$APP_LOG" "MESSENGER banner $peer count=1" 10 || { STAGE_REASON="$me did not log banner $peer count=1 (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  wait_fixed "$APP_LOG" "MESSENGER send-failed keyChangePending" 120 \
    || { STAGE_REASON="the text of $me was not refused with keyChangePending (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  # The quit: the chats the store holds (a second "chats count" line, after the one at the start), then the account stops.
  local end=$((SECONDS + 20))
  while [[ "$(chats_counts "$APP_LOG" | wc -l | tr -d ' ')" -lt 2 ]] && ((SECONDS < end)); do sleep 0.5; done
  [[ "$(chats_counts "$APP_LOG" | wc -l | tr -d ' ')" -ge 2 ]] \
    || { STAGE_REASON="$me printed no 'chats count' line at its start and its quit (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  before="$(chats_counts "$APP_LOG" | tail -n 1)"
  ((before >= 1)) || { STAGE_REASON="$me holds $before chats after a text exchange (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  wait_no_contact "$me" 30 || { STAGE_REASON="$me still has a contact after its script's quit (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  app_stop
  log_a="$APP_LOG" raw_a="$APP_RAW"

  # The Expo app relaunched with the SAME data-dir (its store and E2E state), undecided: the chats are there and the pending
  # change comes back; after accept-key its next text is delivered to the new identity.
  APP_RAW="$LIVE_RUN_DIR/restart-$platform-$me-b.raw.log" APP_LOG="$LIVE_RUN_DIR/restart-$platform-$me-b.log"
  app_launch "$(app_query "$me" "$dir" "wait=8,accept-key=$peer,text=$peer:$t_after,wait=8,quit")" "$run_b" || return 1
  wait_registered "$APP_LOG" "$me" "the relaunched $me (Expo, $platform)" 300 || return 1
  end=$((SECONDS + 20))
  while [[ -z "$(chats_counts "$APP_LOG")" ]] && ((SECONDS < end)); do sleep 0.5; done
  after="$(chats_counts "$APP_LOG" | head -n 1)"
  [[ -n "$after" && "$after" == "$before" ]] \
    || { STAGE_REASON="the relaunched $me holds ${after:-no count of} chats, before the relaunch $before (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  wait_fixed "$APP_LOG" "MESSENGER banner $peer count=1" 20 \
    || { STAGE_REASON="the relaunched $me did not log banner $peer count=1 again (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  id="$(wait_sent "$APP_LOG" "$t_after" 40)" || { STAGE_REASON="after accept-key the text of $me was not sent (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  wait_fixed "$APP_LOG" "MESSENGER delivered $id" 20 || { STAGE_REASON="after accept-key the text of $me was not delivered (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  banner_at="$(line_no "$APP_LOG" "MESSENGER banner $peer count=1")" sent_at="$(grep -n '^MESSENGER sent ' "$APP_LOG" | head -n 1 | cut -d: -f1)"
  ((banner_at < sent_at)) || { STAGE_REASON="the relaunched $me showed the banner only after its text (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  wait_no_contact "$me" 30 || { STAGE_REASON="the relaunched $me still has a contact after its script's quit (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  no_error "$log_a" "$APP_LOG" "$b1_log" "$b2_log" || return 1
  logs_clean "$t_a"$'\n'"$t_b1"$'\n'"$t_b2"$'\n'"$t_blocked"$'\n'"$t_after" \
    "$raw_a" "$log_a" "$APP_RAW" "$APP_LOG" "$b1_log" "$b2_log" "$run_a" "$run_b" || return 1
  {
    echo "$platform: chats before the relaunch $before, after $after"
    grep -h -E '^MESSENGER (registered|chats|key-changed|banner|send-failed|sent|delivered)' "$log_a" | sed "s/^/$me (first launch): /"
    grep -h -E '^MESSENGER (registered|chats|key-changed|banner|send-failed|sent|delivered)' "$APP_LOG" | sed "s/^/$me (relaunch): /"
  } >>"$LOG_FILE"
}

# ---------------------------------------------------------------------------------------------------------------------
# release: a build without EXPO_PUBLIC_WISESIP_AUTOMATION ignores the launch options (scripts/verify-messenger-sample.sh
# stage release). First the control: the automation build given the options registers and prints its lines, so the check can
# fail. Then the build without the flag, given the same options: no MESSENGER line in 15 s, no contact on the PBX, the app
# still up (and on iOS its data-dir never made). iOS: a Release build of the app (xcodebuild, Release, into
# $APP/ios/build/gate-release), installed over the debug build, which is installed again afterwards. Note: an iOS Release
# build of React Native forwards no console.log, so there the line check is weak; the data-dir and the PBX are the proof.
# Android: the release APK built again with the flag unset (its JavaScript bundle made again), copied aside; afterwards the
# bundle's outputs are removed so the next automated build bundles again with the flag.

IOS_SCHEME=WiseSipMessenger
IOS_RELEASE_DERIVED="$APP/ios/build/gate-release"
IOS_RELEASE_INSTALLED=0
ANDROID_BUNDLE_OUTPUTS=("$APP/android/app/build/generated/assets/react/release" "$APP/android/app/build/generated/res/react/release")

stage_release() {
  local rc=0
  trap 'live_cleanup; restore_ios_debug' EXIT
  trap 'exit 130' INT TERM
  release_on ios 1221 1222 || { rc=$?; STAGE_REASON="ios: $STAGE_REASON"; }
  live_cleanup
  restore_ios_debug
  if [[ $rc -eq 0 ]]; then
    release_on android 1223 1224 || { rc=$?; STAGE_REASON="android: $STAGE_REASON"; }
    live_cleanup
  fi
  LIVE_NO_MAC=0
  trap - EXIT INT TERM
  return "$rc"
}

# restore_ios_debug: after a Release install, the debug build is put back on the iPhone simulator (the live stages expect it);
# when that fails, the build marker goes, so the next run builds and installs it again.
restore_ios_debug() {
  local products
  [[ $IOS_RELEASE_INSTALLED -eq 1 ]] || return 0
  IOS_RELEASE_INSTALLED=0
  products="$(xcodebuild -workspace "$APP/ios/$IOS_SCHEME.xcworkspace" -scheme "$IOS_SCHEME" -configuration Debug -sdk iphonesimulator \
    -showBuildSettings 2>/dev/null | sed -n 's/^ *BUILT_PRODUCTS_DIR = //p' | head -n 1)"
  if [[ -z "$products" || ! -d "$products/$IOS_SCHEME.app" ]] \
    || ! xcrun simctl install "$WS_SIM_UDID" "$products/$IOS_SCHEME.app" >/dev/null 2>&1; then
    echo "NOTE: the debug build was not put back on $WS_SIM_UDID; the next run builds it again" >&2
    rm -f "$LOGS/ios-debug.$WS_SIM_UDID".*
  fi
}

# release_on <platform> <expo user> <peer>
release_on() {
  local platform="$1" me="$2" peer="$3" control_dir release_dir query log pid="" run_log t_release="plain text of the release run"
  IOS_SIM_ID=wise-sip
  [[ "$platform" == ios ]] || android_ready
  LIVE_NO_MAC=1
  check_live_setup "$platform" "$me"
  begin_live "release-$platform" "$platform" "$me" "$peer"
  [[ "$platform" == ios ]] || echo "emulator: $EMU_SERIAL (API $EMU_SDK)" >>"$LOG_FILE"
  build_app || return 1

  # Control: the automation build given the options registers, prints its lines and quits by its script.
  app_data_dir "$me"
  control_dir="$APP_DIR"
  APP_RAW="$LIVE_RUN_DIR/release-$platform-control.raw.log" APP_LOG="$LIVE_RUN_DIR/release-$platform-control.log"
  app_launch "$(app_query "$me" "$control_dir" "wait=1,quit")" "$LIVE_RUN_DIR/release-$platform-control-run.log" || return 1
  wait_registered "$APP_LOG" "$me" "control: the automation build" 300 || return 1
  wait_no_contact "$me" 30 || { STAGE_REASON="control: $me kept a contact after the automation build quit"; return 1; }
  if [[ "$platform" == ios && ! -d "$control_dir" ]]; then STAGE_REASON="control: the automation build did not make its data-dir"; return 1; fi
  app_stop
  echo "control ($platform): $(grep -c '^MESSENGER' "$APP_LOG") MESSENGER lines, registered $me, its contact gone after its quit" >>"$LOG_FILE"

  # The build without the flag, given the same options with a text and a call.
  app_data_dir "$me"
  release_dir="$APP_DIR"
  query="$(app_query "$me" "$release_dir" "wait=1,text=$peer:$t_release,call=$peer,wait=5,quit")"
  log="$LIVE_RUN_DIR/release-$platform-$me.log" run_log="$LIVE_RUN_DIR/release-$platform-run.log"
  : >"$log"; : >"$run_log"
  if [[ "$platform" == ios ]]; then
    build_to build-ios-release env -u EXPO_PUBLIC_WISESIP_AUTOMATION xcodebuild build -workspace "$APP/ios/$IOS_SCHEME.xcworkspace" \
      -scheme "$IOS_SCHEME" -configuration Release -destination "id=$WS_SIM_UDID" -derivedDataPath "$IOS_RELEASE_DERIVED" || return 1
    IOS_RELEASE_INSTALLED=1
    build_to install-ios-release xcrun simctl install "$WS_SIM_UDID" "$IOS_RELEASE_DERIVED/Build/Products/Release-iphonesimulator/$IOS_SCHEME.app" || return 1
    local args=() pair pairs=()
    IFS='&' read -r -a pairs <<<"$query"
    for pair in "${pairs[@]}"; do args+=("-${pair%%=*}" "${pair#*=}"); done
    xcrun simctl terminate "$WS_SIM_UDID" "$IOS_BUNDLE" >/dev/null 2>&1 || true
    # --console: the app's stdout and stderr, and simctl ends with the app.
    xcrun simctl launch --console "$WS_SIM_UDID" "$IOS_BUNDLE" "${args[@]}" >"$log" 2>&1 &
    pid=$!
    LIVE_PIDS+=("$pid")
  else
    # The bundle is made again with the flag unset: without its outputs Gradle does not take the task as up to date.
    rm -rf "${ANDROID_BUNDLE_OUTPUTS[@]}"
    build_to build-android-release env -u EXPO_PUBLIC_WISESIP_AUTOMATION bash -c "cd '$APP/android' && ./gradlew :app:assembleRelease"
    local built=$?
    # The next automated build bundles again with the flag (this APK is newer than run-expo-messenger.sh's marker, so it
    # builds again; the bundle's outputs must go for Gradle to bundle again).
    [[ $built -ne 0 ]] || cp "$ANDROID_APK" "$LIVE_RUN_DIR/release-no-automation.apk"
    rm -rf "${ANDROID_BUNDLE_OUTPUTS[@]}"
    [[ $built -eq 0 ]] || return 1
    build_to install-release "$ADB" -s "$EMU_SERIAL" install -r "$LIVE_RUN_DIR/release-no-automation.apk" || return 1
    emu shell pm clear "$ANDROID_PACKAGE" >/dev/null || { STAGE_REASON="pm clear $ANDROID_PACKAGE failed on $EMU_SERIAL"; return 1; }
    APP_RAW="$log" APP_LOG="$LIVE_RUN_DIR/release-$platform-$me.lines.log"
    android_launch "$query" "$run_log" || return 1
  fi
  sleep 15
  if [[ "$platform" == ios ]]; then
    kill -0 "$pid" 2>/dev/null || { STAGE_REASON="the Release app is not running after 15 s (it must stay up, ignoring the options; log: $LOGS/$(basename "$log"))"; return 1; }
    [[ ! -e "$release_dir" ]] || { STAGE_REASON="the Release app used the data-dir it was given"; return 1; }
  else
    [[ -n "$(emu shell pidof "$ANDROID_PACKAGE" 2>/dev/null | tr -d '\r')" ]] \
      || { STAGE_REASON="the app without the flag is not running after 15 s (log: $LOGS/$(basename "$log"))"; return 1; }
  fi
  if grep -q 'MESSENGER' "$log"; then STAGE_REASON="the build without the automation flag printed a MESSENGER line (log: $LOGS/$(basename "$log"))"; return 1; fi
  [[ "$(contacts "$me")" == 0 ]] || { STAGE_REASON="the PBX lists a contact for $me under the build without the automation flag"; return 1; }
  logs_clean "$t_release" "$log" "$run_log" "$LIVE_RUN_DIR/release-$platform-control.raw.log" "$LIVE_RUN_DIR/release-$platform-control.log" || return 1
  echo "release ($platform): $(grep -c 'MESSENGER' "$log") MESSENGER lines in $(wc -l <"$log" | tr -d ' ') log lines, $(contacts "$me") contacts of $me, the app up after 15 s" >>"$LOG_FILE"
}

# ---------------------------------------------------------------------------------------------------------------------
# shots: the screenshots of the 7 Swift screens (scripts/verify-messenger-sample.sh stage shots) on the iPhone simulator
# (ws-sim wise-sip), the iPad simulator (ws-sim wise-sip-ipad) and the Android emulator, light and dark: the Expo app
# seeded, as A; the Swift macOS app as B texts A (the safety number); the CLI as C calls A with its synthetic camera.
# iOS: A 1221, B 1222, C 1223; Android: A 1223, B 1224, C 1221. Output .logs/expo-messenger/shots/
# <iphone|ipad|android>-<screen>-<light|dark>.png.

SHOTS_DIR="$LOGS/shots"
SHOT_HELPER_TEXT="Good morning! See you soon."
# No comma: the script separates its steps with commas.
SHOT_REPLY_TEXT="Great! See you then."
SHOT_SCREENS=(chat-list conversation incoming-call active-call ended-call call-history safety-number)
SHOTS_NODE_PATH=""
SHOTS_CLI=""

# shots_node_path: the node_modules that holds pngjs: this checkout's, else the root checkout's.
shots_node_path() {
  local root
  root="$(cd "$(git rev-parse --git-common-dir)/.." && pwd -P)"
  if [[ -d "$VERIFY/node_modules/pngjs" ]]; then echo "$PWD/$VERIFY/node_modules"
  elif [[ -d "$root/$VERIFY/node_modules/pngjs" ]]; then echo "$root/$VERIFY/node_modules"
  fi
}

# device_size <udid>: "<width>x<height>", the simulator's screen in pixels from its device type's capabilities.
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

# png_info <png>: "<width>x<height> <share of pixels that are not the picture's most common colour>".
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

# shot_capture <device> <screen> <mode>: the device's whole screen as it is.
shot_capture() {
  local out="$SHOTS_DIR/$1-$2-$3.png"
  rm -f "$out"
  if [[ "$1" == android ]]; then
    emu exec-out screencap -p >"$out" 2>/dev/null || { STAGE_REASON="screencap failed on $EMU_SERIAL ($2, $3)"; return 1; }
  else
    xcrun simctl io "$(ios_udid)" screenshot --type=png "$out" >/dev/null 2>&1 || { STAGE_REASON="simctl io screenshot failed on $1 ($2, $3)"; return 1; }
  fi
  [[ -s "$out" ]] || { STAGE_REASON="an empty picture of $2 on $1 ($3)"; return 1; }
}

# shot_ack <screen> <run log>: the gate's acknowledgement link; the app then leaves the screen.
shot_ack() {
  if [[ "$LIVE_PLATFORM" == android ]]; then
    android_open "wisesip-messenger://ack?shot=$1" "$2"
  else
    xcrun simctl openurl "$(ios_udid)" "wisesip-messenger://ack?shot=$1" >/dev/null 2>&1 || { STAGE_REASON="simctl openurl of the ack of $1 failed"; return 1; }
  fi
}

# shot_run <iphone|ipad|android> <light|dark>: one run of the Expo app with its helpers, each announced screen shot and acknowledged.
shot_run() {
  local device="$1" mode="$2" platform=ios me=1221 peer=1222 caller=1223 script run_log helper_log cli_log done=0 total name end
  case "$device" in
    iphone) IOS_SIM_ID=wise-sip ;;
    ipad) IOS_SIM_ID=wise-sip-ipad ;;
    android) platform=android me=1223 peer=1224 caller=1221 ;;
  esac
  check_live_setup "$platform" "$me" "$peer" "$caller"
  begin_live "shots-$device-$mode" "$platform" "$me" "$peer"
  LIVE_USERS+=("$caller")
  LIVE_RAN=1
  [[ "$device" != ipad ]] || LIVE_IOS_UDIDS+=("$WS_SIM_UDID_IPAD")
  [[ "$platform" == ios ]] || { emu shell am force-stop "$ANDROID_PACKAGE" >/dev/null 2>&1; emu shell pm clear "$ANDROID_PACKAGE" >/dev/null; }
  # The safety number is shot once B's text has come (the contact screen waits for it), the conversation after A's reply.
  script="screen=chats,screenshot=chat-list,open=$peer,screen=contact,screenshot=safety-number,text=$peer:$SHOT_REPLY_TEXT,wait=3,"
  script+="screen=conversation,screenshot=conversation,screen=chats,screenshot=incoming-call,answer,screenshot=active-call,hang-up,"
  script+="screenshot=ended-call,wait=3,screen=calls,screenshot=call-history,quit"
  run_log="$LIVE_RUN_DIR/shots-$device-$mode-run.log" helper_log="$LIVE_RUN_DIR/shots-$device-$mode-$peer.log"
  cli_log="$LIVE_RUN_DIR/shots-$device-$mode-cli.log"
  : >"$helper_log"; : >"$cli_log"
  APP_RAW="$LIVE_RUN_DIR/shots-$device-$mode-$me.raw.log" APP_LOG="$LIVE_RUN_DIR/shots-$device-$mode-$me.log"
  app_data_dir "$me"
  # shots-dir: the app keeps the ended call up for its picture (60 s); its acknowledgements come as links.
  app_launch "$(app_query "$me" "$APP_DIR" "$script" seed=1 "appearance=$mode" lang=en "shots-dir=$APP_DIR-shots")" "$run_log" || return 1
  wait_registered "$APP_LOG" "$me" "$me ($device, $mode)" 300 || return 1
  end=$((SECONDS + 300))
  while ((SECONDS < end)); do
    refresh_app_log
    total="$(grep -c '^MESSENGER shot ' "$APP_LOG" || true)"
    while ((done < total)); do
      done=$((done + 1))
      name="$(grep '^MESSENGER shot ' "$APP_LOG" | sed -n "${done}p" | awk '{ print $3 }')"
      shot_capture "$device" "$name" "$mode" || return 1
      shot_ack "$name" "$run_log" || return 1
      case "$name" in
        chat-list)
          # B texts A: the first encrypted text gives A its peer's safety number.
          launch_mac "$peer" 127.0.0.1 "wait=2,text=$me:$SHOT_HELPER_TEXT,wait=30,quit" "$helper_log"
          wait_registered "$helper_log" "$peer" "the helper $peer" 90 || return 1
          ;;
        conversation)
          # C calls A with the synthetic camera while A waits for it on its chat list.
          "$SHOTS_CLI" call "$me" --user "$caller" --password "test$caller" --domain 127.0.0.1 --port "$TLS_PORT" --transport tls \
            --ca-file "$LIVE_RUN_DIR/ca.pem" --video-source camera --duration 120 --cancel-after 60 >"$cli_log" 2>&1 &
          LIVE_PIDS+=("$!")
          ;;
      esac
    done
    ((done < ${#SHOT_SCREENS[@]})) || break
    no_error "$APP_LOG" || { STAGE_REASON="$STAGE_REASON ($device, $mode; log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
    sleep 0.3
  done
  ((done == ${#SHOT_SCREENS[@]})) || { STAGE_REASON="$done of ${#SHOT_SCREENS[@]} pictures announced on $device in $mode (log: $LOGS/$(basename "$APP_LOG"))"; return 1; }
  wait_no_contact "$me" 30 || { STAGE_REASON="$me still has a contact after its script's quit ($device, $mode)"; return 1; }
  no_error "$APP_LOG" "$helper_log" || return 1
  logs_clean "$SHOT_HELPER_TEXT"$'\n'"$SHOT_REPLY_TEXT" "$APP_RAW" "$APP_LOG" "$helper_log" "$run_log" || return 1
  app_stop
  live_cleanup
}

# shots_check: 42 files, each the device's pixel size, none one colour, no two alike per device and mode, the active-call
# pictures hold the test pattern (platforms/expo/verify/scripts/check-test-pattern.js).
shots_check() {
  local device mode screen file info want bad=0 reasons="" count=0 sums dups
  for device in iphone ipad android; do
    case "$device" in
      iphone) want="$(device_size "$WS_SIM_UDID")" || setup_error "no screen size for the iPhone simulator" ;;
      ipad) want="$(device_size "$WS_SIM_UDID_IPAD")" || setup_error "no screen size for the iPad simulator" ;;
      android) want="$(emu shell wm size | sed -n 's/^Physical size: //p' | tr -d '\r')" ;;
    esac
    echo "$device: $want" >>"$LOG_FILE"
    for mode in light dark; do
      for screen in "${SHOT_SCREENS[@]}"; do
        file="$SHOTS_DIR/$device-$screen-$mode.png"
        if [[ ! -s "$file" ]]; then reasons+=" missing $file;"; bad=1; continue; fi
        count=$((count + 1))
        info="$(png_info "$file" 2>&1)" || { reasons+=" unreadable $file ($info);"; bad=1; continue; }
        echo "$file $info" >>"$LOG_FILE"
        awk -v share="${info#* }" 'BEGIN { exit !(share >= 0.01) }' || { reasons+=" $file is one colour (${info#* } of its pixels differ);"; bad=1; }
        [[ "${info% *}" == "$want" ]] || { reasons+=" $file is ${info% *}, want $want;"; bad=1; }
      done
      sums="$(for screen in "${SHOT_SCREENS[@]}"; do [[ -s "$SHOTS_DIR/$device-$screen-$mode.png" ]] && echo "$(md5 -q "$SHOTS_DIR/$device-$screen-$mode.png") $screen"; done | sort)"
      dups="$(awk '{ n[$1]++; s[$1] = s[$1] " " $2 } END { for (k in n) if (n[k] > 1) print s[k] }' <<<"$sums")"
      [[ -z "$dups" ]] || { reasons+=" $device $mode: identical pictures:$(tr '\n' ';' <<<"$dups")"; bad=1; }
      file="$SHOTS_DIR/$device-active-call-$mode.png"
      [[ -s "$file" ]] || continue
      if [[ "$device" == ipad ]]; then
        # The iPad shows the call in a card in the middle, about two thirds of the screen wide and half as high, its video
        # aspect fit (as Swift's): the check looks at that part, as scripts/verify-messenger-sample.sh does (the check takes
        # the middle 60 % of a picture's height, which on the whole screen is mostly the page behind).
        info="$(png_info "$file")" || { reasons+=" cannot read $file;"; bad=1; continue; }
        info="${info% *}"
        sips -c "$(( ${info#*x} / 2 ))" "$(( ${info%x*} * 66 / 100 ))" "$file" --out "$LOGS/shots-crop-$device-$mode.png" >/dev/null 2>&1 \
          || { reasons+=" cannot crop $file;"; bad=1; continue; }
        file="$LOGS/shots-crop-$device-$mode.png"
      fi
      NODE_PATH="$SHOTS_NODE_PATH" node "$VERIFY/scripts/check-test-pattern.js" "$file" >"$LOGS/shots-pattern-$device-$mode.log" 2>&1 \
        || { reasons+=" $file shows no test pattern ($(tr '\n' ' ' <"$LOGS/shots-pattern-$device-$mode.log"));"; bad=1; }
      echo "$file pattern: $(tr '\n' ' ' <"$LOGS/shots-pattern-$device-$mode.log")" >>"$LOG_FILE"
    done
  done
  [[ $count -eq 42 ]] || { reasons+=" $count of 42 files;"; bad=1; }
  [[ $bad -eq 0 ]] || { STAGE_REASON="${reasons# }"; return 1; }
}

stage_shots() {
  local rc=0
  trap live_cleanup EXIT
  trap 'exit 130' INT TERM
  shots || rc=$?
  live_cleanup
  trap - EXIT INT TERM
  return "$rc"
}

# approve_ack_links: the simulator opens the gate's ack links without asking. iOS asks "Open in WiseSip Messenger?" the
# first time `simctl openurl` opens the app's scheme, and nothing on the gate's side can tap that; the answer it stores
# is this entry of the simulator's launchservices.schemeapproval domain (written as a tap on Open would).
approve_ack_links() {
  local udid key="com.apple.CoreSimulator.CoreSimulatorBridge-->wisesip-messenger"
  udid="$(ios_udid)"
  xcrun simctl spawn "$udid" defaults write com.apple.launchservices.schemeapproval "$key" -string "$IOS_BUNDLE" \
    || { STAGE_REASON="could not approve the wisesip-messenger links on $udid"; return 1; }
}

shots() {
  local device mode ipad_type
  [[ -n "${WS_SIM_UDID:-}" && -n "${WS_SIM_UDID_IPAD:-}" ]] || setup_error "the simulators are not held (run the stage as: scripts/verify-expo-messenger.sh shots)"
  ipad_type="$(xcrun simctl list -j devices | jq -r --arg u "$WS_SIM_UDID_IPAD" '.devices[][] | select(.udid == $u) | .deviceTypeIdentifier')"
  [[ "$ipad_type" == *iPad* ]] || setup_error "ws-sim wise-sip-ipad is not an iPad ($ipad_type): create it with WS_SIM_TYPE='iPad Pro 11-inch (M5)' ws-sim wise-sip-ipad"
  command -v node >/dev/null || setup_error "node is not installed (the picture checks need it)"
  command -v jq >/dev/null || setup_error "jq is not installed"
  SHOTS_NODE_PATH="$(shots_node_path)"
  [[ -n "$SHOTS_NODE_PATH" ]] || setup_error "pngjs is not installed (bun install in $VERIFY of the root checkout)"
  SHOTS_CLI="${WISESIP_CLI:-$(cd "$(git rev-parse --git-common-dir)/.." && pwd -P)/target/release/wisesip}"
  [[ -x "$SHOTS_CLI" ]] || setup_error "no wisesip CLI at $SHOTS_CLI (cargo build --release -p wisesip-cli in the root checkout, or set WISESIP_CLI)"
  android_ready
  # WISESIP_SHOTS_CHECK_ONLY=1: only the checks, on the pictures a run left in $SHOTS_DIR.
  if [[ "${WISESIP_SHOTS_CHECK_ONLY:-}" == 1 ]]; then shots_check; return; fi
  # Only this stage's pictures: look-web keeps its web-*.png here too.
  mkdir -p "$SHOTS_DIR"
  rm -f "$SHOTS_DIR"/iphone-*.png "$SHOTS_DIR"/ipad-*.png "$SHOTS_DIR"/android-*.png

  # The builds, once: the macOS helper, the Expo app on both simulators and the emulator.
  check_live_setup ios 1221 1222 1223 1224
  begin_live shots ios 1221 1222
  build_mac || return 1
  IOS_SIM_ID=wise-sip
  build_ios_app || return 1
  approve_ack_links || return 1
  IOS_SIM_ID=wise-sip-ipad
  LIVE_IOS_UDIDS+=("$WS_SIM_UDID_IPAD")
  build_ios_app || return 1
  approve_ack_links || return 1
  LIVE_PLATFORM=android
  build_android_app || return 1
  live_cleanup
  for device in iphone ipad android; do
    for mode in light dark; do
      # One retry, as the Swift gate: under load an app may be slow to start or to decode.
      shot_run "$device" "$mode" || {
        echo "RETRY shots $device $mode: $STAGE_REASON" >&2
        echo "RETRY $device $mode: $STAGE_REASON" >>"$LOG_FILE"
        live_cleanup
        shot_run "$device" "$mode" || return 1
      }
    done
  done
  shots_check
}

mkdir -p "$LOGS"
stages=()
for arg in "$@"; do
  case "$arg" in
    -*) setup_error "unknown option: $arg" ;;
    *) stages+=("$arg") ;;
  esac
done
[[ ${#stages[@]} -gt 0 ]] || stages=("${ALL_STAGES[@]}")
for stage in "${stages[@]}"; do
  [[ " ${ALL_STAGES[*]} " == *" $stage "* ]] || setup_error "unknown stage: $stage (stages: ${ALL_STAGES[*]})"
done

# live-ios, restart and release need the project's simulator, shots the iPad's too: take them (ws-sim holds each lock) and
# run again with WS_SIM_UDID (and WS_SIM_UDID_IPAD) set. A caller that holds wise-sip already goes straight to the iPad.
SELF="$ROOT_DIR/scripts/$(basename "${BASH_SOURCE[0]}")"
wants_iphone=0 wants_ipad=0
for stage in "${stages[@]}"; do
  case "$stage" in
    live-ios|restart|release) wants_iphone=1 ;;
    shots) wants_iphone=1 wants_ipad=1 ;;
  esac
done
if [[ $wants_iphone -eq 1 && -z "${WS_SIM_UDID:-}" ]]; then
  [[ -x "$WS_SIM" ]] || setup_error "ws-sim is not installed ($WS_SIM; set WS_SIM)"
  exec "$WS_SIM" wise-sip -- "$SELF" "${stages[@]}"
fi
if [[ $wants_ipad -eq 1 && -z "${WS_SIM_UDID_IPAD:-}" ]]; then
  [[ -x "$WS_SIM" ]] || setup_error "ws-sim is not installed ($WS_SIM; set WS_SIM)"
  # shellcheck disable=SC2016  # $0 and the variables are for the inner shell
  exec env WS_SIM_UDID_IPHONE="$WS_SIM_UDID" "$WS_SIM" wise-sip-ipad -- \
    bash -c 'WS_SIM_UDID_IPAD=$WS_SIM_UDID WS_SIM_UDID=$WS_SIM_UDID_IPHONE exec "$0" "$@"' "$SELF" "${stages[@]}"
fi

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
