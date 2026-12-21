#!/usr/bin/env bash
# Helpers of scripts/verify-ios-device.sh (sourced). A physical iPhone is touched only through these functions, and only once
# ios_device_require has accepted the device: it must be the one iPhone 11 Pro (productType iPhone12,3), connected, matched
# by exactly one entry of "xcrun devicectl list devices". It never picks a device; the caller names it.
# Nothing here reads a keychain, changes a signing setting of Xcode or stores an identifier: the team id and the device id come
# from the environment of the caller and appear only in the commands that need them.

# This gate is for the iPhone 11 Pro only: the model is fixed here, never read from the environment.
IOS_DEVICE_MODEL=iPhone12,3
export IOS_DEVICE_UDID=""
export IOS_DEVICE_INFO=""

# ios_device_require <id>: <id> is a CoreDevice identifier or a UDID. Returns 0 and sets IOS_DEVICE_UDID and IOS_DEVICE_INFO
# (model, iOS, pairing, transport, developer mode; no name, UDID or serial) when exactly one listed device has that identifier or
# UDID and it is usable: productType $IOS_DEVICE_MODEL (checked first), reality physical, paired, tunnelState not unavailable
# (a disconnected tunnel is opened by devicectl on demand), developer mode enabled when the list reports it, iOS 17 or later.
# Else prints why on stderr (never a name or serial) and returns 2.
ios_device_require() {
  local id="${1:-}" json out
  [[ -n "$id" ]] || { echo "SETUP ERROR: no device given (WISESIP_IOS_DEVICE)" >&2; return 2; }
  json="$(mktemp)" || return 2
  if ! xcrun devicectl list devices --json-output "$json" >/dev/null 2>&1; then
    rm -f "$json"
    echo "SETUP ERROR: xcrun devicectl list devices failed" >&2
    return 2
  fi
  out="$(/usr/bin/python3 -I -c '
import json, sys
want, model = sys.argv[2], sys.argv[3]
try:
    devices = json.load(open(sys.argv[1]))["result"]["devices"]
except Exception as e:
    print("ERR cannot read the device list: %s" % type(e).__name__)
    sys.exit(0)
hits = [d for d in devices if want in (d.get("identifier"), d.get("hardwareProperties", {}).get("udid"))]
if not hits:
    print("ERR the device id matches no listed device (xcrun devicectl list devices)")
elif len(hits) > 1:
    print("ERR the device id matches %d listed devices; give one that is unique" % len(hits))
else:
    d = hits[0]
    hw, conn, props = d.get("hardwareProperties", {}), d.get("connectionProperties", {}), d.get("deviceProperties", {})
    ptype, reality = hw.get("productType"), hw.get("reality")
    pairing, tunnel, transport = conn.get("pairingState"), conn.get("tunnelState"), conn.get("transportType")
    os_version, devmode = props.get("osVersionNumber"), props.get("developerModeStatus")
    try:
        os_major = int(str(os_version).split(".")[0])
    except ValueError:
        os_major = 0
    if ptype != model:
        print("ERR the device is a %s, not the %s this gate is for" % (ptype, model))
    elif reality != "physical":
        print("ERR the device is not a physical device (reality %s)" % reality)
    elif pairing != "paired":
        print("ERR the device is not paired (pairing %s): connect the cable, unlock it and tap Trust" % pairing)
    elif tunnel == "unavailable":
        print("ERR the device is unavailable to devicectl: connect it by cable or put it on the Mac network, and unlock it")
    elif devmode is not None and devmode != "enabled":
        print("ERR Developer Mode is %s on the device: enable it in Settings > Privacy & Security > Developer Mode" % devmode)
    elif os_major < 17:
        print("ERR the device runs iOS %s; the sample needs iOS 17 or later" % os_version)
    else:
        print("OK %s|model=%s ios=%s pairing=%s transport=%s developer-mode=%s" % (
            hw["udid"], ptype, os_version, pairing, transport, devmode if devmode is not None else "not-reported"))
' "$json" "$id" "$IOS_DEVICE_MODEL")"
  rm -f "$json"
  case "$out" in
    "OK "*)
      out="${out#OK }"
      export IOS_DEVICE_UDID="${out%%|*}"
      export IOS_DEVICE_INFO="${out#*|}"
      return 0 ;;
    "ERR "*) echo "SETUP ERROR: ${out#ERR }" >&2; return 2 ;;
    *) echo "SETUP ERROR: cannot read the device list" >&2; return 2 ;;
  esac
}

# ios_device_pbx_matches <host> <container>: 0 when the PBX container's EXTERNAL_IP equals <host> (the Mac's LAN address the
# phone is given); else prints both on stderr and returns 1.
ios_device_pbx_matches() {
  local host="$1" container="$2" ext
  ext="$(docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' "$container" 2>/dev/null | sed -n 's/^EXTERNAL_IP=//p')"
  [[ "$ext" == "$host" ]] && return 0
  echo "SETUP ERROR: WISESIP_PBX_HOST is '$host' but $container has EXTERNAL_IP '${ext:-unset}'; recreate the PBX on that network (scripts/run-pbx.sh)" >&2
  return 1
}

# ios_device_build <project or workspace> <scheme> <derived-data dir> <udid> <team id> [configuration]: a signed build for that
# device. A path ending in .xcworkspace is built with -workspace, any other with -project; no configuration: the scheme's.
# Automatic signing with the caller's team. A setting given here applies to every target of the build, the CocoaPods targets and
# their resource bundles included, so only the team and the signing style (the same for all of them) are given: the bundle id and
# the entitlements are the app target's own (for the Expo sample: ios.bundleIdentifier of app.json, and an empty entitlements file).
ios_device_build() {
  local kind=-project config=()
  [[ "$1" == *.xcworkspace ]] && kind=-workspace
  [[ -z "${6:-}" ]] || config=(-configuration "$6")
  xcodebuild build "$kind" "$1" -scheme "$2" ${config[@]+"${config[@]}"} -derivedDataPath "$3" -destination "platform=iOS,id=$4" \
    -allowProvisioningUpdates DEVELOPMENT_TEAM="$5" CODE_SIGN_STYLE=Automatic -quiet
}

# ios_device_install <udid> <.app>
ios_device_install() { xcrun devicectl device install app --device "$1" "$2"; }

# ios_device_terminate <udid> <app name>: ends the running process of <app name>.app on the device (best effort; always returns 0).
# The process is found in "devicectl device info processes" by its executable path (.../<app name>.app/...), so no other app is
# touched. INFER: the JSON has result.runningProcesses[] with executable and processIdentifier.
ios_device_terminate() {
  local json pid
  json="$(mktemp)" || return 0
  if xcrun devicectl device info processes --device "$1" --json-output "$json" >/dev/null 2>&1; then
    pid="$(/usr/bin/python3 -I -c '
import json, sys
try:
    procs = json.load(open(sys.argv[1]))["result"]["runningProcesses"]
except Exception:
    sys.exit(0)
for p in procs:
    if "/%s.app/" % sys.argv[2] in str(p.get("executable", "")) and isinstance(p.get("processIdentifier"), int):
        print(p["processIdentifier"])
        break
' "$json" "$2")"
    [[ -z "$pid" ]] || xcrun devicectl device process terminate --device "$1" --pid "$pid" >/dev/null 2>&1 || true
  fi
  rm -f "$json"
  return 0
}

# ios_device_uninstall <udid> <bundle id>: removes the app from the device (best effort; always returns 0).
ios_device_uninstall() { xcrun devicectl device uninstall app --device "$1" "$2" >/dev/null 2>&1 || true; }

# ios_device_cleanup <installed: 0|1> <udid> <app name> <bundle id>: at the gate's exit, once it has installed its build (1), ends
# the app and removes it from that device: the automation build obeys wisesip:// links and launch arguments (accounts, passwords,
# auto-answer) and must not stay on the phone. With 0 it touches the device not at all. With
# WISESIP_IOS_KEEP_APP=1 (exactly 1) the app is ended but stays.
ios_device_cleanup() {
  [[ "$1" == 1 ]] || return 0
  ios_device_terminate "$2" "$3"
  [[ "${WISESIP_IOS_KEEP_APP:-}" == 1 ]] || ios_device_uninstall "$2" "$4"
}

# The console of the app: devicectl runs as its own process (own PID, own exit status) writing into a FIFO, and a second process
# copies the FIFO to <logdir>/app.raw as it is and, with each CONFERENCE line stamped with the Mac's time, to <logdir>/app.out.
# devicectl reads arguments that look like its own options, so the app's options come after "--" (the first "--" is not passed on).
# ios_device_console_start <logdir> <udid> <bundle id> [app options]: sets IOS_DEVICE_LAUNCH_PID and IOS_DEVICE_STAMP_PID. An app
# already running is terminated first. A Release build's console.log goes to the system log only: OS_ACTIVITY_DT_MODE makes the
# system copy that log to the app's stderr, which --console passes on (seen on iOS 27.2.1; without it no JavaScript line arrives).
IOS_DEVICE_LAUNCH_PID=""
IOS_DEVICE_STAMP_PID=""
IOS_DEVICE_FIFO=""
ios_device_console_start() {
  local logdir="$1" udid="$2" bundle="$3"
  shift 3
  IOS_DEVICE_FIFO="$logdir/app.fifo"
  rm -f "$IOS_DEVICE_FIFO"
  mkfifo "$IOS_DEVICE_FIFO" || return 1
  { tee "$logdir/app.raw" | ios_device_stamp >"$logdir/app.out"; } <"$IOS_DEVICE_FIFO" &
  IOS_DEVICE_STAMP_PID=$!
  ( exec xcrun devicectl device process launch --device "$udid" --console --terminate-existing \
      --environment-variables '{"OS_ACTIVITY_DT_MODE":"enable"}' "$bundle" -- "$@" ) >"$IOS_DEVICE_FIFO" 2>&1 &
  IOS_DEVICE_LAUNCH_PID=$!
}

# ios_device_console_wait <seconds>: waits for devicectl to end. Returns 0 when it exited 0, 1 when it exited non-zero (status in
# IOS_DEVICE_LAUNCH_RC), 124 when it was still running after <seconds> (it is killed). Then waits up to 10 s for the copy of the
# console to drain, so the files hold every line devicectl printed.
IOS_DEVICE_LAUNCH_RC=0
ios_device_console_wait() {
  local ticks=0 rc=0
  while kill -0 "$IOS_DEVICE_LAUNCH_PID" 2>/dev/null; do
    if (( ticks >= $1 * 10 )); then rc=124; kill "$IOS_DEVICE_LAUNCH_PID" 2>/dev/null || true; break; fi
    sleep 0.1
    ticks=$((ticks + 1))
  done
  IOS_DEVICE_LAUNCH_RC=0
  wait "$IOS_DEVICE_LAUNCH_PID" 2>/dev/null || IOS_DEVICE_LAUNCH_RC=$?
  ticks=0
  while kill -0 "$IOS_DEVICE_STAMP_PID" 2>/dev/null && (( ticks < 100 )); do
    sleep 0.1
    ticks=$((ticks + 1))
  done
  kill "$IOS_DEVICE_STAMP_PID" 2>/dev/null || true
  wait "$IOS_DEVICE_STAMP_PID" 2>/dev/null || true
  [[ $rc == 124 ]] && return 124
  [[ $IOS_DEVICE_LAUNCH_RC == 0 ]]
}

# ios_device_console_stop: ends devicectl and the copy (idempotent) and removes the FIFO.
ios_device_console_stop() {
  local pid
  for pid in "$IOS_DEVICE_LAUNCH_PID" "$IOS_DEVICE_STAMP_PID"; do
    [[ -n "$pid" ]] || continue
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  IOS_DEVICE_LAUNCH_PID=""
  IOS_DEVICE_STAMP_PID=""
  [[ -z "$IOS_DEVICE_FIFO" ]] || rm -f "$IOS_DEVICE_FIFO"
}

# ios_device_stamp: stdin to stdout, each CONFERENCE line restamped with the Mac's time when it arrives (a phone's clock differs
# from the Mac's, and the judge compares the app's times with the far ends'), CR line ends removed; other lines pass unchanged.
# The console puts a prefix before the line ("<time> WiseSipSample[<pid>:<tid>] [javascript] "): it is cut off, so a line starts with CONFERENCE.
ios_device_stamp() {
  perl -MTime::HiRes=time -ne 'BEGIN { $| = 1 } s/\r//g; s/^.*?CONFERENCE \d+/sprintf("CONFERENCE %d", time * 1000)/e; print'
}

# ios_device_contacts_fail <pjsip show contacts output>: the text of FAIL contacts when no account registered in time.
ios_device_contacts_fail() {
  local addrs
  addrs="$(grep -E 'Contact:' <<<"$1" | tr -s ' ' | tr '\n' ';')"
  printf '%s' "no registered line from the app within 40 s. Causes: (1) the phone is not on the Mac's Wi-Fi, or is on a VPN, or the router isolates its clients; (2) the Mac's firewall blocks Docker; (3) the Local Network prompt on the phone was denied; (4) WISESIP_PBX_HOST is not the Mac's address on the phone's network. Contacts on the PBX: ${addrs:-none}"
}
