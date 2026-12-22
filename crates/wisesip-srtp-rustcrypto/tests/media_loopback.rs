//! Encrypted audio between two `MediaSession`s, through a relay that keeps every datagram.

use std::{
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::UdpSocket, time::Instant};
use wisesip_core::{
    AudioSink, AudioSource, AudioSourceSpec, MediaHandle, MediaSession, SrtpError, SrtpKeys,
    SrtpProvider, SrtpSession, SrtpSuite,
};
use wisesip_sdp::{AudioFormat, CryptoSuite, Direction, InlineKey, Negotiated, NegotiatedCrypto};
use wisesip_srtp_rustcrypto::RustCryptoSrtp;

type Packets = Arc<Mutex<Vec<Vec<u8>>>>;

/// The real provider, keeping what it was given to encrypt.
struct Recording(Packets);
struct RecordingSession(Box<dyn SrtpSession>, Packets);

impl SrtpProvider for Recording {
    fn session(&self, keys: &SrtpKeys) -> Box<dyn SrtpSession> {
        Box::new(RecordingSession(
            RustCryptoSrtp.session(keys),
            self.0.clone(),
        ))
    }
    fn generate_keys(&self, suite: SrtpSuite) -> io::Result<SrtpKeys> {
        RustCryptoSrtp.generate_keys(suite)
    }
}

impl SrtpSession for RecordingSession {
    fn protect_rtp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        self.1.lock().unwrap().push(packet[12..].to_vec());
        self.0.protect_rtp(packet)
    }
    fn unprotect_rtp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        self.0.unprotect_rtp(packet)
    }
    fn protect_rtcp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        self.1.lock().unwrap().push(packet[8..].to_vec());
        self.0.protect_rtcp(packet)
    }
    fn unprotect_rtcp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        self.0.unprotect_rtcp(packet)
    }
}

/// An even port and the one above it.
async fn pair() -> (Arc<UdpSocket>, Arc<UdpSocket>) {
    loop {
        let rtp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = rtp.local_addr().unwrap().port();
        if port % 2 == 0
            && let Ok(rtcp) = UdpSocket::bind(("127.0.0.1", port + 1)).await
        {
            return (Arc::new(rtp), Arc::new(rtcp));
        }
    }
}

/// Everything that comes in on `from` goes out of `to` to `target`, and into `wire`.
fn forward(from: Arc<UdpSocket>, to: Arc<UdpSocket>, target: SocketAddr, wire: Packets) {
    tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        while let Ok((n, _)) = from.recv_from(&mut buf).await {
            wire.lock().unwrap().push(buf[..n].to_vec());
            let _ = to.send_to(&buf[..n], target).await;
        }
    });
}

fn key(first: u8) -> InlineKey {
    InlineKey {
        master_key: [first; 16],
        master_salt: [first + 1; 14],
    }
}

fn agreed(remote: SocketAddr, crypto: Option<NegotiatedCrypto>) -> Negotiated {
    Negotiated {
        format: AudioFormat::Pcmu,
        payload_type: 0,
        remote,
        direction: Direction::SendRecv,
        event_payload_type: None,
        crypto,
    }
}

fn keys(suite: CryptoSuite, local: u8, remote: u8) -> Option<NegotiatedCrypto> {
    Some(NegotiatedCrypto {
        suite,
        local: key(local),
        remote: key(remote),
    })
}

fn port_of(port: u16) -> SocketAddr {
    ([127, 0, 0, 1], port).into()
}

fn tone(session: MediaSession, agreed: &Negotiated, cname: &str) -> MediaHandle {
    let tone = AudioSource::open(&AudioSourceSpec::Tone(440)).unwrap();
    session.start(agreed, tone, AudioSink::Null, cname.into())
}

struct Call {
    a: MediaHandle,
    b: MediaHandle,
    /// Where `b` receives RTP, and the relay socket it hears from.
    b_rtp: SocketAddr,
    to_b: Arc<UdpSocket>,
    to_b_rtcp: Arc<UdpSocket>,
    rtp: Packets,
    rtcp: Packets,
    plain: Packets,
}

/// `a` encrypts with key 10 and `b` with key 20; `b` believes that `a`'s key is `b_expects`.
async fn call(suite: CryptoSuite, b_expects: u8) -> Call {
    let bind = || async { MediaSession::bind([127, 0, 0, 1].into()).await.unwrap() };
    let (a, b) = (bind().await, bind().await);
    let ((a_rtp, a_rtcp), (b_rtp, b_rtcp)) = (pair().await, pair().await);
    let (rtp, rtcp, plain) = (Packets::default(), Packets::default(), Packets::default());
    let (at_a, at_b) = (a.local_port(), b.local_port());
    forward(a_rtp.clone(), b_rtp.clone(), port_of(at_b), rtp.clone());
    forward(b_rtp.clone(), a_rtp.clone(), port_of(at_a), rtp.clone());
    forward(
        a_rtcp.clone(),
        b_rtcp.clone(),
        port_of(at_b + 1),
        rtcp.clone(),
    );
    forward(b_rtcp.clone(), a_rtcp, port_of(at_a + 1), rtcp.clone());
    let provider = Arc::new(Recording(plain.clone()));
    let a_agreed = agreed(a_rtp.local_addr().unwrap(), keys(suite, 10, 20));
    let b_agreed = agreed(b_rtp.local_addr().unwrap(), keys(suite, 20, b_expects));
    Call {
        a: tone(a.with_srtp(provider.clone()), &a_agreed, "alice@test"),
        b: tone(b.with_srtp(provider), &b_agreed, "bob@test"),
        b_rtp: port_of(at_b),
        to_b: b_rtp,
        to_b_rtcp: b_rtcp,
        rtp,
        rtcp,
        plain,
    }
}

async fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !done() {
        assert!(Instant::now() < deadline, "no {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn contains(datagram: &[u8], part: &[u8]) -> bool {
    datagram.windows(part.len()).any(|w| w == part)
}

#[tokio::test]
async fn audio_and_reports_are_encrypted_both_ways() {
    for (suite, tag) in [
        (CryptoSuite::AesCm128HmacSha1_80, 10),
        (CryptoSuite::AesCm128HmacSha1_32, 4),
    ] {
        let call = call(suite, 10).await;
        until("audio", || call.rtp.lock().unwrap().len() >= 100).await;
        until("reports", || call.rtcp.lock().unwrap().len() >= 2).await;
        let (a, b) = (call.a.stop().await, call.b.stop().await);
        assert!(a.received >= 40 && b.received >= 40, "{a:?} {b:?}");
        let plain = call.plain.lock().unwrap().clone();
        let rtp = call.rtp.lock().unwrap().clone();
        let rtcp = call.rtcp.lock().unwrap().clone();
        assert!(plain.len() >= 100);
        for datagram in &rtp {
            assert_eq!(datagram.len(), 12 + 160 + tag);
        }
        for datagram in &rtcp {
            assert_eq!(datagram[datagram.len() - 14] & 0x80, 0x80, "the E-bit");
            assert!(!contains(datagram, b"alice@test") && !contains(datagram, b"bob@test"));
        }
        for datagram in rtp.iter().chain(&rtcp) {
            assert!(!plain.iter().any(|p| contains(datagram, p)));
        }
    }
}

#[tokio::test]
async fn audio_under_another_key_is_not_heard() {
    let call = call(CryptoSuite::AesCm128HmacSha1_80, 99).await;
    until("audio", || call.rtp.lock().unwrap().len() >= 60).await;
    let (a, b) = (call.a.stop().await, call.b.stop().await);
    assert!(a.received >= 20, "{a:?}");
    assert_eq!(b.received, 0);
}

/// Plain, forged and replayed datagrams, some before the first good one and from elsewhere:
/// none is played, and none takes the lock that the call's own stream needs.
#[tokio::test]
async fn plain_forged_and_replayed_datagrams_change_nothing() {
    let call = call(CryptoSuite::AesCm128HmacSha1_80, 10).await;
    let attacker = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut plain = vec![0x80, 0, 0, 1, 0, 0, 0, 1, 9, 9, 9, 9];
    plain.resize(172, 0x55);
    let mut forged = plain.clone();
    forged.resize(182, 0xAA);
    // An empty receiver report, plain, and with an index and a tag that are made up.
    let plain_report = vec![0x80, 201, 0, 1, 9, 9, 9, 9];
    let mut forged_report = plain_report.clone();
    forged_report.extend([0x80, 0, 0, 1]);
    forged_report.resize(22, 0xAA);
    let b_rtcp = port_of(call.b_rtp.port() + 1);
    let mut bad = 0;
    for _ in 0..50 {
        for datagram in [&plain, &forged] {
            attacker.send_to(datagram, call.b_rtp).await.unwrap();
            call.to_b.send_to(datagram, call.b_rtp).await.unwrap();
            bad += 2;
        }
        for report in [&plain_report, &forged_report] {
            call.to_b_rtcp.send_to(report, b_rtcp).await.unwrap();
        }
        let old = call.rtp.lock().unwrap().first().cloned();
        if let Some(old) = old {
            call.to_b.send_to(&old, call.b_rtp).await.unwrap();
            bad += 1;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    until("audio", || call.rtp.lock().unwrap().len() >= 100).await;
    let a = call.a.stop().await;
    let sent = a.sent;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let b = call.b.finish().await;
    assert!(bad >= 200);
    assert!(
        b.stats.received >= 40 && b.stats.received <= sent,
        "{b:?} {sent}"
    );
    // A replay that got through would count as a packet too many, and a forgery as dropped.
    assert!(b.stats.lost >= 0 && b.stats.dropped == 0, "{b:?}");
    assert!(b.stats.rtcp_received <= a.rtcp_sent, "{b:?} {a:?}");
    assert_eq!(b.foreign, 0, "nothing unauthentic reaches the lock");
}

/// Keys were agreed but nothing can encrypt: silence, not plain RTP.
#[tokio::test]
async fn without_a_provider_nothing_is_sent() {
    let (rtp, rtcp) = pair().await;
    let session = MediaSession::bind([127, 0, 0, 1].into()).await.unwrap();
    let agreed = agreed(
        rtp.local_addr().unwrap(),
        keys(CryptoSuite::AesCm128HmacSha1_80, 10, 20),
    );
    let handle = tone(session, &agreed, "alice@test");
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
    handle.stop().await;
}

#[test]
fn generated_keys_differ_and_do_not_show_in_debug() {
    let make = || {
        RustCryptoSrtp
            .generate_keys(SrtpSuite::AesCm128HmacSha1_80)
            .unwrap()
    };
    let (a, b) = (make(), make());
    assert_ne!(a.master_key, b.master_key);
    assert_ne!(a.master_salt, b.master_salt);
    assert!(a.master_key != [0; 16] && a.master_salt != [0; 14]);
    assert_eq!(
        format!("{a:?}"),
        "SrtpKeys { suite: AesCm128HmacSha1_80, .. }"
    );
}
