#!/bin/bash
# Run the test programs cancel_loopback and dtls_reinvite again and again, 4 at a time, both at once,
# and name every test that failed. Usage: repeat.sh <runs of each> [test name filter]
set -u -o pipefail
cd "$(dirname "$0")/../.."
runs=$1 filter=${2:-}
out=$(mktemp -d "${TMPDIR:-/tmp}/core-timing.XXXXXX")
mkdir "$out/programs" "$out/failed"
cargo test -p wisesip-core --release --no-run --test cancel_loopback --test dtls_reinvite \
    --message-format=json 2>"$out/build.txt" | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' |
    while read -r program; do cp "$program" "$out/programs/$(basename "$program" | sed 's/-[0-9a-f]*$//')"; done
[ "$(ls "$out/programs" | wc -l)" -eq 2 ] || { cat "$out/build.txt"; exit 2; }
load() { sysctl -n vm.loadavg 2>/dev/null || cat /proc/loadavg; }
echo "commit $(git rev-parse --short HEAD), load before: $(load)"
for n in $(seq "$runs"); do printf '%s\n' "cancel_loopback $n" "dtls_reinvite $n"; done |
    xargs -P 4 -L 1 sh -c '"$0/programs/$2" $1 >"$0/failed/$2.$3" 2>&1 && rm "$0/failed/$2.$3" || true' \
        "$out" "$filter"
echo "load after: $(load)"
for name in cancel_loopback dtls_reinvite; do
    echo "$name: $(find "$out/failed" -name "$name.*" | wc -l | tr -d ' ') of $runs runs failed"
done
find "$out/failed" -type f -exec grep -hE '^test .* FAILED$|^thread .* panicked|^assertion' {} + |
    sed 's/^thread .* panicked/panicked/' | sort | uniq -c
echo "failed runs are kept in $out/failed"
[ -z "$(ls "$out/failed")" ]
