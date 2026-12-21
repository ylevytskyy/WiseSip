#!/usr/bin/env bash
# Run the Expo sample (platforms/expo/wise_sip_demo) for a live demo: a plain expo run with no launch steps and no automation.
# Usage: scripts/demo-expo-sample.sh --ios|--android [--device [NAME]] [--release]
#   --ios       expo run:ios (the Simulator, or a device chosen with --device)
#   --android   expo run:android (the running emulator or a connected phone)
#   --device    pick the device: with NAME that device (Simulator name, iPhone name or Android serial), without one Expo asks
#   --release   iOS Release configuration / Android release variant (the JavaScript is bundled in; no Metro needed afterwards)
# The app starts empty: add an account in its account editor (server, user, password) and call from the dialer.
# The build never has EXPO_PUBLIC_WISESIP_AUTOMATION (it is removed here), so a --release build ignores deep links and launch
# arguments; a debug build still honours them (__DEV__). For scripted runs with launch steps use scripts/run-expo-sample.sh.
# Builds what is missing first: the iOS slices of WiseSipCore.xcframework, the Android core (jniLibs), the sample's node_modules.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
SAMPLE=platforms/expo/wise_sip_demo
unset EXPO_PUBLIC_WISESIP_AUTOMATION

usage() { echo "usage: scripts/demo-expo-sample.sh --ios|--android [--device [NAME]] [--release]" >&2; exit 2; }

platform=""
release=0
device=0
device_name=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --ios|--android) platform="${1#--}" ;;
    --release) release=1 ;;
    --device)
      device=1
      if [[ $# -gt 1 && "$2" != --* ]]; then device_name="$2"; shift; fi ;;
    *) echo "unknown option: $1" >&2; usage ;;
  esac
  shift
done
[[ -n "$platform" ]] || usage

case "$platform" in
  ios)
    if [[ ! -d platforms/swift/WiseSipCore.xcframework/ios-arm64 || ! -d platforms/swift/WiseSipCore.xcframework/ios-arm64-simulator ]]; then
      echo "==> building WiseSipCore.xcframework (iOS device and Simulator slices)" >&2
      scripts/build-apple-xcframework.sh
    fi ;;
  android)
    if ! ls platforms/android/wisesip/src/main/jniLibs/*/libwisesip_jni.so >/dev/null 2>&1; then
      echo "==> building the Android core" >&2
      scripts/build-android-core.sh
    fi ;;
esac

# scripts/run-expo-sample.sh builds the same Android project with the automation flag and leaves this marker. Gradle doesn't
# track environment variables, so it could reuse that flagged JavaScript bundle: remove the build output and the marker
# (that script then builds again with its flag).
STALE_MARKER=.logs/expo-sample/android-automation.built
if [[ "$platform" == android && -f "$STALE_MARKER" ]]; then
  echo "==> removing the Android build made by scripts/run-expo-sample.sh (it has the automation flag)" >&2
  rm -rf "$SAMPLE/android/app/build"
  rm -f "$STALE_MARKER"
fi

cd "$SAMPLE"
if [[ ! -d node_modules ]]; then
  echo "==> installing the sample's dependencies" >&2
  if [[ -f bun.lock ]] && command -v bun >/dev/null; then bun install; else npm install; fi
fi

args=(expo "run:$platform")
if [[ $device -eq 1 ]]; then
  args+=(--device)
  [[ -z "$device_name" ]] || args+=("$device_name")
fi
if [[ $release -eq 1 ]]; then
  if [[ "$platform" == ios ]]; then args+=(--configuration Release); else args+=(--variant release); fi
fi
exec npx "${args[@]}"
