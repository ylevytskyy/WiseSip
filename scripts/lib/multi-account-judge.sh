#!/usr/bin/env bash
# Judge of the far ends' recordings in a multi-account run (sourced by scripts/verify-multi-account.sh and the device gates).
# The app (or "wisesip conference") holds two accounts, app1 and app2, and prints CONFERENCE lines; far1 (tone 600) calls app1
# and far2 (tone 800) calls app2, each recording to <logdir>/<far>.wav with output in <logdir>/<far>.out. The local microphone
# tone is MA_MIC_HZ (default 1000 Hz; the Expo sample's synthetic microphone is 440). Environment: MA_BIN (default target/release/wisesip) is the CLI whose "tones" reads the WAVs; MA_WINDOW_MS
# (default 500) and MA_SKIP_MS (default 300, skipped after each transition) set the windows.
# The conference output must hold a "hanging-up" line (printed once, just before the first hang-up): the last phase ends there.
# Prints "MULTI-ACCOUNT PASS|FAIL <check>" for held-and-private, merged and split; ma_judge returns 1 when any failed.

MA_BIN="${MA_BIN:-target/release/wisesip}"
MA_MIC_HZ="${MA_MIC_HZ:-1000}"
MA_WINDOW_MS="${MA_WINDOW_MS:-500}"
MA_SKIP_MS="${MA_SKIP_MS:-300}"

# ma_conf_ms <conference.out> <regex>: the time of the first line of the conference's output that matches.
ma_conf_ms() { awk -v re="$2" '$0 ~ re { print $2; exit }' "$1"; }
# ma_conf_line <conference.out> <regex>: the number of that line.
ma_conf_line() { grep -nE "$2" "$1" | head -n 1 | cut -d: -f1 || true; }
# ma_answered_ms <call output>: the time of "CALL <unix_ms> answered".
ma_answered_ms() { awk '/^CALL [0-9]+ answered$/ { print $2; exit }' "$1"; }

# ma_phase_ok <wav> <answered_ms> <from unix ms> <to unix ms> <hz=mark ...>: every window of the phase has each mark, and the
# recording reaches the phase end minus one window. Sets MA_PHASE_WHY.
MA_PHASE_WHY=""
ma_phase_ok() {
  local wav="$1" from=$(( $3 - $2 )) to=$(( $4 - $2 )) out want line n=0 last=-1
  shift 4
  (( from < 0 )) && from=0
  out="$("$MA_BIN" tones "$wav" --hz "600,800,$MA_MIC_HZ" --from-ms "$from" --to-ms "$to" --window-ms "$MA_WINDOW_MS" 2>&1)" \
    || { MA_PHASE_WHY="wisesip tones on $wav failed: $(tail -n 1 <<<"$out")"; return 1; }
  while IFS= read -r line; do
    [[ "$line" == TONES* ]] || continue
    n=$((n + 1))
    last="${line#TONES t=}"
    last="${last%% *}"
    for want in "$@"; do
      [[ " $line " == *" $want "* ]] \
        || { MA_PHASE_WHY="$(basename "$wav") $from-$to ms: wanted $want, got: $line"; return 1; }
    done
  done <<<"$out"
  (( n > 0 )) || { MA_PHASE_WHY="$(basename "$wav") $from-$to ms holds no whole window"; return 1; }
  (( last + MA_WINDOW_MS >= to - MA_WINDOW_MS )) \
    || { MA_PHASE_WHY="$(basename "$wav") $from-$to ms: the recording ends early, its last window starts at $last ms"; return 1; }
}

# ma_judge <conference.out> <logdir> <app1> <app2> <far1> <far2>
ma_judge() {
  local conf="$1" logdir="$2" app1="$3" app2="$4" far1="$5" far2="$6" ma_failed=0
  local t_first t_active t_merged t_split t_end a1 a2 active_at held_at check
  _ma_fail() { echo "MULTI-ACCOUNT FAIL $1: $2"; ma_failed=1; }
  _ma_pass() { echo "MULTI-ACCOUNT PASS $1"; }

  t_first="$(ma_conf_ms "$conf" "call $app1 active")"
  t_active="$(ma_conf_ms "$conf" "call $app2 active")"
  t_merged="$(ma_conf_ms "$conf" ' merged$')"
  t_split="$(ma_conf_ms "$conf" " split $app2\$")"
  # The last phase ends at the hang-up: the far ends' recordings stop there, the "ended" lines come about 300 ms later.
  t_end="$(ma_conf_ms "$conf" ' hanging-up$')"
  a1="$(ma_answered_ms "$logdir/$far1.out")"
  a2="$(ma_answered_ms "$logdir/$far2.out")"
  if [[ -z "$t_first" || -z "$t_active" || -z "$t_merged" || -z "$t_split" || -z "$a1" || -z "$a2" ]]; then
    for check in held-and-private merged split; do
      _ma_fail "$check" "a line is missing (first='$t_first' active='$t_active' merged='$t_merged' split='$t_split' answered $far1='$a1' $far2='$a2')"
    done
    return 1
  fi

  # Done-check 2: the hold of app1 is printed after app2 became active. Before that far1 is private with the microphone (1000 Hz).
  # Until the merge far1 (held) hears no 1000 Hz and no 800, and far2 (private) hears 1000 Hz and no 600.
  active_at="$(ma_conf_line "$conf" "call $app2 active")"
  held_at="$(ma_conf_line "$conf" "leg $app1 held")"
  if [[ -z "$held_at" || -z "$active_at" || "$held_at" -le "$active_at" ]]; then
    _ma_fail held-and-private "'leg $app1 held' (line '${held_at:-none}') does not follow 'call $app2 active' (line '${active_at:-none}')"
  elif ! ma_phase_ok "$logdir/$far1.wav" "$a1" $((t_first + MA_SKIP_MS)) "$t_active" "$MA_MIC_HZ=1" 800=0; then
    _ma_fail held-and-private "before $app2 was active: $MA_PHASE_WHY"
  elif ! ma_phase_ok "$logdir/$far1.wav" "$a1" $((t_active + MA_SKIP_MS)) "$t_merged" "$MA_MIC_HZ=0" 800=0; then
    _ma_fail held-and-private "$MA_PHASE_WHY"
  elif ! ma_phase_ok "$logdir/$far2.wav" "$a2" $((t_active + MA_SKIP_MS)) "$t_merged" "$MA_MIC_HZ=1" 600=0; then
    _ma_fail held-and-private "$MA_PHASE_WHY"
  else
    _ma_pass held-and-private
  fi

  # Done-check 3: merged, far1 hears far2's 800 and the microphone's 1000 but not its own 600; far2 the mirror image.
  if ! ma_phase_ok "$logdir/$far1.wav" "$a1" $((t_merged + MA_SKIP_MS)) "$t_split" 800=1 "$MA_MIC_HZ=1" 600=0; then
    _ma_fail merged "$MA_PHASE_WHY"
  elif ! ma_phase_ok "$logdir/$far2.wav" "$a2" $((t_merged + MA_SKIP_MS)) "$t_split" 600=1 "$MA_MIC_HZ=1" 800=0; then
    _ma_fail merged "$MA_PHASE_WHY"
  else
    _ma_pass merged
  fi

  # Done-check 4 (the line "hanging-up" is required): after app2 is split off, far2 is alone with the microphone; far1 (held) hears nothing of either.
  if [[ -z "$t_end" ]]; then
    _ma_fail split "the line 'CONFERENCE <unix_ms> hanging-up' is missing, the last phase has no end"
  elif ! ma_phase_ok "$logdir/$far2.wav" "$a2" $((t_split + MA_SKIP_MS)) "$t_end" "$MA_MIC_HZ=1" 600=0 800=0; then
    _ma_fail split "$MA_PHASE_WHY"
  elif ! ma_phase_ok "$logdir/$far1.wav" "$a1" $((t_split + MA_SKIP_MS)) "$t_end" 800=0 "$MA_MIC_HZ=0"; then
    _ma_fail split "$MA_PHASE_WHY"
  else
    _ma_pass split
  fi

  return "$ma_failed"
}
