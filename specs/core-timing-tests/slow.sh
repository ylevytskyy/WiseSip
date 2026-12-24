#!/bin/bash
# Every test of both files on a machine that is slow. The client and the far end are together on one
# event loop: `turns` has each turn of it take that many milliseconds more, `stalls` stops it again
# and again for a random time up to that many. Builds once from the test files with the slow tasks put
# in, puts the files back, and runs 4 programs at a time.
# Usage: slow.sh [runs of each program at each speed, 10 if not given]
set -u -o pipefail
cd "$(dirname "$0")/../.."
runs=${1:-10}
tests=crates/wisesip-core/tests
kept=$(mktemp -d "${TMPDIR:-/tmp}/slow.XXXXXX")
cp "$tests/cancel_loopback.rs" "$tests/scripted/mod.rs" "$kept/"
back() {
    cp "$kept/cancel_loopback.rs" "$tests/"
    cp "$kept/mod.rs" "$tests/scripted/"
}
trap back EXIT
for file in cancel_loopback.rs scripted/mod.rs; do
    cat >>"$tests/$file" <<'RUST'
fn slow_down() {
    use std::{thread::sleep, time::SystemTime};
    thread_local! { static ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    let max = std::env::var("MS").unwrap().parse().unwrap();
    if std::env::var("HOW").unwrap() == "stalls" {
        // One for each call of a test, so that some tests have three.
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap();
        let mut seed = u64::from(now.subsec_nanos()) | 1;
        let mut random = move |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % below
        };
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(random(60))).await;
                sleep(Duration::from_millis(random(max)));
            }
        });
    } else if !ON.replace(true) {
        tokio::spawn(async move {
            loop {
                sleep(Duration::from_millis(max));
                tokio::task::yield_now().await;
            }
        });
    }
}
RUST
done
perl -0pi -e 's/(\nasync fn far\([^\n]*\{\n)/$1    slow_down();\n/' "$tests/cancel_loopback.rs"
perl -0pi -e 's/(\npub async fn server_that\([^\n]*\{\n)/$1    slow_down();\n/' "$tests/scripted/mod.rs"
for file in cancel_loopback.rs scripted/mod.rs; do
    [ "$(grep -c '^    slow_down();' "$tests/$file")" = 1 ] || { echo "not put into $file"; exit 2; }
done
cargo test -p wisesip-core --release --no-run --test cancel_loopback --test dtls_reinvite \
    --message-format=json 2>"$kept/build.txt" | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' |
    while read -r program; do cp "$program" "$kept/$(basename "$program" | sed 's/-[0-9a-f]*$//')"; done
back
[ -x "$kept/cancel_loopback" ] && [ -x "$kept/dtls_reinvite" ] || { cat "$kept/build.txt"; exit 2; }
speeds="turns:15 turns:25 turns:45 stalls:40 stalls:80 stalls:200"
for n in $(seq "$runs"); do
    for speed in $speeds; do
        for program in cancel_loopback dtls_reinvite; do echo "${speed/:/ } $program $n"; done
    done
done | xargs -P 4 -L 1 sh -c 'log="$0/$3.$1.$2.$4"
    HOW=$1 MS=$2 "$0/$3" >"$log.log" 2>&1 || mv "$log.log" "$log.failed"' "$kept"
for program in cancel_loopback dtls_reinvite; do
    for speed in $speeds; do
        failed=$(find "$kept" -name "$program.${speed/:/.}.*.failed" | wc -l | tr -d ' ')
        echo "$program, ${speed/:/ of } ms: $failed of $runs runs failed"
        find "$kept" -name "$program.${speed/:/.}.*.failed" -exec grep -hE '^test .* FAILED$' {} + |
            sort | uniq -c
        find "$kept" -name "$program.${speed/:/.}.*.failed" -exec grep -hE '^ +(left|right): |^nothing' {} + |
            sort | uniq -c
    done
done
[ -z "$(find "$kept" -name '*.failed')" ]
