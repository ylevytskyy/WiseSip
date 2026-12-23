#!/bin/bash
# A far end that is 50 ms quiet after a re-INVITE (60 are allowed), whose next packet then waits in our
# socket while the process stands still for 100 ms. Counts the handshakes that this begins. The 50 ms
# are a sleep, which a loaded machine makes longer: a handshake after more than 60 ms of real quiet is
# right, and is counted apart. margin.sh [programs at once] [rounds]; exits 1 when one was wrong.
set -u
cd "$(dirname "$0")/../.."
T=crates/wisesip-core/tests/dtls_reinvite.rs; K=$(mktemp -d "${TMPDIR:-/tmp}/margin.XXXXXX"); cp $T $K/keep.rs
trap 'cp $K/keep.rs $T' EXIT
cat >> $T <<'R'

#[tokio::test]
async fn margin() {
    let report = incoming!("actpass", |server, call| {
        let socket = &server.media;
        let (n, _) = shake_as_server(socket).await;
        let same = text(socket, &audio("actpass", THEIR_PRINT, &[]));
        let (mut bad, mut right, mut long) = (0, 0, 0);
        let seq = Cell::new(0);
        let speak = || {
            seq.set(seq.get() + 1);
            let packet = audio_packet(seq.get(), Some(server_key(n)));
            socket.try_send_to(&packet, call.at).unwrap();
            std::time::Instant::now()
        };
        let mut spoke = speak();
        for cseq in 2..22 {
            call.reinvite(cseq, &same).await;
            // What was begun before has nothing to do with this stall.
            came(socket, Duration::ZERO).await;
            // An answer that took long is quiet too.
            let mut quiet = spoke.elapsed();
            spoke = speak();
            tokio::time::sleep(Duration::from_millis(50)).await;
            quiet = quiet.max(spoke.elapsed());
            speak();
            std::thread::sleep(Duration::from_millis(100));
            // From here on it speaks with each packet of the client.
            spoke = std::time::Instant::now();
            let mut after = Vec::new();
            for _ in 0..5 {
                after.extend(next(socket, 1).await);
                quiet = quiet.max(spoke.elapsed());
                spoke = speak();
            }
            after.dedup();
            let began = after != [Under(client_key(n))];
            let really = quiet > Duration::from_millis(60);
            long += u32::from(really);
            bad += u32::from(began && !really);
            right += u32::from(began && really);
            if began {
                println!("BEGAN after {quiet:?} of quiet: {after:?}");
            }
        }
        println!("RESULT {bad} of 20 stalls began a handshake; {long} times the quiet was too long, {right} of them began one");
    });
    assert_eq!(report.reason, EndReason::RemoteBye);
}
R
P=$(cargo test -p wisesip-core --release --no-run --test dtls_reinvite --message-format=json 2>$K/build.txt | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p')
cp $K/keep.rs $T; cp "$P" $K/program || { tail -30 $K/build.txt; exit 2; }
for round in $(seq "${2:-1}"); do
    for i in $(seq "${1:-4}"); do $K/program --exact margin --nocapture > $K/$round.$i.log 2>&1 & done; wait
done
grep -hoE "RESULT.*|BEGAN.*|panicked.*" $K/*.log | sort | uniq -c
[ "$(cat $K/*.log | grep -c 'RESULT 0 of')" = $((${1:-4} * ${2:-1})) ]
