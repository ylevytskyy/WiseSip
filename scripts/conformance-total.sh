#!/usr/bin/env bash
# Usage: scripts/conformance-total.sh <log> <scenario directory>...
# Judges the log of one SDK's conformance runner: its one `CONFORMANCE TOTAL` line must say that it passed as many scenarios
# as there are *.json files in the directories, with none skipped or failed. So a runner that did not run, or missed a new
# scenario, is red.
# Exit 0: it did; 1: it did not (the skipped and failed scenarios are printed); 2: usage or setup error.
set -euo pipefail

setup_error() { echo "SETUP ERROR: $*" >&2; exit 2; }
[[ $# -ge 2 ]] || setup_error "usage: scripts/conformance-total.sh <log> <scenario directory>..."
log="$1"; shift
[[ -r "$log" ]] || setup_error "cannot read $log"

files=0
for dir in "$@"; do
  here="$(find "$dir" -maxdepth 1 -name '*.json' 2>/dev/null | wc -l | tr -d ' ')" || here=0
  [[ "$here" -gt 0 ]] || setup_error "no scenario in $dir"
  files=$((files + here))
done

totals="$(tr -d '\r' <"$log" | sed -n 's/^.*\(CONFORMANCE TOTAL .*\)$/\1/p')"
count="$(grep -c . <<<"$totals" || true)"
want="pass=$files skip=0 fail=0"
if [[ "$count" -eq 0 ]]; then
  echo "no CONFORMANCE TOTAL in $log: the runner did not run to its end"
elif [[ "$count" -gt 1 ]]; then
  echo "$count CONFORMANCE TOTAL lines in $log, wanted one"
elif [[ "$totals" != "CONFORMANCE TOTAL $want" ]]; then
  grep -aE 'CONFORMANCE [^ ]+ (SKIP|FAIL)' "$log" || true
  echo "$totals, wanted $want (one for each scenario file)"
else
  echo "CONFORMANCE: $files of $files scenarios passed"
  exit 0
fi
exit 1
