#!/usr/bin/env bash
# Acceptance gate for several accounts on the iPhone 11 Pro (a physical device; run it with its owner present).
# Usage: WISESIP_IOS_DEVICE=<CoreDevice id or UDID> WISESIP_IOS_TEAM_ID=<team> WISESIP_PBX_HOST=<the Mac's LAN IP> \
#          WISESIP_IOS_ALLOW_PROVISIONING=1 scripts/verify-ios-device.sh
#        WISESIP_IOS_DEVICE=<id> scripts/verify-ios-device.sh --probe
# --probe: the read-only device check only (needs just WISESIP_IOS_DEVICE): prints the model, iOS version, pairing, transport and
# Developer Mode (no name, UDID or serial) and exits 0, or 2 with the reason. It builds, installs and launches nothing.
# WARNING: the signed build uses xcodebuild -allowProvisioningUpdates with the team's Automatic signing. Xcode may then create a
# development certificate and a provisioning profile in the user's Apple developer account, and put the certificate's key in the
# user's keychain. That is why it runs only with WISESIP_IOS_ALLOW_PROVISIONING=1 (exit 2 before the build otherwise).
# Environment: WISESIP_IOS_DEVICE (required; the iPhone12,3 row of "xcrun devicectl list devices", connected, matched exactly once;
# no other device is ever used), WISESIP_IOS_TEAM_ID (required), WISESIP_PBX_HOST (required; must equal the PBX container's
# EXTERNAL_IP), MA_CALLER_SECONDS (default 40), WISESIP_IOS_KEEP_APP (1: leave the app on the phone at exit; default: uninstall).
# The bundle id is the sample's own (ios.bundleIdentifier in its app.json).
# First run on a phone: use WISESIP_IOS_KEEP_APP=1, since the first launches fail until a person allows three things, and removing
# the app takes the trust away again: Settings > General > VPN & Device Management (trust the developer; a free team), Settings >
# Privacy & Security > Local Network (WiseSip Sample on), and the microphone prompt. Uninstall the app when you are done.
# The Expo sample (platforms/expo/wise_sip_demo; accounts 1151 and 1152, no synthetic media: the phone's real audio path, with the
# microphone replaced by a 1000 Hz tone through the launch option tone-hz) is built signed for the device as a Release build that
# embeds its JavaScript (EXPO_PUBLIC_WISESIP_AUTOMATION=1, no Metro), installed and launched with its console in this process;
# the launch options are the "-name value" arguments the sample reads. Its launch script (the one of
# scripts/verify-ios-multi-account.sh) merges, splits and hangs up, and the app prints EXPO_SCRIPT done at its end (the app does
# not exit; this script ends it). 1153 (tone 600) and 1154 (tone 800) call 1151 and 1152 as scripts/verify-ios-multi-account.sh
# does; ma_judge (scripts/lib/multi-account-judge.sh) judges the recordings against the app's CONFERENCE lines, which are stamped
# with the Mac's clock as they arrive (the phone's clock differs; the phone's own times stay in app.raw). The phone beeps 600 and
# 800 Hz from its speaker.
# Passed on the iPhone 11 Pro (iOS 27.2.1) on 2026-12-14 with WISESIP_IOS_KEEP_APP=1; see C37 in specs/platform-sdks/debt.md.
# Prints "MULTI-ACCOUNT PASS|FAIL <check>": contacts, held-and-private, merged, split.
# Exit 0: all passed (--probe: the device is usable). 1: a check failed. 2: setup error (variable missing, device refused, PBX host differs from EXTERNAL_IP, no
# Docker, PBX not healthy, an account missing, channels left, build or install failed). All of these are checked before the
# build; the device is checked before the PBX. Nothing is installed or launched on a device that ios_device_require refused.
# Raw output goes to .logs/multi-account/ios-device/. At exit the app is ended and uninstalled from the phone (once installed), and
# only the channels and contacts of 1151 to 1154 are removed.
# shellcheck disable=SC2329  # cleanup is called by the EXIT trap
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

# shellcheck disable=SC1091  # sourced by path at run time
source scripts/lib/ios-device.sh
# shellcheck disable=SC1091
source scripts/lib/pbx-channels.sh
# shellcheck disable=SC1091
source scripts/lib/pbx-ports.sh
# shellcheck disable=SC1091
source scripts/lib/multi-account-judge.sh

# The device comes first: nothing is built or started before it is known to be the one phone.
case "${1:-}" in
  --probe)
    [[ -n "${WISESIP_IOS_DEVICE:-}" ]] || setup_error "WISESIP_IOS_DEVICE is not set (the iPhone12,3 row of: xcrun devicectl list devices)"
    ios_device_require "$WISESIP_IOS_DEVICE" || exit 2
    echo "PROBE $IOS_DEVICE_INFO"
    exit 0 ;;
  "") ;;
  *) setup_error "unknown argument '$1' (only --probe)" ;;
esac
[[ -n "${WISESIP_IOS_DEVICE:-}" ]] || setup_error "WISESIP_IOS_DEVICE is not set (the iPhone12,3 row of: xcrun devicectl list devices)"
[[ -n "${WISESIP_IOS_TEAM_ID:-}" ]] || setup_error "WISESIP_IOS_TEAM_ID is not set"
[[ -n "${WISESIP_PBX_HOST:-}" ]] || setup_error "WISESIP_PBX_HOST is not set (the Mac LAN IP given to scripts/run-pbx.sh)"
ios_device_require "$WISESIP_IOS_DEVICE" || exit 2
UDID="$IOS_DEVICE_UDID"
[[ "${WISESIP_IOS_ALLOW_PROVISIONING:-}" == 1 ]] \
  || setup_error "the signed build runs xcodebuild -allowProvisioningUpdates, which may create a development certificate and profile in your Apple account and a key in your keychain; set WISESIP_IOS_ALLOW_PROVISIONING=1 to allow it"

PBX_CONTAINER=wisesip-asterisk
PBX_HOST="$WISESIP_PBX_HOST"
PBX_PORT=5070
BIN=target/release/wisesip
export MA_BIN="$BIN"
LOG_DIR=".logs/multi-account/ios-device"
ACCOUNTS="1151 1152 1153 1154"
BUNDLE_ID=org.wisesip.sample.expo # ios.bundleIdentifier of platforms/expo/wise_sip_demo/app.json
SAMPLE_DIR="platforms/expo/wise_sip_demo"
APP_NAME=WiseSipSample
DERIVED="$ROOT_DIR/platforms/swift/.build/ios-device"
# The launch script of scripts/verify-ios-multi-account.sh: both calls, merge, split 1152, hang up.
LAUNCH_SCRIPT="wait-calls=2,wait=4,merge,wait=4,split=1152,wait=4,hang-up=1151,hang-up=1152"
PIDS=()
failed=0
STARTED=0
INSTALLED=0 # 1 from the install attempt on: an install that fails halfway may still leave the build on the phone
CALLER_SECONDS="${MA_CALLER_SECONDS:-40}"

# Remove what 1151 to 1154 hold in the registrar, so a contact a killed client left cannot make the contacts check pass.
pbx_drop_contacts() {
  local key
  for key in $(docker exec "$PBX_CONTAINER" asterisk -rx 'database show registrar' 2>/dev/null \
    | sed -n 's#^/registrar/contact/\(115[1-4];@[0-9a-f]*\):.*#\1#p'); do
    docker exec "$PBX_CONTAINER" asterisk -rx "database del registrar/contact $key" >/dev/null 2>&1 || true
  done
}

# Ask the PBX to hang up the channels of 1151 to 1154 only (another endpoint's call is not ours), and wait up to 30 s.
pbx_hang_up_ours() {
  local deadline=$((SECONDS + 30)) name names left
  names="$(docker exec "$PBX_CONTAINER" asterisk -rx 'core show channels concise' 2>/dev/null | cut -d'!' -f1 \
    | grep -E '^PJSIP/115[1-4]-' || true)"
  for name in $names; do
    docker exec "$PBX_CONTAINER" asterisk -rx "channel request hangup $name" >/dev/null 2>&1 &
  done
  while (( SECONDS < deadline )); do
    left="$(docker exec "$PBX_CONTAINER" asterisk -rx 'core show channels concise' 2>/dev/null | cut -d'!' -f1 \
      | grep -cE '^PJSIP/115[1-4]-' || true)"
    [[ "${left:-0}" == 0 ]] && break
    sleep 1
  done
}


cleanup() {
  local pid
  # The app does not exit by itself: end it and remove the automation build from the phone, then devicectl and the copy of its console.
  ios_device_cleanup "$INSTALLED" "$UDID" "$APP_NAME" "$BUNDLE_ID"
  ios_device_console_stop
  for pid in ${PIDS[@]+"${PIDS[@]}"}; do
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  PIDS=()
  (( STARTED )) || return 0
  pbx_drop_contacts
  pbx_hang_up_ours >/dev/null 2>&1 || true
}
trap cleanup EXIT

pass() { echo "MULTI-ACCOUNT PASS $1"; }
fail() {
  echo "MULTI-ACCOUNT FAIL $1: $2"
  failed=1
}

pbx_contacts() {
  docker exec "$PBX_CONTAINER" asterisk -rx 'pjsip show contacts' 2>&1 || true
}

check_pbx() {
  local health acct endpoint waited=0
  command -v docker >/dev/null 2>&1 || setup_error "docker is not installed"
  docker info >/dev/null 2>&1 || setup_error "Docker is not running"
  health="$(docker inspect --format '{{.State.Health.Status}}' "$PBX_CONTAINER" 2>/dev/null)" \
    || setup_error "container $PBX_CONTAINER does not exist (run scripts/run-pbx.sh)"
  [[ "$health" == healthy ]] || setup_error "container $PBX_CONTAINER is $health, not healthy"
  for acct in $ACCOUNTS; do
    endpoint="$(docker exec "$PBX_CONTAINER" asterisk -rx "pjsip show endpoint $acct" 2>&1 || true)"
    grep -qE "Endpoint: +$acct( |/)" <<<"$endpoint" \
      || setup_error "the PBX has no account $acct (its container is older than docker/asterisk/config/pjsip.conf; recreate it: docker compose down && scripts/run-pbx.sh)"
  done
  # A call that has just ended leaves its channel for a moment: give the PBX 15 s.
  while ! pbx_require_no_channels "$PBX_CONTAINER" 2>"$LOG_DIR/channels.err"; do
    (( waited >= 15 )) && setup_error "$(cat "$LOG_DIR/channels.err")"
    sleep 1
    waited=$((waited + 1))
  done
  local published listing missing
  published="$(docker port "$PBX_CONTAINER" | published_udp_ports)"
  [[ -n "$published" ]] || setup_error "$PBX_CONTAINER publishes no UDP port (start it: scripts/run-pbx.sh)"
  listing="$(lsof -nP -iUDP 2>/dev/null)" || setup_error "cannot list the Mac's UDP sockets (lsof -nP -iUDP failed)"
  missing="$(missing_ports "$published" <<<"$listing")" || setup_error "cannot compare the PBX's published ports with the Mac's sockets"
  [[ -z "$missing" ]] \
    || setup_error "Docker Desktop has no listener on the Mac for the PBX's published UDP ports $missing, so media sent there is lost; recreate the PBX: docker compose down && scripts/run-pbx.sh"
  pbx_drop_contacts
}

# wait_for <file> <regex> <tenths of a second> [pid]: 0 when a line of the file matches; 1 on timeout or when pid has exited.
wait_for() {
  local ticks=0
  until grep -aqE "$2" "$1" 2>/dev/null; do
    if [[ -n "${4:-}" ]] && ! kill -0 "$4" 2>/dev/null; then return 1; fi
    (( ticks >= $3 )) && return 1
    sleep 0.1
    ticks=$((ticks + 1))
  done
}

# wait_exit <pid> <seconds>: 0 when the process has ended; else it is killed and 1.
wait_exit() {
  local ticks=0
  while kill -0 "$1" 2>/dev/null; do
    if (( ticks >= $2 * 10 )); then
      kill -9 "$1" 2>/dev/null || true
      wait "$1" 2>/dev/null || true
      return 1
    fi
    sleep 0.1
    ticks=$((ticks + 1))
  done
  wait "$1" 2>/dev/null || true
}


[[ "$CALLER_SECONDS" =~ ^[0-9]+$ ]] || setup_error "MA_CALLER_SECONDS is not a number: $CALLER_SECONDS"
ios_device_pbx_matches "$PBX_HOST" "$PBX_CONTAINER" || exit 2
mkdir -p "$LOG_DIR"
rm -f "$LOG_DIR"/*.out "$LOG_DIR"/*.raw "$LOG_DIR"/*.wav "$LOG_DIR"/*.err "$LOG_DIR"/*.log
check_pbx
cargo build --quiet --release -p wisesip-cli --bin wisesip >"$LOG_DIR/build.log" 2>&1 \
  || setup_error "cargo build --release failed: $(tail -n 1 "$LOG_DIR/build.log")"
scripts/build-apple-xcframework.sh >"$LOG_DIR/xcframework.log" 2>&1 \
  || setup_error "scripts/build-apple-xcframework.sh failed: $(tail -n 1 "$LOG_DIR/xcframework.log") (log: $LOG_DIR/xcframework.log)"
# The native project is generated (git-ignored): make it when it is missing. The Release build runs the JavaScript bundling step,
# which reads EXPO_PUBLIC_WISESIP_AUTOMATION from this environment: only such a build honours the launch arguments.
if [[ ! -d "$SAMPLE_DIR/ios/$APP_NAME.xcworkspace" ]]; then
  (cd "$SAMPLE_DIR" && CI=1 npx expo prebuild --platform ios) >"$LOG_DIR/prebuild.log" 2>&1 \
    || setup_error "expo prebuild failed: $(tail -n 1 "$LOG_DIR/prebuild.log") (log: $LOG_DIR/prebuild.log)"
fi
EXPO_PUBLIC_WISESIP_AUTOMATION=1 ios_device_build "$SAMPLE_DIR/ios/$APP_NAME.xcworkspace" "$APP_NAME" "$DERIVED" "$UDID" \
  "$WISESIP_IOS_TEAM_ID" Release >"$LOG_DIR/xcodebuild.log" 2>&1 \
  || setup_error "the signed device build failed: $(grep -m1 -E 'error:' "$LOG_DIR/xcodebuild.log" || tail -n 1 "$LOG_DIR/xcodebuild.log") (log: $LOG_DIR/xcodebuild.log)"
INSTALLED=1
ios_device_install "$UDID" "$DERIVED/Build/Products/Release-iphoneos/$APP_NAME.app" >"$LOG_DIR/install.log" 2>&1 \
  || setup_error "installing on the device failed: $(tail -n 1 "$LOG_DIR/install.log") (log: $LOG_DIR/install.log; is the phone unlocked and the developer profile trusted?)"

STARTED=1
# devicectl is its own process (APP: its PID and exit status). app.raw is the console as the app wrote it; app.out has each
# CONFERENCE line stamped with the Mac's time.
ios_device_console_start "$LOG_DIR" "$UDID" "$BUNDLE_ID" -accounts "1151:test1151,1152:test1152" -server "$PBX_HOST" \
  -port "$PBX_PORT" -transport udp -tone-hz 1000 -auto-register 1 -auto-answer 1 -script "$LAUNCH_SCRIPT" \
  || setup_error "cannot start the console of the app"
APP="$IOS_DEVICE_LAUNCH_PID"
# The console may put a prefix before the line ("<time> WiseSipSample[<pid>:<tid>] [javascript] "); ios_device_stamp cuts it, and so does this.
conf_lines() { grep -a 'CONFERENCE ' "$LOG_DIR/app.out" 2>/dev/null | tr -d '\r' | sed 's/^.*\(CONFERENCE \)/\1/' >"$LOG_DIR/conference.out" || true; }
wait_conf() { # <regex> <tenths of a second> [pid]
  local ticks=0
  while :; do
    conf_lines
    grep -qE "$1" "$LOG_DIR/conference.out" && return 0
    if [[ -n "${3:-}" ]] && ! kill -0 "$3" 2>/dev/null; then conf_lines; grep -qE "$1" "$LOG_DIR/conference.out"; return; fi
    (( ticks >= $2 )) && return 1
    sleep 0.2
    ticks=$((ticks + 2))
  done
}

# Done-check 1: both accounts report registered within 40 s of the launch and the PBX lists their contacts.
if wait_conf 'registered 1151' 400 "$APP" && wait_conf 'registered 1152' 100 "$APP"; then
  contacts="$(pbx_contacts)"
  if grep -qE 'Contact: +1151/' <<<"$contacts" && grep -qE 'Contact: +1152/' <<<"$contacts"; then
    pass contacts
  else
    fail contacts "pjsip show contacts does not list both 1151 and 1152: $(grep -E 'Contact:' <<<"$contacts" | tr -s ' ' | tr '\n' ';')"
  fi
else
  if ! kill -0 "$APP" 2>/dev/null; then
    ios_device_console_wait 1 || true
    fail contacts "devicectl ended with status $IOS_DEVICE_LAUNCH_RC before the app registered: $(tail -n 1 "$LOG_DIR/app.raw" 2>/dev/null | tr -d '\r')"
    for check in held-and-private merged split; do fail "$check" "not run: the launch failed"; done
    exit 1
  fi
  fail contacts "$(ios_device_contacts_fail "$(pbx_contacts)")"
  for check in held-and-private merged split; do fail "$check" "not run: the accounts did not register"; done
  exit 1
fi

LAST_PID=""
start_call() { # <caller> <target> <hz>
  "$BIN" call "$2" --user "$1" --password "test$1" --domain "$PBX_HOST" --port "$PBX_PORT" --duration "$CALLER_SECONDS" \
    --audio-source "tone:$3" --audio-sink "file:$LOG_DIR/$1.wav" >"$LOG_DIR/$1.out" 2>&1 &
  LAST_PID=$!
  PIDS+=("$LAST_PID")
}
not_run=""
start_call 1153 1151 600
C1=$LAST_PID
if wait_for "$LOG_DIR/1153.out" '^CALL [0-9]+ answered' 150 "$C1" && wait_conf 'call 1151 active' 50 "$APP"; then
  sleep 2.5 # a private phase of 1153 long enough to be checked before 1152's call starts
  start_call 1154 1152 800
  C2=$LAST_PID
  wait_for "$LOG_DIR/1154.out" '^CALL [0-9]+ answered' 150 "$C2" \
    && wait_conf 'call 1152 active' 50 "$APP" \
    || not_run="1154's call to 1152 was not answered: $(tail -n 1 "$LOG_DIR/1154.out")"
else
  not_run="1153's call to 1151 was not answered: $(tail -n 1 "$LOG_DIR/1153.out")"
fi

if [[ -z "$not_run" ]]; then
  # The script's hang-up is at 12 s of the calls; "EXPO_SCRIPT done" follows it. devicectl ending first means the app died.
  if ! wait_for "$LOG_DIR/app.out" 'EXPO_SCRIPT done' 600 "$APP"; then
    if kill -0 "$APP" 2>/dev/null; then
      not_run="the app did not print EXPO_SCRIPT done within 60 s of the calls being answered (does a Release build's console.log reach devicectl?): $(tail -n 1 "$LOG_DIR/app.out")"
    else
      ios_device_console_wait 1 || true
      not_run="devicectl exited $IOS_DEVICE_LAUNCH_RC before EXPO_SCRIPT done: $(tail -n 1 "$LOG_DIR/app.out")"
    fi
  fi
  # End the app, give devicectl 10 s to follow it, and drain the console before the lines are read.
  ios_device_terminate "$UDID" "$APP_NAME"
  ios_device_console_wait 10 || true
fi
if [[ -z "$not_run" ]]; then
  wait_exit "$C1" 10 || not_run="1153's call was still running 10 s after the hang-up"
fi
if [[ -z "$not_run" ]]; then
  wait_exit "$C2" 10 || not_run="1154's call was still running 10 s after the hang-up"
fi
conf_lines

if [[ -n "$not_run" ]]; then
  for check in held-and-private merged split; do fail "$check" "not run: $not_run"; done
  exit 1
fi
# EXPO_SCRIPT done was waited for above.

# Done-checks 2 to 4 (held-and-private, merged, split) are judged from the app's lines and the far ends' recordings.
ma_judge "$LOG_DIR/conference.out" "$LOG_DIR" 1151 1152 1153 1154 || failed=1

exit "$failed"
