//! Our own hold and resume, over real loopback sockets: two real `Client`s, each on its own
//! UDP socket, with a minimal proxy between them so that the SIP and the RTP are the real ones;
//! and a real `Client` against a scripted far end for the answers a real one does not give.

use bytes::Bytes;
use std::{
    collections::{HashSet, VecDeque},
    net::SocketAddr,
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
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
    EndReason, Ice, IcePair, ListenOptions, ListenProgress, Transport, UdpTransport, VideoOptions,
    VideoSource,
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
    /// The clients made for it. It hears no other: ports are used again, and a phone of another
    /// test that is still leaving may write to this one.
    clients: Clients,
    answers: Answers,
}

type Clients = Arc<Mutex<Vec<SocketAddr>>>;

/// When the 200 to each INVITE first passed the proxy, who sent it, and its CSeq.
type Answers = Arc<Mutex<Vec<(Instant, SocketAddr, String)>>>;

/// Whether `from` is one of the `clients`. What another sends is shown when the test fails.
async fn is_ours(clients: &Clients, from: SocketAddr, datagram: &[u8]) -> bool {
    let ours = clients.lock().await.contains(&from);
    if !ours {
        let text = String::from_utf8_lossy(datagram);
        println!("a stranger, {from}: {}", text.escape_debug());
    }
    ours
}

async fn proxy() -> Proxy {
    let sock = UdpSocket::bind(LOOPBACK).await.unwrap();
    let addr = sock.local_addr().unwrap();
    let (clients, answers) = (Clients::default(), Answers::default());
    let (known, answered) = (clients.clone(), answers.clone());
    tokio::spawn(async move {
        let mut parties: Vec<SocketAddr> = Vec::new();
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.unwrap();
            if !is_ours(&known, from, &buf[..n]).await {
                continue;
            }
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
                message => {
                    if let SipMessage::Response(ok) = &message
                        && ok.status == 200
                        && let Some(cseq) = ok.headers.get("CSeq").filter(|c| c.ends_with("INVITE"))
                    {
                        let mut answers = answered.lock().await;
                        if !answers.iter().any(|(_, by, c)| *by == from && c == cseq) {
                            answers.push((Instant::now(), from, cseq.to_owned()));
                        }
                    }
                    if let Some(to) = parties.iter().find(|p| **p != from) {
                        sock.send_to(&buf[..n], to).await.unwrap();
                    }
                }
            }
        }
    });
    Proxy {
        addr,
        clients,
        answers,
    }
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

/// A client for `proxy`, which hears it from now on.
async fn client(proxy: &Proxy) -> Client {
    client_with(proxy, fast_timers()).await
}

async fn client_with(proxy: &Proxy, timers: Timers) -> Client {
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    proxy.clients.lock().await.push(t.local_addr().unwrap());
    Client::new(Driver::start_with_timers(t, timers))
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
    ice: Ice,
    media_timeout: Duration,
}

impl Side {
    /// No hold, audio only, the usual media limit.
    fn plain() -> Side {
        Side {
            hold_at: None,
            hold_for: Duration::from_secs(3),
            video: false,
            ice: Ice::Off,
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

    fn with_ice(self) -> Side {
        Side {
            ice: Ice::On,
            ..self
        }
    }

    fn with_video(self) -> Side {
        Side {
            video: true,
            ..self
        }
    }
}

/// What a finished call left: both reports, and when each side's INVITEs were answered.
struct Pair {
    /// How many ticks the caller had, one each 20 ms unless the machine is too busy.
    ticks: u64,
    caller: CallReport,
    listener: CallReport,
    /// What each side told of ICE.
    caller_pairs: Vec<IcePair>,
    listener_pairs: Vec<IcePair>,
    /// Of the call itself, its hold and its resume.
    caller_answered: Vec<Instant>,
    /// Of the hold and the resume.
    listener_answered: Vec<Instant>,
}

/// One call from 1001 to 1003 through a proxy, hung up by the caller after `seconds`, which
/// leaves room for late answers to a hold and to its resume. Both sides have SIP's own timers: an
/// answer to a hold waits for real video to stop, and with [`fast_timers`] the other side gives up
/// on it after 1.28 s instead of 32 s.
async fn call_between(caller: Side, listener: Side, seconds: u64) -> Pair {
    static CALLS: AtomicU32 = AtomicU32::new(0);
    let heard = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "heard-{}-{}.wav",
        std::process::id(),
        CALLS.fetch_add(1, Ordering::Relaxed)
    ));
    let proxy = proxy().await;
    let (progress, mut steps) = mpsc::unbounded_channel();
    let listening = client_with(&proxy, Timers::default())
        .await
        .with_ice(listener.ice);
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

    let (call_progress, mut call_steps) = mpsc::unbounded_channel();
    let caller_report = client_with(&proxy, Timers::default())
        .await
        .with_ice(caller.ice)
        .call_with_video(
            account("1001", &proxy),
            CallOptions {
                target: "1003".into(),
                duration: Duration::from_secs(seconds),
                audio_source: AudioSourceSpec::Tone(440),
                audio_sink: AudioSinkSpec::File(heard.clone()),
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
    let (mut listener_report, mut listener_pairs) = (None, Vec::new());
    while let Ok(step) = steps.try_recv() {
        match step {
            ListenProgress::Ended(report) => listener_report = Some(report),
            ListenProgress::IceConnected(pair) => listener_pairs.push(pair),
            _ => {}
        }
    }
    let mut caller_pairs = Vec::new();
    while let Ok(step) = call_steps.try_recv() {
        if let CallProgress::IceConnected(pair) = step {
            caller_pairs.push(pair);
        }
    }
    // The listener's client was made first.
    let listener_addr = proxy.clients.lock().await[0];
    let answers = proxy.answers.lock().await;
    let (by_listener, by_caller): (Vec<_>, Vec<_>) =
        answers.iter().partition(|(_, by, _)| *by == listener_addr);
    let times = |of: Vec<&(Instant, SocketAddr, String)>| of.iter().map(|(at, ..)| *at).collect();
    // The file has 20 ms of 16-bit samples for each tick, after a header of 44 bytes.
    let ticks = (std::fs::metadata(&heard).unwrap().len() - 44) / 320;
    std::fs::remove_file(heard).unwrap();
    Pair {
        ticks,
        caller: caller_report,
        listener: listener_report.expect("the listener's call ended"),
        caller_pairs,
        listener_pairs,
        caller_answered: times(by_listener),
        listener_answered: times(by_caller),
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

/// After a hold at second 1 and its resume the sound of the far end is back within 2 s, as it had to
/// be when these calls lasted 4 s: of the packets due until the end, at the pace of the ticks, at most those of 2 s are missing.
/// The hold lasts from the one to the other of its `answers`, as the proxy saw them pass: what the
/// holder says itself would take in the time that it was late.
fn assert_back_soon(done: &Pair, answers: &[Instant]) {
    let [held, resumed] = answers else {
        panic!("one hold and one resume: {answers:?}");
    };
    let hold_ms = (*resumed - *held).as_millis() as u64;
    let whole = done.caller.duration.as_millis() as u64;
    let left = whole.saturating_sub(1000 + hold_ms + 2000);
    let due = done.ticks * left / whole;
    for report in [&done.caller, &done.listener] {
        assert!(
            report.rtp_received_after_resume > due,
            "{due} due after the resume: {report:?}"
        );
    }
}

#[tokio::test]
async fn a_caller_that_holds_at_one_second_for_one_second_counts_one_hold_and_sends_nothing_in_it()
{
    let done = call_between(Side::holding(1, 1), Side::plain(), 8).await;
    assert_eq!(done.caller.reason, EndReason::LocalBye);
    assert_held(&done.caller, 1000);
    assert_was_held(&done.listener);
    assert_back_soon(&done, &done.caller_answered[1..]);
    assert_eq!(done.caller.remote_holds, 0, "{:?}", done.caller);
    assert_eq!(done.listener.holds, 0, "{:?}", done.listener);
}

#[tokio::test]
async fn a_listener_that_holds_counts_one_hold_and_the_caller_it_held_counts_one_remote_hold() {
    let done = call_between(Side::plain(), Side::holding(1, 1), 8).await;
    assert_eq!(done.caller.reason, EndReason::LocalBye);
    assert_held(&done.listener, 1000);
    assert_was_held(&done.caller);
    assert_back_soon(&done, &done.listener_answered);
    assert_eq!(done.listener.remote_holds, 0, "{:?}", done.listener);
    assert_eq!(done.caller.holds, 0, "{:?}", done.caller);
}

/// What the video of a finished call shows: pictures decoded again after the resume, and
/// counters that skip no more than 5 % of those between the first and the last, nor of those that a
/// call of `seconds` has: one that is longer to leave room for late answers may not lose more.
fn assert_video_resumed(report: &CallReport, seconds: u64) {
    let video = report.video.as_ref().expect("video ran");
    let stats = video.stats;
    assert!(report.video_decoded_after_resume > 0, "{report:?}");
    let span = u64::from(stats.counter_last.unwrap()) - u64::from(stats.counter_first.unwrap()) + 1;
    assert!(
        stats.counter_missing * 20 <= span.min(seconds * u64::from(video.config.fps)),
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
        8,
    )
    .await;
    assert_held(&done.caller, 1000);
    assert_was_held(&done.listener);
    assert_back_soon(&done, &done.caller_answered[1..]);
    for report in [&done.caller, &done.listener] {
        assert_video_resumed(report, 5);
    }
}

#[tokio::test]
async fn both_sides_that_hold_at_the_same_second_each_hold_once_and_send_nothing_in_it() {
    // Both re-INVITEs go out at second 1 and meet: each side is answered 491 and tries once
    // more after its wait: the listener, not the owner of the Call-ID, within 2 s, the caller
    // after 2.1 to 4 s. The listener holds until the caller has held and resumed: a resume that
    // met the caller's second try would refuse it for good.
    let done = call_between(
        Side::holding(1, 1).with_video(),
        Side::holding(1, 6).with_video(),
        12,
    )
    .await;
    for (holder, other) in [
        (&done.caller, &done.listener),
        (&done.listener, &done.caller),
    ] {
        assert_held(holder, 1000);
        assert_was_held(other);
        assert_video_resumed(holder, 12);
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
    assert_back_soon(&done, &done.caller_answered[1..]);
    assert_was_held(&done.listener);
    for report in [&done.caller, &done.listener] {
        assert_video_resumed(report, 9);
    }
}

#[tokio::test]
async fn a_listener_with_video_that_holds_sends_no_picture_and_both_sides_decode_again_after_the_resume()
 {
    let done = call_between(
        Side::plain().with_video(),
        Side::holding(1, 1).with_video(),
        8,
    )
    .await;
    assert_held(&done.listener, 1000);
    assert_was_held(&done.caller);
    assert_back_soon(&done, &done.listener_answered);
    for report in [&done.caller, &done.listener] {
        assert_video_resumed(report, 5);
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

/// A sound file of 40 s in which each 20 ms carry their number. A client takes 20 ms from it at each
/// tick, sent or not, so the numbers that come are its own clock and show what it left out.
fn numbered_sound() -> AudioSourceSpec {
    static FILE: OnceLock<PathBuf> = OnceLock::new();
    let file = FILE.get_or_init(|| {
        let samples = (0..2000usize).flat_map(|number| {
            let mut frame = [0i16; 160];
            frame[0] = level(number / 100);
            frame[1] = level(number % 100);
            frame
        });
        let data: Vec<u8> = samples.flat_map(i16::to_le_bytes).collect();
        let mut wav = Vec::from(*b"RIFF");
        wav.extend((36 + data.len() as u32).to_le_bytes());
        wav.extend(*b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        wav.extend(8000u32.to_le_bytes());
        wav.extend(16000u32.to_le_bytes());
        wav.extend(*b"\x02\0\x10\0data");
        wav.extend((data.len() as u32).to_le_bytes());
        wav.extend(data);
        // Another copy of this program may be reading it: it is there whole or not at all.
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let part = dir.join(format!("numbered-{}", std::process::id()));
        let file = dir.join("numbered.wav");
        std::fs::write(&part, wav).unwrap();
        std::fs::rename(part, &file).unwrap();
        file
    });
    AudioSourceSpec::File(file.clone())
}

/// The sample that PCMU sends as the byte `0x80 + digit`.
fn level(digit: usize) -> i16 {
    let code = 0x7F - digit as i16;
    ((((code & 0x0F) << 3) + 0x84) << (code >> 4)) - 0x84
}

/// The number that [`numbered_sound`] gave the sound of this PCMU packet.
fn number_of(packet: &[u8]) -> usize {
    let digit = |at: usize| usize::from(packet[at] & 0x7F);
    digit(12) * 100 + digit(13)
}

/// A UDP socket for RTP and a log of when each datagram reached it, and from where.
struct Media {
    sock: Arc<UdpSocket>,
    /// When each datagram came, from whom, and the number of its sound (see [`numbered_sound`]).
    log: Arc<Mutex<Vec<(Instant, SocketAddr, usize)>>>,
}

impl Media {
    async fn bind() -> Media {
        let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let (socket, seen) = (sock.clone(), log.clone());
        tokio::spawn(async move {
            let mut buf = vec![0u8; 2048];
            while let Ok((_, sender)) = socket.recv_from(&mut buf).await {
                let number = number_of(&buf);
                seen.lock().await.push((Instant::now(), sender, number));
            }
        });
        Media { sock, log }
    }

    fn port(&self) -> u16 {
        self.sock.local_addr().unwrap().port()
    }

    /// The datagrams of `client` that arrived in `[from, to)`. A call of another test may have
    /// had this port in its far end.
    async fn between(&self, client: SocketAddr, from: Instant, to: Instant) -> usize {
        self.log
            .lock()
            .await
            .iter()
            .filter(|(at, sender, _)| *sender == client && *at >= from && *at < to)
            .count()
    }

    /// The number of the last sound of `client` that had come by `at`.
    async fn last_number(&self, client: SocketAddr, at: Instant) -> usize {
        let log = self.log.lock().await;
        let earlier = log
            .iter()
            .filter(|(t, from, _)| *from == client && *t <= at);
        earlier.map(|(.., number)| *number).max().expect("sound")
    }

    /// How many of the sounds `numbers` of `client` came.
    async fn came(&self, client: SocketAddr, numbers: Range<usize>) -> usize {
        let log = self.log.lock().await;
        log.iter()
            .filter(|(_, from, number)| *from == client && numbers.contains(number))
            .count()
    }

    /// Of the second of sound that `client` had after `refused_at`, at least 40 packets of the 50
    /// came. It is a second of the client's own ticks, which a loaded machine makes longer.
    async fn assert_goes_on(&self, client: SocketAddr, refused_at: Instant) {
        let last = self.last_number(client, refused_at).await;
        let came = self.came(client, last + 1..last + 51).await;
        assert!(came >= 40, "{came} of the 50 packets after the refusal");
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
    /// The client made for it: it hears no other, as [`Proxy`].
    clients: Clients,
    /// Where the client has its audio.
    audio: Arc<Mutex<Option<SocketAddr>>>,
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

/// How late a [`Reply::LateStatus`] and the answer to our BYE are: more than T1 (20 ms), less than 2 * T1 more.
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
    let clients = Clients::default();
    let audio = Arc::new(Mutex::new(None));
    let first = Arc::new(Mutex::new(None));
    let responses = Arc::new(Mutex::new(Vec::new()));
    let shared = (
        clients.clone(),
        audio.clone(),
        first.clone(),
        responses.clone(),
    );
    let task = (
        sock.clone(),
        media.clone(),
        requests.clone(),
        answered.clone(),
        sends.clone(),
    );
    tokio::spawn(async move {
        let (sock, media, requests, answered, sends) = task;
        let (clients, audio, first, responses) = shared;
        let mut script = VecDeque::from(script);
        let mut version = 5;
        let mut audio_port = media.port();
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.unwrap();
            if !is_ours(&clients, from, &buf[..n]).await {
                continue;
            }
            let req = match parse(&buf[..n]) {
                Ok(SipMessage::Request(req)) => req,
                Ok(SipMessage::Response(response)) => {
                    if let Ok(answer) = wisesip_sdp::parse(&response.body) {
                        let port = answer.media[0].port;
                        *audio.lock().await = Some(SocketAddr::new(from.ip(), port));
                    }
                    responses.lock().await.push((Instant::now(), response));
                    continue;
                }
                Err(_) => continue,
            };
            requests.lock().await.push((Instant::now(), req.clone()));
            let mut answer_status = None;
            // Our BYE is always answered late: it comes twice, as to a loaded far end.
            let mut late = req.method == Method::Bye;
            let reply = match req.method {
                Method::Register => {
                    let mut ok = Response::for_request(&req, 200, "OK");
                    ok.headers.push("Expires", "300");
                    Some(SipMessage::Response(ok).to_bytes().to_vec())
                }
                Method::Bye => Some(response(&req, 200, addr, String::new())),
                Method::Invite if !in_dialog(&req) => {
                    let offer = wisesip_sdp::parse(&req.body).expect("an offer");
                    let ours = SocketAddr::new(from.ip(), offer.media[0].port);
                    *audio.lock().await = Some(ours);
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
                if late {
                    tokio::time::sleep(LATE_ANSWER).await;
                }
                if let Some(status) = answer_status {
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
        clients,
        audio,
        first,
        responses,
    }
}

impl Far {
    /// It as the registrar of its client.
    fn proxy(&self) -> Proxy {
        Proxy {
            addr: self.addr,
            clients: self.clients.clone(),
            answers: Answers::default(),
        }
    }

    /// Where its client is.
    async fn client(&self) -> SocketAddr {
        self.clients.lock().await[0]
    }

    /// Where its client has its audio.
    async fn audio(&self) -> SocketAddr {
        self.audio.lock().await.expect("a call")
    }

    /// The requests of `method` received so far, with their arrival times, the repeated ones too.
    async fn requests_of(&self, method: Method) -> Vec<(Instant, Request)> {
        self.requests
            .lock()
            .await
            .iter()
            .filter(|(_, r)| r.method == method)
            .cloned()
            .collect()
    }

    /// The requests of `method` received so far, each once: a retransmission (the same top Via
    /// branch) is not another.
    async fn new_requests_of(&self, method: Method) -> Vec<(Instant, Request)> {
        let mut seen = HashSet::new();
        self.requests_of(method)
            .await
            .into_iter()
            .filter(|(_, r)| seen.insert(top_branch(r)))
            .collect()
    }

    /// Our BYEs received so far, each once. The client has taken the answers.
    async fn byes(&self) -> Vec<(Instant, Request)> {
        let all = self.requests_of(Method::Bye).await;
        let all: Vec<Request> = all.into_iter().map(|(_, r)| r).collect();
        assert_answer_taken(&all);
        self.new_requests_of(Method::Bye).await
    }

    /// Our re-INVITEs received so far, each once.
    async fn reinvites(&self) -> Vec<(Instant, Request)> {
        let mut all = self.new_requests_of(Method::Invite).await;
        all.retain(|(_, r)| in_dialog(r));
        all
    }
}

/// A client may send a request again until it has read the answer, but no more often than this: one
/// that never takes the answer sends it about 17 times (at T1, 3*T1, 7*T1, then every T2 up to
/// 64*T1).
const COPIES: usize = 14;

fn assert_answer_taken(copies: &[Request]) {
    for request in copies {
        let branch = top_branch(request);
        let sent = copies.iter().filter(|r| top_branch(r) == branch).count();
        assert!(sent <= COPIES, "sent {sent} times: {request:?}");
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
    let proxy = far.proxy();
    let (progress, steps) = mpsc::unbounded_channel();
    let caller = client(&proxy).await;
    let account = account("1001", &proxy);
    let options = CallOptions {
        target: "1003".into(),
        duration: Duration::from_secs(seconds),
        audio_source: numbered_sound(),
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
    let client = done.far.audio().await;
    done.far.media.assert_goes_on(client, refused_at).await;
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
    let client = done.far.audio().await;
    done.far.media.assert_goes_on(client, last_refusal).await;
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
    assert_eq!(done.far.byes().await.len(), 1);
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
    assert_eq!(done.far.byes().await.len(), 1);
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
        8,
        1,
        wisesip_core::DEFAULT_MEDIA_TIMEOUT,
    )
    .await;
    assert_eq!(done.report.holds, 1, "{:?}", done.report);
    let (held, resumed) = {
        let answered = done.far.answered.lock().await;
        (answered[0].0, answered[1].0)
    };
    // After the resume, a moment for the last packets to the old port to land.
    let from = resumed + Duration::from_millis(200);
    let until = from + Duration::from_secs(2);
    let client = done.far.audio().await;
    let old = done.far.media.between(client, from, until).await;
    // The new port has the sound of the 2 s after that too, by the client's own ticks: at least 80
    // packets of 100, counted on from the last before the hold by the time between the answers.
    let last = done.far.media.last_number(client, resumed).await;
    let due = last + (resumed - held).as_millis() as usize / 20;
    let new = moved.came(client, due + 11..due + 111).await;
    assert_eq!(old, 0, "{old} packets still to the old port");
    assert!(new >= 80, "{new} of 100 packets to the new port");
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
    let client = far.client().await;
    // Our hold is due at second 1. The far end re-offers the same session half a second before that
    // and acknowledges the answer just after it: the client gives up on an ACK after 64 * T1 = 1.28 s.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let offer = sdp(100, far.media.port(), "sendrecv");
    far.sock
        .send_to(
            &far_request(far, &invite, &ok, Method::Invite, 1, &offer),
            client,
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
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
    let proxy = far.proxy();
    let (progress, mut steps) = mpsc::unbounded_channel();
    let listening = client(&proxy).await;
    let account = account("1003", &proxy);
    let options = ListenOptions {
        auto_answer: true,
        answer_after: Duration::ZERO,
        reject: None,
        reject_after: Duration::ZERO,
        max_calls: Some(1),
        audio_source: numbered_sound(),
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
    let client_addr = far.client().await;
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
    let client = far.audio().await;
    far.media.assert_goes_on(client, refused_at).await;
}

/// A phone of another test, whose proxy had this port, hangs up.
async fn a_stranger_hangs_up(to: SocketAddr) {
    let stranger = UdpSocket::bind(LOOPBACK).await.unwrap();
    let from = stranger.local_addr().unwrap();
    let bye = format!(
        "BYE sip:1001@{to} SIP/2.0\r\nVia: SIP/2.0/UDP {from};branch=z9hG4bKstranger\r\n\
         Max-Forwards: 70\r\nFrom: <sip:1002@{to}>;tag=stranger\r\nTo: <sip:1001@{to}>;tag=1\r\n\
         Call-ID: stranger\r\nCSeq: 2 BYE\r\nContent-Length: 0\r\n\r\n"
    );
    stranger.send_to(bye.as_bytes(), to).await.unwrap();
    // It has been read by then, as the client's own.
    tokio::time::sleep(Duration::from_millis(50)).await;
}

#[tokio::test]
async fn a_listener_whose_hold_is_never_answered_hangs_up_with_a_bye() {
    let (far, events) = listener_against_far(vec![Reply::Silence], None).await;
    assert!(
        events.contains(&ListenProgress::HoldFailed { status: 408 }),
        "{events:?}"
    );
    assert_eq!(ended(&events).reason, EndReason::LocalBye);
    a_stranger_hangs_up(far.addr).await;
    let byes = far.byes().await;
    assert_eq!(byes.len(), 1, "{byes:?}");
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

/// ICE connects once, and a hold and its resume, which repeat its credentials, keep the pair.
#[tokio::test]
async fn a_hold_keeps_the_pair_that_ice_chose() {
    let holds = Side::holding(1, 1).with_ice();
    let done = call_between(holds, Side::plain().with_ice(), 5).await;
    let ([ours], [theirs]) = (&done.caller_pairs[..], &done.listener_pairs[..]) else {
        panic!("{:?} {:?}", done.caller_pairs, done.listener_pairs);
    };
    assert_eq!((ours.local, ours.remote), (theirs.remote, theirs.local));
    assert_held(&done.caller, 900);
    assert_was_held(&done.listener);
    assert_back_soon(&done, &done.caller_answered[1..]);
}

/// The video has a pair of its own, and goes on over it after a hold.
#[tokio::test]
async fn a_hold_keeps_the_way_of_the_video_too() {
    let holds = Side::holding(1, 1).with_ice().with_video();
    let answers = Side::plain().with_ice().with_video();
    let done = call_between(holds, answers, 5).await;
    assert_eq!((done.caller_pairs.len(), done.listener_pairs.len()), (1, 1));
    for report in [&done.caller, &done.listener] {
        assert!(report.video_decoded_after_resume > 0, "{report:?}");
    }
}

/// With ICE on one side only everything is as it was without.
#[tokio::test]
async fn a_call_that_cannot_use_ice_goes_without() {
    let (plain, ice) = (Side::plain(), Side::plain().with_ice());
    for (caller, listener) in [
        (ice, plain),
        (plain, ice),
        (ice.with_video(), plain.with_video()),
        (plain.with_video(), ice.with_video()),
    ] {
        let done = call_between(caller, listener, 1).await;
        assert!(done.caller_pairs.is_empty() && done.listener_pairs.is_empty());
        for report in [&done.caller, &done.listener] {
            assert!(report.stats.received > 0, "{report:?}");
        }
    }
}
