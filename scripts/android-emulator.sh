#!/usr/bin/env bash
# Usage: scripts/android-emulator.sh [--stop]
# Makes sure an Android device is attached and booted. When one is, it is used as it is. When none is, the first AVD
# (or the one named by WISESIP_AVD) is started headless and the script waits for sys.boot_completed, and then until Android has
# started its own apps: for about half a minute they leave a call too little processor time for its sound and pictures.
# The emulator it starts is recorded in .logs/android-emulator.pid and, with its serial, in .logs/android-emulator.started
# (the second file exists only when this run started the emulator). A pid file whose process is gone is removed at start.
# An emulator that was already running is never touched.
# --stop: stops the emulator of .logs/android-emulator.started (nothing else) and removes both files. Exit 0 always.
# Exit 0: a device is booted. 2: no SDK, no AVD, or the boot did not finish in time (no device in 120 s, or 360 s to boot).
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

: "${ANDROID_HOME:?android-emulator: ANDROID_HOME is not set}"
adb="$ANDROID_HOME/platform-tools/adb"
emulator="$ANDROID_HOME/emulator/emulator"
[[ -x "$adb" ]] || { echo "android-emulator: no adb at $adb" >&2; exit 2; }

PID_FILE=.logs/android-emulator.pid
STARTED_FILE=.logs/android-emulator.started

if [[ "${1:-}" == --stop ]]; then
  if [[ -f "$STARTED_FILE" ]]; then
    pid="$(cat "$PID_FILE" 2>/dev/null || true)"
    started_serial="$(sed -n 2p "$STARTED_FILE")"
    [[ -z "$started_serial" ]] || "$adb" -s "$started_serial" emu kill >/dev/null 2>&1 || true
    if [[ -n "$pid" ]]; then
      for _ in $(seq 1 20); do kill -0 "$pid" 2>/dev/null || break; sleep 1; done
      if kill -0 "$pid" 2>/dev/null; then
        kill "$pid" 2>/dev/null || true
        for _ in $(seq 1 10); do kill -0 "$pid" 2>/dev/null || break; sleep 1; done
        ! kill -0 "$pid" 2>/dev/null || kill -9 "$pid" 2>/dev/null || true
      fi
    fi
    rm -f "$PID_FILE" "$STARTED_FILE"
    echo "android-emulator: stopped the emulator this run started"
  fi
  exit 0
fi

# A pid file of an emulator that is gone is stale.
if [[ -f "$PID_FILE" ]] && ! kill -0 "$(cat "$PID_FILE" 2>/dev/null || echo 0)" 2>/dev/null; then
  rm -f "$PID_FILE"
fi
rm -f "$STARTED_FILE"

attached() { "$adb" devices | awk 'NR > 1 && $2 == "device" {print $1; exit}'; }

serial="$(attached || true)"
if [[ -z "$serial" ]]; then
  [[ -x "$emulator" ]] || { echo "android-emulator: no emulator at $emulator" >&2; exit 2; }
  avd="${WISESIP_AVD:-$("$emulator" -list-avds | head -n 1)}"
  [[ -n "$avd" ]] || { echo "android-emulator: no AVD (create one with avdmanager)" >&2; exit 2; }
  mkdir -p .logs
  echo "android-emulator: starting $avd"
  "$emulator" -avd "$avd" -no-window -no-audio -no-boot-anim -no-snapshot-save >.logs/android-emulator.log 2>&1 &
  emulator_pid=$!
  echo "$emulator_pid" >"$PID_FILE"
  printf '%s\n' "$emulator_pid" >"$STARTED_FILE" # its serial comes later: --stop works for an interrupted boot too
  disown
  # adb wait-for-device has no timeout of its own: it runs in the background and is cut after 120 s, or when the emulator dies.
  "$adb" wait-for-device &
  waiter=$!
  for _ in $(seq 1 120); do
    kill -0 "$waiter" 2>/dev/null || break
    kill -0 "$emulator_pid" 2>/dev/null || break
    sleep 1
  done
  kill "$waiter" 2>/dev/null || true
  wait "$waiter" 2>/dev/null || true
  serial="$(attached || true)"
  printf '%s\n%s\n' "$emulator_pid" "$serial" >"$STARTED_FILE"
  [[ -n "$serial" ]] || { echo "android-emulator: no device within 120 s (log: .logs/android-emulator.log)" >&2; exit 2; }
fi

# settle: waits until the processors have been at least 60 % idle for 6 s on end. After 120 s it says so and goes on.
settle() {
  local before="" now quiet=0
  for _ in $(seq 1 60); do
    # The first line: "cpu", then the time spent as user, nice, system, idle, iowait, irq, softirq, steal.
    now="$("$adb" -s "$serial" shell head -n 1 /proc/stat 2>/dev/null | tr -d '\r')" || now=""
    if awk -v a="$before" -v b="$now" 'BEGIN {
      n = split(a, x, " "); if (n < 9 || split(b, y, " ") < 9) exit 1
      for (i = 2; i <= 9; i++) all += y[i] - x[i]
      idle = y[5] + y[6] - x[5] - x[6]
      exit !(all > 0 && idle >= 0.6 * all) }'; then quiet=$((quiet + 1)); else quiet=0; fi
    (( quiet < 3 )) || return 0
    before="$now"
    sleep 2
  done
  echo "android-emulator: $serial is still busy with its own apps after 120 s"
}

for _ in $(seq 1 180); do
  if [[ "$("$adb" -s "$serial" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == 1 ]]; then
    [[ ! -f "$STARTED_FILE" ]] || settle
    echo "android-emulator: $serial is booted"
    exit 0
  fi
  sleep 2
done
echo "android-emulator: $serial did not finish booting in 360 s (log: .logs/android-emulator.log)" >&2
exit 2
