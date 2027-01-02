#!/usr/bin/env bash
# The Core's checks of a pull request (.github/workflows/core.yml); they need no PBX, no Docker and no H.264 streams.
# Usage: scripts/check-core.sh [fmt|lint|deps|tests]...   (all four by default)
#   fmt    cargo fmt --check
#   lint   clippy over every target, warnings are errors
#   deps   cargo deny: licences, advisories, and which crate may depend on which (deny.toml)
#   tests  every test of the workspace, release build, but those that scripts/core-tests-left-out.txt names: they read the
#          H.264 streams or JM, which a clean machine does not have. Each name must match exactly one test, and every test
#          listed must have run, be ignored or be named there, so none goes missing unseen. Needs ffmpeg and python3.
#          Not seen here: tests built for another system only (Apple, Android, Windows), and how many are marked `ignore`.
# Exit 0: all pass; 1: a stage failed (the others still run); 2: usage or setup error.
# shellcheck disable=SC2329  # the stage_* functions are called by name
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
LEFT_OUT="${WISESIP_LEFT_OUT:-scripts/core-tests-left-out.txt}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

setup_error() { echo "SETUP ERROR: $*" >&2; exit 2; }

stage_fmt() { cargo fmt --all --check; }
stage_lint() { cargo clippy --workspace --all-targets --locked -- -D warnings; }
stage_deps() { cargo deny --locked check; }

# sum <word>: the total of `<n> <word>` over the result lines of every test binary.
sum() { sed -n "s/^test result: .* \([0-9][0-9]*\) $1.*/\1/p" "$WORK/run" | awk '{ n += $1 } END { print n + 0 }'; }

stage_tests() {
  local name hits listed passed ignored left_out named=0 rc=0 skip=()
  if [[ -z "${WISESIP_G711_READY:-}" ]]; then scripts/audio/make-g711-vectors.sh || return 1; fi
  # An inherited WISESIP_H264_SETS would shrink the conformance test to some of its streams.
  unset WISESIP_H264_SETS
  [[ -r "$LEFT_OUT" ]] || { echo "cannot read $LEFT_OUT"; return 1; }
  cargo test --workspace --release --locked -- --list >"$WORK/list" || return 1
  sed -n 's/: test$//p' "$WORK/list" >"$WORK/names"
  listed="$(wc -l <"$WORK/names" | tr -d ' ')"
  (( listed > 0 )) || { echo "no test was listed"; return 1; }
  while IFS= read -r name || [[ -n "$name" ]]; do
    [[ -z "$name" || "$name" == \#* ]] && continue
    hits="$(grep -cFx -- "$name" "$WORK/names" || true)"
    case "$hits" in
      1) skip+=(--skip "$name"); named=$((named + 1)) ;;
      0) echo "$LEFT_OUT names no test: $name"; rc=1 ;;
      *) echo "$LEFT_OUT names $hits tests: $name"; rc=1 ;;
    esac
  done <"$LEFT_OUT"
  [[ $rc -eq 0 ]] || return 1
  cargo test --workspace --no-fail-fast --release --locked -- --exact ${skip[@]+"${skip[@]}"} 2>&1 | tee "$WORK/run" || rc=1
  passed="$(sum passed)" ignored="$(sum ignored)" left_out="$(sum 'filtered out')"
  echo "TESTS listed=$listed passed=$passed ignored=$ignored left_out=$left_out"
  if (( passed + ignored + left_out != listed || left_out != named )); then
    echo "the numbers do not add up: $named tests are named in $LEFT_OUT, and passed + ignored + left_out must be the listed number"
    rc=1
  fi
  return "$rc"
}

[[ $# -gt 0 ]] || set -- fmt lint deps tests
for stage in "$@"; do
  case "$stage" in fmt | lint | deps | tests) ;; *) setup_error "unknown stage: $stage" ;; esac
done
for stage in "$@"; do
  [[ "$stage" != tests ]] || command -v ffmpeg >/dev/null 2>&1 || setup_error "ffmpeg is not installed"
done
failed=0
for stage in "$@"; do
  echo "==> $stage"
  # Each stage in its own shell: `set -e` is off inside a condition, so every command that matters ends in `|| return 1`.
  if ("stage_$stage"); then echo "PASS $stage"; else echo "FAIL $stage"; failed=1; fi
done
exit "$failed"
