#!/bin/bash
# Force on the four tests what a loaded machine does to them now and then: an answer that comes late,
# or a process that stands still. Builds once, from the test files with the delays put in, puts the
# files back, and runs every case at the same time.
# Usage: forced.sh [runs of each case, 5 if not given]
set -u -o pipefail
cd "$(dirname "$0")/../.."
runs=${1:-5}
tests=crates/wisesip-core/tests
kept=$(mktemp -d "${TMPDIR:-/tmp}/forced.XXXXXX")
cp "$tests/cancel_loopback.rs" "$tests/dtls_reinvite.rs" "$tests/scripted/mod.rs" "$kept/"
back() {
    cp "$kept/cancel_loopback.rs" "$kept/dtls_reinvite.rs" "$tests/"
    cp "$kept/mod.rs" "$tests/scripted/"
}
trap back EXIT
insert_after() { # <file> <line that is there> <line to add>
    grep -qF "$2" "$1" || { echo "no such line in $1: $2"; exit 2; }
    LINE="$2" ADD="$3" perl -0pi -e 's/\Q$ENV{LINE}\E\n/$ENV{LINE}\n$ENV{ADD}\n/g' "$1"
}
insert_after "$tests/scripted/mod.rs" "    let answer = hello(b'S', datagram[2], THEIR_PRINT);" \
    '    tokio::time::sleep(Duration::from_millis(forced("LATE"))).await;'
insert_after "$tests/cancel_loopback.rs" \
    '                            r#"Digest realm="test", nonce="abc", algorithm=MD5, qop="auth""#,
                        );' 'tokio::time::sleep(Duration::from_millis(forced("LATE"))).await;'
for file in cancel_loopback.rs scripted/mod.rs; do
    echo 'pub fn forced(what: &str) -> u64 { std::env::var(what).map_or(0, |ms| ms.parse().unwrap()) }' \
        >>"$tests/$file"
done
stall='std::thread::sleep(Duration::from_millis(forced("STALL")));'
insert_after "$tests/dtls_reinvite.rs" \
    'socket.send_to(&packet, self.at).await.unwrap();' \
    "$stall if seq % 5 == 4 { ${stall/STALL/LAST} }"
# The named tests wait for the client in `next`, but in the base commit they send by themselves.
if grep -qF "async fn next(" "$tests/dtls_reinvite.rs"; then
    came='        all.extend(came_at_last(socket, Duration::ZERO).await);'
    insert_after "$tests/dtls_reinvite.rs" "$came
    }" "if count == 5 { ${stall/STALL/LAST} }"
    insert_after "$tests/dtls_reinvite.rs" "$came" "$stall"
else
    insert_after "$tests/dtls_reinvite.rs" \
        'server.media.send_to(&packet, to).await.unwrap();' "$stall"
fi
cargo test -p wisesip-core --release --no-run --test cancel_loopback --test dtls_reinvite \
    --message-format=json 2>"$kept/build.txt" | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' |
    while read -r program; do cp "$program" "$kept/$(basename "$program" | sed 's/-[0-9a-f]*$//')"; done
back
[ -x "$kept/cancel_loopback" ] && [ -x "$kept/dtls_reinvite" ] || { cat "$kept/build.txt"; exit 2; }

try() { # <LATE, STALL or LAST> <ms> <test>
    local failed=0 log="$kept/$1.$2.$3" program=dtls_reinvite
    [ "$3" = "$again" ] && program=cancel_loopback
    for _ in $(seq "$runs"); do
        env "$1=$2" "$kept/$program" --exact "$3" >>"$log" 2>&1 || failed=$((failed + 1))
    done
    {
        echo "$1 of $2 ms · $3: $failed of $runs runs failed"
        grep -hE -A2 'panicked at' "$log" | grep -vE '^--|note:' |
            sed 's/^thread .* panicked/    panicked/' | sort | uniq -c | sort -rn | head -5
    } >"$log.result"
}
again=an_invite_sent_again_with_credentials_is_cancelled_by_its_second_branch
of_ours=srtp_reinvite_dtls_of_ours_keeps_the_association
of_theirs=srtp_reinvite_dtls_of_the_far_end_keeps_the_association
changed=srtp_reinvite_dtls_of_ours_answered_with_a_change_brings_a_new_handshake
# LATE: the far end answers our INVITE or hello after it was due again. STALL: the whole process
# stands still after each packet of the far end, which waits in our socket meanwhile. LAST: only
# after the fifth and last packet of each talk.
try LATE 60 $again & try LATE 100 $changed & try LATE 100 $of_ours &
for ms in 45 70 150; do
    try LAST $ms $of_theirs & try STALL $ms $of_ours &
done
wait
cat "$kept"/*.result
! grep -q ': [1-9][0-9]* of' "$kept"/*.result
