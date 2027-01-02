#!/usr/bin/env bash
# Tests of scripts/check-sdk.sh's judge: a test that was skipped without being named is red. Nothing is built.
# Usage: scripts/tests/check-sdk.sh. Exit 0: all pass; 1: a test failed.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
number() { find "$@" -name '*.json' | wc -l | tr -d ' '; }
cd "$ROOT_DIR/conformance"
ALL="CONFORMANCE TOTAL pass=$(number scenarios bridge messages) skip=0 fail=0"
TWO="CONFORMANCE TOTAL pass=$(number scenarios bridge) skip=0 fail=0"

failed=0
# run <name> <expected exit> <text the output must hold> <sdk> <lines of the log...>
run() {
  local name="$1" want="$2" text="$3" sdk="$4" out rc=0; shift 4
  printf '%s\n' "$@" >"$WORK/log"
  out="$("$ROOT_DIR/scripts/check-sdk.sh" "$sdk" --judge "$WORK/log" 2>&1)" || rc=$?
  if [[ $rc -eq $want && "$out" == *"$text"* ]]; then echo "ok   $name"
  else echo "FAIL $name: exit $rc (wanted $want), wanted '$text' in: $out"; failed=1; fi
}

run "swift: the named tests may skip" 0 "PASS swift" swift "$ALL" '􀙟  Test accountOverTLSRegistersWithThePBXsCA() skipped: "set WISESIP_PBX_TLS=1"' '􀙟  Test theRealCamerasBuffersHoldWhatTheABIReads() skipped: "opens the real device"'
run "swift: another skipped test fails and is named" 1 "aCallHasSound" swift "$ALL" '􀙟  Test aCallHasSound() skipped: "run through scripts/with-testproxy.sh"'
run "swift: a skipped suite fails" 1 "PhoneTests" swift "$ALL" '􀙟  Suite PhoneTests skipped.'
run "kotlin: the named tests may skip" 0 "PASS kotlin" kotlin "    $ALL" 'TlsTest > anAccountOverTlsRegistersWithThePbxsCa SKIPPED'
run "kotlin: another skipped test fails and is named" 1 "SessionTest > aCallHasSound" kotlin "    $ALL" 'SessionTest > aCallHasSound SKIPPED'
run "dotnet: no skipped test" 0 "PASS dotnet" dotnet " $TWO" '  Passed WiseSip.Tests.A.b [1 ms]'
run "dotnet: a skipped test fails and is named" 1 "WiseSip.Tests.A.b" dotnet " $TWO" '  Skipped WiseSip.Tests.A.b [1 ms]'
run "python: no skipped test" 0 "PASS python" python "$TWO" '= 430 passed in 430.24s ='
run "python: a skipped test fails and is named" 1 "test_example.py" python "$TWO" 'SKIPPED [1] tests/test_example.py:87: no source tree' '= 429 passed, 1 skipped in 1.00s ='
run "python: the two scenarios of messages are not its own" 1 "the conformance scenarios" python "$ALL"
run "swift: the scenarios of messages are wanted" 1 "the conformance scenarios" swift "$TWO"
run "an unknown SDK is a usage error" 2 "unknown SDK: perl" perl "$ALL"
exit "$failed"
