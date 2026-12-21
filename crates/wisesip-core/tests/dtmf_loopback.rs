//! Digits in calls (RFC 4733 events): two real clients through a small proxy, and a scripted
//! peer whose answer decides whether `telephone-event` was agreed.

use bytes::Bytes;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    net::UdpSocket,
    sync::{Mutex, Notify, mpsc},
};
use wisesip_core::{
    Account, AudioSinkSpec, AudioSourceSpec, CallOptions, CallReport, Client, Driver, EndReason,
    ListenOptions, ListenProgress, Transport, UdpTransport,
};
use wisesip_sip::{Headers, Method, Response, SipMessage, parse, timers::Timers};

const LOOPBACK: &str = "127.0.0.1:0";
const CALL_SECONDS: u64 = 3;
/// Seconds after the answer at which digits go out in these tests.
const DIGITS_AT: Duration = Duration::from_millis(500);

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

/// A registrar that is also a proxy for two parties: it answers REGISTER itself and hands every
/// other message to the registered party that did not send it.
struct Proxy {
    addr: SocketAddr,
}

async fn proxy() -> Proxy {
    let sock = UdpSocket::bind(LOOPBACK).await.unwrap();
    let addr = sock.local_addr().unwrap();
    tokio::spawn(async move {
        let mut parties: Vec<SocketAddr> = Vec::new();
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.unwrap();
            let Ok(message) = parse(&buf[..n]) else {
                continue;
            };
            match message {
                SipMessage::Request(req) if req.method == Method::Register => {
                    if !parties.contains(&from) {
                        parties.push(from);
                    }
                    let mut ok = Response::for_request(&req, 200, "OK");
                    let asked = req.headers.get("Expires").unwrap_or("300");
                    ok.headers.push("Expires", asked.min("300"));
                    sock.send_to(&SipMessage::Response(ok).to_bytes(), from)
                        .await
                        .unwrap();
                }
                _ => {
                    if let Some(to) = parties.iter().find(|p| **p != from) {
                        sock.send_to(&buf[..n], to).await.unwrap();
                    }
                }
            }
        }
    });
    Proxy { addr }
}

fn account(user: &str, proxy: &Proxy) -> Account {
    Account {
        outbound_proxy: None,
        user: user.into(),
        password: "secret".into(),
        domain: "127.0.0.1".into(),
        port: proxy.addr.port(),
        transport: Transport::Udp,
    }
}

async fn client() -> Client {
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    Client::new(Driver::start_with_timers(t, fast_timers()))
}

/// What a finished call left: both reports.
struct Finished {
    caller: CallReport,
    listener: CallReport,
}

/// One call of `CALL_SECONDS` from 1001 to 1003 through a proxy; each side sends its digits
/// (none when empty) at `DIGITS_AT` after the answer.
async fn call_between(caller_digits: &str, listener_digits: &str) -> Finished {
    call_recording(caller_digits, listener_digits, AudioSinkSpec::Null).await
}

/// [`call_between`], the caller recording what it hears into `caller_sink`.
async fn call_recording(
    caller_digits: &str,
    listener_digits: &str,
    caller_sink: AudioSinkSpec,
) -> Finished {
    let proxy = proxy().await;
    let (progress, mut steps) = mpsc::unbounded_channel();
    let listening = client().await;
    let stop = Arc::new(Notify::new());
    let stopped = stop.clone();
    let listener_account = account("1003", &proxy);
    let listener_digits = listener_digits.to_string();
    let listen_task = tokio::spawn(async move {
        listening
            .listen(
                listener_account,
                ListenOptions {
                    auto_answer: true,
                    answer_after: Duration::ZERO,
                    reject: None,
                    reject_after: Duration::ZERO,
                    max_calls: Some(1),
                    audio_source: AudioSourceSpec::Tone(880),
                    audio_sink: AudioSinkSpec::Null,
                    media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
                    dtmf: listener_digits,
                    dtmf_at: DIGITS_AT,
                    hold_at: None,
                    hold_for: Duration::from_secs(3),
                    session_expires: None,
                },
                async move { stopped.notified().await },
                progress,
            )
            .await
    });
    assert!(matches!(
        steps.recv().await,
        Some(ListenProgress::Registered { .. })
    ));
    assert_eq!(steps.recv().await, Some(ListenProgress::Listening));

    let (call_progress, _ignored) = mpsc::unbounded_channel();
    let caller_report = client()
        .await
        .call(
            account("1001", &proxy),
            CallOptions {
                target: "1003".into(),
                duration: Duration::from_secs(CALL_SECONDS),
                audio_source: AudioSourceSpec::Tone(440),
                audio_sink: caller_sink,
                media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
                dtmf: caller_digits.to_string(),
                dtmf_at: DIGITS_AT,
                hold_at: None,
                hold_for: Duration::from_secs(3),
                session_expires: None,
                cancel_after: None,
                answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
            },
            call_progress,
        )
        .await
        .expect("the call succeeds");
    tokio::time::timeout(Duration::from_secs(10), listen_task)
        .await
        .expect("listen returns after its one call")
        .unwrap()
        .expect("listen ends cleanly");
    let mut listener_report = None;
    while let Ok(step) = steps.try_recv() {
        if let ListenProgress::Ended(report) = step {
            listener_report = Some(report);
        }
    }
    Finished {
        caller: caller_report,
        listener: listener_report.expect("the listener's call ended"),
    }
}

#[tokio::test]
async fn digits_the_caller_sends_arrive_in_order_at_the_listener_and_only_there() {
    let done = call_between("123#", "").await;
    assert_eq!(done.caller.reason, EndReason::LocalBye);
    assert_eq!(done.caller.dtmf_sent, "123#");
    assert_eq!(done.listener.dtmf_received, "123#");
    // What one side sent is not what it received, nor the other way round.
    assert_eq!(done.caller.dtmf_received, "");
    assert_eq!(done.listener.dtmf_sent, "");
}

#[tokio::test]
async fn digits_the_listener_sends_arrive_in_order_at_the_caller_and_only_there() {
    let done = call_between("", "#321").await;
    assert_eq!(done.listener.dtmf_sent, "#321");
    assert_eq!(done.caller.dtmf_received, "#321");
    assert_eq!(done.listener.dtmf_received, "");
    assert_eq!(done.caller.dtmf_sent, "");
}

#[tokio::test]
async fn digits_sent_by_both_sides_at_once_each_arrive_whole_and_in_order() {
    let done = call_between("123#", "*0AD").await;
    assert_eq!(done.caller.dtmf_sent, "123#");
    assert_eq!(done.listener.dtmf_received, "123#");
    assert_eq!(done.listener.dtmf_sent, "*0AD");
    assert_eq!(done.caller.dtmf_received, "*0AD");
}

#[tokio::test]
async fn the_recorded_tone_still_passes_its_check_when_digits_are_sent_mid_call() {
    let file = std::env::temp_dir().join(format!("wisesip-dtmf-{}.wav", std::process::id()));
    let done = call_recording("", "123#", AudioSinkSpec::File(file.clone())).await;
    assert_eq!(done.caller.dtmf_received, "123#");
    let wav = wisesip_audio::wav::parse(&std::fs::read(&file).unwrap()).unwrap();
    let _ = std::fs::remove_file(&file);
    let report = wisesip_audio::tone::analyze(&wav.samples, 8000);
    // The listener sends 880 Hz; the digits take about a second of its audio.
    assert_eq!(report.dominant_hz, 880, "{report:?}");
    assert!(report.active_ms >= 1500, "{report:?}");
}

/// An RTP datagram and when it arrived.
type Datagram = (std::time::Instant, Vec<u8>);

/// A scripted far end: answers an INVITE with a session description (its RTP port filled in)
/// and keeps every RTP datagram that reaches that port, with its arrival time.
struct Scripted {
    sip: SocketAddr,
    answered_at: Arc<Mutex<Option<std::time::Instant>>>,
    rtp: Arc<Mutex<Vec<Datagram>>>,
}

/// `events`: whether the answer agrees `telephone-event` on payload type 101.
async fn scripted(events: bool) -> Scripted {
    let sock = UdpSocket::bind(LOOPBACK).await.unwrap();
    let sip = sock.local_addr().unwrap();
    let rtp_sock = UdpSocket::bind(LOOPBACK).await.unwrap();
    let rtp_port = rtp_sock.local_addr().unwrap().port();
    let rtp = Arc::new(Mutex::new(Vec::new()));
    let log = rtp.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 2048];
        loop {
            let (n, _) = rtp_sock.recv_from(&mut buf).await.unwrap();
            log.lock()
                .await
                .push((std::time::Instant::now(), buf[..n].to_vec()));
        }
    });
    let answered_at = Arc::new(Mutex::new(None));
    let marked = answered_at.clone();
    let event_lines = if events {
        "a=rtpmap:101 telephone-event/8000\r\na=fmtp:101 0-15\r\n"
    } else {
        ""
    };
    let formats = if events { "0 101" } else { "0" };
    let sdp = format!(
        "v=0\r\no=- 9 9 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
         m=audio {rtp_port} RTP/AVP {formats}\r\na=rtpmap:0 PCMU/8000\r\n{event_lines}"
    );
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.unwrap();
            let Ok(SipMessage::Request(req)) = parse(&buf[..n]) else {
                continue;
            };
            let reply = |body: &str| {
                let mut h = Headers::new();
                for name in ["Via", "From", "To", "Call-ID", "CSeq"] {
                    for v in req.headers.get_all(name) {
                        if name == "To" && !v.contains("tag=") {
                            h.push(name, format!("{v};tag=peer1"));
                        } else {
                            h.push(name, v);
                        }
                    }
                }
                h.push("Contact", format!("<sip:peer@{sip}>"));
                if !body.is_empty() {
                    h.push("Content-Type", "application/sdp");
                }
                h.push("Content-Length", body.len().to_string());
                SipMessage::Response(Response {
                    status: 200,
                    reason: "OK".into(),
                    headers: h,
                    body: Bytes::copy_from_slice(body.as_bytes()),
                })
                .to_bytes()
            };
            match req.method {
                Method::Register => {
                    let mut ok = Response::for_request(&req, 200, "OK");
                    ok.headers.push("Expires", "300");
                    sock.send_to(&SipMessage::Response(ok).to_bytes(), from)
                        .await
                        .unwrap();
                }
                Method::Invite => {
                    *marked.lock().await = Some(std::time::Instant::now());
                    sock.send_to(&reply(&sdp), from).await.unwrap();
                }
                Method::Bye => {
                    sock.send_to(&reply(""), from).await.unwrap();
                }
                _ => {}
            }
        }
    });
    Scripted {
        sip,
        answered_at,
        rtp,
    }
}

/// A call to the scripted peer that sends `digits` at `at` after the answer and lasts `lasts`.
async fn call_scripted(peer: &Scripted, digits: &str, at: Duration, lasts: Duration) -> CallReport {
    let (progress, _ignored) = mpsc::unbounded_channel();
    client()
        .await
        .call(
            Account {
                outbound_proxy: None,
                user: "1001".into(),
                password: "secret".into(),
                domain: "127.0.0.1".into(),
                port: peer.sip.port(),
                transport: Transport::Udp,
            },
            CallOptions {
                target: "1003".into(),
                duration: lasts,
                audio_source: AudioSourceSpec::Null,
                audio_sink: AudioSinkSpec::Null,
                media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
                dtmf: digits.to_string(),
                dtmf_at: at,
                hold_at: None,
                hold_for: Duration::from_secs(3),
                session_expires: None,
                cancel_after: None,
                answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
            },
            progress,
        )
        .await
        .expect("the call succeeds")
}

/// The payload type of an RTP datagram.
fn payload_type(datagram: &[u8]) -> u8 {
    datagram[1] & 0x7f
}

#[tokio::test]
async fn a_far_end_that_did_not_agree_telephone_event_gets_no_event_packet() {
    let peer = scripted(false).await;
    let report = call_scripted(
        &peer,
        "123#",
        Duration::from_millis(200),
        Duration::from_millis(1500),
    )
    .await;
    assert_eq!(report.reason, EndReason::LocalBye);
    assert_eq!(report.dtmf_sent, "");
    let packets = peer.rtp.lock().await;
    assert!(packets.len() > 30, "audio still flows: {}", packets.len());
    assert!(
        packets.iter().all(|(_, p)| payload_type(p) == 0),
        "only PCMU goes out"
    );
}

#[tokio::test]
async fn the_digits_wait_for_their_time_after_the_answer_and_go_out_as_events() {
    let peer = scripted(true).await;
    let at = Duration::from_millis(900);
    let report = call_scripted(&peer, "1", at, Duration::from_millis(2000)).await;
    assert_eq!(report.dtmf_sent, "1");
    let answered = peer.answered_at.lock().await.expect("the peer answered");
    let packets = peer.rtp.lock().await;
    let events: Vec<_> = packets
        .iter()
        .filter(|(_, p)| payload_type(p) == 101)
        .collect();
    // 8 packets of 20 ms, the last one three times.
    assert_eq!(events.len(), 10, "{} event packets", events.len());
    // Nothing before the time given: the peer marks its 200 slightly before the caller sees it.
    let first = events[0].0.duration_since(answered);
    assert!(
        first >= at - Duration::from_millis(50),
        "first at {first:?}"
    );
    assert!(
        first <= at + Duration::from_millis(500),
        "first at {first:?}"
    );
    // The event is digit 1 (RFC 4733: the event code is the first payload byte).
    assert_eq!(events[0].1[12], 1);
}
