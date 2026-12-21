//! Our own hold and resume, over real loopback sockets: two real `Client`s, each on its own
//! UDP socket, with a minimal proxy between them so that the SIP and the RTP are the real ones;
//! and a real `Client` against a scripted far end for the answers a real one does not give.

use bytes::Bytes;
use std::{
    collections::{HashSet, VecDeque},
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    net::UdpSocket,
    sync::{Mutex, Notify, mpsc},
    task::JoinHandle,
};
use wisesip_core::{
    Account, AudioSinkSpec, AudioSourceSpec, CallOptions, CallProgress, CallReport, Client, Driver,
    EndReason, ListenOptions, ListenProgress, Transport, UdpTransport, VideoOptions, VideoSource,
};
use wisesip_sip::{Headers, Method, Request, Response, SipMessage, parse, timers::Timers};

const LOOPBACK: &str = "127.0.0.1:0";

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

// ---- two real clients through a proxy ----------------------------------------------------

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

fn video_options(enabled: bool) -> VideoOptions {
    VideoOptions {
        source: if enabled {
            VideoSource::Camera
        } else {
            VideoSource::None
        },
        ..VideoOptions::default()
    }
}

/// What one side of a call is asked to do.
#[derive(Clone, Copy)]
struct Side {
    hold_at: Option<Duration>,
    hold_for: Duration,
    video: bool,
    media_timeout: Duration,
}

impl Side {
    /// No hold, audio only, the usual media limit.
    fn plain() -> Side {
        Side {
            hold_at: None,
            hold_for: Duration::from_secs(3),
            video: false,
            media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
        }
    }

    fn holding(at_secs: u64, for_secs: u64) -> Side {
        Side {
            hold_at: Some(Duration::from_secs(at_secs)),
            hold_for: Duration::from_secs(for_secs),
            ..Side::plain()
        }
    }

    fn with_video(self) -> Side {
        Side {
            video: true,
            ..self
        }
    }
}

/// What a finished call left: both reports.
struct Pair {
    caller: CallReport,
    listener: CallReport,
}

/// One call from 1001 to 1003 through a proxy, hung up by the caller after `seconds`.
async fn call_between(caller: Side, listener: Side, seconds: u64) -> Pair {
    let proxy = proxy().await;
    let (progress, mut steps) = mpsc::unbounded_channel();
    let listening = client().await;
    let stop = Arc::new(Notify::new());
    let stopped = stop.clone();
    let listener_account = account("1003", &proxy);
    let listen_task = tokio::spawn(async move {
        listening
            .listen_with_video(
                listener_account,
                ListenOptions {
                    auto_answer: true,
                    answer_after: Duration::ZERO,
                    reject: None,
                    reject_after: Duration::ZERO,
                    max_calls: Some(1),
                    audio_source: AudioSourceSpec::Tone(880),
                    audio_sink: AudioSinkSpec::Null,
                    media_timeout: listener.media_timeout,
                    dtmf: String::new(),
                    dtmf_at: Duration::ZERO,
                    hold_at: listener.hold_at,
                    hold_for: listener.hold_for,
                    session_expires: None,
                },
                video_options(listener.video),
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
        .call_with_video(
            account("1001", &proxy),
            CallOptions {
                target: "1003".into(),
                duration: Duration::from_secs(seconds),
                audio_source: AudioSourceSpec::Tone(440),
                audio_sink: AudioSinkSpec::Null,
                media_timeout: caller.media_timeout,
                dtmf: String::new(),
                dtmf_at: Duration::ZERO,
                hold_at: caller.hold_at,
                hold_for: caller.hold_for,
                session_expires: None,
                cancel_after: None,
                answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
            },
            video_options(caller.video),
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
    Pair {
        caller: caller_report,
        listener: listener_report.expect("the listener's call ended"),
    }
}

/// The holder's side of the gate's numbers: one hold of at least `held_ms`, with nothing sent.
fn assert_held(holder: &CallReport, held_ms: u64) {
    assert_eq!(holder.holds, 1, "{holder:?}");
    assert!(holder.hold_ms >= held_ms, "{holder:?}");
    assert_eq!(holder.hold_rtp_sent, 0, "{holder:?}");
    assert!(holder.rtp_received_after_resume > 0, "{holder:?}");
}

/// The held side's: the far end's hold seen once, nothing sent while it lasted.
fn assert_was_held(held: &CallReport) {
    assert_eq!(held.remote_holds, 1, "{held:?}");
    assert_eq!(held.remote_hold_rtp_sent, 0, "{held:?}");
    assert!(held.rtp_received_after_resume > 0, "{held:?}");
}

#[tokio::test]
async fn a_caller_that_holds_at_one_second_for_one_second_counts_one_hold_and_sends_nothing_in_it()
{
    let done = call_between(Side::holding(1, 1), Side::plain(), 4).await;
    assert_eq!(done.caller.reason, EndReason::LocalBye);
    assert_held(&done.caller, 1000);
    assert_was_held(&done.listener);
    assert_eq!(done.caller.remote_holds, 0, "{:?}", done.caller);
    assert_eq!(done.listener.holds, 0, "{:?}", done.listener);
}

#[tokio::test]
async fn a_listener_that_holds_counts_one_hold_and_the_caller_it_held_counts_one_remote_hold() {
    let done = call_between(Side::plain(), Side::holding(1, 1), 4).await;
    assert_eq!(done.caller.reason, EndReason::LocalBye);
    assert_held(&done.listener, 1000);
    assert_was_held(&done.caller);
    assert_eq!(done.listener.remote_holds, 0, "{:?}", done.listener);
    assert_eq!(done.caller.holds, 0, "{:?}", done.caller);
}

/// What the video of a finished call shows: pictures decoded again after the resume, and
/// counters that skip no more than 5 % of those between the first and the last.
fn assert_video_resumed(report: &CallReport) {
    let video = report.video.as_ref().expect("video ran");
    let stats = video.stats;
    assert!(report.video_decoded_after_resume > 0, "{report:?}");
    let span = u64::from(stats.counter_last.unwrap()) - u64::from(stats.counter_first.unwrap()) + 1;
    assert!(
        stats.counter_missing * 20 <= span,
        "{} of {span} counters missing: {stats:?}",
        stats.counter_missing
    );
}

#[tokio::test]
async fn a_caller_with_video_that_holds_sends_no_picture_and_both_sides_decode_again_after_the_resume()
 {
    let done = call_between(
        Side::holding(1, 1).with_video(),
        Side::plain().with_video(),
        5,
    )
    .await;
    assert_held(&done.caller, 1000);
    assert_was_held(&done.listener);
    for report in [&done.caller, &done.listener] {
        assert_video_resumed(report);
    }
}

#[tokio::test]
async fn both_sides_that_hold_at_the_same_second_each_hold_once_and_send_nothing_in_it() {
    // Both re-INVITEs go out at second 1 and meet: each side is answered 491 and tries once
    // more after its wait (the listener, not the owner of the Call-ID, the sooner), so the
    // holds end up one after the other or overlapping, depending on the draw.
    let done = call_between(
        Side::holding(1, 1).with_video(),
        Side::holding(1, 1).with_video(),
        10,
    )
    .await;
    for (holder, other) in [
        (&done.caller, &done.listener),
        (&done.listener, &done.caller),
    ] {
        assert_held(holder, 1000);
        assert_was_held(other);
        assert_video_resumed(holder);
    }
}

#[tokio::test]
async fn a_hold_inside_the_far_ends_longer_hold_leaves_each_side_with_one_hold_and_one_remote_hold()
{
    // The caller holds from second 1 to 5; the listener, held by then, holds from 2 to 3 and
    // resumes while the caller still holds: each of them still gets its resume's answer.
    let done = call_between(
        Side::holding(1, 4).with_video(),
        Side::holding(2, 1).with_video(),
        9,
    )
    .await;
    assert_held(&done.caller, 4000);
    assert_held(&done.listener, 1000);
    assert_was_held(&done.caller);
    assert_was_held(&done.listener);
    for report in [&done.caller, &done.listener] {
        assert_video_resumed(report);
    }
}

#[tokio::test]
async fn a_listener_with_video_that_holds_sends_no_picture_and_both_sides_decode_again_after_the_resume()
 {
    let done = call_between(
        Side::plain().with_video(),
        Side::holding(1, 1).with_video(),
        5,
    )
    .await;
    assert_held(&done.listener, 1000);
    assert_was_held(&done.caller);
    for report in [&done.caller, &done.listener] {
        assert_video_resumed(report);
    }
}

// ---- a scripted far end ------------------------------------------------------------------

/// What the scripted far end answers to our next re-INVITE.
#[derive(Debug, Clone, Copy)]
enum Reply {
    /// 200, its media on the port it has had; `recvonly` to a hold, `sendrecv` to a resume.
    Accept,
    /// 200 as `Accept`, with its audio now on this port.
    AcceptAt(u16),
    /// This final response, nothing more.
    Status(u16),
    /// This final response, given [`LATE_ANSWER`] late: after T1 (20 ms here), so a
    /// retransmission of the re-INVITE has come by then, as from a loaded far end.
    LateStatus(u16),
    /// No response at all.
    Silence,
}

/// A UDP socket for RTP and a log of when each datagram reached it.
struct Media {
    sock: Arc<UdpSocket>,
    log: Arc<Mutex<Vec<Instant>>>,
}

impl Media {
    async fn bind() -> Media {
        let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let (socket, seen) = (sock.clone(), log.clone());
        tokio::spawn(async move {
            let mut buf = vec![0u8; 2048];
            while socket.recv_from(&mut buf).await.is_ok() {
                seen.lock().await.push(Instant::now());
            }
        });
        Media { sock, log }
    }

    fn port(&self) -> u16 {
        self.sock.local_addr().unwrap().port()
    }

    /// The datagrams that arrived in `[from, to)`.
    async fn between(&self, from: Instant, to: Instant) -> usize {
        self.log
            .lock()
            .await
            .iter()
            .filter(|at| **at >= from && **at < to)
            .count()
    }
}

/// A PCMU packet of 20 ms from SSRC 7.
fn rtp(sequence: u16) -> Vec<u8> {
    let mut packet = vec![0x80, 0x00];
    packet.extend_from_slice(&sequence.to_be_bytes());
    packet.extend_from_slice(&(u32::from(sequence) * 160).to_be_bytes());
    packet.extend_from_slice(&7u32.to_be_bytes());
    packet.extend_from_slice(&[0xFF; 160]);
    packet
}

/// The far end's audio session description.
fn sdp(version: u64, port: u16, direction: &str) -> String {
    format!(
        "v=0\r\no=- 5 {version} IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
         m=audio {port} RTP/AVP 0\r\na={direction}\r\n"
    )
}

/// The far end: registrar and callee in one socket. It answers our INVITE, then our re-INVITEs
/// as its script says, and sends RTP to our audio port the while `sends` is set.
struct Far {
    addr: SocketAddr,
    media: Arc<Media>,
    requests: Arc<Mutex<Vec<(Instant, Request)>>>,
    /// When each response to a re-INVITE went out, and its status.
    answered: Arc<Mutex<Vec<(Instant, u16)>>>,
    sock: Arc<UdpSocket>,
    /// Where the client registered from.
    client: Arc<Mutex<Option<SocketAddr>>>,
    /// Our INVITE and the 200 the far end sent to it.
    first: Arc<Mutex<Option<(Request, Response)>>>,
    /// The responses the client sent to the far end's own requests.
    responses: Arc<Mutex<Vec<(Instant, Response)>>>,
}

/// Whether `request` is inside the dialog (its To has a tag).
fn in_dialog(request: &Request) -> bool {
    request.headers.to().is_ok_and(|to| to.tag().is_some())
}

/// A 200 or other final response to `request`, with `body` if any.
fn response(request: &Request, status: u16, contact: SocketAddr, body: String) -> Vec<u8> {
    let mut reply = Response::for_request(request, status, "Scripted");
    if status == 200 {
        reply
            .headers
            .push("Contact", format!("<sip:1003@{contact}>"));
    }
    if !body.is_empty() {
        reply.headers.push("Content-Type", "application/sdp");
    }
    reply.body = Bytes::from(body);
    let mut headers = Headers::new();
    for (name, value) in reply.headers.iter() {
        if !name.eq_ignore_ascii_case("Content-Length") {
            headers.push(name, value);
        }
    }
    headers.push("Content-Length", reply.body.len().to_string());
    reply.headers = headers;
    SipMessage::Response(reply).to_bytes().to_vec()
}

/// How late a [`Reply::LateStatus`] is: more than T1 (20 ms), less than 2 * T1 more.
const LATE_ANSWER: Duration = Duration::from_millis(30);

/// A far end whose answers to our re-INVITEs are `script`, in order; the last one repeats.
/// It stops sending RTP when it accepts a hold, and sends again after a resume when
/// `resumes_sending` says so.
async fn far(script: Vec<Reply>, resumes_sending: bool) -> Far {
    far_answering(script, resumes_sending, sdp).await
}

/// [`far`], with its own session descriptions: `body(version, audio port, direction)`.
async fn far_answering(
    script: Vec<Reply>,
    resumes_sending: bool,
    body: fn(u64, u16, &str) -> String,
) -> Far {
    let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
    let addr = sock.local_addr().unwrap();
    let media = Arc::new(Media::bind().await);
    let requests = Arc::new(Mutex::new(Vec::new()));
    let answered = Arc::new(Mutex::new(Vec::new()));
    let sends = Arc::new(AtomicBool::new(true));
    let client = Arc::new(Mutex::new(None));
    let first = Arc::new(Mutex::new(None));
    let responses = Arc::new(Mutex::new(Vec::new()));
    let shared = (client.clone(), first.clone(), responses.clone());
    let task = (
        sock.clone(),
        media.clone(),
        requests.clone(),
        answered.clone(),
        sends.clone(),
    );
    tokio::spawn(async move {
        let (sock, media, requests, answered, sends) = task;
        let (client, first, responses) = shared;
        let mut script = VecDeque::from(script);
        let mut version = 5;
        let mut audio_port = media.port();
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.unwrap();
            let req = match parse(&buf[..n]) {
                Ok(SipMessage::Request(req)) => req,
                Ok(SipMessage::Response(response)) => {
                    responses.lock().await.push((Instant::now(), response));
                    continue;
                }
                Err(_) => continue,
            };
            requests.lock().await.push((Instant::now(), req.clone()));
            let mut answer_status = None;
            let mut late = false;
            let reply = match req.method {
                Method::Register => {
                    *client.lock().await = Some(from);
                    let mut ok = Response::for_request(&req, 200, "OK");
                    ok.headers.push("Expires", "300");
                    Some(SipMessage::Response(ok).to_bytes().to_vec())
                }
                Method::Bye => Some(response(&req, 200, addr, String::new())),
                Method::Invite if !in_dialog(&req) => {
                    let offer = wisesip_sdp::parse(&req.body).expect("an offer");
                    let ours = SocketAddr::new(from.ip(), offer.media[0].port);
                    let sends = sends.clone();
                    let media = media.clone();
                    tokio::spawn(async move {
                        let mut sequence = 0u16;
                        loop {
                            tokio::time::sleep(Duration::from_millis(20)).await;
                            if sends.load(Ordering::Acquire) {
                                let _ = media.sock.send_to(&rtp(sequence), ours).await;
                                sequence = sequence.wrapping_add(1);
                            }
                        }
                    });
                    let bytes = response(&req, 200, addr, body(version, audio_port, "sendrecv"));
                    if let Ok(SipMessage::Response(ok)) = parse(&bytes) {
                        *first.lock().await = Some((req.clone(), ok));
                    }
                    Some(bytes)
                }
                Method::Invite => {
                    let step = if script.len() > 1 {
                        script.pop_front()
                    } else {
                        script.front().copied()
                    };
                    let holding = String::from_utf8_lossy(&req.body).contains("a=sendonly");
                    let reply = match step.unwrap_or(Reply::Silence) {
                        Reply::Accept | Reply::AcceptAt(_) => {
                            if let Some(Reply::AcceptAt(port)) = step {
                                audio_port = port;
                            }
                            version += 1;
                            sends.store(!holding && resumes_sending, Ordering::Release);
                            let direction = if holding { "recvonly" } else { "sendrecv" };
                            Some((200, body(version, audio_port, direction)))
                        }
                        Reply::Status(status) => Some((status, String::new())),
                        Reply::LateStatus(status) => {
                            late = true;
                            Some((status, String::new()))
                        }
                        Reply::Silence => None,
                    };
                    reply.map(|(status, body)| {
                        answer_status = Some(status);
                        response(&req, status, addr, body)
                    })
                }
                _ => None,
            };
            if let Some(bytes) = reply {
                if let Some(status) = answer_status {
                    if late {
                        tokio::time::sleep(LATE_ANSWER).await;
                    }
                    answered.lock().await.push((Instant::now(), status));
                }
                sock.send_to(&bytes, from).await.unwrap();
            }
        }
    });
    Far {
        addr,
        media,
        requests,
        answered,
        sock,
        client,
        first,
        responses,
    }
}

impl Far {
    /// The requests of `method` received so far, with their arrival times.
    async fn requests_of(&self, method: Method) -> Vec<(Instant, Request)> {
        self.requests
            .lock()
            .await
            .iter()
            .filter(|(_, r)| r.method == method)
            .cloned()
            .collect()
    }

    /// The re-INVITEs received so far.
    /// Our re-INVITEs, each once: a retransmission (the same top Via branch) is not another.
    async fn reinvites(&self) -> Vec<(Instant, Request)> {
        let mut seen = HashSet::new();
        self.requests_of(Method::Invite)
            .await
            .into_iter()
            .filter(|(_, r)| in_dialog(r))
            .filter(|(_, r)| seen.insert(top_branch(r)))
            .collect()
    }
}

fn top_branch(request: &Request) -> Option<String> {
    let vias = request.headers.via().ok()?;
    vias.first()?.branch().map(str::to_string)
}

/// What a call to the scripted far end told its user and left.
struct Scripted {
    far: Far,
    events: Vec<CallProgress>,
    report: CallReport,
}

/// A call under way against the scripted far end.
struct Launched {
    far: Far,
    task: JoinHandle<Result<CallReport, wisesip_core::CallError>>,
    steps: mpsc::UnboundedReceiver<CallProgress>,
    seconds: u64,
}

/// Start a call from 1001 that holds at second 1 for `hold_for_secs`, lasts `seconds` and has
/// the media limit `limit`, against a far end with this script.
async fn launch_far(
    script: Vec<Reply>,
    resumes_sending: bool,
    seconds: u64,
    hold_for_secs: u64,
    limit: Duration,
) -> Launched {
    launch_far_with(
        script,
        resumes_sending,
        seconds,
        hold_for_secs,
        limit,
        false,
        sdp,
    )
    .await
}

/// [`launch_far`], offering video when `video` is set, against a far end that describes its
/// sessions with `body`.
async fn launch_far_with(
    script: Vec<Reply>,
    resumes_sending: bool,
    seconds: u64,
    hold_for_secs: u64,
    limit: Duration,
    video: bool,
    body: fn(u64, u16, &str) -> String,
) -> Launched {
    let far = far_answering(script, resumes_sending, body).await;
    let proxy = Proxy { addr: far.addr };
    let (progress, steps) = mpsc::unbounded_channel();
    let caller = client().await;
    let account = account("1001", &proxy);
    let options = CallOptions {
        target: "1003".into(),
        duration: Duration::from_secs(seconds),
        audio_source: AudioSourceSpec::Tone(440),
        audio_sink: AudioSinkSpec::Null,
        media_timeout: limit,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: Some(Duration::from_secs(1)),
        hold_for: Duration::from_secs(hold_for_secs),
        session_expires: None,
        cancel_after: None,
        answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
    };
    let task = tokio::spawn(async move {
        caller
            .call_with_video(account, options, video_options(video), progress)
            .await
    });
    Launched {
        far,
        task,
        steps,
        seconds,
    }
}

impl Launched {
    /// Wait for the call to end, which it must do within ten seconds of its length.
    async fn finish(mut self) -> Scripted {
        let report = tokio::time::timeout(Duration::from_secs(self.seconds + 10), self.task)
            .await
            .expect("the call ends")
            .unwrap()
            .expect("the call succeeds");
        let mut events = Vec::new();
        while let Ok(step) = self.steps.try_recv() {
            events.push(step);
        }
        Scripted {
            far: self.far,
            events,
            report,
        }
    }
}

/// [`launch_far`], waited for.
async fn call_far(
    script: Vec<Reply>,
    resumes_sending: bool,
    seconds: u64,
    hold_for_secs: u64,
    limit: Duration,
) -> Scripted {
    launch_far(script, resumes_sending, seconds, hold_for_secs, limit)
        .await
        .finish()
        .await
}
/// A call from 1001 that holds at second 1 for `hold_for_secs`, lasts `seconds` and has the

#[tokio::test]
async fn a_hold_the_far_end_refuses_with_488_leaves_the_media_flowing_and_is_reported_as_failed() {
    let done = call_far(
        vec![Reply::Status(488)],
        true,
        4,
        1,
        wisesip_core::DEFAULT_MEDIA_TIMEOUT,
    )
    .await;
    assert!(
        done.events
            .contains(&CallProgress::HoldFailed { status: 488 }),
        "{:?}",
        done.events
    );
    assert!(
        !done.events.contains(&CallProgress::Held),
        "{:?}",
        done.events
    );
    assert_eq!(done.report.reason, EndReason::LocalBye);
    assert_eq!(done.report.holds, 0, "{:?}", done.report);
    assert_eq!(done.report.hold_ms, 0, "{:?}", done.report);
    // One re-INVITE, never repeated, and our RTP kept arriving in the second after the 488.
    assert_eq!(done.far.reinvites().await.len(), 1);
    let (refused_at, status) = done.far.answered.lock().await[0];
    assert_eq!(status, 488);
    let flowing = done
        .far
        .media
        .between(
            refused_at + Duration::from_millis(100),
            refused_at + Duration::from_millis(1100),
        )
        .await;
    assert!(
        flowing >= 40,
        "{flowing} packets in the second after the 488"
    );
}

#[tokio::test]
async fn a_hold_answered_491_is_sent_once_more_after_the_wait_and_then_holds() {
    let done = call_far(
        vec![Reply::Status(491), Reply::Accept],
        true,
        9,
        1,
        wisesip_core::DEFAULT_MEDIA_TIMEOUT,
    )
    .await;
    assert!(
        !done
            .events
            .iter()
            .any(|e| matches!(e, CallProgress::HoldFailed { .. }))
    );
    assert_eq!(done.report.holds, 1, "{:?}", done.report);
    assert_eq!(done.report.hold_rtp_sent, 0, "{:?}", done.report);
    let reinvites = done.far.reinvites().await;
    assert_eq!(reinvites.len(), 3, "hold, hold again, resume");
    // RFC 3261 section 14.1: the owner of the Call-ID, which is the caller, waits 2.1 to 4 s.
    let waited = reinvites[1].0 - reinvites[0].0;
    assert!(
        waited >= Duration::from_millis(2100) && waited <= Duration::from_millis(4500),
        "{waited:?}"
    );
    // The same offer again: a refused offer did not use up its session version.
    assert_eq!(reinvites[0].1.body, reinvites[1].1.body);
}

#[tokio::test]
async fn a_hold_answered_491_twice_fails_and_leaves_the_media_flowing() {
    let done = call_far(
        vec![Reply::Status(491)],
        true,
        8,
        1,
        wisesip_core::DEFAULT_MEDIA_TIMEOUT,
    )
    .await;
    assert!(
        done.events
            .contains(&CallProgress::HoldFailed { status: 491 }),
        "{:?}",
        done.events
    );
    assert_eq!(done.report.holds, 0, "{:?}", done.report);
    assert_eq!(done.far.reinvites().await.len(), 2);
    let (last_refusal, _) = *done.far.answered.lock().await.last().unwrap();
    let flowing = done
        .far
        .media
        .between(last_refusal, last_refusal + Duration::from_secs(1))
        .await;
    assert!(
        flowing >= 40,
        "{flowing} packets in the second after the last 491"
    );
}

/// A far end that answers after T1 has had our re-INVITE twice, as a loaded one does: a
/// retransmission is not a third try of the hold.
#[tokio::test]
async fn a_hold_answered_491_twice_late_counts_each_re_invite_once() {
    let done = call_far(
        vec![Reply::LateStatus(491)],
        true,
        8,
        1,
        wisesip_core::DEFAULT_MEDIA_TIMEOUT,
    )
    .await;
    assert!(
        done.events
            .contains(&CallProgress::HoldFailed { status: 491 }),
        "{:?}",
        done.events
    );
    let all = done.far.requests_of(Method::Invite).await;
    assert!(
        all.iter().filter(|(_, r)| in_dialog(r)).count() > 2,
        "control: the re-INVITEs were retransmitted"
    );
    assert_eq!(done.far.reinvites().await.len(), 2);
}

#[tokio::test]
async fn a_far_end_that_never_answers_the_hold_gets_a_bye_and_the_call_ends() {
    // A 30 s call, ended by the unanswered re-INVITE long before.
    let started = Instant::now();
    let done = call_far(
        vec![Reply::Silence],
        true,
        30,
        1,
        wisesip_core::DEFAULT_MEDIA_TIMEOUT,
    )
    .await;
    assert_eq!(done.report.reason, EndReason::LocalBye);
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "{:?}",
        started.elapsed()
    );
    assert!(
        done.events
            .contains(&CallProgress::HoldFailed { status: 408 }),
        "{:?}",
        done.events
    );
    assert_eq!(done.far.requests_of(Method::Bye).await.len(), 1);
    assert_eq!(done.report.holds, 0, "{:?}", done.report);
}

#[tokio::test]
async fn a_hold_that_gets_only_100_trying_is_treated_as_unanswered_after_64_t1() {
    // The far end says 100 and never answers: the transaction has no timer of its own left.
    // A 12 s call, ended by the unanswered re-INVITE after 64 * T1 = 1.28 s (T1 is 20 ms).
    let started = Instant::now();
    let done = call_far(
        vec![Reply::Status(100)],
        true,
        12,
        1,
        wisesip_core::DEFAULT_MEDIA_TIMEOUT,
    )
    .await;
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(done.report.reason, EndReason::LocalBye);
    assert!(
        done.events
            .contains(&CallProgress::HoldFailed { status: 408 }),
        "{:?}",
        done.events
    );
    assert_eq!(done.far.requests_of(Method::Bye).await.len(), 1);
    assert_eq!(done.report.holds, 0, "{:?}", done.report);
}

#[tokio::test]
async fn a_resume_the_far_end_refuses_leaves_a_silent_call_to_end_by_the_media_limit() {
    // The far end accepts the hold and stops sending, refuses the resume with 488 and stays
    // silent. The call is stuck on hold, but the limit counts again from the refusal: 1 s.
    let started = Instant::now();
    let done = call_far(
        vec![Reply::Accept, Reply::Status(488)],
        false,
        30,
        1,
        Duration::from_secs(1),
    )
    .await;
    assert_eq!(
        done.report.reason,
        EndReason::MediaTimeout,
        "{:?}",
        done.report
    );
    assert_eq!(done.report.holds, 1, "{:?}", done.report);
    assert!(
        done.events
            .contains(&CallProgress::HoldFailed { status: 488 }),
        "{:?}",
        done.events
    );
    let (refused_at, _) = *done.far.answered.lock().await.last().unwrap();
    let ended_after = done.far.requests_of(Method::Bye).await[0].0 - refused_at;
    assert!(
        ended_after >= Duration::from_millis(800) && ended_after < Duration::from_secs(3),
        "{ended_after:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn media_goes_to_the_port_the_answer_to_our_resume_names() {
    let moved = Media::bind().await;
    let done = call_far(
        vec![Reply::Accept, Reply::AcceptAt(moved.port())],
        true,
        5,
        1,
        wisesip_core::DEFAULT_MEDIA_TIMEOUT,
    )
    .await;
    assert_eq!(done.report.holds, 1, "{:?}", done.report);
    let resumed = done.far.answered.lock().await[1].0;
    // After the resume, a moment for the last packets to the old port to land.
    let from = resumed + Duration::from_millis(200);
    let until = from + Duration::from_secs(2);
    let old = done.far.media.between(from, until).await;
    let new = moved.between(from, until).await;
    assert_eq!(old, 0, "{old} packets still to the old port");
    assert!(new >= 80, "{new} packets to the new port in 2 s");
}

#[tokio::test]
async fn a_one_second_media_limit_does_not_end_a_three_second_hold_of_ours_and_applies_again_after()
{
    // The far end sends until it accepts the hold and never again: our limit is off while we
    // hold and on again from the resume, which ends the call 1 s later, long before its 30 s.
    let done = call_far(vec![Reply::Accept], false, 30, 3, Duration::from_secs(1)).await;
    assert_eq!(
        done.report.reason,
        EndReason::MediaTimeout,
        "{:?}",
        done.report
    );
    assert_eq!(done.report.holds, 1, "{:?}", done.report);
    assert!(done.report.hold_ms >= 3000, "{:?}", done.report);
    assert_eq!(done.report.hold_rtp_sent, 0, "{:?}", done.report);
}

impl Side {
    fn with_limit(self, limit: Duration) -> Side {
        Side {
            media_timeout: limit,
            ..self
        }
    }
}

#[tokio::test]
async fn a_one_second_media_limit_on_both_sides_survives_a_three_second_hold_by_the_caller() {
    let limit = Duration::from_secs(1);
    let done = call_between(
        Side::holding(1, 3).with_limit(limit),
        Side::plain().with_limit(limit),
        8,
    )
    .await;
    assert_eq!(done.caller.reason, EndReason::LocalBye, "{:?}", done.caller);
    assert_eq!(
        done.listener.reason,
        EndReason::RemoteBye,
        "{:?}",
        done.listener
    );
    assert_held(&done.caller, 3000);
    assert_was_held(&done.listener);
    // The reports of both streams went out and came in while the call was held (the first is
    // due 2.5 s after the answer, the next 5 s later): RTCP is not paused with the media.
    for report in [&done.caller, &done.listener] {
        assert!(report.stats.rtcp_sent >= 1, "{report:?}");
        assert!(report.stats.rtcp_received >= 1, "{report:?}");
    }
}

#[tokio::test]
async fn a_one_second_media_limit_on_both_sides_survives_a_three_second_hold_by_the_listener() {
    let limit = Duration::from_secs(1);
    let done = call_between(
        Side::plain().with_limit(limit),
        Side::holding(1, 3).with_limit(limit),
        8,
    )
    .await;
    assert_eq!(done.caller.reason, EndReason::LocalBye, "{:?}", done.caller);
    assert_eq!(
        done.listener.reason,
        EndReason::RemoteBye,
        "{:?}",
        done.listener
    );
    assert_held(&done.listener, 3000);
    assert_was_held(&done.caller);
    for report in [&done.caller, &done.listener] {
        assert!(report.stats.rtcp_sent >= 1, "{report:?}");
        assert!(report.stats.rtcp_received >= 1, "{report:?}");
    }
}

/// A request from the far end inside the dialog of the client's call.
fn far_request(
    far: &Far,
    invite: &Request,
    ok: &Response,
    method: Method,
    cseq: u32,
    body: &str,
) -> Vec<u8> {
    let mut h = Headers::new();
    h.push(
        "Via",
        format!("SIP/2.0/UDP {};branch=z9hG4bKfar{cseq}{method}", far.addr),
    );
    h.push("Max-Forwards", "70");
    h.push("From", ok.headers.get("To").unwrap());
    h.push("To", invite.headers.get("From").unwrap());
    h.push("Call-ID", invite.headers.call_id().unwrap());
    h.push("CSeq", format!("{cseq} {method}"));
    h.push("Contact", format!("<sip:1003@{}>", far.addr));
    if !body.is_empty() {
        h.push("Content-Type", "application/sdp");
    }
    h.push("Content-Length", body.len().to_string());
    SipMessage::Request(Request {
        method,
        uri: invite.headers.contact().unwrap().remove(0).uri,
        headers: h,
        body: Bytes::copy_from_slice(body.as_bytes()),
    })
    .to_bytes()
    .to_vec()
}

impl Far {
    /// Wait until `found` says yes of what has arrived, for up to five seconds.
    async fn wait_until<F: Fn(&[(Instant, Request)]) -> bool>(&self, found: F) {
        for _ in 0..1000 {
            if found(&self.requests.lock().await) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the far end waited five seconds for a request");
    }
}

#[tokio::test]
async fn a_hold_due_while_the_far_ends_re_invite_is_unfinished_goes_out_after_its_ack() {
    let run = launch_far(
        vec![Reply::Accept],
        true,
        6,
        1,
        wisesip_core::DEFAULT_MEDIA_TIMEOUT,
    )
    .await;
    let far = &run.far;
    far.wait_until(|all| all.iter().any(|(_, r)| r.method == Method::Ack))
        .await;
    let (invite, ok) = far
        .first
        .lock()
        .await
        .clone()
        .expect("the call was answered");
    let client = far.client.lock().await.expect("the client registered");
    // The far end re-offers the same session at once and keeps the call waiting for its ACK
    // for 1.1 s (the client gives up on an ACK after 64 * T1 = 1.28 s); our hold is due at second 1.
    let offer = sdp(100, far.media.port(), "sendrecv");
    far.sock
        .send_to(
            &far_request(far, &invite, &ok, Method::Invite, 1, &offer),
            client,
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let acked_at = Instant::now();
    far.sock
        .send_to(&far_request(far, &invite, &ok, Method::Ack, 1, ""), client)
        .await
        .unwrap();
    let done = run.finish().await;
    assert!(
        done.far
            .responses
            .lock()
            .await
            .iter()
            .any(|(_, r)| r.status == 200 && r.headers.get("CSeq") == Some("1 INVITE")),
        "the client answered the far end's re-INVITE"
    );
    assert_eq!(done.report.holds, 1, "{:?}", done.report);
    let ours = done.far.reinvites().await;
    assert_eq!(ours.len(), 2, "our hold and our resume");
    // Not before the ACK, and soon after it.
    assert!(ours[0].0 >= acked_at, "sent before the far end's ACK");
    assert!(
        ours[0].0 - acked_at < Duration::from_secs(1),
        "{:?}",
        ours[0].0 - acked_at
    );
}

/// A request from the scripted far end, as a caller, to the client as listener. The far end's
/// dialog is `listen-call-1`; `to` carries the client's tag once it has one.
fn caller_request(
    far: &Far,
    uri: &str,
    method: Method,
    cseq: u32,
    to: &str,
    body: &str,
) -> Vec<u8> {
    let mut h = Headers::new();
    h.push(
        "Via",
        format!(
            "SIP/2.0/UDP {};branch=z9hG4bKlisten{cseq}{method}",
            far.addr
        ),
    );
    h.push("Max-Forwards", "70");
    h.push("From", "<sip:1001@127.0.0.1>;tag=far1");
    h.push("To", to);
    h.push("Call-ID", "listen-call-1");
    h.push("CSeq", format!("{cseq} {method}"));
    h.push("Contact", format!("<sip:1001@{}>", far.addr));
    if !body.is_empty() {
        h.push("Content-Type", "application/sdp");
    }
    h.push("Content-Length", body.len().to_string());
    SipMessage::Request(Request {
        method,
        uri: wisesip_sip::Uri::new(uri),
        headers: h,
        body: Bytes::copy_from_slice(body.as_bytes()),
    })
    .to_bytes()
    .to_vec()
}

/// A client that listens and holds at second 1 for 1 s, called by the scripted far end, which
/// answers our hold as `script` says and hangs up after `bye_after` if it is given. Returns
/// the far end and what the listener told its user.
async fn listener_against_far(
    script: Vec<Reply>,
    bye_after: Option<Duration>,
) -> (Far, Vec<ListenProgress>) {
    let far = far(script, true).await;
    let proxy = Proxy { addr: far.addr };
    let (progress, mut steps) = mpsc::unbounded_channel();
    let listening = client().await;
    let account = account("1003", &proxy);
    let options = ListenOptions {
        auto_answer: true,
        answer_after: Duration::ZERO,
        reject: None,
        reject_after: Duration::ZERO,
        max_calls: Some(1),
        audio_source: AudioSourceSpec::Tone(880),
        audio_sink: AudioSinkSpec::Null,
        media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: Some(Duration::from_secs(1)),
        hold_for: Duration::from_secs(1),
        session_expires: None,
    };
    let task = tokio::spawn(async move {
        listening
            .listen(account, options, std::future::pending(), progress)
            .await
    });
    while !matches!(steps.recv().await, Some(ListenProgress::Listening)) {}
    let client_addr = far.client.lock().await.expect("the client registered");
    let offer = sdp(5, far.media.port(), "sendrecv");
    let invite = caller_request(
        &far,
        "sip:1003@127.0.0.1",
        Method::Invite,
        1,
        "<sip:1003@127.0.0.1>",
        &offer,
    );
    far.sock.send_to(&invite, client_addr).await.unwrap();
    let ok = loop {
        let found = far
            .responses
            .lock()
            .await
            .iter()
            .find(|(_, r)| r.status == 200 && r.headers.get("CSeq") == Some("1 INVITE"))
            .map(|(_, r)| r.clone());
        if let Some(ok) = found {
            break ok;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    let to = ok.headers.get("To").unwrap().to_string();
    let uri = ok.headers.contact().unwrap().remove(0).uri;
    let uri = uri.as_str();
    let ack = caller_request(&far, uri, Method::Ack, 1, &to, "");
    far.sock.send_to(&ack, client_addr).await.unwrap();
    if let Some(after) = bye_after {
        tokio::time::sleep(after).await;
        let bye = caller_request(&far, uri, Method::Bye, 2, &to, "");
        far.sock.send_to(&bye, client_addr).await.unwrap();
    }
    tokio::time::timeout(Duration::from_secs(15), task)
        .await
        .expect("listen returns after its one call")
        .unwrap()
        .expect("listen ends cleanly");
    let mut events = Vec::new();
    while let Ok(step) = steps.try_recv() {
        events.push(step);
    }
    (far, events)
}

/// The report the listener ended its call with.
fn ended(events: &[ListenProgress]) -> &CallReport {
    events
        .iter()
        .find_map(|e| match e {
            ListenProgress::Ended(report) => Some(report),
            _ => None,
        })
        .expect("the call ended")
}

#[tokio::test]
async fn a_listener_whose_hold_is_refused_with_488_reports_it_and_keeps_sending() {
    let (far, events) =
        listener_against_far(vec![Reply::Status(488)], Some(Duration::from_secs(4))).await;
    assert!(
        events.contains(&ListenProgress::HoldFailed { status: 488 }),
        "{events:?}"
    );
    assert!(!events.contains(&ListenProgress::Held), "{events:?}");
    let report = ended(&events);
    assert_eq!(report.reason, EndReason::RemoteBye, "{report:?}");
    assert_eq!(report.holds, 0, "{report:?}");
    let (refused_at, _) = far.answered.lock().await[0];
    let flowing = far
        .media
        .between(
            refused_at + Duration::from_millis(100),
            refused_at + Duration::from_millis(1100),
        )
        .await;
    assert!(
        flowing >= 40,
        "{flowing} packets in the second after the 488"
    );
}

#[tokio::test]
async fn a_listener_whose_hold_is_never_answered_hangs_up_with_a_bye() {
    let (far, events) = listener_against_far(vec![Reply::Silence], None).await;
    assert!(
        events.contains(&ListenProgress::HoldFailed { status: 408 }),
        "{events:?}"
    );
    assert_eq!(ended(&events).reason, EndReason::LocalBye);
    assert_eq!(far.requests_of(Method::Bye).await.len(), 1);
}

/// A far end that takes PCMA and events, and declines video (port 0).
fn pcma_without_video(version: u64, port: u16, direction: &str) -> String {
    format!(
        "v=0\r\no=- 5 {version} IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
         m=audio {port} RTP/AVP 8 101\r\na=rtpmap:8 PCMA/8000\r\n\
         a=rtpmap:101 telephone-event/8000\r\na={direction}\r\nm=video 0 RTP/AVP 96\r\n"
    )
}

#[tokio::test]
async fn a_hold_after_an_answer_that_declined_video_and_took_pcma_offers_only_what_was_agreed() {
    let done = launch_far_with(
        vec![Reply::Accept],
        true,
        4,
        1,
        wisesip_core::DEFAULT_MEDIA_TIMEOUT,
        true,
        pcma_without_video,
    )
    .await
    .finish()
    .await;
    assert_eq!(done.report.holds, 1, "{:?}", done.report);
    let reinvites = done.far.reinvites().await;
    assert_eq!(reinvites.len(), 2, "hold and resume");
    for (_, request) in &reinvites {
        let body = String::from_utf8_lossy(&request.body);
        assert!(body.contains("m=video 0 "), "{body}");
        let audio = body
            .lines()
            .find(|l| l.starts_with("m=audio "))
            .unwrap_or_default();
        assert!(audio.ends_with("RTP/AVP 8 101"), "{body}");
        assert!(!body.contains("PCMU"), "{body}");
        assert!(!body.contains("H264"), "{body}");
    }
    assert!(
        String::from_utf8_lossy(&reinvites[0].1.body).contains("a=sendonly"),
        "the hold"
    );
}

/// A far end that takes PCMU and H.264 video, the video one port above the audio.
fn pcmu_with_video(version: u64, port: u16, direction: &str) -> String {
    format!(
        "v=0\r\no=- 5 {version} IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
         m=audio {port} RTP/AVP 0\r\na={direction}\r\n\
         m=video {video} RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\n\
         a=fmtp:96 profile-level-id=42C01E;packetization-mode=1\r\na={direction}\r\n",
        video = port.wrapping_add(2)
    )
}

#[tokio::test]
async fn the_ack_of_our_hold_goes_out_soon_after_the_far_ends_200_while_our_video_is_busy() {
    let done = launch_far_with(
        vec![Reply::Accept],
        true,
        3,
        1,
        wisesip_core::DEFAULT_MEDIA_TIMEOUT,
        true,
        pcmu_with_video,
    )
    .await
    .finish()
    .await;
    assert_eq!(done.report.holds, 1, "{:?}", done.report);
    let (answered_at, status) = done.far.answered.lock().await[0];
    assert_eq!(status, 200);
    let ack_at = done
        .far
        .requests_of(Method::Ack)
        .await
        .into_iter()
        .map(|(at, _)| at)
        .find(|at| *at >= answered_at)
        .expect("an ACK of the hold");
    // The far end gives a hold's ACK 64 * T1 (32 s on the wire) before it hangs up; a test
    // far end with short timers gives a little over a second. A picture takes longer than
    // that to encode in a test build, so the ACK must not wait for the video to stop.
    assert!(
        ack_at.duration_since(answered_at) < Duration::from_millis(100),
        "the ACK came {:?} after the 200",
        ack_at.duration_since(answered_at)
    );
}
