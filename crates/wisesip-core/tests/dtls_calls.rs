//! The DTLS handshake on the sockets of a call's media: what goes out and what is taken before
//! and after it, and what becomes of a call that gets no keys.

mod scripted;

use scripted::*;
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};
use tokio::{net::UdpSocket, sync::mpsc};
use wisesip_core::{
    CallOptions, CallReport, EndReason, Fingerprint, KeyExchange, ListenProgress, MediaEncryption,
};
use wisesip_sip::Method;

const DTLS: &str = "UDP/TLS/RTP/SAVP";

/// Audio at the server's own port and video at `video`, with a fingerprint each.
fn lines(setup: &str, prints: [Fingerprint; 2], video: u16) -> Vec<String> {
    let mut lines = vec![format!("m=audio PORT {DTLS} 0")];
    lines.extend(dtls_lines(setup, prints[0]));
    lines.push(format!("m=video {video} {DTLS} 96"));
    lines.extend(H264.map(String::from));
    lines.extend(dtls_lines(setup, prints[1]));
    lines
}

/// The far end's video socket, and the one above it, where nothing may come.
async fn pair() -> (UdpSocket, UdpSocket) {
    loop {
        let rtp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = rtp.local_addr().unwrap().port();
        if let Ok(rtcp) = UdpSocket::bind(("127.0.0.1", port.wrapping_add(1))).await {
            return (rtp, rtcp);
        }
    }
}

/// What comes in on `socket` in `time`.
async fn all_on(socket: &UdpSocket, time: Duration) -> Vec<Vec<u8>> {
    let mut buf = [0u8; 2048];
    let mut got = Vec::new();
    let until = tokio::time::Instant::now() + time;
    while let Ok(Ok((n, _))) = tokio::time::timeout_at(until, socket.recv_from(&mut buf)).await {
        got.push(buf[..n].to_vec());
    }
    got
}

/// Whether every packet has the tag of `key`; and how many are RTP and how many RTCP.
fn sealed(packets: &[Vec<u8>], key: u8) -> (usize, usize) {
    let media: Vec<_> = packets.iter().filter(|p| p[0] != 22).collect();
    for packet in &media {
        assert_eq!(packet[packet.len() - TAG..], [key; TAG], "not under {key}");
    }
    let reports = media.iter().filter(|p| (192..=223).contains(&p[1])).count();
    (media.len() - reports, reports)
}

fn call_for(ms: u64) -> CallOptions {
    CallOptions {
        duration: Duration::from_millis(ms),
        ..call_options()
    }
}

/// A call of ours whose far end waits for our hello: nothing else goes out before the keys, plain
/// media that comes before or after them is not taken, and everything is on one port for each line.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_media_goes_out_or_in_before_the_keys() {
    let (video, above) = pair().await;
    let video_port = video.local_addr().unwrap().port();
    let answer = move |_: &str| (200, lines("passive", [THEIR_PRINT; 2], video_port));
    let server = server_that(Some(Box::new(answer)), None).await;
    let (client, _) = server
        .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
        .await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let call = client.call_with_video(server.account(), call_for(4000), camera(), progress);
    let far = async {
        let mut early = Vec::new();
        for socket in [&server.media, &video] {
            // Its hellos are said again while nobody answers.
            let (first, to) = next_on(socket).await;
            socket.send_to(&audio_packet(1, None), to).await.unwrap();
            socket.send_to(&report_packet(None), to).await.unwrap();
            let guess = audio_packet(2, Some(server_key(1)));
            socket.send_to(&guess, to).await.unwrap();
            early.push(first);
        }
        for socket in [&server.media, &video] {
            let waiting = all_on(socket, Duration::from_millis(300)).await;
            assert!(waiting.len() >= 3, "{}", waiting.len());
            early.extend(waiting);
        }
        assert!(early.iter().all(|p| p[..2] == [22, b'C']), "{early:?}");

        let (audio_n, to) = shake_as_server(&server.media).await;
        let (video_n, _) = shake_as_server(&video).await;
        assert_ne!(audio_n, video_n);
        for seq in 10..15 {
            let packet = audio_packet(seq, Some(server_key(audio_n)));
            server.media.send_to(&packet, to).await.unwrap();
            let plain = audio_packet(seq + 20, None);
            server.media.send_to(&plain, to).await.unwrap();
        }
        let report = report_packet(Some(server_key(audio_n)));
        server.media.send_to(&report, to).await.unwrap();
        // A report under the audio's key on the other port is nobody's.
        let above_ours = SocketAddr::new(to.ip(), to.port() + 1);
        server.media.send_to(&report, above_ours).await.unwrap();
        let (audio, pictures) = tokio::join!(
            all_on(&server.media, Duration::from_millis(5000)),
            all_on(&video, Duration::from_millis(5000)),
        );
        let (rtp, rtcp) = sealed(&audio, client_key(audio_n));
        assert!(rtp > 50 && rtcp > 0, "{rtp} {rtcp}");
        let (rtp, rtcp) = sealed(&pictures, client_key(video_n));
        assert!(rtp > 5 && rtcp > 0, "{rtp} {rtcp}");
    };
    let (report, ()) = tokio::join!(call, far);
    let report = report.unwrap();
    assert_eq!(report.reason, EndReason::LocalBye);
    assert_eq!((report.stats.received, report.stats.rtcp_received), (5, 1));
    assert_eq!(report.video.unwrap().stats.rtp_received, 0);
    assert!(all_on(&above, Duration::from_millis(50)).await.is_empty());
}

/// The far end begins: we answer it, but nobody else, and answer it again when it asks again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_far_end_that_begins_is_answered_and_nobody_else_is() {
    let answer = move |_: &str| {
        let mut lines = vec![format!("m=audio PORT {DTLS} 0")];
        lines.extend(dtls_lines("active", THEIR_PRINT));
        (200, lines)
    };
    let server = server_that(Some(Box::new(answer)), None).await;
    let (client, _) = server
        .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
        .await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let call = client.call(server.account(), call_for(1500), progress);
    let far = async {
        let to = server.answered_offer("audio").await;
        let stranger = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let theirs = hello(b'C', 8, [0xCC; 32]);
        stranger.send_to(&theirs, to).await.unwrap();
        // We are the server: silent until the far end begins, whatever a stranger says.
        assert!(!server.heard_media().await);
        shake_as_client(&server.media, to, 9).await;
        let (packet, _) = next_on(&server.media).await;
        assert_eq!(packet[packet.len() - TAG..], [server_key(9); TAG]);
        shake_as_client(&server.media, to, 9).await;
        for seq in 0..5 {
            let packet = audio_packet(seq, Some(client_key(9)));
            server.media.send_to(&packet, to).await.unwrap();
        }
        assert!(
            all_on(&stranger, Duration::from_millis(50))
                .await
                .is_empty()
        );
    };
    let (report, ()) = tokio::join!(call, far);
    let report = report.unwrap();
    assert_eq!(
        (report.reason, report.stats.received),
        (EndReason::LocalBye, 5)
    );
}

/// Play a far end that has another certificate than it said, on the audio or the video line, and
/// check that no media goes to that line. Returns when our BYE is there.
async fn impostor(server: &Server, video: &UdpSocket, wrong: usize) {
    let sockets = [&server.media, video];
    if wrong == 1 {
        shake_as_server(sockets[0]).await;
    }
    let (theirs, to) = next_on(sockets[wrong]).await;
    let answer = hello(b'S', theirs[2], [0xCC; 32]);
    sockets[wrong].send_to(&answer, to).await.unwrap();
    let after = all_on(sockets[wrong], Duration::from_millis(500)).await;
    assert!(after.iter().all(|p| p[0] == 22), "media went out");
    assert_eq!(server.requests(Method::Bye).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_certificate_ends_a_call_of_ours() {
    for wrong in [0, 1] {
        let video = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = video.local_addr().unwrap().port();
        let answer = move |_: &str| (200, lines("passive", [THEIR_PRINT; 2], port));
        let server = server_that(Some(Box::new(answer)), None).await;
        let (client, _) = server
            .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
            .await;
        let (progress, _kept) = mpsc::unbounded_channel();
        let call = client.call_with_video(server.account(), call_for(5000), camera(), progress);
        let (report, ()) = tokio::join!(call, impostor(&server, &video, wrong));
        let report = report.unwrap();
        assert_eq!(report.reason, EndReason::NoMediaKeys);
        assert!(report.ended_line().contains("reason=no-media-keys "));
        assert!(report.duration < Duration::from_secs(2));
    }
}

async fn report_of(mut events: mpsc::UnboundedReceiver<ListenProgress>) -> CallReport {
    loop {
        if let ListenProgress::Ended(report) = events.recv().await.expect("the call's report") {
            return report;
        }
    }
}

/// `acked`: whether the far end acknowledged our 200 before it showed its certificate.
async fn wrong_certificate_of_a_caller(wrong: usize, acked: bool) {
    let video = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = video.local_addr().unwrap().port();
    let offer = lines("actpass", [THEIR_PRINT; 2], port);
    let offer: Vec<&str> = offer.iter().map(String::as_str).collect();
    let server = server(None, Some(&offer)).await;
    let (client, _) = server
        .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
        .await;
    let (progress, events) = mpsc::unbounded_channel();
    let script = async {
        let answered = server.final_response().await;
        assert_eq!(answered.status, 200);
        let ack = || {
            let to = answered.headers.get("To").unwrap();
            let ack = request(server.port, Method::Ack, 1, to, "");
            server.send.send(ack).unwrap();
        };
        if acked {
            ack();
            impostor(&server, &video, wrong).await;
        } else {
            let (theirs, to) = next_on(&server.media).await;
            let answer = hello(b'S', theirs[2], [0xCC; 32]);
            server.media.send_to(&answer, to).await.unwrap();
            let after = all_on(&server.media, Duration::from_millis(300)).await;
            assert!(after.iter().all(|p| p[0] == 22), "media went out");
            // No BYE before the ACK (RFC 3261 section 15).
            assert!(server.requests(Method::Bye).is_empty());
            ack();
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(server.requests(Method::Bye).len(), 1);
        }
        report_of(events).await
    };
    let report = listen_with(&server, client, progress, script).await;
    assert_eq!(report.reason, EndReason::NoMediaKeys);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_certificate_ends_a_call_that_we_answered() {
    wrong_certificate_of_a_caller(0, true).await;
    wrong_certificate_of_a_caller(1, true).await;
    wrong_certificate_of_a_caller(0, false).await;
}

/// Nobody answers, or nobody begins: the call ends after 10 s, and nothing but hellos went out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_handshake_in_ten_seconds_ends_the_call() {
    async fn silent(setup: &'static str) {
        let answer = move |_: &str| {
            let mut lines = vec![format!("m=audio PORT {DTLS} 0")];
            lines.extend(dtls_lines(setup, THEIR_PRINT));
            (200, lines)
        };
        let server = server_that(Some(Box::new(answer)), None).await;
        let (client, _) = server
            .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
            .await;
        let (progress, _kept) = mpsc::unbounded_channel();
        let began = Instant::now();
        let call = client.call(server.account(), call_for(20_000), progress);
        let heard = all_on(&server.media, Duration::from_millis(10_500));
        let (report, heard) = tokio::join!(call, heard);
        let report = report.unwrap();
        assert_eq!(report.reason, EndReason::NoMediaKeys);
        let took = began.elapsed();
        assert!(took >= Duration::from_secs(10), "{took:?}");
        assert!(
            report.duration < Duration::from_millis(10_500),
            "{report:?}"
        );
        assert!(heard.iter().all(|p| p[0] == 22), "media went out");
        assert_eq!(heard.is_empty(), setup == "active");
        assert_eq!(server.requests(Method::Bye).len(), 1);
    }
    tokio::join!(silent("passive"), silent("active"));
}
