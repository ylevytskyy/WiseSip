#!/usr/bin/env bash
# standstill.sh [runs]: dtls_reinvite while its process stands still. Once by a sleep in the client
# right after its call was answered, and once by stopping the whole program at some moment.
# call.rs is changed for the build only and put back. Exits 1 when a run failed.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)" || exit 2
runs=${1:-6}
call=crates/wisesip-core/src/call.rs
kept=$(mktemp -d "${TMPDIR:-/tmp}/standstill.XXXXXX")
git diff --quiet -- "$call" || { echo "$call has changes"; exit 2; }
cp "$call" "$kept/call.rs"
trap 'cp "$kept/call.rs" "$call"' EXIT
perl -0pi -e 's/options\.hold_at\.map\(\|at\| answered_at \+ at\)/{
    let ms = std::env::var("AFTER").map_or(0, |ms| ms.parse().unwrap());
    if options.hold_at.is_some() { std::thread::sleep(Duration::from_millis(ms)); }
    options.hold_at.map(|at| answered_at + at) }/' "$call"
grep -q '"AFTER"' "$call" || { echo "not put into $call"; exit 2; }
program=$(cargo test -p wisesip-core --release --no-run --test dtls_reinvite \
    --message-format=json 2>"$kept/build.txt" | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p')
cp "$kept/call.rs" "$call"
[ -x "$program" ] || { cat "$kept/build.txt"; exit 2; }
cp "$program" "$kept/program"
say() { # <what> <log prefix>
    local failed
    failed=$(grep -L '^test result: ok' "$kept/$2".*.log | wc -l | tr -d ' ')
    echo "$1: $failed of $runs runs failed"
    cat "$kept/$2".*.log | grep -E '^test .* FAILED$' | sort | uniq -c
    cat "$kept/$2".*.log | grep -A3 'panicked at' | grep -vE '^--|^thread|^note|^$' | sort | uniq -c
    [ "$failed" = 0 ] || touch "$kept/failed"
}
for ms in 400 1000 4000; do
    for n in $(seq "$runs"); do AFTER=$ms "$kept/program" >"$kept/after$ms.$n.log" 2>&1; done
    say "$ms ms right after the answer" "after$ms"
done
for s in 1.5 4; do
    for n in $(seq "$runs"); do
        (
            "$kept/program" >"$kept/stop$s.$n.log" 2>&1 &
            sleep "0.$((n % 9 + 1))"; kill -STOP $!; sleep "$s"; kill -CONT $!; wait $!
        ) &
    done
    wait
    say "stopped for $s s" "stop$s"
done
[ ! -e "$kept/failed" ]
