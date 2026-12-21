#!/usr/bin/env bash
# Tests of scripts/lib/android-device.sh and of scripts/verify-android-device.sh's refusals (M11.2). adb, docker, cargo and the
# Gradle wrapper are stubs on PATH: no phone, emulator or PBX is touched, and a refusal must happen before anything is installed.
# Usage: scripts/tests/android-device.sh. Exit 0: all pass; 1: a test failed.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/bin"

# adb stub, configured by STUB_* variables; every call is appended to $WORK/adb.log.
cat >"$WORK/bin/adb" <<'STUB'
#!/usr/bin/env bash
echo "$*" >>"$STUB_DIR/adb.log"
if [[ "${1:-}" == -s ]]; then shift 2; fi
case "$1" in
  devices) printf 'List of devices attached\n%s\t%s\n' "${STUB_SERIAL:-REDMI123}" "${STUB_STATE:-device}" ;;
  install) if [[ "${STUB_INSTALL:-ok}" == fail ]]; then echo "Failure [INSTALL_FAILED_USER_RESTRICTED]"; exit 1; fi; echo Success ;;
  logcat)
    for a in "$@"; do [[ "$a" == -c ]] && exit 0; done
    # As the real one (seen on an Android 16 emulator): adb quotes the arguments itself, so quotes of ours reach logcat.
    while (( $# )); do
      if [[ "$1" == -T && ! "$2" =~ ^[0-9]{2}-[0-9]{2}\ [0-9]{2}:[0-9]{2}:[0-9]{2}\.[0-9]{3}$ ]]; then
        echo "logcat: -T '$2' not in time format."
        exit 1
      fi
      shift
    done
    cat "$STUB_DIR/logcat.txt" 2>/dev/null
    exec sleep 30 ;;
  get-state) if [[ "${STUB_STATE:-device}" == device ]]; then echo device; else echo "error: device unauthorized" >&2; exit 1; fi ;;
  shell)
    shift
    case "$1 $2" in
      "getprop ro.product.model") printf '%s\r\n' "${STUB_MODEL:-Redmi Note 7}" ;;
      "getprop ro.product.device") printf '%s\r\n' "${STUB_DEVICE:-lavender}" ;;
      "getprop ro.build.version.release") printf '9\r\n' ;;
      "getprop ro.build.version.sdk") printf '%s\r\n' "${STUB_SDK:-28}" ;;
      "getprop ro.product.cpu.abilist") printf '%s\r\n' "${STUB_ABI:-arm64-v8a,armeabi-v7a,armeabi}" ;;
      "settings get") echo "${STUB_STAYON:-0}" ;;
      "dumpsys package")
        case "${STUB_GRANT:-install}" in
          install) echo "    android.permission.RECORD_AUDIO: granted=true" ;;
          pm) [[ -f "$STUB_DIR/granted" ]] && echo "    android.permission.RECORD_AUDIO: granted=true" ;;
        esac
        exit 0 ;;
      "dumpsys window")
        screen="${STUB_SCREEN:-unlocked}"
        if [[ "$screen" == locks-later ]]; then
          screen=locked
          (( $(grep -c 'dumpsys window' "$STUB_DIR/adb.log") > 1 )) || screen=unlocked
        fi
        case "$screen" in
          unlocked) printf '      showing=false\r\n      interactiveState=INTERACTIVE_STATE_AWAKE\r\n        mIsShowing=false\r\n' ;;
          locked) printf '      showing=true\r\n      interactiveState=INTERACTIVE_STATE_AWAKE\r\n        mIsShowing=true\r\n' ;;
          off) printf '      showing=false\r\n      interactiveState=INTERACTIVE_STATE_SLEEP\r\n        mIsShowing=false\r\n' ;;
        esac
        exit 0 ;;
      "pm grant") [[ "${STUB_GRANT:-install}" == pm ]] && touch "$STUB_DIR/granted"; exit 0 ;;
      "date '+%m-%d"*) echo "11-29 10:00:00.000" ;;
      "ping -c")
        if [[ "${STUB_PING:-ok}" == ok ]]; then echo "1 packets transmitted, 1 received, 0% packet loss"; else echo "ping: sendto: Network is unreachable"; exit 1; fi ;;
    esac ;;
esac
exit 0
STUB
# shellcheck disable=SC2016  # $* and $STUB_DIR expand in the stub, not here
for tool in docker cargo gradlew; do
  printf '#!/usr/bin/env bash\necho "%s $*" >>"$STUB_DIR/other.log"\nexit 1\n' "$tool" >"$WORK/bin/$tool"
done
chmod +x "$WORK"/bin/*
export STUB_DIR="$WORK" PATH="$WORK/bin:$PATH" ANDROID_HOME="$WORK/no-sdk"
unset ANDROID_SERIAL WISESIP_PBX_HOST WISESIP_ANDROID_MODEL WISESIP_ANDROID_DEVICE STUB_SERIAL STUB_STATE STUB_MODEL STUB_DEVICE STUB_SDK STUB_ABI STUB_PING

failed=0
check() { # <name> <expected> <actual>
  if [[ "$2" == "$3" ]]; then echo "PASS $1"; else echo "FAIL $1: expected '$2', got '$3'"; failed=1; fi
}
# run <args...>: runs the gate with the stubs; sets code and out; clears the logs first.
run() {
  : >"$WORK/adb.log"; : >"$WORK/other.log"
  set +e
  out="$("$ROOT_DIR/scripts/verify-android-device.sh" "$@" 2>&1)"
  code=$?
  set -e
}
no_change() { # <name>: the stub saw only reads (no install, setting, package or app command) and no build tool or docker ran
  check "$1: adb saw no install, svc, settings, pm, am, push or logcat" "0" "$(grep -cE '(^| )(install|uninstall|push|svc|settings|pm|am|logcat) ' "$WORK/adb.log" || true)"
  check "$1: no docker, cargo or gradle ran" "0" "$(wc -l <"$WORK/other.log" | tr -d ' ')"
}

export WISESIP_PBX_HOST=192.168.1.20

run
check "ANDROID_SERIAL unset: exit 2" "2" "$code"
check "ANDROID_SERIAL unset: says so" "1" "$(grep -c 'ANDROID_SERIAL' <<<"$out")"
no_change "serial unset"

export ANDROID_SERIAL=REDMI123
STUB_MODEL="Redmi Note 7 Pro" STUB_DEVICE=violet run
check "Note 7 Pro / violet: exit 2" "2" "$code"
check "Note 7 Pro / violet: names the model it found" "yes" "$(grep -q 'Redmi Note 7 Pro' <<<"$out" && echo yes || echo no)"
no_change "Note 7 Pro"

STUB_DEVICE=violet run
check "right model, wrong device: exit 2" "2" "$code"
no_change "wrong device"

bystander() { bash -c 'exec -a "adb -s REDMI123 logcat" sleep 60' & BYSTANDER=$!; }
bystander
STUB_SDK=25 run
check "a refusal leaves another adb logcat of the same serial alone" "yes" "$(kill -0 "$BYSTANDER" 2>/dev/null && echo yes || echo no)"
kill "$BYSTANDER" 2>/dev/null || true
check "sdk 25: exit 2" "2" "$code"
check "sdk 25: names the API level" "yes" "$(grep -q 'API level 25' <<<"$out" && echo yes || echo no)"
no_change "sdk 25"

STUB_ABI=armeabi-v7a,armeabi run
check "no arm64-v8a: exit 2" "2" "$code"
no_change "no arm64"

STUB_STATE=unauthorized run
check "unauthorized: exit 2" "2" "$code"
check "unauthorized: says unauthorized" "1" "$(grep -c 'unauthorized' <<<"$out")"
no_change "unauthorized"

STUB_MODEL="Pixel 8" STUB_DEVICE=shiba WISESIP_ANDROID_MODEL="Pixel 8" WISESIP_ANDROID_DEVICE=shiba run --probe
check "the environment cannot change what our phone is: a Pixel is refused" "2" "$code"
STUB_MODEL="Pixel 8" STUB_DEVICE=shiba WISESIP_ANDROID_MODEL="Pixel 8" WISESIP_ANDROID_DEVICE=shiba run
check "the environment cannot change what our phone is (full run): exit 2" "2" "$code"
no_change "pixel with overrides"

run --probe
check "probe of the right phone: exit 0" "0" "$code"
for v in "Redmi Note 7" lavender "API level 28" "arm64-v8a,armeabi-v7a,armeabi" "Android 9"; do
  check "probe prints '$v'" "1" "$(grep -cF "$v" <<<"$out")"
done
no_change "probe"

STUB_MODEL="Redmi Note 7 Pro" run --probe
check "probe of the wrong phone: exit 2" "2" "$code"

(unset ANDROID_SERIAL; run --probe; exit "$code") && code=0 || code=$?
check "probe without a serial: exit 2" "2" "$code"

(unset WISESIP_PBX_HOST; run; echo "$out" >"$WORK/nohost.out"; exit "$code") && code=0 || code=$?
check "no WISESIP_PBX_HOST: exit 2" "2" "$code"
check "no WISESIP_PBX_HOST: says so" "1" "$(grep -c 'WISESIP_PBX_HOST' "$WORK/nohost.out")"

WISESIP_PBX_HOST=127.0.0.1 run
check "loopback host: exit 2" "2" "$code"
no_change "loopback host"

STUB_PING=fail run
check "phone cannot ping the host: exit 2" "2" "$code"
check "ping failure names the LAN" "1" "$(grep -ci 'client isolation' <<<"$out")"
check "ping failure names the host" "1" "$(grep -cF "$WISESIP_PBX_HOST" <<<"$out")"
no_change "ping failure"
for screen in locked off unreadable; do
  STUB_SCREEN=$screen run
  check "screen $screen: exit 2" "2" "$code"
  check "screen $screen: says to unlock the phone" "1" "$(grep -c 'unlock the phone' <<<"$out")"
  no_change "screen $screen"
done
STUB_SCREEN=locked run --probe
check "probe of a locked phone: exit 0" "0" "$code"
STUB_PING=fail run
check "the ping really was asked of the phone" "1" "$(grep -c 'shell ping -c 1' "$WORK/adb.log")"

# ---- the whole scenario, with stubs: a copy of the scripts in a fake root, so the build steps, the PBX, the far ends and the judge are stubs
ROOT2="$WORK/root"
mkdir -p "$ROOT2/scripts/lib" "$ROOT2/platforms/android/sample" "$ROOT2/target/release" "$WORK/bin2"
cp "$ROOT_DIR/scripts/verify-android-device.sh" "$ROOT2/scripts/"
cp "$ROOT_DIR"/scripts/lib/{android-device,pbx-channels,pbx-ports}.sh "$ROOT2/scripts/lib/"
cat >"$ROOT2/scripts/lib/multi-account-judge.sh" <<'STUB'
ma_judge() {
  echo "ma_judge $*" >>"$STUB_DIR/judge.log"
  local c
  for c in held-and-private merged split; do echo "MULTI-ACCOUNT PASS $c"; done
  return "${STUB_JUDGE:-0}"
}
STUB
# shellcheck disable=SC2016  # $STUB_DIR and $0 expand in the stub, not here
printf '#!/usr/bin/env bash\necho core >>"$STUB_DIR/build.log"\nexit 0\n' >"$ROOT2/scripts/build-android-core.sh"
# shellcheck disable=SC2016
printf '#!/usr/bin/env bash\necho gradle >>"$STUB_DIR/build.log"\nmkdir -p "$(dirname "$0")/build/outputs/apk/debug"; : >"$(dirname "$0")/build/outputs/apk/debug/sample-debug.apk"\nexit 0\n' >"$ROOT2/platforms/android/sample/gradlew"
cat >"$ROOT2/target/release/wisesip" <<'STUB'
#!/usr/bin/env bash
echo "wisesip $*" >>"$STUB_DIR/wisesip.log"
echo "CALL 1 answered"
sleep "${STUB_CALL_SECONDS:-1}"
STUB
cat >"$WORK/bin2/docker" <<'STUB'
#!/usr/bin/env bash
echo "docker $*" >>"$STUB_DIR/docker.log"
case "$1" in
  info) exit 0 ;;
  inspect) if [[ "$*" == *Health* ]]; then echo healthy; else echo "EXTERNAL_IP=${STUB_EXTIP:-192.168.1.20}"; fi ;;
  port) echo "10100/udp -> 0.0.0.0:10100" ;;
  exec)
    case "${@: -1}" in
      "pjsip show endpoint "*) n="${@: -1}"; echo " Endpoint:  ${n##* }/${n##* }" ;;
      "core show channels count") echo "0 active channels" ;;
      "pjsip show contacts") if [[ "${STUB_CONTACTS:-both}" == both ]]; then echo " Contact:  1161/sip:1161@192.168.1.50:5060 Avail"; echo " Contact:  1162/sip:1162@192.168.1.50:5061 Avail"; fi ;;
    esac ;;
esac
exit 0
STUB
printf '#!/usr/bin/env bash\necho "docker 1 u IPv4 0 0t0 UDP *:10100"\n' >"$WORK/bin2/lsof"
printf '#!/usr/bin/env bash\nexit 0\n' >"$WORK/bin2/cargo"
chmod +x "$ROOT2/scripts/build-android-core.sh" "$ROOT2/platforms/android/sample/gradlew" "$ROOT2/target/release/wisesip" "$WORK"/bin2/*

# full <name>: runs the copy of the gate; sets code and out; the logs are cleared first.
full() {
  rm -f "$WORK"/{adb,docker,wisesip,judge,build}.log "$WORK/granted"
  : >"$WORK/adb.log"
  printf '%s\n' "CONFERENCE 100 registered 1161" "CONFERENCE 101 registered 1162" "CONFERENCE 102 call 1161 active" "CONFERENCE 103 call 1162 active" "QUICKSTART_MULTI done" >"$WORK/logcat.txt"
  [[ -z "${STUB_NOREG:-}" ]] || printf '%s\n' "CONFERENCE 102 call 1161 active" >"$WORK/logcat.txt"
  bystander
  set +e
  out="$(PATH="$WORK/bin2:$PATH" MA_REGISTER_SECONDS=3 MA_CALLER_SECONDS=5 "$ROOT2/scripts/verify-android-device.sh" 2>&1)"
  code=$?
  set -e
  [[ -z "${DEBUG_OUT:-}" ]] || { echo "---- $1 (exit $code)"; echo "$out" | tail -n 12; }
  sleep 0.3
  check "$1: another adb logcat of the same serial was left alone" "yes" "$(kill -0 "$BYSTANDER" 2>/dev/null && echo yes || echo no)"
  kill "$BYSTANDER" 2>/dev/null || true
  check "$1: none of our own stub logcat is left running" "0" "$(pgrep -f "sleep 30" | wc -l | tr -d ' ')"
}
count() { local n; n="$(grep -cE "$1" "$2" 2>/dev/null)" || true; echo "${n:-0}"; }

STUB_GRANT=pm STUB_STAYON=3 full "full run, pm grant, setting 3"
check "full run: exit 0" "0" "$code"
check "full run: contacts passes first" "yes" "$(awk '/MULTI-ACCOUNT PASS contacts/ { c = NR } /MULTI-ACCOUNT PASS merged/ { m = NR } END { print (c && m && c < m) ? "yes" : "no" }' <<<"$out")"
check "full run: four PASS lines" "4" "$(count 'MULTI-ACCOUNT PASS' <(echo "$out"))"
check "full run: the judge got 1161 1162 1163 1164" "1" "$(count 'ma_judge .* 1161 1162 1163 1164$' "$WORK/judge.log")"
check "full run: installed with -r -g" "1" "$(count '^-s REDMI123 install -r -g ' "$WORK/adb.log")"
check "full run: RECORD_AUDIO was granted with pm grant" "1" "$(count 'shell pm grant org.wisesip.sample android.permission.RECORD_AUDIO' "$WORK/adb.log")"
check "full run: stay-on set, whatever charges the phone" "1" "$(count 'shell svc power stayon true' "$WORK/adb.log")"
check "full run: the stay-on setting was restored to 3" "1" "$(count 'shell settings put global stay_on_while_plugged_in 3$' "$WORK/adb.log")"
check "full run: the app was started with the PBX host and no synthetic extra" "1" "$(grep -E 'shell am start' "$WORK/adb.log" | grep -c 'server 192.168.1.20')"
check "full run: no synthetic extra" "0" "$(grep -c 'synthetic' "$WORK/adb.log" || true)"
check "full run: logcat was never cleared (no -c)" "0" "$(grep -cE 'logcat .*-c( |$)' "$WORK/adb.log" || true)"
check "full run: logcat starts at the device's time (-T)" "1" "$(grep -c "logcat .*-T 11-29 10:00:00.000 " "$WORK/adb.log")"
check "full run: both far ends called" "2" "$(count '^wisesip call' "$WORK/wisesip.log")"
check "full run: the app was stopped at exit" "1" "$(count 'shell am force-stop' <(grep -A99 'am start' "$WORK/adb.log"))"

STUB_GRANT=install STUB_STAYON=null full "unreadable stay-on setting"
check "unreadable setting: exit 0" "0" "$code"
check "unreadable setting: nothing written to it" "0" "$(count 'settings put' "$WORK/adb.log")"
check "unreadable setting: svc power stayon skipped" "0" "$(count 'svc power' "$WORK/adb.log")"
check "unreadable setting: says so" "yes" "$(grep -qi 'stay_on_while_plugged_in.*not changed\|left alone' <<<"$out" && echo yes || echo no)"
check "unreadable setting: no pm grant when install -g did it" "0" "$(count 'pm grant' "$WORK/adb.log")"

STUB_SCREEN=locks-later full "locked during the build"
check "locked during the build: exit 2" "2" "$code"
check "locked during the build: it was built" "2" "$(count . "$WORK/build.log")"
check "locked during the build: nothing was installed or set" "0" "$(count 'install|svc power' "$WORK/adb.log")"

STUB_INSTALL=fail STUB_STAYON=0 full "failed install"
check "failed install: exit 2" "2" "$code"
check "failed install: the app was never started" "0" "$(count 'shell am start' "$WORK/adb.log")"
check "failed install: the setting is restored" "1" "$(count 'settings put global stay_on_while_plugged_in 0$' "$WORK/adb.log")"
check "failed install: no call was made" "0" "$(count '.' "$WORK/wisesip.log")"

STUB_GRANT=never full "permission never granted"
check "permission never granted: exit 2" "2" "$code"
check "permission never granted: the app was never started" "0" "$(count 'shell am start' "$WORK/adb.log")"

STUB_CONTACTS=none full "no contacts on the PBX"
check "no contacts: exit 1" "1" "$code"
check "no contacts: FAIL contacts" "1" "$(count 'MULTI-ACCOUNT FAIL contacts' <(echo "$out"))"
check "no contacts: names the causes" "yes" "$(grep -qi 'firewall' <<<"$out" && grep -qi 'autostart' <<<"$out" && echo yes || echo no)"
check "no contacts: the other three checks are 'not run'" "3" "$(count 'MULTI-ACCOUNT FAIL .*not run' <(echo "$out"))"
check "no contacts: no call started" "0" "$(count '.' "$WORK/wisesip.log")"
check "no contacts: the judge did not run" "0" "$(count '.' "$WORK/judge.log")"

STUB_NOREG=1 full "app never registers"
check "never registers: exit 1" "1" "$code"
check "never registers: FAIL contacts" "1" "$(count 'MULTI-ACCOUNT FAIL contacts' <(echo "$out"))"
check "never registers: no call started" "0" "$(count '.' "$WORK/wisesip.log")"

STUB_JUDGE=1 full "judge fails"
check "judge fails: exit 1" "1" "$code"

exit "$failed"
