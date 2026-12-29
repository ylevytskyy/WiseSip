//! Encrypted video between two `VideoSession`s, through a relay that keeps every datagram.

mod relay;

use relay::{Packets, Recording, contains, first_sequence, forward, keys, pair, port_of, until};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::net::UdpSocket;
use wisesip_core::{VideoHandle, VideoOptions, VideoSession, VideoSource};
use wisesip_sdp::{AgreedKeys, CryptoSuite, Direction, NegotiatedCrypto, VideoNegotiated};

fn agreed(remote: SocketAddr, crypto: Option<NegotiatedCrypto>) -> VideoNegotiated {
    VideoNegotiated {
        payload_type: 96,
        remote,
        direction: Direction::SendRecv,
        packetization_mode: 1,
        crypto: crypto.map(AgreedKeys::Sdes),
        rtcp_mux: false,
        ice: None,
    }
}

fn camera(session: VideoSession, agreed: &VideoNegotiated, cname: &str) -> VideoHandle {
    let options = VideoOptions {
        source: VideoSource::Camera,
        ..VideoOptions::default()
    };
    session
        .start(agreed, VideoSource::Camera, &options, cname.into())
        .unwrap()
}

struct Call {
    a: VideoHandle,
    b: VideoHandle,
    /// Where `b` receives RTP, and the relay sockets it hears from.
    b_rtp: SocketAddr,
    to_b: Arc<UdpSocket>,
    to_b_rtcp: Arc<UdpSocket>,
    from_a: Packets,
    from_b: Packets,
    rtcp: Packets,
    plain: Packets,
}

/// `a` encrypts with key 10 and `b` with key 20; `b` believes that `a`'s key is `b_expects`.
async fn call(suite: CryptoSuite, b_expects: u8) -> Call {
    let bind = || async { VideoSession::bind([127, 0, 0, 1].into()).await.unwrap() };
    let (a, b) = (bind().await, bind().await);
    let ((a_rtp, a_rtcp), (b_rtp, b_rtcp)) = (pair().await, pair().await);
    let (from_a, from_b) = (Packets::default(), Packets::default());
    let (rtcp, plain) = (Packets::default(), Packets::default());
    let (at_a, at_b) = (port_of(a.local_port()), port_of(b.local_port()));
    let above = |to: SocketAddr| port_of(to.port() + 1);
    forward(a_rtp.clone(), b_rtp.clone(), at_b, from_a.clone());
    forward(b_rtp.clone(), a_rtp.clone(), at_a, from_b.clone());
    forward(a_rtcp.clone(), b_rtcp.clone(), above(at_b), rtcp.clone());
    forward(b_rtcp.clone(), a_rtcp, above(at_a), rtcp.clone());
    let provider = Arc::new(Recording(plain.clone()));
    let a_agreed = agreed(a_rtp.local_addr().unwrap(), keys(suite, 10, 20));
    let b_agreed = agreed(b_rtp.local_addr().unwrap(), keys(suite, 20, b_expects));
    Call {
        a: camera(a.with_srtp(provider.clone()), &a_agreed, "alice@test"),
        b: camera(b.with_srtp(provider), &b_agreed, "bob@test"),
        b_rtp: at_b,
        to_b: b_rtp,
        to_b_rtcp: b_rtcp,
        from_a,
        from_b,
        rtcp,
        plain,
    }
}

fn count(packets: &Packets) -> usize {
    packets.lock().unwrap().len()
}

#[tokio::test]
async fn video_and_its_reports_are_encrypted_both_ways() {
    for (suite, tag) in [
        (CryptoSuite::AesCm128HmacSha1_80, 10),
        (CryptoSuite::AesCm128HmacSha1_32, 4),
    ] {
        let call = call(suite, 10).await;
        until("video", || {
            count(&call.from_a).min(count(&call.from_b)) >= 60
        })
        .await;
        until("reports", || count(&call.rtcp) >= 2).await;
        let (a, b) = (call.a.stop().await.unwrap(), call.b.stop().await.unwrap());
        assert!(a.stats.frames_decoded >= 3, "{:?}", a.stats);
        assert!(b.stats.frames_decoded >= 3, "{:?}", b.stats);
        let plain = call.plain.lock().unwrap().clone();
        let sizes: Vec<usize> = plain.iter().map(Vec::len).collect();
        let rtp = [&call.from_a, &call.from_b].map(|p| p.lock().unwrap().clone());
        for datagram in rtp.iter().flatten() {
            assert!(sizes.contains(&(datagram.len() - 12 - tag)));
            let body = &datagram[12..];
            assert!(!plain.iter().any(|p| body.starts_with(p)));
        }
        for datagram in call.rtcp.lock().unwrap().iter() {
            assert_eq!(datagram[datagram.len() - 14] & 0x80, 0x80, "the E-bit");
            assert!(!contains(datagram, b"alice@test") && !contains(datagram, b"bob@test"));
        }
    }
}

#[tokio::test]
async fn video_under_another_key_is_not_heard() {
    let call = call(CryptoSuite::AesCm128HmacSha1_80, 99).await;
    until("video", || {
        count(&call.from_a).min(count(&call.from_b)) >= 40
    })
    .await;
    let (a, b) = (call.a.stop().await.unwrap(), call.b.stop().await.unwrap());
    assert!(a.stats.rtp_received >= 20, "{:?}", a.stats);
    assert_eq!(b.stats.rtp_received, 0);
    assert_eq!(b.stats.frames_decoded, 0);
}

/// Plain, forged and replayed datagrams, some before the first good one and from elsewhere: none
/// is taken, and none takes the lock that the call's own stream needs.
#[tokio::test]
async fn plain_forged_and_replayed_datagrams_change_nothing() {
    let call = call(CryptoSuite::AesCm128HmacSha1_80, 10).await;
    let attacker = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut plain = vec![0x80, 96, 0, 1, 0, 0, 0, 1, 9, 9, 9, 9, 0x67];
    plain.resize(200, 0x55);
    let mut forged = plain.clone();
    forged.resize(210, 0xAA);
    let plain_report = vec![0x80, 201, 0, 1, 9, 9, 9, 9];
    let mut forged_report = plain_report.clone();
    forged_report.extend([0x80, 0, 0, 1]);
    forged_report.resize(22, 0xAA);
    let b_rtcp = port_of(call.b_rtp.port() + 1);
    let mut replays = 0;
    for _ in 0..50 {
        for datagram in [&plain, &forged] {
            attacker.send_to(datagram, call.b_rtp).await.unwrap();
            call.to_b.send_to(datagram, call.b_rtp).await.unwrap();
        }
        for report in [&plain_report, &forged_report] {
            attacker.send_to(report, b_rtcp).await.unwrap();
            call.to_b_rtcp.send_to(report, b_rtcp).await.unwrap();
        }
        let old = call.from_a.lock().unwrap().first().cloned();
        if let Some(old) = old {
            call.to_b.send_to(&old, call.b_rtp).await.unwrap();
            replays += 1;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    until("video", || count(&call.from_a) >= 60).await;
    call.a.stop().await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let b = call.b.stop().await.unwrap();
    assert!(replays >= 10, "{replays}");
    assert!(b.stats.frames_decoded >= 3, "{:?}", b.stats);
    // One replay or forgery that got through would be a packet too many.
    assert!(
        b.stats.rtp_received <= count(&call.from_a) as u64,
        "{:?} of {}",
        b.stats,
        count(&call.from_a)
    );
    assert_eq!(b.foreign, 0, "nothing unauthentic reaches the lock");
}

/// Keys were agreed but nothing can encrypt: silence, not plain RTP.
#[tokio::test]
async fn without_a_provider_no_video_is_sent() {
    let (rtp, rtcp) = pair().await;
    let session = VideoSession::bind([127, 0, 0, 1].into()).await.unwrap();
    let agreed = agreed(
        rtp.local_addr().unwrap(),
        keys(CryptoSuite::AesCm128HmacSha1_80, 10, 20),
    );
    let handle = camera(session, &agreed, "alice@test");
    let (mut one, mut two) = ([0u8; 2048], [0u8; 2048]);
    let heard = async {
        tokio::select! {
            _ = rtp.recv_from(&mut one) => {}
            _ = rtcp.recv_from(&mut two) => {}
        }
    };
    assert!(
        tokio::time::timeout(Duration::from_secs(6), heard)
            .await
            .is_err()
    );
    let report = handle.stop().await.unwrap();
    assert!(
        report.stats.frames_encoded > 0,
        "the camera ran: {:?}",
        report.stats
    );
}

/// Packets lost at the start must not hide a rollover from the far end (RFC 3711 section 3.3.1).
/// Of 16 streams that started anywhere, all would pass once in 65536 runs.
#[tokio::test]
async fn every_stream_starts_in_the_lower_half_of_the_sequence_numbers() {
    for _ in 0..16 {
        let far = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let session = VideoSession::bind([127, 0, 0, 1].into()).await.unwrap();
        let agreed = agreed(far.local_addr().unwrap(), None);
        let handle = camera(session, &agreed, "alice@test");
        let first = first_sequence(&far).await;
        assert!(first < 0x8000, "{first}");
        handle.stop().await;
    }
}
