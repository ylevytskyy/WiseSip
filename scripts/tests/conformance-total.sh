#!/usr/bin/env bash
# Tests of scripts/conformance-total.sh: a runner passes only when it played every scenario file there is.
# Usage: scripts/tests/conformance-total.sh. Exit 0: all pass; 1: a test failed.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/scenarios" "$WORK/bridge" "$WORK/empty"
touch "$WORK/scenarios/01-a.json" "$WORK/scenarios/02-b.json" "$WORK/scenarios/README.md" "$WORK/bridge/03-c.json"

failed=0
# run <name> <expected exit> <text the output must hold> <the log's content> <directories...>
run() {
  local name="$1" want="$2" text="$3" out rc=0; printf '%b' "$4" >"$WORK/log"; shift 4
  out="$("$ROOT_DIR/scripts/conformance-total.sh" "$WORK/${LOG:-log}" "${@/#/$WORK/}" 2>&1)" || rc=$?
  if [[ $rc -eq $want && "$out" == *"$text"* ]]; then echo "ok   $name"
  else echo "FAIL $name: exit $rc (wanted $want), wanted '$text' in: $out"; failed=1; fi
}
FULL='CONFORMANCE 01-a PASS\nCONFORMANCE TOTAL pass=3 skip=0 fail=0\n'

run "every scenario file played passes" 0 "3 of 3" "$FULL" scenarios bridge
run "the indented line of a test tool counts" 0 "3 of 3" "    CONFORMANCE TOTAL pass=3 skip=0 fail=0\n" scenarios bridge
run "a Windows line end does not matter" 0 "3 of 3" "CONFORMANCE TOTAL pass=3 skip=0 fail=0\r\n" scenarios bridge
run "fewer scenarios than files fails" 1 "wanted pass=3 skip=0 fail=0" "CONFORMANCE TOTAL pass=2 skip=0 fail=0\n" scenarios bridge
run "more scenarios than files fails" 1 "wanted pass=2 skip=0 fail=0" "$FULL" scenarios
run "a number that only begins alike fails" 1 "wanted pass=3" "CONFORMANCE TOTAL pass=3 skip=0 fail=01\n" scenarios bridge
run "a skipped scenario fails and is named" 1 "CONFORMANCE 02-b SKIP no server" "CONFORMANCE 02-b SKIP no server\nCONFORMANCE TOTAL pass=2 skip=1 fail=0\n" scenarios bridge
run "a failed scenario fails and is named" 1 "CONFORMANCE 02-b FAIL late" "CONFORMANCE 02-b FAIL late\nCONFORMANCE TOTAL pass=2 skip=0 fail=1\n" scenarios bridge
run "a runner that did not run fails" 1 "no CONFORMANCE TOTAL" "all tests passed\n" scenarios bridge
run "two totals fail, they cannot be told apart" 1 "2 CONFORMANCE TOTAL" "$FULL$FULL" scenarios bridge
run "a directory without a scenario fails" 2 "no scenario in" "$FULL" scenarios bridge empty
run "a directory that does not exist fails" 2 "no scenario in" "$FULL" scenarios bridge gone
LOG=nowhere run "a missing log fails" 2 "cannot read" "" scenarios bridge
run "no directory is a usage error" 2 "usage" "$FULL"
exit "$failed"
