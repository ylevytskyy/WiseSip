#!/usr/bin/env bash
# Build and run the Expo Messenger (platforms/expo/messenger) on the web, iOS or Android.
# Usage: scripts/run-expo-messenger.sh (--web|--ios|--android) [--build-only] [--log <file>] [-- <launch query>]
#   --web         web export served on 127.0.0.1:$WISESIP_WEB_PORT (default 8098); the query is appended to the address
#   --ios         debug build on the project's own simulator (ws-sim wise-sip) with Metro on $WISESIP_METRO_PORT (default 8192);
#                 each name=value of the query becomes a launch argument (-name value)
#   --android     release APK on the running emulator, never a phone (scripts/android-emulator.sh starts one), launched by the deep link
#                 wisesip-messenger://launch?<query>
#   --build-only  builds what the platform needs and exits 0 without launching (web: the export in $APP/dist-run;
#                 iOS: the app installed on the simulator; Android: the release APK, no emulator needed)
#   --log F       the app's log lines go to F as well as to the terminal (default .logs/expo-messenger/run-<platform>.log)
#   -- <query>    the launch options, as a URL query (their names arrive with the automation slice; none are needed today)
# Builds only what is missing or stale: WiseSipCore.xcframework with the iOS slices; the Android core (jniLibs), also again
# whenever a source of the crates the JNI library is built from (crates/wisesip-jni, wisesip-core and their wisesip-* dependencies)
# or Cargo.lock is newer than the libraries; the app itself (iOS: once per simulator and Metro port, again when the native module's
# sources are newer; Android: when the APK is missing or any source is newer than it). WISESIP_EXPO_REBUILD=1 builds the app again.
# Prints "LAUNCHED <platform>" when the app is up, then follows its log until interrupted; with --build-only prints
# "BUILT <platform>". On exit it stops what it started (by pid; the iOS app is terminated by bundle id).
# Build logs: .logs/expo-messenger/build-*.log.
# The build sets EXPO_PUBLIC_WISESIP_AUTOMATION=1: only a development build or a build made with it honours the launch query.
# Environment: WS_SIM (path of ws-sim), WS_SIM_ID (default wise-sip), WISESIP_WEB_PORT, WISESIP_METRO_PORT. The ports differ from
# the softphone's (scripts/run-expo-sample.sh: 8099, 8191), so both can run at once.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

APP=platforms/expo/messenger
LOGS=.logs/expo-messenger
IOS_BUNDLE=org.wisesip.messenger.expo
ANDROID_PACKAGE=org.wisesip.messenger.expo
SCHEME=wisesip-messenger
JNI_LIBS=platforms/android/wisesip/src/main/jniLibs
# The crates libwisesip_jni.so is built from (cargo tree -p wisesip-jni -e normal), and the lock file.
CORE_SOURCES=(Cargo.lock crates/wisesip-jni crates/wisesip-abi crates/wisesip-core crates/wisesip-audio crates/wisesip-crypto
  crates/wisesip-dtls crates/wisesip-e2e-vodozemac crates/wisesip-h264 crates/wisesip-ice crates/wisesip-rtp crates/wisesip-sdp
  crates/wisesip-sip crates/wisesip-srtp-rustcrypto crates/wisesip-tls-rustls crates/wisesip-video)
WS_SIM="${WS_SIM:-$(command -v ws-sim || echo "$HOME/Documents/Projects/.workspace/bin/ws-sim")}"
WS_SIM_ID="${WS_SIM_ID:-wise-sip}"
WEB_PORT="${WISESIP_WEB_PORT:-8098}"
METRO_PORT="${WISESIP_METRO_PORT:-8192}"
# Launch options are honoured by a development build and by a build made with this flag; this script and
# scripts/verify-expo-messenger.sh are the only places that set it. Keep such a release APK on test devices and never share it.
export EXPO_PUBLIC_WISESIP_AUTOMATION=1

usage="usage: scripts/run-expo-messenger.sh (--web|--ios|--android) [--build-only] [--log <file>] [-- <launch query>]"
platform=""
build_only=0
log_file=""
query=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --ios|--android|--web) platform="${1#--}" ;;
    --build-only) build_only=1 ;;
    --log) shift; log_file="${1:?--log needs a file}" ;;
    --) shift; query="${1:-}"; break ;;
    *) echo "unknown option: $1" >&2; echo "$usage" >&2; exit 2 ;;
  esac
  shift
done
[[ -n "$platform" ]] || { echo "$usage" >&2; exit 2; }
[[ -d "$APP/node_modules" ]] || { echo "run-expo-messenger: $APP/node_modules is missing (run: cd $APP && npm ci)" >&2; exit 2; }
mkdir -p "$LOGS"
[[ -n "$log_file" ]] || log_file="$LOGS/run-$platform.log"
: >"$log_file"

PIDS=()
cleanup() {
  local pid
  for pid in ${PIDS[@]+"${PIDS[@]}"}; do kill "$pid" 2>/dev/null || true; done
  [[ $build_only -eq 0 ]] || return 0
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
    echo "run-expo-messenger: $name failed with exit $rc (log: $LOGS/build-$name.log)" >&2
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

# newer_than <file> <path>...: 0 when a file under the paths is newer than <file>.
newer_than() {
  local ref="$1"
  shift
  [[ -n "$(find "$@" -type f -newer "$ref" -not -path '*/target/*' -print -quit 2>/dev/null)" ]]
}

# ensure_android_core: builds the jniLibs when one is missing or a source of the JNI library is newer than the oldest of them.
ensure_android_core() {
  local lib oldest=""
  for lib in "$JNI_LIBS"/arm64-v8a/libwisesip_jni.so "$JNI_LIBS"/x86_64/libwisesip_jni.so; do
    if [[ ! -f "$lib" ]]; then oldest=""; break; fi
    if [[ -z "$oldest" || "$lib" -ot "$oldest" ]]; then oldest="$lib"; fi
  done
  if [[ -z "$oldest" ]] || newer_than "$oldest" "${CORE_SOURCES[@]}"; then
    build_logged android-core scripts/build-android-core.sh
  fi
}

# build_ios_app: expo run:ios builds, installs and starts the app with its own Metro on $METRO_PORT, and then stays in the
# foreground; once it says the logs follow, the build is done and that process (its pid) is stopped.
build_ios_app() {
  local log="$LOGS/build-ios.log" pid waited=0
  echo "==> ios (log: $log)" >&2
  # expo run:ios installs the pods again when their versions change, not when the module, or the Swift SDK that it is built from,
  # has a new source file.
  local source note pods
  for source in platforms/expo/wisesip-expo/ios/*.swift $(find platforms/swift/Sources/WiseSip -name "*.swift"); do
    [[ ! -d "$APP/ios/Pods" ]] || grep -qF "/* $(basename "$source") */" "$APP/ios/Pods/Pods.xcodeproj/project.pbxproj" \
      || { build_logged pods bash -c "cd '$APP/ios' && LANG=en_US.UTF-8 LC_ALL=en_US.UTF-8 pod install"
        # The build unpacks the Debug or the Release archives of React Native, Hermes and Expo's modules by a note beside each. The
        # install drops the notes or writes "debug" over what a Release build left there: a Debug build then does not link, or the
        # app ends at its start. A note that is neither makes that build unpack the right ones.
        pods="$APP/ios/Pods"
        for note in "$pods"/{React-Core-prebuilt,ReactNativeDependencies,hermes-engine} "$pods"/Expo*/artifacts; do
          [[ ! -d "$note" ]] || printf unknown >"$note/.last_build_configuration"
        done
        break; }
  done
  ( cd "$APP" && exec env CI=1 ./node_modules/.bin/expo run:ios --device "$UDID" --port "$METRO_PORT" ) >"$log" 2>&1 &
  pid=$!
  until grep -q 'Logs for your project will appear below' "$log"; do
    if ! kill -0 "$pid" 2>/dev/null; then
      local rc=0; wait "$pid" || rc=$?
      tail -n 30 "$log" >&2
      echo "run-expo-messenger: the iOS build failed with exit $rc (log: $log)" >&2
      exit 1
    fi
    (( waited >= 2400 )) && { kill "$pid" 2>/dev/null || true; echo "run-expo-messenger: the iOS build took over 40 min (log: $log)" >&2; exit 1; }
    sleep 1
    waited=$((waited + 1))
  done
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
}

run_ios() {
  [[ -x "$WS_SIM" ]] || { echo "run-expo-messenger: ws-sim not found at $WS_SIM (set WS_SIM)" >&2; exit 2; }
  UDID="$("$WS_SIM" "$WS_SIM_ID")"
  [[ -n "$UDID" ]] || { echo "run-expo-messenger: ws-sim $WS_SIM_ID gave no device" >&2; exit 2; }
  if [[ ! -d platforms/swift/WiseSipCore.xcframework/ios-arm64-simulator ]]; then
    build_logged xcframework scripts/build-apple-xcframework.sh
  fi
  local marker="$LOGS/ios-debug.$UDID.$METRO_PORT"
  # The JavaScript comes from Metro each time; only the native module's sources and the app config need a new build.
  if [[ ! -f "$marker" || "${WISESIP_EXPO_REBUILD:-0}" == 1 ]] \
    || newer_than "$marker" platforms/expo/wisesip-expo/ios platforms/expo/wisesip-expo/plugin "$APP/app.json" "$APP/package.json" \
      platforms/swift/Sources/WiseSip; then
    build_ios_app
    : >"$marker"
  fi
  if [[ $build_only -eq 1 ]]; then
    echo "BUILT ios $UDID" | tee -a "$log_file"
    return 0
  fi
  local args=() pair pairs=()
  [[ -z "$query" ]] || IFS='&' read -r -a pairs <<<"$query"
  for pair in ${pairs[@]+"${pairs[@]}"}; do
    [[ "$pair" == *=* ]] && args+=("-${pair%%=*}" "${pair#*=}")
  done
  xcrun simctl terminate "$UDID" "$IOS_BUNDLE" >/dev/null 2>&1 || true
  # shellcheck disable=SC2016  # $1 and $2 are for the inner shell
  follow bash -c 'cd "$1" && exec env CI=1 ./node_modules/.bin/expo start --port "$2"' _ "$APP" "$METRO_PORT"
  local waited=0
  # The exact port: a Metro that came up on another port (this one was taken) is not the one the app was built for.
  until grep -Eq "Waiting on http://[^ ]*:$METRO_PORT([^0-9]|$)" "$log_file"; do
    (( waited >= 120 )) && { echo "run-expo-messenger: Metro did not come up on port $METRO_PORT within 120 s (log: $log_file)" >&2; exit 1; }
    sleep 1
    waited=$((waited + 1))
  done
  # After a build expo run:ios starts the app too, on a slow Mac only now: that one has not got the arguments.
  follow xcrun simctl launch --terminate-running-process --console "$UDID" "$IOS_BUNDLE" ${args[@]+"${args[@]}"}
  echo "LAUNCHED ios $UDID" >>"$log_file"
}

run_android() {
  ensure_android_core
  local apk="$APP/android/app/build/outputs/apk/release/app-release.apk"
  # The release APK holds the JavaScript, so any source newer than it means a new build.
  local flagged="$LOGS/android-automation.built"
  # An APK that is newer than the marker of this script's own build was not made by it (it may lack the flag): build again.
  if [[ ! -f "$apk" || ! -f "$flagged" || "$apk" -nt "$flagged" || "${WISESIP_EXPO_REBUILD:-0}" == 1 ]] \
    || newer_than "$apk" "$APP/src" "$APP/index.ts" "$APP/app.json" "$APP/package.json" "$APP/assets" platforms/expo/wisesip-expo/src \
      platforms/expo/wisesip-expo/android/src platforms/expo/wisesip-expo/android/build.gradle platforms/expo/wisesip-expo/plugin \
      platforms/android/wisesip/src/main/kotlin "$JNI_LIBS"; then
    [[ -d "$APP/android" ]] || build_logged android-prebuild bash -c "cd $APP && CI=1 npx expo prebuild -p android --no-install"
    # Gradle does not track EXPO_PUBLIC_WISESIP_AUTOMATION, so a bundle made without it (a release build of the app) would
    # count as up to date: its outputs go first, and the JavaScript is bundled again with the flag.
    rm -rf "$APP/android/app/build/generated/assets/react/release" "$APP/android/app/build/generated/res/react/release"
    build_logged android bash -c "cd $APP/android && ./gradlew :app:assembleRelease"
    : >"$flagged"
  fi
  [[ -f "$apk" ]] || { echo "run-expo-messenger: no APK at $apk after the build" >&2; exit 1; }
  if [[ $build_only -eq 1 ]]; then
    echo "BUILT android $apk" | tee -a "$log_file"
    return 0
  fi
  scripts/android-emulator.sh >&2
  : "${ANDROID_HOME:?run-expo-messenger: ANDROID_HOME is not set}"
  local adb="$ANDROID_HOME/platform-tools/adb" serial="" candidate
  # Only an emulator, as the gate (verify-expo-messenger.sh emulator_serial): android-emulator.sh takes any attached device,
  # and this build carries the automation flag, so it must never go to a phone. ANDROID_SERIAL then names it for every adb call.
  for candidate in ${WISESIP_ANDROID_SERIAL:-${ANDROID_SERIAL:-$("$adb" devices | awk 'NR > 1 && $2 == "device" {print $1}')}}; do
    [[ "$candidate" == emulator-* ]] || continue
    [[ "$("$adb" -s "$candidate" shell getprop ro.kernel.qemu 2>/dev/null | tr -d '\r')" == 1 ]] || continue
    [[ "$("$adb" -s "$candidate" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == 1 ]] || continue
    serial="$candidate"
    break
  done
  [[ -n "$serial" ]] || { echo "run-expo-messenger: no booted emulator (a phone is never used; start one, or detach the phone so one is started)" >&2; exit 2; }
  export ANDROID_SERIAL="$serial"
  ADB="$adb"
  "$ADB" install -r "$apk" >"$LOGS/build-android-install.log" 2>&1 \
    || { cat "$LOGS/build-android-install.log" >&2; exit 1; }
  "$ADB" shell am force-stop "$ANDROID_PACKAGE" >/dev/null
  # The log is read from the emulator's clock rather than cleared: logcat -c fails now and then on API 26
  # ("failed to clear the 'main' log"), as in run-expo-sample.sh.
  local since
  since="$("$ADB" shell "date +'%m-%d %H:%M:%S.000'" | tr -d '\r')"
  follow "$ADB" logcat -v time -T "$since" ReactNativeJS:V '*:S'
  "$ADB" shell am start -a android.intent.action.VIEW -d "'$SCHEME://launch?$query'" "$ANDROID_PACKAGE" >/dev/null
  echo "LAUNCHED android" >>"$log_file"
}

run_web() {
  local dist=dist-run
  build_logged web bash -c "cd $APP && CI=1 npx expo export -p web --output-dir $dist"
  if [[ $build_only -eq 1 ]]; then
    echo "BUILT web $APP/$dist" | tee -a "$log_file"
    return 0
  fi
  follow node "platforms/expo/verify/scripts/serve-dist.mjs" "$WEB_PORT" "$APP/$dist"
  sleep 1
  echo "LAUNCHED web http://127.0.0.1:$WEB_PORT/${query:+?$query}" >>"$log_file"
  command -v open >/dev/null && open "http://127.0.0.1:$WEB_PORT/${query:+?$query}" || true
}

"run_$platform"
[[ $build_only -eq 0 ]] || exit 0
show_log
wait
