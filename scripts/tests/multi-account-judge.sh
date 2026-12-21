#!/usr/bin/env bash
# Tests of scripts/lib/multi-account-judge.sh without a PBX: "wisesip tones" is a stub that answers from a timeline of
# the phases of a good run (far ends 1153/1154, app accounts 1151/1152). Usage: scripts/tests/multi-account-judge.sh.
# Exit 0: all pass; 1: a test failed.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/logs"

# Timeline (ms, answered at 0): 1152 active 3500, merged 5500, split 9500, hanging-up 13200, ended 13500. STUB_BAD names a phase the
# stub gets wrong; STUB_REC_MS is where the recording stops (default: at the hang-up), no window is printed past it.
cat >"$WORK/wisesip" <<'STUB'
#!/usr/bin/env bash
wav="$(basename "$2" .wav)"; from="$6"; to="$8"; win="${10}"; mic="${STUB_MIC_HZ:-1000}"
[[ "$4" == "600,800,$mic" ]] || { echo "tones asked for --hz $4, wanted 600,800,$mic" >&2; exit 1; }
for ((t = from; t + win <= to && t + win <= ${STUB_REC_MS:-13200}; t += win)); do
  if (( t < 3500 )); then ph=first; elif (( t < 5500 )); then ph=held; elif (( t < 9500 )); then ph=merged; else ph=split; fi
  case "$wav:$ph" in
    1153:first) m="600=0 800=0 $mic=1" ;;
    1153:held|1153:split) m="600=0 800=0 $mic=0" ;;
    1153:merged) m="600=0 800=1 $mic=1" ;;
    1154:merged) m="600=1 800=0 $mic=1" ;;
    *) m="600=0 800=0 $mic=1" ;;
  esac
  [[ "${STUB_BAD:-}" == "$wav:$ph" ]] && m="600=1 800=1 $mic=0"
  echo "TONES t=$t $m"
done
STUB
chmod +x "$WORK/wisesip"
printf 'CALL 0 answered\n' >"$WORK/logs/1153.out"
printf 'CALL 0 answered\n' >"$WORK/logs/1154.out"
: >"$WORK/logs/1153.wav"; : >"$WORK/logs/1154.wav"
conference() { # lines of a good run, optionally without the lines matching $1
  printf '%s\n' 'CONFERENCE 100 registered 1151' 'CONFERENCE 100 registered 1152' 'CONFERENCE 1000 call 1151 active' \
    'CONFERENCE 3500 call 1152 active' 'CONFERENCE 3500 leg 1151 held' 'CONFERENCE 3500 leg 1152 private' \
    'CONFERENCE 5500 merged' 'CONFERENCE 9500 split 1152' 'CONFERENCE 13200 hanging-up' 'CONFERENCE 13500 call 1151 ended' 'CONFERENCE 13500 call 1152 ended' \
    | { if [[ -n "${1:-}" ]]; then grep -v "$1"; else cat; fi; }
}

# shellcheck disable=SC1091  # sourced by path at run time
source "$ROOT_DIR/scripts/lib/multi-account-judge.sh"
export MA_BIN="$WORK/wisesip"

failed=0
check() { # <name> <expected> <actual>
  if [[ "$2" == "$3" ]]; then echo "ok   $1"; else echo "FAIL $1: expected '$2', got '$3'"; failed=1; fi
}
judge() { rc=0; out="$(ma_judge "$WORK/conference.out" "$WORK/logs" 1151 1152 1153 1154)" || rc=$?; }

conference >"$WORK/conference.out"
check "ma_conf_ms reads the time of the first match" "3500" "$(ma_conf_ms "$WORK/conference.out" 'call 1152 active')"
check "ma_conf_line reads the line number" "4" "$(ma_conf_line "$WORK/conference.out" 'call 1152 active')"
check "ma_answered_ms reads the answer time" "0" "$(ma_answered_ms "$WORK/logs/1153.out")"

judge
check "a good run passes three checks" "MULTI-ACCOUNT PASS held-and-private
MULTI-ACCOUNT PASS merged
MULTI-ACCOUNT PASS split" "$out"
check "a good run returns 0" "0" "$rc"

conference 'leg 1151 held' >"$WORK/conference.out"
judge
check "a missing hold of 1151 fails held-and-private and names it" "1" "$(grep -c "^MULTI-ACCOUNT FAIL held-and-private: 'leg 1151 held'" <<<"$out")"
check "a missing hold still judges merged and split" "2" "$(grep -c '^MULTI-ACCOUNT PASS \(merged\|split\)' <<<"$out")"
check "a missing hold returns 1" "1" "$rc"

conference >"$WORK/conference.out"
STUB_BAD=1153:merged judge
check "a far end that does not hear the merge fails merged" "1" "$(grep -c '^MULTI-ACCOUNT FAIL merged' <<<"$out")"
check "that failure returns 1" "1" "$rc"

conference 'merged$' >"$WORK/conference.out"
judge
check "no merged line fails merged" "1" "$(grep -c '^MULTI-ACCOUNT FAIL merged: a line is missing' <<<"$out")"

conference >"$WORK/conference.out"
judge
check "an ended line 300 ms after the hang-up, the recording stopping at the hang-up, passes" "0" "$rc"
STUB_REC_MS=11700 judge
check "a recording that stops 1500 ms before the hang-up fails split" "1" "$(grep -c '^MULTI-ACCOUNT FAIL split: .*ends early' <<<"$out")"

conference 'hanging-up$' >"$WORK/conference.out"
judge
check "no hanging-up line fails split and names it" "1" "$(grep -c "^MULTI-ACCOUNT FAIL split: .*hanging-up" <<<"$out")"
check "no hanging-up line still judges merged" "1" "$(grep -c '^MULTI-ACCOUNT PASS merged' <<<"$out")"

conference >"$WORK/conference.out"
MA_MIC_HZ=440 STUB_MIC_HZ=440 judge
check "with MA_MIC_HZ=440 and a 440 Hz microphone a good run passes three checks" "MULTI-ACCOUNT PASS held-and-private
MULTI-ACCOUNT PASS merged
MULTI-ACCOUNT PASS split" "$out"
MA_MIC_HZ=440 judge
check "with MA_MIC_HZ=440 a recording of the default 1000 Hz microphone does not pass" "1" "$rc"

exit "$failed"
