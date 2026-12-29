#!/usr/bin/env bash
# Usage: scripts/run-android-quickstart.sh [name=value ...]
# Builds the standalone quickstart app (platforms/android/sample), installs it on the attached device or emulator (every
# runtime permission granted) and starts it with the given extras. The extras: user, password, server, port, synthetic
# (true), auto_call (a number), auto_answer (true), no_telecom (true), and the others named in its MainActivity.kt. Its log is: adb logcat -s WiseSipQuickstart.
# A device that is not attached is not started here: scripts/android-emulator.sh does that.
# Target: ANDROID_SERIAL when set (it must be attached); when unset, the one attached device only if it is an emulator
# (emulator-*). Several devices, none, or a lone physical phone without ANDROID_SERIAL: exit 2 before anything is built.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

: "${ANDROID_HOME:?run-android-quickstart: ANDROID_HOME is not set}"
adb="$ANDROID_HOME/platform-tools/adb"
package=org.wisesip.sample

extras=()
for pair in "$@"; do
  [[ "$pair" == *=* ]] || { echo "run-android-quickstart: not name=value: $pair" >&2; exit 2; }
  extras+=(--es "${pair%%=*}" "${pair#*=}")
done

attached=()
while IFS= read -r line; do attached+=("$line"); done < <("$adb" devices | awk 'NR > 1 && $2 == "device" { print $1 }')
if [[ -n "${ANDROID_SERIAL:-}" ]]; then
  serial="$ANDROID_SERIAL"
  found=0
  for d in ${attached[@]+"${attached[@]}"}; do [[ "$d" == "$serial" ]] && found=1; done
  [[ "$found" == 1 ]] || { echo "run-android-quickstart: ANDROID_SERIAL=$serial is not attached as a device (adb devices)" >&2; exit 2; }
elif [[ ${#attached[@]} -eq 0 ]]; then
  echo "run-android-quickstart: no device attached; start an emulator with scripts/android-emulator.sh" >&2; exit 2
elif [[ ${#attached[@]} -gt 1 ]]; then
  echo "run-android-quickstart: several devices attached (${attached[*]}) and ANDROID_SERIAL is unset; set ANDROID_SERIAL" >&2; exit 2
elif [[ "${attached[0]}" != emulator-* ]]; then
  echo "run-android-quickstart: the only device is ${attached[0]}, not an emulator; set ANDROID_SERIAL to use it on purpose" >&2; exit 2
else
  serial="${attached[0]}"
fi
adb=("$adb" -s "$serial")

platforms/android/sample/gradlew -p platforms/android/sample assembleDebug
"${adb[@]}" shell am force-stop "$package" >/dev/null 2>&1 || true
"${adb[@]}" install -r -g platforms/android/sample/build/outputs/apk/debug/sample-debug.apk
"${adb[@]}" logcat -c
"${adb[@]}" shell am start -n "$package/.MainActivity" ${extras[@]+"${extras[@]}"}
