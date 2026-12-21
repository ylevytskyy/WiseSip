#!/usr/bin/env bash
# Tests of ios_test_totals_ok (scripts/sdk-stages/ios.sh): the iOS test run counts, so a removed or compiled-out suite fails the stage.
# Usage: scripts/tests/ios-test-totals.sh. Exit 0: all pass; 1: a test failed.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck disable=SC1091  # sourced by path at run time
source "$ROOT_DIR/scripts/sdk-stages/ios.sh"

failed=0
check() {  # <name> <expected exit> <log text> [expected total]
  local log code=0
  log="$(mktemp)"
  printf '%s\n' "$3" >"$log"
  ios_test_totals_ok "$log" "${4:-62}" || code=$?
  rm -f "$log"
  if [[ "$code" == "$2" ]]; then
    echo "ok   $1"
  else
    echo "FAIL $1: expected exit $2, got $code"
    failed=1
  fi
}

SUITES='✔ Suite AudioSessionTests passed after 0.245 seconds.
✔ Suite SystemCallControllerTests passed after 0.207 seconds.'
RUNS='✔ Test run with 40 tests in 7 suites passed after 11.397 seconds.
✔ Test run with 14 tests in 1 suite passed after 41.059 seconds.
✔ Test run with 8 tests in 1 suite passed after 0.208 seconds.'

check "the expected total and both suites pass" 0 "$SUITES
$RUNS"
check "a bundle whose tests are gone (one run line less) fails" 1 "$SUITES
$(sed '3d' <<<"$RUNS")"
check "fewer tests in a run fail" 1 "$SUITES
${RUNS//with 8 tests/with 4 tests}"
check "more tests than expected fail too (the number is kept in step)" 1 "$SUITES
$RUNS" 61
check "a suite that did not report passed fails" 1 "$(sed '2d' <<<"$SUITES")
$RUNS"
check "a failed test fails" 1 "$SUITES
$RUNS
✘ Test x() failed after 0.1 seconds with 1 issue."
check "a skipped test fails" 1 "$SUITES
$RUNS
↩ Test y() skipped."

exit "$failed"
