//! A call whose far end sends no RTP and no RTCP packet for the media timeout ends itself:
//! a listener against a scripted registrar and caller, a caller against a scripted callee,
//! both over real loopback UDP sockets. Every test uses a 1 s limit, never the default.

use bytes::Bytes;
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::UdpSocket,
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use wisesip_core::{
    Account, CallError, CallOptions, CallReport, Client, DEFAULT_MEDIA_TIMEOUT, Driver, EndReason,
    ListenError, ListenOptions, ListenProgress, Transport, UdpTransport, VideoOptions, VideoSource,
};
use wisesip_sip::{Headers, Method, Request, Response, SipMessage, Uri, parse, timers::Timers};

const LOOPBACK: &str = "127.0.0.1:0";
const LIMIT: Duration = Duration::from_secs(1);
/// Long enough that a call cut at the limit is told from one that is still up.
const HOLD: Duration = Duration::from_secs(3);

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

/// A receiver report with no blocks: the smallest RTCP packet there is.
const RTCP: [u8; 8] = [0x80, 0xC9, 0, 1, 0, 0, 0, 1];

/// A PCMU packet of 20 ms.
fn rtp(sequence: u16) -> Vec<u8> {
    let mut packet = vec![0x80, 0x00];
    packet.extend_from_slice(&sequence.to_be_bytes());
    packet.extend_from_slice(&(u32::from(sequence) * 160).to_be_bytes());
    packet.extend_from_slice(&7u32.to_be_bytes());
    packet.extend_from_slice(&[0xFF; 160]);
    packet
}

/// An RTP socket on an even port and the RTCP socket above it: the far end's media.
struct Media {
    rtp: UdpSocket,
    rtcp: UdpSocket,
}

impl Media {
    async fn bind() -> Media {
        loop {
            let rtp = UdpSocket::bind(LOOPBACK).await.unwrap();
            let port = rtp.local_addr().unwrap().port();
            if port % 2 != 0 || port == u16::MAX {
                continue;
            }
            if let Ok(rtcp) = UdpSocket::bind(("127.0.0.1", port + 1)).await {
                return Media { rtp, rtcp };
            }
        }
    }

    fn port(&self) -> u16 {
        self.rtp.local_addr().unwrap().port()
    }

    async fn send_rtp(&self, to_port: u16, sequence: u16) {
        self.rtp
            .send_to(&rtp(sequence), ("127.0.0.1", to_port))
            .await
            .unwrap();
    }

    async fn send_rtcp(&self, to_rtp_port: u16) {
        self.rtcp
            .send_to(&RTCP, ("127.0.0.1", to_rtp_port + 1))
            .await
            .unwrap();
    }
}

/// An SDP body with an audio line and, with `video`, a video line.
fn sdp(audio: u16, video: Option<u16>) -> String {
    let mut sdp = format!(
        "v=0\r\no=- 5 5 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio {audio} RTP/AVP 0\r\n"
    );
    if let Some(port) = video {
        sdp.push_str(&format!(
            "m=video {port} RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\na=fmtp:96 profile-level-id=42C01E;packetization-mode=1\r\n"
        ));
    }
    sdp
}

/// The far end: registrar and, for the caller tests, callee, in one socket. It answers REGISTER
/// and BYE with 200 and records every request; with `callee_media` it answers an INVITE with
/// a 200 that names that media.
struct Far {
    sock: Arc<UdpSocket>,
    addr: SocketAddr,
    /// Where the client registered from.
    client: Arc<Mutex<Option<SocketAddr>>>,
    requests: Arc<Mutex<Vec<Request>>>,
    responses: Arc<Mutex<Vec<Response>>>,
}

async fn far(callee_media: Option<u16>) -> Far {
    let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
    let addr = sock.local_addr().unwrap();
    let client = Arc::new(Mutex::new(None));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let responses = Arc::new(Mutex::new(Vec::new()));
    let (s, c, rq, rs) = (
        sock.clone(),
        client.clone(),
        requests.clone(),
        responses.clone(),
    );
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = s.recv_from(&mut buf).await.unwrap();
            match parse(&buf[..n]) {
                Ok(SipMessage::Request(req)) => {
                    rq.lock().await.push(req.clone());
                    let reply = match req.method {
                        Method::Register => {
                            *c.lock().await = Some(from);
                            let mut ok = Response::for_request(&req, 200, "OK");
                            ok.headers.push("Expires", "300");
                            Some(ok)
                        }
                        Method::Bye => Some(Response::for_request(&req, 200, "OK")),
                        Method::Invite if callee_media.is_some() => {
                            let body = sdp(callee_media.unwrap(), None);
                            let mut ok = Response::for_request(&req, 200, "OK");
                            ok.headers.push("Contact", format!("<sip:1003@{addr}>"));
                            ok.headers.push("Content-Type", "application/sdp");
                            ok.body = Bytes::from(body);
                            Some(ok)
                        }
                        _ => None,
                    };
                    if let Some(mut reply) = reply {
                        // The Content-Length of what we attached, in place of the 0.
                        let mut headers = Headers::new();
                        for (name, value) in reply.headers.iter() {
                            if !name.eq_ignore_ascii_case("Content-Length") {
                                headers.push(name, value);
                            }
                        }
                        headers.push("Content-Length", reply.body.len().to_string());
                        reply.headers = headers;
                        s.send_to(&SipMessage::Response(reply).to_bytes(), from)
                            .await
                            .unwrap();
                    }
                }
                Ok(SipMessage::Response(r)) => rs.lock().await.push(r),
                Err(_) => {}
            }
        }
    });
    Far {
        sock,
        addr,
        client,
        requests,
        responses,
    }
}

impl Far {
    fn request(&self, method: Method, cseq: u32, to_tag: Option<&str>, body: &str) -> Vec<u8> {
        let mut h = Headers::new();
        h.push(
            "Via",
            format!("SIP/2.0/UDP {};branch=z9hG4bKc1{method}{cseq}", self.addr),
        );
        h.push("Max-Forwards", "70");
        h.push("From", "<sip:1001@127.0.0.1>;tag=caller1");
        h.push(
            "To",
            match to_tag {
                Some(tag) => format!("<sip:1003@127.0.0.1>;tag={tag}"),
                None => "<sip:1003@127.0.0.1>".to_string(),
            },
        );
        h.push("Call-ID", "c1");
        h.push("CSeq", format!("{cseq} {method}"));
        h.push("Contact", format!("<sip:1001@{}>", self.addr));
        if !body.is_empty() {
            h.push("Content-Type", "application/sdp");
        }
        h.push("Content-Length", body.len().to_string());
        SipMessage::Request(Request {
            method,
            uri: Uri::new("sip:1003@127.0.0.1"),
            headers: h,
            body: Bytes::copy_from_slice(body.as_bytes()),
        })
        .to_bytes()
    }

    async fn send(&self, bytes: &[u8]) {
        let to = self.client.lock().await.expect("the client registered");
        self.sock.send_to(bytes, to).await.unwrap();
    }

    async fn requests_of(&self, method: Method) -> Vec<Request> {
        let all = self.requests.lock().await;
        all.iter().filter(|r| r.method == method).cloned().collect()
    }

    /// Wait for the first request of `method`.
    async fn wait_for(&self, method: Method) -> Request {
        for _ in 0..1000 {
            if let Some(found) = self.requests_of(method.clone()).await.into_iter().next() {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no {method} within 5 s");
    }

    async fn wait_for_200(&self) -> Response {
        for _ in 0..400 {
            let found = self
                .responses
                .lock()
                .await
                .iter()
                .find(|r| r.status == 200 && r.headers.get("CSeq") == Some("1 INVITE"))
                .cloned();
            if let Some(r) = found {
                return r;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no 200 within 2 s");
    }
}

async fn client() -> Client {
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    Client::new(Driver::start_with_timers(t, fast_timers()))
}

fn account(user: &str, far: &Far) -> Account {
    Account {
        outbound_proxy: None,
        user: user.into(),
        password: "secret".into(),
        domain: "127.0.0.1".into(),
        port: far.addr.port(),
        transport: Transport::Udp,
    }
}

// ---- the listener ------------------------------------------------------------------------

struct Listener {
    task: JoinHandle<Result<(), ListenError>>,
    progress: mpsc::UnboundedReceiver<ListenProgress>,
}

/// Start `Client::listen_with_video` for one call with `limit` and wait until it listens.
async fn listen(far: &Far, limit: Duration, video: bool) -> Listener {
    let client = client().await;
    let options = ListenOptions {
        auto_answer: true,
        answer_after: Duration::ZERO,
        reject: None,
        reject_after: Duration::ZERO,
        max_calls: Some(1),
        audio_source: wisesip_core::AudioSourceSpec::Tone(440),
        audio_sink: wisesip_core::AudioSinkSpec::Null,
        media_timeout: limit,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: None,
        hold_for: Duration::from_secs(3),
        session_expires: None,
    };
    let video = VideoOptions {
        source: if video {
            VideoSource::Camera
        } else {
            VideoSource::None
        },
        ..VideoOptions::default()
    };
    let (tx, mut progress) = mpsc::unbounded_channel();
    let account = account("1003", far);
    let task = tokio::spawn(async move {
        client
            .listen_with_video(account, options, video, std::future::pending(), tx)
            .await
    });
    assert!(matches!(
        progress.recv().await,
        Some(ListenProgress::Registered { .. })
    ));
    assert_eq!(progress.recv().await, Some(ListenProgress::Listening));
    Listener { task, progress }
}

/// The ports the listener's 200 names, and the tag of its dialog.
struct Answered {
    audio: u16,
    video: Option<u16>,
    tag: String,
}

/// Send the INVITE for `offer`, read the 200 and acknowledge it.
async fn invite_and_ack(far: &Far, offer: &str) -> Answered {
    far.send(&far.request(Method::Invite, 1, None, offer)).await;
    let ok = far.wait_for_200().await;
    let answer = wisesip_sdp::parse(&ok.body).expect("an SDP answer");
    let tag = ok.headers.to().unwrap().tag().unwrap().to_string();
    far.send(&far.request(Method::Ack, 1, Some(&tag), "")).await;
    Answered {
        audio: answer.media[0].port,
        video: answer.media.get(1).map(|m| m.port).filter(|p| *p != 0),
        tag,
    }
}

async fn finished(listener: Listener) -> (Result<(), ListenError>, Vec<ListenProgress>) {
    let Listener { task, mut progress } = listener;
    let result = tokio::time::timeout(Duration::from_secs(6), task)
        .await
        .expect("listen returns")
        .unwrap();
    let steps = std::iter::from_fn(|| progress.try_recv().ok()).collect();
    (result, steps)
}

fn ended(steps: &[ListenProgress]) -> Vec<&CallReport> {
    steps
        .iter()
        .filter_map(|s| match s {
            ListenProgress::Ended(report) => Some(report),
            _ => None,
        })
        .collect()
}

/// While `for_time`, send `what` every `every`.
async fn keep_sending<F, Fut>(for_time: Duration, every: Duration, mut what: F)
where
    F: FnMut(u16) -> Fut,
    Fut: Future<Output = ()>,
{
    let start = Instant::now();
    let mut n = 0u16;
    while start.elapsed() < for_time {
        what(n).await;
        n += 1;
        tokio::time::sleep(every).await;
    }
}

/// No BYE has come from the listener and no call has ended.
async fn still_up(far: &Far, listener: &mut Listener) {
    assert!(
        far.requests_of(Method::Bye).await.is_empty(),
        "a BYE was sent"
    );
    while let Ok(step) = listener.progress.try_recv() {
        assert!(!matches!(step, ListenProgress::Ended(_)), "{step:?}");
    }
}

/// The caller hangs up; the call ends as the remote's BYE.
async fn hang_up_from_far(far: &Far, listener: Listener, tag: &str) {
    far.send(&far.request(Method::Bye, 2, Some(tag), "")).await;
    let (result, steps) = finished(listener).await;
    result.expect("listen ends after its one call");
    let reports = ended(&steps);
    assert_eq!(reports.len(), 1, "{steps:?}");
    assert_eq!(reports[0].reason, EndReason::RemoteBye);
}

#[tokio::test]
async fn a_caller_that_vanishes_after_the_ack_ends_the_call_with_a_bye_and_media_timeout() {
    let far = far(None).await;
    let media = Media::bind().await;
    let listener = listen(&far, LIMIT, false).await;
    let answered = invite_and_ack(&far, &sdp(media.port(), None)).await;
    // Some audio, then nothing. The listener sends audio to us all the while: that must not
    // keep the call up.
    keep_sending(Duration::from_millis(300), Duration::from_millis(20), |n| {
        media.send_rtp(answered.audio, n)
    })
    .await;
    let silent_since = Instant::now();

    let (result, steps) = finished(listener).await;
    result.expect("listen ends after its one call");
    let reports = ended(&steps);
    assert_eq!(reports.len(), 1, "{steps:?}");
    assert_eq!(reports[0].reason, EndReason::MediaTimeout);
    assert!(silent_since.elapsed() >= LIMIT - Duration::from_millis(100));
    let byes = far.requests_of(Method::Bye).await;
    assert_eq!(byes.len(), 1, "one BYE");
    assert_eq!(byes[0].headers.call_id(), Some("c1"));
}

#[tokio::test]
async fn a_caller_that_never_sends_anything_is_timed_from_the_answer() {
    let far = far(None).await;
    let media = Media::bind().await;
    let listener = listen(&far, LIMIT, false).await;
    let answered_at = Instant::now();
    invite_and_ack(&far, &sdp(media.port(), None)).await;

    let (result, steps) = finished(listener).await;
    result.expect("listen ends after its one call");
    let reports = ended(&steps);
    assert_eq!(reports.len(), 1, "{steps:?}");
    assert_eq!(reports[0].reason, EndReason::MediaTimeout);
    assert!(answered_at.elapsed() >= LIMIT, "ended before the limit");
    assert!(reports[0].duration >= LIMIT, "{:?}", reports[0].duration);
    assert_eq!(far.requests_of(Method::Bye).await.len(), 1);
}

#[tokio::test]
async fn a_caller_that_sends_only_rtcp_keeps_the_call_up() {
    let far = far(None).await;
    let media = Media::bind().await;
    let mut listener = listen(&far, LIMIT, false).await;
    let answered = invite_and_ack(&far, &sdp(media.port(), None)).await;
    keep_sending(HOLD, Duration::from_millis(500), |_| {
        media.send_rtcp(answered.audio)
    })
    .await;
    still_up(&far, &mut listener).await;
    hang_up_from_far(&far, listener, &answered.tag).await;
}

#[tokio::test]
async fn a_limit_of_zero_never_ends_the_call() {
    let far = far(None).await;
    let media = Media::bind().await;
    let mut listener = listen(&far, Duration::ZERO, false).await;
    let answered = invite_and_ack(&far, &sdp(media.port(), None)).await;
    tokio::time::sleep(HOLD).await;
    still_up(&far, &mut listener).await;
    hang_up_from_far(&far, listener, &answered.tag).await;
}

#[tokio::test]
async fn with_video_one_silent_stream_does_not_end_the_call() {
    let far = far(None).await;
    let media = Media::bind().await;
    let video = Media::bind().await;
    let mut listener = listen(&far, LIMIT, true).await;
    let answered = invite_and_ack(&far, &sdp(media.port(), Some(video.port()))).await;
    let video_port = answered.video.expect("the video was accepted");
    // Only the video stream is heard; the audio is silent.
    keep_sending(HOLD, Duration::from_millis(500), |_| {
        video.send_rtcp(video_port)
    })
    .await;
    still_up(&far, &mut listener).await;
    // Now only the audio stream is heard; the video is silent.
    keep_sending(HOLD, Duration::from_millis(500), |_| {
        media.send_rtcp(answered.audio)
    })
    .await;
    still_up(&far, &mut listener).await;
    hang_up_from_far(&far, listener, &answered.tag).await;
}

#[tokio::test]
async fn with_video_silence_on_both_streams_ends_the_call() {
    let far = far(None).await;
    let media = Media::bind().await;
    let video = Media::bind().await;
    let listener = listen(&far, LIMIT, true).await;
    let answered = invite_and_ack(&far, &sdp(media.port(), Some(video.port()))).await;
    assert!(answered.video.is_some(), "the video was accepted");

    let (result, steps) = finished(listener).await;
    result.expect("listen ends after its one call");
    let reports = ended(&steps);
    assert_eq!(reports.len(), 1, "{steps:?}");
    assert_eq!(reports[0].reason, EndReason::MediaTimeout);
    assert!(reports[0].video.is_some());
    assert_eq!(far.requests_of(Method::Bye).await.len(), 1);
}

// ---- the caller --------------------------------------------------------------------------

/// A call to the scripted callee, which answers with `callee`'s media; the call lasts
/// `duration` unless the media timeout ends it.
async fn call(far: &Far, duration: Duration) -> JoinHandle<Result<CallReport, CallError>> {
    let client = client().await;
    let account = account("1001", far);
    let options = CallOptions {
        target: "1003".into(),
        duration,
        audio_source: wisesip_core::AudioSourceSpec::Tone(440),
        audio_sink: wisesip_core::AudioSinkSpec::Null,
        media_timeout: LIMIT,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: None,
        hold_for: Duration::from_secs(3),
        session_expires: None,
        cancel_after: None,
        answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
    };
    let (progress, _ignored) = mpsc::unbounded_channel();
    tokio::spawn(async move { client.call(account, options, progress).await })
}

/// The port the caller's INVITE names for its audio.
async fn caller_port(far: &Far) -> u16 {
    let invite = far.wait_for(Method::Invite).await;
    wisesip_sdp::parse(&invite.body)
        .expect("an SDP offer")
        .media[0]
        .port
}

#[tokio::test]
async fn a_callee_that_goes_silent_ends_our_call_with_a_bye_and_media_timeout() {
    let callee = Media::bind().await;
    let far = far(Some(callee.port())).await;
    let call = call(&far, Duration::from_secs(60)).await;
    let port = caller_port(&far).await;
    keep_sending(Duration::from_millis(300), Duration::from_millis(20), |n| {
        callee.send_rtp(port, n)
    })
    .await;
    let silent_since = Instant::now();

    let report = tokio::time::timeout(Duration::from_secs(6), call)
        .await
        .expect("the call returns")
        .unwrap()
        .expect("the call succeeds");
    assert_eq!(report.reason, EndReason::MediaTimeout);
    assert!(silent_since.elapsed() >= LIMIT - Duration::from_millis(100));
    let byes = far.requests_of(Method::Bye).await;
    assert_eq!(byes.len(), 1, "one BYE");
    assert_eq!(
        byes[0].headers.call_id(),
        far.wait_for(Method::Invite).await.headers.call_id()
    );
}

#[tokio::test]
async fn a_callee_that_sends_only_rtcp_keeps_our_call_up() {
    let callee = Media::bind().await;
    let far = far(Some(callee.port())).await;
    let call = call(&far, HOLD).await;
    let port = caller_port(&far).await;
    keep_sending(HOLD, Duration::from_millis(500), |_| callee.send_rtcp(port)).await;
    let report = tokio::time::timeout(Duration::from_secs(6), call)
        .await
        .expect("the call returns")
        .unwrap()
        .expect("the call succeeds");
    assert_eq!(report.reason, EndReason::LocalBye);
}

#[test]
fn the_default_media_timeout_is_30_seconds() {
    assert_eq!(DEFAULT_MEDIA_TIMEOUT, Duration::from_secs(30));
}
