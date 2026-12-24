#!/usr/bin/env bash
# Tests of android_quickstart (scripts/sdk-stages/android.sh): the host calls the sample app once the PBX has the app's registration,
# however late it comes, and not at all when it never comes. A registration left by an earlier phone does not count. The PBX, the emulator and the caller are stand-ins.
# Usage: scripts/tests/android-quickstart-wait.sh. Exit 0: all pass; 1: a test failed.
# shellcheck disable=SC2329,SC2034  # the functions are called, and the variables read, by android_quickstart
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck disable=SC1091  # sourced by path at run time
source "$ROOT_DIR/scripts/sdk-stages/android.sh"

WORK="$(mktemp -d)"
trap 'rm -rf "${WORK:?}"' EXIT
cd "$WORK"
mkdir -p .logs target/release platform-tools
ANDROID_HOME="$WORK"
ANDROID_QS_REGISTER_SECONDS=8
printf '#!/bin/sh\necho picture\n' >platform-tools/adb
# The caller: the PBX refuses a call to a phone it does not know.
printf '#!/bin/sh\n[ -e registered ] && echo answered >call || echo refused >call\n' >target/release/wisesip
chmod +x platform-tools/adb target/release/wisesip

LATE=0  # seconds from the app's start to its registration; "never"
run_logged() {
  [[ "$1" == android-quickstart-second && "$LATE" != never ]] || return 0
  (sleep "$LATE"; touch registered) &
}
docker() {
  if [[ "$*" == *"database del "* ]]; then rm -f leftover; return 0; fi
  if [[ -e registered || -e leftover ]]; then echo '/registrar/contact/1047;@0a1b2c: {"uri":"sip:1047@10.0.2.16"}';
  else echo '0 results found.'; fi
}
android_qs_quit() { :; }
# The first run calls the echo by itself; in the second one the app has a call when the caller was not refused.
runs=0
android_qs_wait() {
  runs=$((runs + 1))
  [[ $runs -gt 1 ]] || { echo first >.logs/android-quickstart.log; return 0; }
  for _ in $(seq 1 20); do [[ -s call ]] && break; sleep 0.1; done
  echo 'QUICKSTART_STATE incoming' >.logs/android-quickstart.log
  [[ "$(cat call)" == answered ]]
}

failed=0
check() {  # <name> <seconds or never> <expected exit> <expected call> [text of the reason] [leftover]
  local code=0 call
  LATE="$2" runs=0 STAGE_REASON=""
  rm -f registered call leftover
  [[ -z "${6:-}" ]] || touch leftover
  android_quickstart || code=$?
  wait
  call="$(cat call 2>/dev/null || echo none)"
  if [[ "$code" == "$3" && "$call" == "$4" && "$STAGE_REASON" == *"${5:-}"* ]]; then
    echo "ok   $1"
  else
    echo "FAIL $1: exit $code (want $3), call $call (want $4), reason: $STAGE_REASON"
    failed=1
  fi
}

check "an app that registers at once is called" 0 0 answered
check "an app that registers after 5 s is called then, not before" 5 0 answered
check "an app that never registers is not called, and the reason says so" never 1 none "did not register"
check "a registration left by an earlier phone does not count" 5 0 answered "" leftover
exit "$failed"
