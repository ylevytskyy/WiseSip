#!/usr/bin/env bash
# Tests of scripts/lib/ios-device.sh and of the set-up checks of scripts/verify-ios-device.sh, with xcrun, xcodebuild and docker as
# stubs on PATH (no device, no PBX). The device list is a fixture with made-up identifiers: the same shape as
# "xcrun devicectl list devices --json-output", reduced to the fields the gate reads. The stubs write every command that could
# touch a phone (install, launch, xcodebuild, any docker call) to a log; the refusals must leave it empty.
# Usage: scripts/tests/ios-device.sh. Exit 0: all pass; 1: a test failed.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/bin"

# device <identifier> <udid> <productType> <tunnelState> [pairing=paired] [os=27.2.1] [developerMode=enabled, - = not reported]
# [reality=physical]: one entry of result.devices.
device() {
  local dm
  if [[ "${7:-enabled}" == - ]]; then dm=""; else dm=",\"developerModeStatus\":\"${7:-enabled}\""; fi
  printf '{"identifier":"%s","hardwareProperties":{"udid":"%s","productType":"%s","reality":"%s"},"connectionProperties":{"tunnelState":"%s","pairingState":"%s","transportType":"localNetwork"},"deviceProperties":{"name":"fake","osVersionNumber":"%s"%s}}' \
    "$1" "$2" "$3" "${8:-physical}" "$4" "${5:-paired}" "${6:-27.2.1}" "$dm"
}
dev() { device "AAAAAAAA-0000-4000-8000-00000000000$1" "FAKE-UDID-$1" "${@:2}"; }
list() { local IFS=,; printf '{"info":{"outcome":"success"},"result":{"devices":[%s]}}' "$*"; }
list "$(device AAAAAAAA-0000-4000-8000-000000000001 FAKE-UDID-1 iPhone12,3 connected)" \
  "$(device AAAAAAAA-0000-4000-8000-000000000002 FAKE-UDID-2 iPhone14,2 connected)" \
  "$(device AAAAAAAA-0000-4000-8000-000000000003 FAKE-UDID-3 iPhone12,3 unavailable)" \
  "$(device AAAAAAAA-0000-4000-8000-000000000004 FAKE-UDID-4 iPhone12,3 connected)" \
  "$(device AAAAAAAA-0000-4000-8000-000000000004 FAKE-UDID-5 iPhone12,3 connected)" \
  "$(dev 6 iPhone12,3 disconnected)" \
  "$(dev 7 iPhone12,3 connected unpaired)" \
  "$(dev 8 iPhone12,3 connected paired 27.2.1 disabled)" \
  "$(dev 9 iPhone12,3 connected paired 27.2.1 enabled virtual)" \
  "$(dev 10 iPhone12,3 connected paired 16.7.2)" \
  "$(dev 11 iPhone12,3 connected paired 17.0 -)" >"$WORK/list.json"

cat >"$WORK/bin/xcrun" <<'STUB'
#!/usr/bin/env bash
if [[ "$1 $2 $3" == "devicectl list devices" ]]; then
  echo "list" >>"$STUB_DIR/calls"
  cp "$STUB_DIR/list.json" "${@: -1}"   # --json-output <path> is the last argument
  exit 0
fi
if [[ "$1 $2 $3 $4" == "devicectl device info processes" ]]; then
  echo "xcrun $*" >>"$STUB_DIR/calls"
  cp "$STUB_DIR/procs.json" "${@: -1}"
  exit 0
fi
echo "xcrun $*" >>"$STUB_DIR/calls"
if [[ "$1 $2 $3 $4" == "devicectl device process launch" ]]; then
  case "${STUB_LAUNCH:-ok}" in
    ok) printf 'CONFERENCE 1 registered 1151\r\nCONFERENCE 1 registered 1152\r\n' ;;
    fail) printf 'CONFERENCE 1 registered 1151\r\nboom\r\n'; exit 1 ;;
    hang) printf 'CONFERENCE 1 registered 1151\r\n'; exec sleep 600 ;;
  esac
fi
STUB
cat >"$WORK/bin/xcodebuild" <<'STUB'
#!/usr/bin/env bash
echo "xcodebuild $*" >>"$STUB_DIR/calls"
STUB
cat >"$WORK/bin/docker" <<'STUB'
#!/usr/bin/env bash
echo "docker $*" >>"$STUB_DIR/calls"
[[ "$1" == inspect && "$*" == *Config.Env* ]] && echo "EXTERNAL_IP=${STUB_EXTERNAL_IP:-192.0.2.10}"
exit 0
STUB
chmod +x "$WORK/bin/"*
export STUB_DIR="$WORK" PATH="$WORK/bin:$PATH"

# shellcheck disable=SC1091  # sourced by path at run time
source "$ROOT_DIR/scripts/lib/ios-device.sh"

failed=0
check() { # <what> <want> <got>
  if [[ "$2" == "$3" ]]; then echo "ok   $1"; else echo "FAIL $1: want '$2', got '$3'"; failed=1; fi
}
touched() { grep -cE 'install|launch|xcodebuild' "$WORK/calls" 2>/dev/null || true; }

ID1=AAAAAAAA-0000-4000-8000-000000000001
gate() { # <env assignments...>: runs the gate with the given environment; its exit code in $code, output in $out
  : >"$WORK/calls"
  code=0
  out="$(env -i PATH="$PATH" STUB_DIR="$WORK" HOME="$HOME" "$@" "$ROOT_DIR/scripts/verify-ios-device.sh" ${GATE_ARG:+"$GATE_ARG"} 2>&1)" || code=$?
}
GOOD=(WISESIP_IOS_TEAM_ID=TEAM000000 WISESIP_PBX_HOST=192.0.2.10 WISESIP_IOS_ALLOW_PROVISIONING=1)
GATE_ARG=""

# Acceptance 1: the refusals exit 2 before anything is built, installed or launched.
gate "${GOOD[@]}"
check "WISESIP_IOS_DEVICE unset exits 2" "2" "$code"
check "  ... and touches nothing" "0" "$(touched)"
gate WISESIP_IOS_DEVICE=AAAAAAAA-0000-4000-8000-000000000002 "${GOOD[@]}"
check "another model exits 2" "2" "$code"
check "  ... naming the model" "yes" "$(grep -q 'iPhone14,2' <<<"$out" && echo yes || echo no)"
check "  ... and touches nothing" "0" "$(touched)"
gate WISESIP_IOS_DEVICE=AAAAAAAA-0000-4000-8000-000000000004 "${GOOD[@]}"
check "an id matching two listed devices exits 2" "2" "$code"
check "  ... and touches nothing" "0" "$(touched)"
gate WISESIP_IOS_DEVICE=AAAAAAAA-0000-4000-8000-000000000003 "${GOOD[@]}"
check "an unavailable iPhone 11 Pro exits 2" "2" "$code"
check "  ... and touches nothing" "0" "$(touched)"
# Usable or not, each with its own message (the real phone is paired, its tunnel disconnected: devicectl opens it on demand).
refused() { # <n> <message fragment>
  gate WISESIP_IOS_DEVICE=AAAAAAAA-0000-4000-8000-00000000000"$1" "${GOOD[@]}"
  check "device $1 is refused with exit 2 saying '$2'" "2 yes 0" "$code $(grep -q "$2" <<<"$out" && echo yes || echo no) $(touched)"
}
refused 7 "not paired"
refused 8 "Developer Mode is disabled"
refused 9 "not a physical device"
refused 10 "iOS 16.7.2"
refused 3 "unavailable"
refused 2 "iPhone14,2"
code=0; ios_device_require AAAAAAAA-0000-4000-8000-000000000006 2>/dev/null || code=$?
check "a paired iPhone 11 Pro with a disconnected tunnel is accepted" "0" "$code"
code=0; ios_device_require AAAAAAAA-0000-4000-8000-00000000000"11" 2>/dev/null || code=$?
check "a device whose list does not report Developer Mode is accepted" "0 yes" "$code $([[ "$IOS_DEVICE_INFO" == *not-reported* ]] && echo yes || echo no)"
check "the model cannot be changed from the environment" "iPhone12,3" "$(IOS_DEVICE_MODEL=iPhone14,2 bash -c 'source "$1"; echo "$IOS_DEVICE_MODEL"' _ "$ROOT_DIR/scripts/lib/ios-device.sh")"
gate IOS_DEVICE_MODEL=iPhone14,2 WISESIP_IOS_DEVICE=AAAAAAAA-0000-4000-8000-000000000002 "${GOOD[@]}"
check "  ... so the gate refuses another model even then" "2" "$code"

# The signed build needs an explicit opt-in: the signed build can create a certificate and profile in the Apple account.
gate WISESIP_IOS_DEVICE=AAAAAAAA-0000-4000-8000-000000000001 WISESIP_IOS_TEAM_ID=TEAM000000 WISESIP_PBX_HOST=192.0.2.10
check "without WISESIP_IOS_ALLOW_PROVISIONING=1 the gate exits 2 before the build" "2 yes 0" \
  "$code $(grep -q WISESIP_IOS_ALLOW_PROVISIONING <<<"$out" && echo yes || echo no) $(touched)"

# --probe: read-only, needs only the device, prints no name, UDID or serial.
GATE_ARG=--probe
gate WISESIP_IOS_DEVICE=AAAAAAAA-0000-4000-8000-000000000006
check "--probe on the real shape of the phone exits 0 with its facts" "0 PROBE model=iPhone12,3 ios=27.2.1 pairing=paired transport=localNetwork developer-mode=enabled" "$code $out"
check "  ... runs no build, install, launch or docker" "0 0" "$(touched) $(grep -c '^docker' "$WORK/calls" || true)"
check "  ... and prints no UDID" "no" "$(grep -q FAKE-UDID <<<"$out" && echo yes || echo no)"
gate WISESIP_IOS_DEVICE=AAAAAAAA-0000-4000-8000-000000000002
check "--probe on another model exits 2" "2" "$code"
gate
check "--probe without a device exits 2" "2" "$code"
GATE_ARG=--bogus
gate WISESIP_IOS_DEVICE=AAAAAAAA-0000-4000-8000-000000000006
check "an unknown argument exits 2" "2" "$code"
GATE_ARG=""
gate WISESIP_IOS_DEVICE=NOT-LISTED "${GOOD[@]}"
check "an id matching no device exits 2" "2" "$code"
gate WISESIP_IOS_DEVICE=$ID1 WISESIP_PBX_HOST=192.0.2.10
check "a missing team id exits 2" "2" "$code"
check "  ... and touches nothing" "0" "$(touched)"
gate WISESIP_IOS_DEVICE=$ID1 WISESIP_IOS_TEAM_ID=TEAM000000
check "a missing PBX host exits 2" "2" "$code"
REAL_LOGS="$ROOT_DIR/.logs/multi-account/ios-device"
mkdir -p "$REAL_LOGS"
touch "$REAL_LOGS/stub-test-marker.log"
gate WISESIP_IOS_DEVICE=$ID1 WISESIP_IOS_TEAM_ID=TEAM000000 WISESIP_PBX_HOST=192.0.2.99 WISESIP_IOS_ALLOW_PROVISIONING=1
check "a refused run keeps the logs of the last real one" "yes" "$([[ -e "$REAL_LOGS/stub-test-marker.log" ]] && echo yes || echo no)"
rm -f "$REAL_LOGS/stub-test-marker.log"
check "a PBX host that is not the container's EXTERNAL_IP exits 2" "2" "$code"
check "  ... and builds nothing" "0" "$(touched)"
check "  ... naming both addresses" "yes" "$(grep -q '192.0.2.99' <<<"$out" && grep -q '192.0.2.10' <<<"$out" && echo yes || echo no)"
check "the device is looked at before the PBX (no docker call on a refused device)" "0" \
  "$(gate WISESIP_IOS_DEVICE=NOT-LISTED "${GOOD[@]}"; grep -c '^docker' "$WORK/calls" || true)"

# ios_device_require.
code=0; ios_device_require "$ID1" 2>/dev/null || code=$?
check "ios_device_require accepts the connected iPhone 11 Pro by identifier" "0 FAKE-UDID-1" "$code $IOS_DEVICE_UDID"
IOS_DEVICE_UDID=""; code=0; ios_device_require FAKE-UDID-1 2>/dev/null || code=$?
check "  ... and by UDID" "0 FAKE-UDID-1" "$code $IOS_DEVICE_UDID"
code=0; ios_device_require "" 2>/dev/null || code=$?
check "an empty id returns 2" "2" "$code"
check "the message names no device name or serial" "no" "$(grep -q fake <<<"$(ios_device_require NOT-LISTED 2>&1)" && echo yes || echo no)"

# Commands built.
: >"$WORK/calls"
ios_device_build P.xcodeproj S /tmp/dd FAKE-UDID-1 TEAM000000
ios_device_install FAKE-UDID-1 /tmp/App.app
# A setting on the command line applies to every target, the Pods' resource bundles too: only the team and the signing style
# (the same for all) are given; the bundle id and the entitlements stay the app target's own.
check "xcodebuild targets the device with the team and sets no bundle id or entitlements for every target" \
  "xcodebuild build -project P.xcodeproj -scheme S -derivedDataPath /tmp/dd -destination platform=iOS,id=FAKE-UDID-1 -allowProvisioningUpdates DEVELOPMENT_TEAM=TEAM000000 CODE_SIGN_STYLE=Automatic -quiet" \
  "$(grep '^xcodebuild' "$WORK/calls")"
ios_device_build W.xcworkspace S /tmp/dd FAKE-UDID-1 TEAM000000 Release
check "a workspace is built with -workspace and the given configuration" \
  "xcodebuild build -workspace W.xcworkspace -scheme S -configuration Release -derivedDataPath /tmp/dd -destination platform=iOS,id=FAKE-UDID-1 -allowProvisioningUpdates DEVELOPMENT_TEAM=TEAM000000 CODE_SIGN_STYLE=Automatic -quiet" \
  "$(grep '^xcodebuild' "$WORK/calls" | tail -n 1)"
check "install names the device" "xcrun devicectl device install app --device FAKE-UDID-1 /tmp/App.app" "$(grep '^xcrun' "$WORK/calls")"

# The app is ended by its process id, found by its bundle directory (the app ends nothing itself): only that app, never another.
cat >"$WORK/procs.json" <<'JSON'
{"result": {"runningProcesses": [
 {"executable": "file:///private/var/containers/Bundle/Application/AAAA/Other.app/Other", "processIdentifier": 111},
 {"executable": "file:///private/var/containers/Bundle/Application/CCCC/NotWiseSipSample.app/NotWiseSipSample", "processIdentifier": 333},
 {"executable": "file:///private/var/containers/Bundle/Application/BBBB/WiseSipSample.app/WiseSipSample", "processIdentifier": 4242},
 {"processIdentifier": 1}
]}}
JSON
: >"$WORK/calls"
ios_device_terminate FAKE-UDID-1 WiseSipSample
check "terminate ends the process of the named app only, by its id" "xcrun devicectl device process terminate --device FAKE-UDID-1 --pid 4242" \
  "$(grep 'process terminate' "$WORK/calls")"
check "  ... and exactly one process" "1" "$(grep -c 'process terminate' "$WORK/calls")"
: >"$WORK/calls"
ios_device_terminate FAKE-UDID-1 NoSuchApp
check "terminate of an app that is not running ends nothing and returns 0" "0 0" "$? $(grep -c 'process terminate' "$WORK/calls" || true)"

# At exit the automation build is ended and removed from the phone, but only once the gate has installed it.
: >"$WORK/calls"
ios_device_cleanup 0 FAKE-UDID-1 WiseSipSample org.example.app
check "cleanup before the install touches the phone not at all" "0" "$(grep -c '^xcrun' "$WORK/calls" || true)"
: >"$WORK/calls"
ios_device_cleanup 1 FAKE-UDID-1 WiseSipSample org.example.app
check "cleanup after the install ends the app, then uninstalls it from that device only" \
  "xcrun devicectl device process terminate --device FAKE-UDID-1 --pid 4242|xcrun devicectl device uninstall app --device FAKE-UDID-1 org.example.app" \
  "$(grep -E 'process terminate|uninstall' "$WORK/calls" | paste -sd'|' -)"

# With WISESIP_IOS_KEEP_APP=1 the app is ended and stays: a free team's developer trust and the Local Network permission go with the last app.
: >"$WORK/calls"
WISESIP_IOS_KEEP_APP=1 ios_device_cleanup 1 FAKE-UDID-1 WiseSipSample org.example.app
check "cleanup with WISESIP_IOS_KEEP_APP=1 ends the app and uninstalls nothing" \
  "xcrun devicectl device process terminate --device FAKE-UDID-1 --pid 4242" \
  "$(grep -E 'process terminate|uninstall' "$WORK/calls" | paste -sd'|' -)"

# The console: devicectl is its own process with its own status; the copy drains before the files are read.
alive() { kill -0 "$1" 2>/dev/null && echo yes || echo no; }
console() { # <ok|fail|hang>: starts the console in a fresh log dir
  CD="$(mktemp -d "$WORK/console.XXXXXX")"; : >"$WORK/calls"
  STUB_LAUNCH="$1" ios_device_console_start "$CD" FAKE-UDID-1 org.example.app -accounts a:b -tone-hz 1000
}
console ok
code=0; ios_device_console_wait 10 || code=$?
check "devicectl gets the app's options after --" \
  "xcrun devicectl device process launch --device FAKE-UDID-1 --console --terminate-existing --environment-variables {\"OS_ACTIVITY_DT_MODE\":\"enable\"} org.example.app -- -accounts a:b -tone-hz 1000" \
  "$(grep 'process launch' "$WORK/calls")"
check "a launch that exits 0 returns 0, with both lines stamped and no CR in app.out" "0 2 0" \
  "$code $(grep -c '^CONFERENCE [0-9]* registered' "$CD/app.out") $(grep -c $'\r' "$CD/app.out" || true)"
ios_device_console_stop
console fail
pid=$IOS_DEVICE_LAUNCH_PID
code=0; ios_device_console_wait 10 || code=$?
check "a launch that exits 1 after printing returns 1 with its status" "1 1" "$code $IOS_DEVICE_LAUNCH_RC"
check "  ... and every line it printed has reached app.out and app.raw" "yes yes" \
  "$(grep -q boom "$CD/app.out" && echo yes || echo no) $(grep -q boom "$CD/app.raw" && echo yes || echo no)"
ios_device_console_stop
console hang
pid=$IOS_DEVICE_LAUNCH_PID; spid=$IOS_DEVICE_STAMP_PID
check "the launch PID is a live process of its own, not the copy's" "yes no" "$(alive "$pid") $([[ "$pid" == "$spid" ]] && echo yes || echo no)"
code=0; ios_device_console_wait 1 || code=$?
check "a launch that never ends is given up on after the timeout (124) and killed" "124 no" "$code $(alive "$pid")"
check "  ... the copy has ended too" "no" "$(alive "$spid")"
ios_device_console_stop
console hang
pid=$IOS_DEVICE_LAUNCH_PID; spid=$IOS_DEVICE_STAMP_PID; fifo="$IOS_DEVICE_FIFO"
ios_device_console_stop
check "stop ends devicectl and the copy of a launch still running, and removes the FIFO" "no no no" \
  "$(alive "$pid") $(alive "$spid") $([[ -e "$fifo" ]] && echo yes || echo no)"

# The Mac's clock stamps the app's lines.
now_ms=$(( $(date +%s) * 1000 ))
stamped="$(printf 'CONFERENCE 1 registered 1151\r\nEXPO_STATE x\r\n' | ios_device_stamp)"
stamp_ms="$(awk 'NR == 1 { print $2 }' <<<"$stamped")"
check "a CONFERENCE line gets the Mac's time and loses its CR" "registered 1151" "$(awk 'NR == 1 { print $3, $4 }' <<<"$stamped")"
check "  ... the time is the Mac's and no CR is left" "1 0" "$(( stamp_ms - now_ms < 5000 && now_ms - stamp_ms < 5000 )) $(grep -c $'\r' <<<"$stamped" || true)"
check "other lines pass unchanged" "EXPO_STATE x" "$(sed -n 2p <<<"$stamped")"

# The console of the Expo sample puts a prefix before the line; it is cut off, the Mac's time stays.
stamped="$(printf '2026-12-14 10:55:10.609542+0200 WiseSipSample[29597:8556300] [javascript] CONFERENCE 1 registered 1152\r\n WARN  something else CONFERENCE-less\r\nEXPO_SCRIPT done\r\n' | ios_device_stamp)"
check "a prefixed CONFERENCE line is stamped and the prefix is cut off" "yes" \
  "$(grep -qE '^CONFERENCE [0-9]{13} registered 1152$' <<<"$(sed -n 1p <<<"$stamped")" && echo yes || echo no)"
check "  ... other lines (also with a prefix) pass unchanged but for the CR" " WARN  something else CONFERENCE-less|EXPO_SCRIPT done" "$(sed -n 2p <<<"$stamped")|$(sed -n 3p <<<"$stamped")"

# FAIL contacts text.
msg="$(ios_device_contacts_fail "$(printf ' Contact:  1151/sip:1151@192.0.2.50:5060  abc Avail\n')")"
check "FAIL contacts names the four causes and the contact addresses" "yes yes yes yes yes" \
  "$(grep -qi 'Wi-Fi' <<<"$msg" && echo yes || echo no) $(grep -qi 'firewall' <<<"$msg" && echo yes || echo no) $(grep -qi 'Local Network' <<<"$msg" && echo yes || echo no) $(grep -q 'WISESIP_PBX_HOST' <<<"$msg" && echo yes || echo no) $(grep -q '192.0.2.50' <<<"$msg" && echo yes || echo no)"

exit "$failed"
