#!/usr/bin/env bash
# Build and run the Expo sample (platforms/expo/wise_sip_demo): the macOS demo's screens on iOS, Android and the web.
# Usage: scripts/run-expo-sample.sh [--ios|--android|--web] [--log <file>] [-- <launch query>]
#   --ios      debug build on the project's own simulator (ws-sim wise-sip) with Metro on $WISESIP_METRO_PORT (default 8191),
#              launched with the query as launch arguments
#   --android  release APK on the running emulator, never a phone (scripts/android-emulator.sh starts one), launched by the deep
#              link; WISESIP_ANDROID_SERIAL or ANDROID_SERIAL picks the emulator
#   --web      web export served on 127.0.0.1:$WISESIP_WEB_PORT (default 8099), the query is appended to the address
#   --log F    the app's log lines (EXPO_CALL, ...) go to F as well as to the terminal (default .logs/expo-sample/run-<platform>.log)
#   -- <query> the launch steps, as a URL query: accounts=1001:test1001&server=127.0.0.1&port=5070&transport=udp&synthetic=1
#              &silent=1&auto-register=1&script=wait=4,call=1003 (names: accounts, script, server, port, transport, synthetic,
#              silent, auto-register, auto-answer; script steps are those of the macOS demo's --script). On Android the query is
#              the deep link wisesip://launch?<query>; on iOS each name=value becomes a launch argument (-name value, values
#              taken literally); on the web the other keys are theme, lang, capture=flat (the simulated phone, no PBX).
#              Without a query: iOS calls 1003 as 1001 at 127.0.0.1:5070, Android calls 1013 as 1011 at 10.0.2.2:5070.
# Builds only what is missing: WiseSipCore.xcframework with the iOS slices, the Android core (jniLibs), the app itself
# (iOS: once per simulator and Metro port, again when the native module's sources are newer; Android: when the APK is missing or
# any source is newer than it; set WISESIP_EXPO_REBUILD=1 to build again).
# Prints "LAUNCHED <platform>" when the app is up, then follows its log until interrupted. On exit it stops what it started
# (by pid; the iOS app is terminated by bundle id). Build logs: .logs/expo-sample/build-*.log.
# The build sets EXPO_PUBLIC_WISESIP_AUTOMATION=1: only a development build or a build made with it honours the launch query.
# Environment: WS_SIM (path of ws-sim), WS_SIM_ID (default wise-sip), WISESIP_WEB_PORT, WISESIP_METRO_PORT.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

SAMPLE=platforms/expo/wise_sip_demo
LOGS=.logs/expo-sample
IOS_BUNDLE=org.wisesip.sample.expo
ANDROID_PACKAGE=org.wisesip.sample.expo
WS_SIM="${WS_SIM:-$(command -v ws-sim || echo "$HOME/Documents/Projects/.workspace/bin/ws-sim")}"
WS_SIM_ID="${WS_SIM_ID:-wise-sip}"
WEB_PORT="${WISESIP_WEB_PORT:-8099}"
METRO_PORT="${WISESIP_METRO_PORT:-8191}"
# Launch steps (deep link, launch arguments) are honoured by a development build and by a build made with this flag; this script and
# scripts/verify-expo-sample.sh are the only places that set it. The Android release APK built here has it too, so it obeys deep links
# (accounts, server, calls): keep it on test devices and never share it.
export EXPO_PUBLIC_WISESIP_AUTOMATION=1

platform=""
log_file=""
query=""
have_query=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --ios|--android|--web) platform="${1#--}" ;;
    --log) shift; log_file="${1:?--log needs a file}" ;;
    --) shift; query="${1:-}"; have_query=1; break ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done
[[ -n "$platform" ]] || { echo "usage: scripts/run-expo-sample.sh [--ios|--android|--web] [-- <launch query>]" >&2; exit 2; }
mkdir -p "$LOGS"
[[ -n "$log_file" ]] || log_file="$LOGS/run-$platform.log"
: >"$log_file"

PIDS=()
cleanup() {
  local pid
  for pid in ${PIDS[@]+"${PIDS[@]}"}; do kill "$pid" 2>/dev/null || true; done
  case "$platform" in
    ios) [[ -z "${UDID:-}" ]] || xcrun simctl terminate "$UDID" "$IOS_BUNDLE" >/dev/null 2>&1 || true ;;
    android) [[ -z "${ADB:-}" ]] || "$ADB" shell am force-stop "$ANDROID_PACKAGE" >/dev/null 2>&1 || true ;;
  esac
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# build_logged <name> <command...>: output to $LOGS/build-<name>.log; a failure shows its tail and exits 1.
build_logged() {
  local name="$1" rc=0
  shift
  echo "==> $name (log: $LOGS/build-$name.log)" >&2
  "$@" >"$LOGS/build-$name.log" 2>&1 || rc=$?
  if [[ $rc -ne 0 ]]; then
    tail -n 30 "$LOGS/build-$name.log" >&2
    echo "run-expo-sample: $name failed with exit $rc (log: $LOGS/build-$name.log)" >&2
    exit 1
  fi
}

# follow <command...>: the command runs in the background with its output in the log file (its pid is kept).
follow() {
  "$@" >>"$log_file" 2>&1 &
  PIDS+=("$!")
}

# show_log: prints the log file's lines as they come (a second background process, its pid kept).
show_log() {
  tail -n +1 -f "$log_file" &
  PIDS+=("$!")
}

# build_ios_app: expo run:ios builds, installs and starts the app with its own Metro on $METRO_PORT, and then stays in the
# foreground; once it says the logs follow, the build is done and that process (its pid) is stopped.
# newer_than <file> <path>...: 0 when a file under the paths is newer than <file> (the app must be built again).
newer_than() {
  local ref="$1"
  shift
  [[ -n "$(find "$@" -type f -newer "$ref" -print -quit 2>/dev/null)" ]]
}

build_ios_app() {
  local log="$LOGS/build-ios.log" pid waited=0
  echo "==> ios (log: $log)" >&2
  # expo run:ios installs the pods again when their versions change, not when the module, or the Swift SDK that it is built from,
  # has a new source file.
  local source note pods
  for source in platforms/expo/wisesip-expo/ios/*.swift $(find platforms/swift/Sources/WiseSip -name "*.swift"); do
    [[ ! -d "$SAMPLE/ios/Pods" ]] || grep -qF "/* $(basename "$source") */" "$SAMPLE/ios/Pods/Pods.xcodeproj/project.pbxproj" \
      || { build_logged pods bash -c "cd '$SAMPLE/ios' && LANG=en_US.UTF-8 LC_ALL=en_US.UTF-8 pod install"
        # The build unpacks the Debug or the Release archives of React Native, Hermes and Expo's modules by a note beside each. The
        # install drops the notes or writes "debug" over what a Release build left there: a Debug build then does not link, or the
        # app ends at its start. A note that is neither makes that build unpack the right ones.
        pods="$SAMPLE/ios/Pods"
        for note in "$pods"/{React-Core-prebuilt,ReactNativeDependencies,hermes-engine} "$pods"/Expo*/artifacts; do
          [[ ! -d "$note" ]] || printf unknown >"$note/.last_build_configuration"
        done
        break; }
  done
  ( cd "$SAMPLE" && exec env CI=1 ./node_modules/.bin/expo run:ios --device "$UDID" --port "$METRO_PORT" ) >"$log" 2>&1 &
  pid=$!
  until grep -q 'Logs for your project will appear below' "$log"; do
    if ! kill -0 "$pid" 2>/dev/null; then
      local rc=0; wait "$pid" || rc=$?
      tail -n 30 "$log" >&2
      echo "run-expo-sample: the iOS build failed with exit $rc (log: $log)" >&2
      exit 1
    fi
    (( waited >= 2400 )) && { kill "$pid" 2>/dev/null || true; echo "run-expo-sample: the iOS build took over 40 min (log: $log)" >&2; exit 1; }
    sleep 1
    waited=$((waited + 1))
  done
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
}

run_ios() {
  [[ -x "$WS_SIM" ]] || { echo "run-expo-sample: ws-sim not found at $WS_SIM (set WS_SIM)" >&2; exit 2; }
  UDID="$("$WS_SIM" "$WS_SIM_ID")"
  [[ -n "$UDID" ]] || { echo "run-expo-sample: ws-sim $WS_SIM_ID gave no device" >&2; exit 2; }
  if [[ ! -d platforms/swift/WiseSipCore.xcframework/ios-arm64-simulator ]]; then
    build_logged xcframework scripts/build-apple-xcframework.sh
  fi
  local marker="$LOGS/ios-debug.$UDID.$METRO_PORT"
  # The JavaScript comes from Metro each time; only the native module's sources and the app config need a new build.
  if [[ ! -f "$marker" || "${WISESIP_EXPO_REBUILD:-0}" == 1 ]] \
    || newer_than "$marker" platforms/expo/wisesip-expo/ios platforms/expo/wisesip-expo/plugin "$SAMPLE/app.json" platforms/swift/Sources/WiseSip; then
    build_ios_app
    : >"$marker"
  fi
  [[ $have_query -eq 1 ]] || query='accounts=1001:test1001&server=127.0.0.1&port=5070&transport=udp&synthetic=1&auto-register=1&script=wait=4,call=1003'
  local args=() pair
  IFS='&' read -r -a pairs <<<"$query"
  for pair in "${pairs[@]}"; do
    [[ "$pair" == *=* ]] && args+=("-${pair%%=*}" "${pair#*=}")
  done
  xcrun simctl terminate "$UDID" "$IOS_BUNDLE" >/dev/null 2>&1 || true
  # A debug build loads its JavaScript from Metro (the Release configuration of the pods does not build here, see the README).
  # shellcheck disable=SC2016  # $1 and $2 are for the inner shell
  follow bash -c 'cd "$1" && exec env CI=1 ./node_modules/.bin/expo start --port "$2"' _ "$SAMPLE" "$METRO_PORT"
  local waited=0
  # The exact port: a Metro that came up on another port (this one was taken) is not the one the app was built for.
  until grep -Eq "Waiting on http://[^ ]*:$METRO_PORT([^0-9]|$)" "$log_file"; do
    (( waited >= 120 )) && { echo "run-expo-sample: Metro did not come up on port $METRO_PORT within 120 s (log: $log_file)" >&2; exit 1; }
    sleep 1
    waited=$((waited + 1))
  done
  # After a build expo run:ios starts the app too, on a slow Mac only now: that one has not got the arguments.
  follow xcrun simctl launch --terminate-running-process --console "$UDID" "$IOS_BUNDLE" "${args[@]}"
  echo "LAUNCHED ios $UDID" >>"$log_file"
}

run_android() {
  scripts/android-emulator.sh >&2
  : "${ANDROID_HOME:?run-expo-sample: ANDROID_HOME is not set}"
  local adb="$ANDROID_HOME/platform-tools/adb" serial="" candidate
  # Only an emulator, as run-expo-messenger.sh: android-emulator.sh takes any attached device, and this build carries the
  # automation flag, so it must never go to a phone. ANDROID_SERIAL then names it for every adb call.
  for candidate in ${WISESIP_ANDROID_SERIAL:-${ANDROID_SERIAL:-$("$adb" devices | awk 'NR > 1 && $2 == "device" {print $1}')}}; do
    [[ "$candidate" == emulator-* ]] || continue
    [[ "$("$adb" -s "$candidate" shell getprop ro.kernel.qemu 2>/dev/null | tr -d '\r')" == 1 ]] || continue
    [[ "$("$adb" -s "$candidate" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == 1 ]] || continue
    serial="$candidate"
    break
  done
  [[ -n "$serial" ]] || { echo "run-expo-sample: no booted emulator (a phone is never used; start one, or detach the phone so one is started)" >&2; exit 2; }
  export ANDROID_SERIAL="$serial"
  ADB="$adb"
  if ! ls platforms/android/wisesip/src/main/jniLibs/*/libwisesip_jni.so >/dev/null 2>&1; then
    build_logged android-core scripts/build-android-core.sh
  fi
  local apk="$SAMPLE/android/app/build/outputs/apk/release/app-release.apk"
  # The release APK holds the JavaScript, so any source newer than it means a new build.
  local flagged="$LOGS/android-automation.built"
  # An APK that is newer than the marker of this script's own build was not made by it (it may lack the flag): build again.
  if [[ ! -f "$apk" || ! -f "$flagged" || "$apk" -nt "$flagged" || "${WISESIP_EXPO_REBUILD:-0}" == 1 ]] \
    || newer_than "$apk" "$SAMPLE/src" "$SAMPLE/index.ts" "$SAMPLE/app.json" "$SAMPLE/assets" platforms/expo/wisesip-expo/src \
      platforms/expo/wisesip-expo/android/src platforms/expo/wisesip-expo/android/build.gradle platforms/expo/wisesip-expo/plugin \
      platforms/android/wisesip/src/main/kotlin; then
    # Built with Gradle, as run-expo-messenger.sh: `expo run:android` also installs and opens the app on the device it picks
    # itself (the first one adb lists, ANDROID_SERIAL ignored), which may be a phone. The install below goes to the emulator.
    [[ -d "$SAMPLE/android" ]] || build_logged android-prebuild bash -c "cd $SAMPLE && CI=1 npx expo prebuild -p android --no-install"
    # Gradle does not track EXPO_PUBLIC_WISESIP_AUTOMATION, so a bundle made without it (demo-expo-sample.sh) would count as
    # up to date: its outputs go first, and the JavaScript is bundled again with the flag.
    rm -rf "$SAMPLE/android/app/build/generated/assets/react/release" "$SAMPLE/android/app/build/generated/res/react/release"
    build_logged android bash -c "cd $SAMPLE/android && ./gradlew :app:assembleRelease"
    : >"$flagged"
  fi
  [[ -f "$apk" ]] || { echo "run-expo-sample: no APK at $apk after the build" >&2; exit 1; }
  "$ADB" install -r "$apk" >"$LOGS/build-android-install.log" 2>&1 \
    || { cat "$LOGS/build-android-install.log" >&2; exit 1; }
  [[ $have_query -eq 1 ]] || query='accounts=1011:test1011&server=10.0.2.2&port=5070&transport=udp&synthetic=1&auto-register=1&script=wait=4,call=1013'
  "$ADB" shell am force-stop "$ANDROID_PACKAGE" >/dev/null
  # The log is read from the emulator's clock now rather than cleared: logcat -c fails now and then on API 26
  # ("failed to clear the 'main' log").
  local since
  since="$("$ADB" shell "date +'%m-%d %H:%M:%S.000'" | tr -d '\r')"
  follow "$ADB" logcat -v time -T "$since" ReactNativeJS:V '*:S'
  # The screen on and the lock screen gone, as in verify-expo-messenger.sh: under the keyguard the app draws no video and its
  # JS timers (the script's waits) stop.
  "$ADB" shell input keyevent KEYCODE_WAKEUP >/dev/null 2>&1 || true
  "$ADB" shell wm dismiss-keyguard >/dev/null 2>&1 || true
  local end=$((SECONDS + 10))
  while grep -q 'isStatusBarKeyguard=true' <<<"$("$ADB" shell dumpsys window policy 2>/dev/null)"; do
    ((SECONDS < end)) || { echo "run-expo-sample: the lock screen of $ANDROID_SERIAL does not go (wm dismiss-keyguard; a PIN or pattern is set?)" >&2; exit 1; }
    sleep 0.5
  done
  "$ADB" shell am start -a android.intent.action.VIEW -d "'wisesip://launch?$query'" "$ANDROID_PACKAGE" >/dev/null
  echo "LAUNCHED android" >>"$log_file"
}

run_web() {
  local dist=dist-run
  build_logged web bash -c "cd $SAMPLE && npx expo export -p web --output-dir $dist"
  follow node "platforms/expo/verify/scripts/serve-dist.mjs" "$WEB_PORT" "$SAMPLE/$dist"
  sleep 1
  echo "LAUNCHED web http://127.0.0.1:$WEB_PORT/${query:+?$query}" >>"$log_file"
  command -v open >/dev/null && open "http://127.0.0.1:$WEB_PORT/${query:+?$query}" || true
}

"run_$platform"
show_log
wait
