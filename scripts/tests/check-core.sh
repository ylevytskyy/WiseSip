#!/usr/bin/env bash
# Tests of scripts/check-core.sh: each stage fails when its command fails, and no test is left out without being named.
# cargo is a stub on PATH, so nothing is built. Usage: scripts/tests/check-core.sh. Exit 0: all pass; 1: a test failed.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/bin"

# cargo stub: every call is appended to $WORK/cargo.log; STUB_FAIL names the subcommand that fails. `test` answers as
# libtest does: two binaries, the names of $WORK/tests-a and $WORK/tests-b, one of them ignored, --skip with --exact obeyed.
cat >"$WORK/bin/cargo" <<'STUB'
#!/usr/bin/env bash
echo "$*" >>"$STUB_DIR/cargo.log"
[[ "${STUB_FAIL:-}" == "$1" ]] && { echo "error: stub $1 failed"; exit 1; }
[[ "$1" == test ]] || exit 0
args=" $* "
for binary in a b; do
  if [[ "$args" == *" --list "* ]]; then
    sed 's/$/: test/' "$STUB_DIR/tests-$binary"; echo; echo "$(grep -c . "$STUB_DIR/tests-$binary") tests, 0 benchmarks"; continue
  fi
  passed=0 ignored=0 left=0 failed=0
  while IFS= read -r name; do
    if [[ "$args" == *" --exact "* && "$args" == *" --skip $name "* ]]; then left=$((left + 1))
    elif [[ "$name" == *ignored* ]]; then ignored=$((ignored + 1))
    elif [[ "$name" == "${STUB_LOSES:-}" ]]; then :
    elif [[ "$name" == "${STUB_RED:-}" ]]; then failed=$((failed + 1)); echo "test $name ... FAILED"
    else passed=$((passed + 1)); fi
  done <"$STUB_DIR/tests-$binary"
  echo "test result: ok. $passed passed; $failed failed; $ignored ignored; 0 measured; $left filtered out; finished in 0.00s"
  [[ $failed -eq 0 ]] || rc=101
done
exit "${rc:-0}"
STUB
printf '#!/usr/bin/env bash\nexit 0\n' >"$WORK/bin/ffmpeg"
chmod +x "$WORK/bin/cargo" "$WORK/bin/ffmpeg"
printf '%s\n' one two::needs_streams three_ignored >"$WORK/tests-a"
printf '%s\n' four five >"$WORK/tests-b"

failed=0
# run <name> <expected exit> <text the output must hold> <left-out names> [VAR=value...] -- <arguments>
run() {
  local name="$1" want="$2" text="$3" out rc=0; printf '%s\n' "$4" >"$WORK/left-out"; shift 4
  local vars=(); while [[ "$1" != -- ]]; do vars+=("$1"); shift; done; shift
  : >"$WORK/cargo.log"
  out="$(env PATH="$WORK/bin:$PATH" STUB_DIR="$WORK" WISESIP_LEFT_OUT="$WORK/left-out" WISESIP_G711_READY=1 \
    ${vars[@]+"${vars[@]}"} "$ROOT_DIR/scripts/check-core.sh" "$@" 2>&1)" || rc=$?
  if [[ $rc -eq $want && "$out" == *"$text"* ]]; then echo "ok   $name"
  else echo "FAIL $name: exit $rc (wanted $want), wanted '$text' in: $out"; failed=1; fi
}
GOOD='# streams
two::needs_streams'

run "the tests stage tells how many ran and how many it left out" 0 "TESTS listed=5 passed=3 ignored=1 left_out=1" "$GOOD" -- tests
run "a failing test fails the stage and is named" 1 "test four ... FAILED" "$GOOD" STUB_RED=four -- tests
printf '# streams\ntwo::needs_streams\ngone' >"$WORK/no-newline"
run "a last name without a line end counts too" 1 "names no test: gone" "" WISESIP_LEFT_OUT="$WORK/no-newline" -- tests
run "a missing list fails" 1 "cannot read" "" WISESIP_LEFT_OUT="$WORK/nowhere" -- tests
run "a name that matches no test fails" 1 "names no test: gone" "$GOOD"$'\ngone' -- tests
printf '%s\n' four five two::needs_streams >"$WORK/tests-b"
run "a name that two tests have fails" 1 "names 2 tests: two::needs_streams" "$GOOD" -- tests
printf '%s\n' four five >"$WORK/tests-b"
run "a test that is listed and did not run fails" 1 "listed=5" "$GOOD" STUB_LOSES=five -- tests
printf '' >"$WORK/tests-a"; printf '' >"$WORK/tests-b"
run "a run without any test fails" 1 "no test" "" -- tests
run "bad formatting fails" 1 "FAIL fmt" "$GOOD" STUB_FAIL=fmt -- fmt
run "a lint fails" 1 "FAIL lint" "$GOOD" STUB_FAIL=clippy -- lint
run "a broken dependency rule fails" 1 "FAIL deps" "$GOOD" STUB_FAIL=deny -- deps
run "an unknown stage is a usage error" 2 "unknown stage: nope" "$GOOD" -- nope
run "a later stage still runs after a red one, and the exit says red" 1 "PASS lint" "$GOOD" STUB_FAIL=fmt -- fmt lint
exit "$failed"
