#!/usr/bin/env bash
# Tests of scripts/demo-expo-sample.sh. The script runs in a scratch copy of the repository layout with stub build scripts and
# stub npx/bun on PATH: nothing is built, installed or launched.
# Usage: scripts/tests/demo-expo-sample.sh. Exit 0: all pass; 1: a test failed.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
fails=0

# fake_root <dir>: the repository layout the script needs; stubs append their name, arguments and the flag to $dir/calls.log.
fake_root() {
  local dir="$1"
  mkdir -p "$dir/scripts" "$dir/bin" "$dir/platforms/expo/wise_sip_demo/node_modules" \
    "$dir/platforms/swift/WiseSipCore.xcframework/ios-arm64" "$dir/platforms/swift/WiseSipCore.xcframework/ios-arm64-simulator" \
    "$dir/platforms/android/wisesip/src/main/jniLibs/arm64-v8a"
  : >"$dir/platforms/android/wisesip/src/main/jniLibs/arm64-v8a/libwisesip_jni.so"
  cp "$ROOT_DIR/scripts/demo-expo-sample.sh" "$dir/scripts/"
  local name
  # shellcheck disable=SC2016  # the stub expands these when it runs, not here
  for name in scripts/build-apple-xcframework.sh scripts/build-android-core.sh bin/npx bin/bun bin/npm; do
    printf '#!/usr/bin/env bash\necho "%s $* flag=${EXPO_PUBLIC_WISESIP_AUTOMATION-unset} cwd=${PWD##*/}" >>"%s/calls.log"\n' \
      "${name##*/}" "$dir" >"$dir/$name"
    chmod +x "$dir/$name"
  done
}

# run_case <name> <dir> <args...>: runs the copy with the stubs first on PATH and the automation flag set, as a shell that ran
# the verify script would have it; exit code in $rc.
run_case() {
  local dir="$2"
  shift 2
  rc=0
  PATH="$dir/bin:$PATH" EXPO_PUBLIC_WISESIP_AUTOMATION=1 "$dir/scripts/demo-expo-sample.sh" "$@" >"$dir/out.log" 2>&1 || rc=$?
}

check() {
  local name="$1" ok="$2"
  if [[ "$ok" == 1 ]]; then echo "PASS $name"; else echo "FAIL $name"; sed 's/^/    /' "$3" 2>/dev/null || true; fails=$((fails + 1)); fi
}

has() { grep -qF -- "$2" "$1" 2>/dev/null; }

# 1. No platform: usage, exit 2, nothing run.
d="$WORK/usage"; fake_root "$d"; run_case usage "$d"
check "no platform exits 2 and runs nothing" "$([[ $rc -eq 2 && ! -f $d/calls.log ]] && echo 1 || echo 0)" "$d/out.log"

# 2. iOS: expo run:ios in the sample, the automation flag removed, no core build when the slices are there.
d="$WORK/ios"; fake_root "$d"; run_case ios "$d" --ios
check "ios runs expo run:ios without the automation flag" \
  "$([[ $rc -eq 0 ]] && has "$d/calls.log" "npx expo run:ios flag=unset cwd=wise_sip_demo" && ! has "$d/calls.log" build-apple && echo 1 || echo 0)" "$d/calls.log"

# 3. iOS on a named device, Release configuration.
d="$WORK/ios-device"; fake_root "$d"; run_case ios-device "$d" --ios --device "Lion iPhone" --release
check "ios --device NAME --release passes them to expo" \
  "$([[ $rc -eq 0 ]] && has "$d/calls.log" "npx expo run:ios --device Lion iPhone --configuration Release flag=unset" && echo 1 || echo 0)" "$d/calls.log"

# 4. iOS with a device slice missing: the xcframework is built first.
d="$WORK/ios-build"; fake_root "$d"; rm -rf "$d/platforms/swift/WiseSipCore.xcframework/ios-arm64"; run_case ios-build "$d" --ios
check "ios builds the xcframework when a slice is missing" \
  "$([[ $rc -eq 0 ]] && has "$d/calls.log" "build-apple-xcframework.sh  flag=unset" && echo 1 || echo 0)" "$d/calls.log"

# 5. Android: the core is built when jniLibs are missing, then expo run:android --variant release.
d="$WORK/android"; fake_root "$d"; rm -rf "$d/platforms/android/wisesip/src/main/jniLibs"; run_case android "$d" --android --release
check "android builds the core and runs the release variant" \
  "$([[ $rc -eq 0 ]] && has "$d/calls.log" "build-android-core.sh" && has "$d/calls.log" "npx expo run:android --variant release flag=unset cwd=wise_sip_demo" && echo 1 || echo 0)" "$d/calls.log"

# 6. Dependencies missing and a bun.lock: bun install in the sample before the run.
d="$WORK/install"; fake_root "$d"; rm -rf "$d/platforms/expo/wise_sip_demo/node_modules"; : >"$d/platforms/expo/wise_sip_demo/bun.lock"
run_case install "$d" --ios
check "missing node_modules with bun.lock runs bun install first" \
  "$([[ $rc -eq 0 ]] && [[ "$(head -1 "$d/calls.log")" == "bun install flag=unset cwd=wise_sip_demo" ]] && echo 1 || echo 0)" "$d/calls.log"

# 8. Bare --device before --release: Expo asks for the device, --release still applies.
d="$WORK/bare-device"; fake_root "$d"; run_case bare-device "$d" --ios --device --release
check "bare --device keeps --release" \
  "$([[ $rc -eq 0 ]] && has "$d/calls.log" "npx expo run:ios --device --configuration Release flag=unset" && echo 1 || echo 0)" "$d/calls.log"

# 9. Android on a named device.
d="$WORK/android-device"; fake_root "$d"; run_case android-device "$d" --android --device emulator-5554
check "android --device SERIAL passes it to expo" \
  "$([[ $rc -eq 0 ]] && has "$d/calls.log" "npx expo run:android --device emulator-5554 flag=unset" && echo 1 || echo 0)" "$d/calls.log"

# 10. Dependencies missing, bun.lock present but no bun on PATH: npm install.
d="$WORK/npm"; fake_root "$d"; rm -rf "$d/platforms/expo/wise_sip_demo/node_modules" "$d/bin/bun"; : >"$d/platforms/expo/wise_sip_demo/bun.lock"
rc=0; PATH="$d/bin:/usr/bin:/bin" EXPO_PUBLIC_WISESIP_AUTOMATION=1 "$d/scripts/demo-expo-sample.sh" --ios >"$d/out.log" 2>&1 || rc=$?
check "without bun it falls back to npm install" \
  "$([[ $rc -eq 0 ]] && [[ "$(head -1 "$d/calls.log")" == "npm install flag=unset cwd=wise_sip_demo" ]] && echo 1 || echo 0)" "$d/calls.log"

# 11. An Android release after scripts/run-expo-sample.sh (its marker exists): the flagged build output is removed first, and
# the marker too, so that script builds again with its flag next time.
d="$WORK/android-stale"; fake_root "$d"; mkdir -p "$d/.logs/expo-sample" "$d/platforms/expo/wise_sip_demo/android/app/build/generated"
: >"$d/.logs/expo-sample/android-automation.built"
run_case android-stale "$d" --android --release
check "android --release after a flagged build removes app/build and the marker" \
  "$([[ $rc -eq 0 && ! -e $d/platforms/expo/wise_sip_demo/android/app/build && ! -e $d/.logs/expo-sample/android-automation.built ]] && echo 1 || echo 0)" "$d/out.log"

# 12. Without the marker the Android build output is kept.
d="$WORK/android-keep"; fake_root "$d"; mkdir -p "$d/platforms/expo/wise_sip_demo/android/app/build/generated"
run_case android-keep "$d" --android --release
check "android --release without the marker keeps app/build" \
  "$([[ $rc -eq 0 && -d $d/platforms/expo/wise_sip_demo/android/app/build ]] && echo 1 || echo 0)" "$d/out.log"

# 7. An unknown option: exit 2.
d="$WORK/unknown"; fake_root "$d"; run_case unknown "$d" --ios --bogus
check "unknown option exits 2" "$([[ $rc -eq 2 && ! -f $d/calls.log ]] && echo 1 || echo 0)" "$d/out.log"

[[ $fails -eq 0 ]] || { echo "$fails test(s) failed"; exit 1; }
echo "all passed"
