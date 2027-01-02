//! The far end hangs up right after its answer, over UDP and over TCP: the caller must always
//! hear of it, whichever of the 200, its ACK and the BYE each side has handled by then.
//!
//! Two kinds of far end: a second phone behind an in-test registrar and proxy (the stress
//! loops), and a scripted one that sends exactly what a test tells it to.

use bytes::Bytes;
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UdpSocket, tcp::OwnedWriteHalf},
    sync::mpsc,
};
use wisesip_core::{
    Account, AudioFeed, AudioInput, Bridge, CallEnd, CallId, Client, Driver, LegMode, Phone,
    PhoneConfig, PhoneEvent, PhoneHandle, PhoneMedia, TcpTransport, Transport, UdpTransport,
    VideoFeed, VideoInput, bridge::forward_events,
};
use wisesip_sip::{
    Headers, Method, Request, Response, SipMessage, Uri, framing::StreamFramer, parse,
    session_timer::SessionTimerConfig, timers::Timers,
};

const LOOPBACK: &str = "127.0.0.1:0";
/// How long a test waits for something that must happen.
const WAIT: Duration = Duration::from_secs(10);
/// The caller hears of the hang up within this.
const HEARD: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Wire {
    Udp,
    Tcp,
}

/// A user name that no other phone has, in this process or another. A phone that stops when its
/// test is over unregisters, and its proxy's port may be that of another test's by then.
fn unique(user: &str) -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    // It ends in a letter, so that none is the beginning of another.
    format!("{user}p{}n{n}x", std::process::id())
}

// ---- the registrar and proxy ---------------------------------------------------------------

/// What passed the proxy, as (when, Call-ID, label) in order.
type Ladder = Arc<Mutex<Vec<(Instant, String, String)>>>;

enum Heard {
    Message(SocketAddr, Vec<u8>),
    Connected(SocketAddr, OwnedWriteHalf),
}

struct Proxy {
    addr: SocketAddr,
    ladder: Ladder,
    lost: Arc<Mutex<Option<LostAck>>>,
}

/// The ACK of the next INVITE of `user` is lost, each time it is sent, until `user` sends a
/// newer INVITE.
struct LostAck {
    user: String,
    cseq: Option<u32>,
    /// How often it was lost.
    times: u32,
    over: bool,
}

impl LostAck {
    fn takes(&mut self, request: &Request) -> bool {
        let from = request.headers.from().unwrap();
        let cseq = request.headers.cseq().unwrap().seq;
        if self.over || user_of(from.uri.as_str()) != self.user {
            return false;
        }
        match (&request.method, self.cseq) {
            (Method::Invite, None) => self.cseq = Some(cseq),
            (Method::Invite, Some(lost)) => self.over = cseq > lost,
            (Method::Ack, Some(lost)) if cseq == lost => {
                self.times += 1;
                return true;
            }
            _ => {}
        }
        false
    }
}

impl Proxy {
    /// The messages of the call with this Call-ID, in milliseconds from its first one.
    fn call(&self, call_id: &str) -> Vec<String> {
        let ladder = self.ladder.lock().unwrap();
        let mut first = None;
        ladder
            .iter()
            .filter(|(_, id, _)| id == call_id)
            .map(|(at, _, label)| {
                let first = *first.get_or_insert(*at);
                format!(
                    "{:.2} {label}",
                    at.duration_since(first).as_secs_f64() * 1e3
                )
            })
            .collect()
    }
}

/// The user part of a `sip:user@host` URI.
fn user_of(uri: &str) -> &str {
    let rest = uri.split_once(':').map_or(uri, |(_, rest)| rest);
    rest.split('@').next().unwrap_or(rest)
}

/// A registrar that is also a proxy: each request goes to the user its Request-URI names, each
/// response to the address in its top Via.
async fn proxy(wire: Wire) -> Proxy {
    let (heard, mut messages) = mpsc::unbounded_channel();
    let ladder: Ladder = Arc::default();
    let log = ladder.clone();
    let lost: Arc<Mutex<Option<LostAck>>> = Arc::default();
    let losing = lost.clone();
    let mut socket = None;
    let addr = match wire {
        Wire::Udp => {
            let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
            socket = Some(sock.clone());
            let addr = sock.local_addr().unwrap();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65535];
                loop {
                    let (n, from) = sock.recv_from(&mut buf).await.unwrap();
                    let _ = heard.send(Heard::Message(from, buf[..n].to_vec()));
                }
            });
            addr
        }
        Wire::Tcp => {
            let listener = TcpListener::bind(LOOPBACK).await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                loop {
                    let (stream, from) = listener.accept().await.unwrap();
                    stream.set_nodelay(true).unwrap();
                    let (mut read, write) = stream.into_split();
                    let heard = heard.clone();
                    let _ = heard.send(Heard::Connected(from, write));
                    tokio::spawn(async move {
                        let mut framer = StreamFramer::new(1 << 20);
                        let mut buf = [0u8; 4096];
                        loop {
                            while let Some(Ok(message)) = framer.next_message() {
                                let _ = heard.send(Heard::Message(from, message.to_vec()));
                            }
                            match read.read(&mut buf).await {
                                Ok(n) if n > 0 => framer.push(&buf[..n]),
                                _ => return,
                            }
                        }
                    });
                }
            });
            addr
        }
    };
    tokio::spawn(async move {
        let mut users: HashMap<String, SocketAddr> = HashMap::new();
        let mut streams: HashMap<SocketAddr, OwnedWriteHalf> = HashMap::new();
        while let Some(item) = messages.recv().await {
            let (from, bytes) = match item {
                Heard::Connected(from, write) => {
                    streams.insert(from, write);
                    continue;
                }
                Heard::Message(from, bytes) => (from, bytes),
            };
            let (to, bytes) = match parse(&bytes) {
                Err(_) => continue,
                Ok(SipMessage::Request(req)) if req.method == Method::Register => {
                    let to = req.headers.to().unwrap();
                    users.insert(user_of(to.uri.as_str()).to_string(), from);
                    let mut ok = Response::for_request(&req, 200, "OK");
                    ok.headers.push("Expires", "300");
                    (from, SipMessage::Response(ok).to_bytes())
                }
                Ok(SipMessage::Request(req)) => {
                    let user = user_of(req.uri.as_str());
                    log.lock().unwrap().push((
                        Instant::now(),
                        req.headers.call_id().unwrap_or_default().to_string(),
                        format!("{}>{user}", req.method),
                    ));
                    if losing
                        .lock()
                        .unwrap()
                        .as_mut()
                        .is_some_and(|l| l.takes(&req))
                    {
                        continue;
                    }
                    let Some(to) = users.get(user) else { continue };
                    (*to, bytes)
                }
                Ok(SipMessage::Response(response)) => {
                    let via = &response.headers.via().unwrap()[0];
                    let cseq = response.headers.cseq().unwrap();
                    log.lock().unwrap().push((
                        Instant::now(),
                        response.headers.call_id().unwrap_or_default().to_string(),
                        format!("{}/{}", response.status, cseq.method),
                    ));
                    let to = format!("{}:{}", via.host, via.port.unwrap_or(5060));
                    (to.parse().unwrap(), bytes)
                }
            };
            match (&socket, streams.get_mut(&to)) {
                (Some(socket), _) => drop(socket.send_to(&bytes, to).await),
                (None, Some(stream)) => drop(stream.write_all(&bytes).await),
                (None, None) => {}
            }
        }
    });
    Proxy { addr, ladder, lost }
}

// ---- a phone -------------------------------------------------------------------------------

struct Side {
    phone: PhoneHandle,
    events: mpsc::UnboundedReceiver<PhoneEvent>,
}

async fn side(user: &str, server: SocketAddr, wire: Wire, timers: Timers) -> Side {
    side_with_media_timeout(user, server, wire, timers, Duration::ZERO).await
}

async fn side_with_media_timeout(
    user: &str,
    server: SocketAddr,
    wire: Wire,
    timers: Timers,
    media_timeout: Duration,
) -> Side {
    let setup = Setup {
        media_timeout,
        ..Setup::default()
    };
    side_with(user, server, wire, timers, setup).await
}

/// What a test may want otherwise than usual.
struct Setup {
    media_timeout: Duration,
    session_expires: Option<SessionTimerConfig>,
    media: PhoneMedia,
}

impl Default for Setup {
    fn default() -> Setup {
        Setup {
            media_timeout: Duration::ZERO,
            session_expires: None,
            media: PhoneMedia {
                audio_feed: AudioFeed::new(),
                audio_tap: None,
                video_feed: VideoFeed::new(),
                video_tap: None,
            },
        }
    }
}

async fn side_with(
    user: &str,
    server: SocketAddr,
    wire: Wire,
    timers: Timers,
    setup: Setup,
) -> Side {
    let (driver, transport) = match wire {
        Wire::Udp => {
            let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
            (Driver::start_with_timers(t, timers), Transport::Udp)
        }
        Wire::Tcp => {
            let t = TcpTransport::connect(server).await.unwrap();
            (Driver::start_tcp_with_timers(t, timers), Transport::Tcp)
        }
    };
    let (phone, events) = Phone::start(
        Client::new(driver),
        PhoneConfig {
            account: Account {
                outbound_proxy: None,
                user: user.into(),
                password: "pw".into(),
                domain: "127.0.0.1".into(),
                port: server.port(),
                transport,
            },
            media_timeout: setup.media_timeout,
            answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
            session_expires: setup.session_expires,
            message_types: wisesip_core::default_message_types(),
        },
        setup.media,
    );
    let mut side = Side { phone, events };
    side.until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    side
}

impl Side {
    #[track_caller]
    fn until<'a>(
        &'a mut self,
        done: impl Fn(&PhoneEvent) -> bool + 'a,
    ) -> impl Future<Output = PhoneEvent> + 'a {
        let at = std::panic::Location::caller();
        async move {
            let mut seen = Vec::new();
            let found = tokio::time::timeout(WAIT, async {
                loop {
                    let event = self.events.recv().await.expect("the phone runs");
                    if done(&event) {
                        return event;
                    }
                    seen.push(event);
                }
            })
            .await;
            found.unwrap_or_else(|_| {
                panic!(
                    "line {}: no such event within {WAIT:?}; saw {seen:?}",
                    at.line()
                )
            })
        }
    }

    async fn within(
        &mut self,
        wait: Duration,
        done: impl Fn(&PhoneEvent) -> bool,
    ) -> Option<PhoneEvent> {
        tokio::time::timeout(wait, async {
            loop {
                let event = self.events.recv().await.expect("the phone runs");
                if done(&event) {
                    return event;
                }
            }
        })
        .await
        .ok()
    }

    async fn incoming(&mut self) -> (CallId, String) {
        match self
            .until(|e| matches!(e, PhoneEvent::Incoming { .. }))
            .await
        {
            PhoneEvent::Incoming {
                call, sip_call_id, ..
            } => (call, sip_call_id),
            other => panic!("{other:?}"),
        }
    }
}

fn end_of(event: &PhoneEvent) -> Option<CallEnd> {
    match event {
        PhoneEvent::Ended { end, .. } => Some(*end),
        _ => None,
    }
}

// ---- two phones ----------------------------------------------------------------------------

/// When the callee hangs up.
#[derive(Clone, Copy, Debug)]
enum HangUp {
    /// In the same breath as its answer.
    WithTheAnswer,
    /// When it has been told `Answered`, after a wait that grows by 20 us a call up to 1 ms.
    AfterAnswered,
    /// When the caller answers a question about the call: it has sent its ACK, which the
    /// callee may not have handled.
    WhenTheCallerIsUp,
}

/// Call `calls` times, the callee hanging up at once; returns what passed the proxy in each call
/// whose caller had not ended within a second of the callee.
async fn two_phones(wire: Wire, video: bool, hang_up: HangUp, calls: u32) -> Vec<String> {
    let proxy = proxy(wire).await;
    let [a_user, b_user] = ["1001", "1002"].map(unique);
    let mut a = side(&a_user, proxy.addr, wire, Timers::default()).await;
    let mut b = side(&b_user, proxy.addr, wire, Timers::default()).await;
    let mut missed = Vec::new();
    for n in 0..calls {
        let a_call = a.phone.dial(&b_user, video).unwrap();
        let (b_call, sip_call_id) = b.incoming().await;
        b.phone.answer(b_call, video).unwrap();
        if let HangUp::AfterAnswered = hang_up {
            b.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
            let until = Instant::now() + Duration::from_micros(u64::from(n % 50) * 20);
            while Instant::now() < until {
                tokio::task::yield_now().await;
            }
        }
        if let HangUp::WhenTheCallerIsUp = hang_up {
            let deadline = Instant::now() + WAIT;
            while a.phone.snapshot(a_call).await.is_err() {
                assert!(Instant::now() < deadline, "call {n} never came up");
                tokio::task::yield_now().await;
            }
        }
        b.phone.hang_up(b_call).unwrap();
        let b_end = b.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
        if a.within(HEARD, |e| matches!(e, PhoneEvent::Ended { .. }))
            .await
            .is_none()
        {
            missed.push(format!(
                "call {n}, the callee ended as {:?}: {:?}",
                end_of(&b_end).unwrap(),
                proxy.call(&sip_call_id)
            ));
            let _ = a.phone.hang_up(a_call);
            a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
        }
    }
    missed
}

/// How many calls a stress loop makes (`WISESIP_STRESS_CALLS`).
fn stress_calls() -> u32 {
    std::env::var("WISESIP_STRESS_CALLS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1000)
}

fn assert_none_missed(what: &str, calls: u32, missed: &[String]) {
    let sent = missed.iter().filter(|m| m.contains("BYE")).count();
    eprintln!(
        "{what}: {} of {calls} calls missed, {sent} of them with a BYE",
        missed.len()
    );
    assert!(
        missed.is_empty(),
        "{what}: {} of {calls} calls missed the hang up; the first: {}",
        missed.len(),
        missed[..missed.len().min(3)].join("\n")
    );
}

async fn stress(wire: Wire, video: bool, hang_up: HangUp) {
    let calls = stress_calls();
    let missed = two_phones(wire, video, hang_up, calls).await;
    assert_none_missed(
        &format!("two phones, {wire:?}, video {video}, {hang_up:?}"),
        calls,
        &missed,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress: 1000 calls"]
async fn stress_udp_after_answered() {
    stress(Wire::Udp, false, HangUp::AfterAnswered).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress: 1000 calls"]
async fn stress_tcp_after_answered() {
    stress(Wire::Tcp, false, HangUp::AfterAnswered).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress: 1000 calls"]
async fn stress_udp_video_after_answered() {
    stress(Wire::Udp, true, HangUp::AfterAnswered).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress: 1000 calls"]
async fn stress_udp_when_the_caller_is_up() {
    stress(Wire::Udp, false, HangUp::WhenTheCallerIsUp).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress: 1000 calls"]
async fn stress_tcp_when_the_caller_is_up() {
    stress(Wire::Tcp, false, HangUp::WhenTheCallerIsUp).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress: 1000 calls"]
async fn stress_udp_with_the_answer() {
    stress(Wire::Udp, false, HangUp::WithTheAnswer).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress: 1000 calls"]
async fn stress_tcp_with_the_answer() {
    stress(Wire::Tcp, false, HangUp::WithTheAnswer).await;
}

// ---- a scripted far end --------------------------------------------------------------------

const SDP: &str = "v=0\r\no=- 9 9 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 30000 RTP/AVP 0\r\n";

/// Short timers, for what is not about a timeout.
fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(50),
        t2: Duration::from_millis(200),
        t4: Duration::from_millis(100),
    }
}

/// Shorter still, for a test that waits for 64*T1: that is 1.28 s.
fn timeout_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

/// Registrar and far end in one, for one phone: it answers REGISTER, and everything else is the
/// test's to read and to answer.
struct Far {
    addr: SocketAddr,
    /// The user name of its phone: what another phone sends is not for this test.
    user: String,
    wire: Wire,
    messages: mpsc::UnboundedReceiver<SipMessage>,
    out: mpsc::UnboundedSender<Vec<u8>>,
    /// Makes the branch of each request new.
    branches: u32,
    /// The branch of the INVITE that rang; empty until one has.
    invite_branch: String,
    /// The BYEs that [`acks_and_byes`] has counted.
    byes: Vec<Request>,
    /// Whether the next refresh of a leased registration is refused, or granted.
    refuses: Arc<AtomicBool>,
    /// Set once a refresh of the registration has been refused.
    refused: Arc<AtomicBool>,
}

/// The far end's side of a dialog: what its requests carry.
#[derive(Clone)]
struct Leg {
    from: String,
    to: String,
    call_id: String,
    target: Uri,
}

async fn far(wire: Wire) -> Far {
    far_leasing(wire, None).await
}

/// As [`far`]. With `lease` a registration lasts that many seconds, and is then refused, unless
/// `refuses` was cleared: the phone refreshes it after 90% of them, and has lost it.
async fn far_leasing(wire: Wire, lease: Option<u32>) -> Far {
    let (heard, messages) = mpsc::unbounded_channel();
    let (out, mut to_send) = mpsc::unbounded_channel::<Vec<u8>>();
    let user = unique("1001");
    let expected = user.clone();
    let mut leased = false;
    let refusals: Arc<AtomicBool> = Arc::default();
    let refusing = refusals.clone();
    let refuses = Arc::new(AtomicBool::new(true));
    let refuse = refuses.clone();
    let mut registered = move |message: &SipMessage| match message {
        SipMessage::Request(req) if req.method == Method::Register => {
            let refused = lease.is_some()
                && std::mem::replace(&mut leased, true)
                && refuse.load(Ordering::SeqCst);
            let answer = if refused {
                refusing.store(true, Ordering::SeqCst);
                Response::for_request(req, 403, "Forbidden")
            } else {
                let mut ok = Response::for_request(req, 200, "OK");
                ok.headers.push("Expires", lease.unwrap_or(300).to_string());
                ok
            };
            Some(SipMessage::Response(answer).to_bytes())
        }
        _ => None,
    };
    let addr = match wire {
        Wire::Udp => {
            let sock = UdpSocket::bind(LOOPBACK).await.unwrap();
            let addr = sock.local_addr().unwrap();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65535];
                let mut phone = None;
                loop {
                    tokio::select! {
                        got = sock.recv_from(&mut buf) => {
                            let (n, from) = got.unwrap();
                            let Ok(message) = parse(&buf[..n]) else { continue };
                            // Ports are used again: a phone of another test that has not given
                            // up yet may still write to this one, to unregister for example.
                            let registers = matches!(
                                &message,
                                SipMessage::Request(r) if r.method == Method::Register
                                    && r.headers.to().is_ok_and(|to| {
                                        user_of(to.uri.as_str()) == expected
                                    })
                            );
                            if phone.is_none() && registers {
                                phone = Some(from);
                            }
                            if phone != Some(from) {
                                continue;
                            }
                            match registered(&message) {
                                Some(ok) => drop(sock.send_to(&ok, from).await),
                                None => drop(heard.send(message)),
                            }
                        }
                        Some(bytes) = to_send.recv() => {
                            sock.send_to(&bytes, phone.expect("registered")).await.unwrap();
                        }
                    }
                }
            });
            addr
        }
        Wire::Tcp => {
            let listener = TcpListener::bind(LOOPBACK).await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                stream.set_nodelay(true).unwrap();
                let mut framer = StreamFramer::new(1 << 20);
                let mut buf = [0u8; 4096];
                loop {
                    while let Some(Ok(message)) = framer.next_message() {
                        let Ok(message) = parse(&message) else {
                            continue;
                        };
                        match registered(&message) {
                            Some(ok) => stream.write_all(&ok).await.unwrap(),
                            None => drop(heard.send(message)),
                        }
                    }
                    tokio::select! {
                        got = stream.read(&mut buf) => match got {
                            Ok(n) if n > 0 => framer.push(&buf[..n]),
                            _ => return,
                        },
                        Some(bytes) = to_send.recv() => {
                            if bytes.is_empty() {
                                return;
                            }
                            stream.write_all(&bytes).await.unwrap();
                        }
                    }
                }
            });
            addr
        }
    };
    Far {
        addr,
        user,
        wire,
        messages,
        out,
        branches: 0,
        invite_branch: String::new(),
        byes: Vec::new(),
        refuses,
        refused: refusals,
    }
}

impl Far {
    /// The next message that `wanted` takes something from; the others are dropped.
    async fn next<T>(&mut self, what: &str, wanted: impl Fn(&SipMessage) -> Option<T>) -> T {
        let found = async {
            loop {
                let message = self.messages.recv().await.expect("the far end runs");
                if let Some(found) = wanted(&message) {
                    return found;
                }
            }
        };
        tokio::time::timeout(HEARD, found)
            .await
            .unwrap_or_else(|_| panic!("no {what} within {HEARD:?}"))
    }

    async fn request(&mut self, method: Method) -> Request {
        let what = method.to_string();
        self.next(&what, |m| match m {
            SipMessage::Request(r) if r.method == method => Some(r.clone()),
            _ => None,
        })
        .await
    }

    /// The final response to our request `method`.
    async fn response(&mut self, method: Method) -> Response {
        let what = format!("response to {method}");
        self.next(&what, |m| match m {
            SipMessage::Response(r)
                if r.status >= 200 && r.headers.cseq().is_ok_and(|c| c.method == method) =>
            {
                Some(r.clone())
            }
            _ => None,
        })
        .await
    }

    /// Everything that comes within `wait`, as labels: `BYE`, `200/INVITE`.
    async fn labels(&mut self, wait: Duration) -> Vec<String> {
        self.labels_besides(None, wait).await
    }

    /// As [`labels`](Self::labels), without the repeats of `known`.
    async fn labels_besides(&mut self, known: Option<&Request>, wait: Duration) -> Vec<String> {
        let mut labels = Vec::new();
        let until = tokio::time::Instant::now() + wait;
        while let Ok(Some(message)) = tokio::time::timeout_at(until, self.messages.recv()).await {
            labels.push(match message {
                SipMessage::Request(r) if known.is_some_and(|k| repeats(self.wire, &r, k)) => {
                    continue;
                }
                SipMessage::Request(r) => r.method.to_string(),
                SipMessage::Response(r) => {
                    format!("{}/{}", r.status, r.headers.cseq().unwrap().method)
                }
            });
        }
        labels
    }

    fn send(&self, bytes: Vec<u8>) {
        self.out.send(bytes).unwrap();
    }

    /// Close the connection (TCP).
    fn close(&self) {
        self.send(Vec::new());
    }

    /// Send all of `messages` at once: on TCP in one write.
    fn send_together(&self, messages: &[Vec<u8>]) {
        match self.wire {
            Wire::Udp => messages.iter().for_each(|m| self.send(m.clone())),
            Wire::Tcp => self.send(messages.concat()),
        }
    }

    fn respond(&self, request: &Request, status: u16, reason: &str) {
        let response = Response::for_request(request, status, reason);
        self.send(SipMessage::Response(response).to_bytes());
    }

    fn contact(&self) -> String {
        match self.wire {
            Wire::Udp => format!("<sip:1002@{}>", self.addr),
            Wire::Tcp => format!("<sip:1002@{};transport=tcp>", self.addr),
        }
    }

    /// The 200 to `invite` with our tag, and our side of the dialog it makes.
    fn answer(&self, invite: &Request, tag: &str) -> (Vec<u8>, Leg) {
        let to = format!("{};tag={tag}", invite.headers.get("To").unwrap());
        let mut ok = Response::for_request(invite, 200, "OK");
        let mut headers = Headers::new();
        for (name, value) in ok.headers.iter() {
            if name.eq_ignore_ascii_case("To") {
                headers.push(name, to.clone());
            } else if !name.eq_ignore_ascii_case("Content-Length") {
                headers.push(name, value);
            }
        }
        headers.push("Contact", self.contact());
        headers.push("Content-Type", "application/sdp");
        headers.push("Content-Length", SDP.len().to_string());
        ok.headers = headers;
        ok.body = Bytes::from_static(SDP.as_bytes());
        let leg = Leg {
            from: to,
            to: invite.headers.get("From").unwrap().to_string(),
            call_id: invite.headers.call_id().unwrap().to_string(),
            target: invite.headers.contact().unwrap().remove(0).uri,
        };
        (SipMessage::Response(ok).to_bytes(), leg)
    }

    /// The 200 to a re-INVITE, taking what it offers.
    fn accept(&self, request: &Request) -> Response {
        let offer = String::from_utf8_lossy(&request.body);
        let held = offer.contains("a=sendonly");
        let sdp = format!("{SDP}{}", if held { "a=recvonly\r\n" } else { "" });
        let mut ok = Response::for_request(request, 200, "OK");
        let mut headers = Headers::new();
        for (name, value) in ok.headers.iter() {
            if !name.eq_ignore_ascii_case("Content-Length") {
                headers.push(name, value);
            }
        }
        headers.push("Contact", self.contact());
        if let Some(timer) = request.headers.get("Session-Expires") {
            headers.push("Session-Expires", timer);
            headers.push("Require", "timer");
        }
        headers.push("Content-Type", "application/sdp");
        headers.push("Content-Length", sdp.len().to_string());
        ok.headers = headers;
        ok.body = sdp.into();
        ok
    }

    fn say(&self, response: &Response) {
        self.send(SipMessage::Response(response.clone()).to_bytes());
    }

    /// The phone's next request is the ACK of the INVITE with this CSeq number.
    async fn acked(&mut self, cseq: u32) {
        let ack = self.request(Method::Ack).await;
        assert_eq!(
            ack.headers.get("CSeq"),
            Some(format!("{cseq} ACK").as_str())
        );
    }

    /// A request of ours, with a branch of its own.
    fn build(&mut self, leg: &Leg, method: Method, cseq: u32, body: &str) -> Vec<u8> {
        self.branches += 1;
        let branch = format!("z9hG4bKfar{}", self.branches);
        self.build_on(leg, method, cseq, body, &branch)
    }

    fn build_on(&self, leg: &Leg, method: Method, cseq: u32, body: &str, branch: &str) -> Vec<u8> {
        let mut h = Headers::new();
        let protocol = match self.wire {
            Wire::Udp => "UDP",
            Wire::Tcp => "TCP",
        };
        h.push(
            "Via",
            format!("SIP/2.0/{protocol} {};branch={branch}", self.addr),
        );
        h.push("Max-Forwards", "70");
        h.push("From", leg.from.clone());
        h.push("To", leg.to.clone());
        h.push("Call-ID", leg.call_id.clone());
        h.push("CSeq", format!("{cseq} {method}"));
        h.push("Contact", self.contact());
        if !body.is_empty() {
            h.push("Content-Type", "application/sdp");
        }
        h.push("Content-Length", body.len().to_string());
        SipMessage::Request(Request {
            method,
            uri: leg.target.clone(),
            headers: h,
            body: Bytes::copy_from_slice(body.as_bytes()),
        })
        .to_bytes()
    }

    /// Take the phone's call up to its 180; returns the INVITE.
    async fn ringing(&mut self) -> Request {
        let invite = self.request(Method::Invite).await;
        self.respond(&invite, 180, "Ringing");
        invite
    }

    /// Call the phone and wait until it has answered (its app is to do that); returns our side
    /// of the dialog, the INVITE as it was sent, and the phone's 200.
    async fn invite(&mut self, phone: &mut Side, call_id: &str) -> (Leg, Vec<u8>, CallId) {
        self.invite_with(phone, call_id, SDP, "").await
    }

    async fn invite_with(
        &mut self,
        phone: &mut Side,
        call_id: &str,
        sdp: &str,
        headers: &str,
    ) -> (Leg, Vec<u8>, CallId) {
        let leg = Leg {
            from: "<sip:1002@127.0.0.1>;tag=far".to_string(),
            to: "<sip:1001@127.0.0.1>".to_string(),
            call_id: call_id.to_string(),
            target: Uri::new("sip:1001@127.0.0.1"),
        };
        // A phone says that it is registered a moment before it listens, and until then an
        // INVITE gets a 480. That is not what these tests are about: the first call is made
        // again, a few times. No other may be refused.
        let mut tries = if self.invite_branch.is_empty() { 5 } else { 1 };
        let invite = loop {
            self.branches += 1;
            let branch = format!("z9hG4bKinvite{}", self.branches);
            let invite = self.build_on(&leg, Method::Invite, 1, sdp, &branch);
            let invite = String::from_utf8(invite).unwrap();
            let invite = invite.replacen("Max-Forwards", &format!("{headers}Max-Forwards"), 1);
            let invite = invite.into_bytes();
            self.send(invite.clone());
            let first = self
                .next("response to INVITE", |m| match m {
                    SipMessage::Response(r) if r.status > 100 => Some(r.clone()),
                    _ => None,
                })
                .await;
            if first.status == 180 {
                self.invite_branch = branch;
                break invite;
            }
            tries -= 1;
            assert!(first.status == 480 && tries > 0, "refused: {first:?}");
            let refused = Leg {
                to: first.headers.get("To").unwrap().to_string(),
                ..leg.clone()
            };
            let ack = self.build_on(&refused, Method::Ack, 1, "", &branch);
            self.send(ack);
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let (call, _) = phone.incoming().await;
        (leg, invite, call)
    }

    /// The phone's 200 to our INVITE; its tag goes into `leg`. Returns the ports that its
    /// session description names: where it receives each stream, and sends it from.
    async fn answered(&mut self, leg: &mut Leg) -> Vec<u16> {
        let ok = self.response(Method::Invite).await;
        assert_eq!(ok.status, 200);
        leg.to = ok.headers.get("To").unwrap().to_string();
        let answer = wisesip_sdp::parse(&ok.body).expect("a session description");
        answer.media.iter().map(|media| media.port).collect()
    }
}

/// Where a stream of the phone's is sent to. Only what comes from the port that the phone named
/// counts: ports are used again, and a call of another test may still send to this one.
///
/// The socket is not the runtime's, which says that nothing is there until it has been told
/// otherwise. A thread of its own reads it all the time: the pictures that come while a test
/// sleeps are more than the receive buffer of Linux holds, which drops the rest.
struct Stream {
    socket: std::net::UdpSocket,
    /// The port that each packet came from, in the order of their arrival.
    senders: std::sync::Mutex<std::sync::mpsc::Receiver<u16>>,
    from: u16,
}

/// Ends the thread that reads a [`Stream`]'s socket.
const END_OF_STREAM: &[u8] = b"end of stream";

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self
            .socket
            .send_to(END_OF_STREAM, ("127.0.0.1", self.port()));
    }
}

impl Stream {
    async fn bind() -> Stream {
        let socket = std::net::UdpSocket::bind(LOOPBACK).unwrap();
        let reader = socket.try_clone().unwrap();
        let (sender, senders) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 2048];
            while let Ok((len, from)) = reader.recv_from(&mut buf) {
                if &buf[..len] == END_OF_STREAM || sender.send(from.port()).is_err() {
                    break;
                }
            }
        });
        Stream {
            socket,
            senders: std::sync::Mutex::new(senders),
            from: 0,
        }
    }

    fn port(&self) -> u16 {
        self.socket.local_addr().unwrap().port()
    }

    /// Send the phone a packet of silence (PCMU).
    fn speak(&self, seq: u16) {
        let mut packet = vec![0x80, 0];
        packet.extend(seq.to_be_bytes());
        packet.extend((u32::from(seq) * 160).to_be_bytes());
        packet.extend(7u32.to_be_bytes());
        packet.extend([0xff; 160]);
        self.socket
            .send_to(&packet, ("127.0.0.1", self.from))
            .unwrap();
    }

    /// How many packets of the phone's have come since the last look.
    fn arrived(&self) -> usize {
        let senders = self.senders.lock().unwrap();
        senders.try_iter().filter(|port| *port == self.from).count()
    }

    /// How many packets of the phone's have come since the last look, with all that was sent
    /// before this was called: what is sent on loopback arrives in order, but not at once, and
    /// this waits for a datagram of its own.
    fn sent_before_now(&self) -> usize {
        let marker = std::net::UdpSocket::bind(LOOPBACK).unwrap();
        let own = marker.local_addr().unwrap().port();
        let to = self.socket.local_addr().unwrap();
        marker.send_to(b"marker", to).unwrap();
        let senders = self.senders.lock().unwrap();
        let deadline = Instant::now() + WAIT;
        let mut count = 0;
        loop {
            let port = senders
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("the marker does not arrive");
            if port == own {
                return count;
            }
            count += usize::from(port == self.from);
        }
    }

    /// Wait until the phone sends.
    async fn runs(&self, what: &str) {
        let deadline = Instant::now() + HEARD;
        while self.arrived() == 0 {
            assert!(Instant::now() < deadline, "no {what} before the hang up");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

/// The call ended, within a second, as `end`.
async fn assert_ends(phone: &mut Side, end: CallEnd) {
    let event = phone
        .within(HEARD, |e| matches!(e, PhoneEvent::Ended { .. }))
        .await
        .unwrap_or_else(|| panic!("the call is still up {HEARD:?} later"));
    assert_eq!(end_of(&event), Some(end), "{event:?}");
}

/// The phone's next request is its BYE, which ends the call it hung up; no other follows.
async fn assert_only_the_bye(far: &mut Far, phone: &mut Side, wire: Wire) {
    let request = far
        .next("request", |m| match m {
            SipMessage::Request(r) => Some(r.clone()),
            SipMessage::Response(_) => None,
        })
        .await;
    assert_eq!(request.method, Method::Bye, "{wire:?}");
    far.respond(&request, 200, "OK");
    assert_ends(phone, CallEnd::LocalHangup).await;
    let rest = far.labels(Duration::from_millis(300)).await;
    assert_eq!(rest, Vec::<String>::new(), "{wire:?}");
}

const WIRES: [Wire; 2] = [Wire::Udp, Wire::Tcp];

impl Wire {
    /// How often a request is sent: again on UDP, as if it had been retransmitted. Over TCP
    /// nothing is, and its server transaction ends with its response (Timer J is zero).
    fn copies(self) -> usize {
        match self {
            Wire::Udp => 2,
            Wire::Tcp => 1,
        }
    }
}

// ---- the caller ----------------------------------------------------------------------------

#[tokio::test]
async fn a_bye_before_the_200_is_answered_and_ends_the_call_and_the_200_gets_its_ack() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, fast_timers()).await;
        phone.phone.dial("1002", false).unwrap();
        let invite = far.ringing().await;
        let (ok, leg) = far.answer(&invite, "callee");
        let bye = far.build(&leg, Method::Bye, 1, "");
        far.send(bye.clone());
        assert_eq!(far.response(Method::Bye).await.status, 200, "{wire:?}");
        assert_ends(&mut phone, CallEnd::RemoteHangup).await;
        // The BYE again gets the same answer.
        if wire == Wire::Udp {
            far.send(bye);
            assert_eq!(far.response(Method::Bye).await.status, 200);
        }

        // The 200 comes late, twice: an ACK each time, and no BYE for a call that is over.
        for _ in 0..2 {
            far.send(ok.clone());
            let ack = far.request(Method::Ack).await;
            assert_eq!(ack.headers.get("To"), Some(leg.from.as_str()));
        }
        let rest = far.labels(Duration::from_millis(300)).await;
        assert!(!rest.contains(&"BYE".to_string()), "{wire:?}: {rest:?}");
    }
}

/// Whether `request` is `earlier` sent again by its transaction, as on UDP when the answer is
/// late: the same branch, CSeq number and method. Nothing is sent again over TCP.
fn repeats(wire: Wire, request: &Request, earlier: &Request) -> bool {
    let same = |name| request.headers.get(name) == earlier.headers.get(name);
    wire == Wire::Udp && same("Via") && same("CSeq")
}

/// The ACKs and BYEs of the phone within `wait`, each with the tag it is for; the BYEs get 200.
/// A BYE that its transaction sends again counts once; a second BYE is one of its own.
async fn acks_and_byes(far: &mut Far, wait: Duration) -> Vec<String> {
    let mut seen = Vec::new();
    let until = tokio::time::Instant::now() + wait;
    while let Ok(Some(message)) = tokio::time::timeout_at(until, far.messages.recv()).await {
        if let SipMessage::Request(r) = message
            && matches!(r.method, Method::Ack | Method::Bye)
        {
            if r.method == Method::Bye {
                far.respond(&r, 200, "OK");
                if far.byes.iter().any(|bye| repeats(far.wire, &r, bye)) {
                    continue;
                }
                far.byes.push(r.clone());
            }
            let to = r.headers.to().unwrap();
            seen.push(format!("{} {}", r.method, to.tag().unwrap()));
        }
    }
    seen
}

#[tokio::test]
async fn a_second_fork_that_answers_after_the_firsts_bye_is_acknowledged_and_hung_up() {
    for wire in WIRES {
        for first in ["fork1", "fork2"] {
            let mut far = far(wire).await;
            let mut phone = side(&far.user, far.addr, wire, fast_timers()).await;
            phone.phone.dial("1002", false).unwrap();
            let invite = far.ringing().await;
            let (ok1, leg1) = far.answer(&invite, "fork1");
            let (ok2, _) = far.answer(&invite, "fork2");
            let bye = far.build(&leg1, Method::Bye, 1, "");
            far.send(bye);
            assert_eq!(far.response(Method::Bye).await.status, 200, "{wire:?}");
            assert_ends(&mut phone, CallEnd::RemoteHangup).await;

            let oks = if first == "fork1" {
                [ok1, ok2]
            } else {
                [ok2, ok1]
            };
            let wait = Duration::from_millis(200);
            let mut seen = Vec::new();
            for ok in &oks {
                far.send(ok.clone());
                seen.extend(acks_and_byes(&mut far, wait).await);
            }
            seen.sort();
            let wanted = ["ACK fork1", "ACK fork2", "BYE fork2"];
            assert_eq!(seen, wanted, "{wire:?}, {first} first");
            // Each again: its own ACK, and no other BYE.
            for ok in oks {
                far.send(ok);
            }
            let mut again = acks_and_byes(&mut far, wait).await;
            again.sort();
            assert_eq!(again, ["ACK fork1", "ACK fork2"], "{wire:?}, {first} first");
        }
    }
}

/// The far ends repeat a 200 for 64*T1 (1.28 s here) from when it was sent, which may be long
/// after the call was given up.
#[tokio::test]
async fn a_second_fork_is_hung_up_though_it_answers_long_after_the_call_was_given_up() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, timeout_timers()).await;
        phone.phone.dial("1002", false).unwrap();
        let invite = far.ringing().await;
        let (ok1, leg1) = far.answer(&invite, "fork1");
        let (ok2, _) = far.answer(&invite, "fork2");
        let bye = far.build(&leg1, Method::Bye, 1, "");
        far.send(bye);
        assert_ends(&mut phone, CallEnd::RemoteHangup).await;
        tokio::time::sleep(Duration::from_millis(900)).await;
        far.send(ok1);
        let seen = acks_and_byes(&mut far, Duration::from_millis(700)).await;
        assert_eq!(seen, ["ACK fork1"], "{wire:?}");
        // 1.6 s after the end, 0.7 s after the first 200.
        far.send(ok2);
        let seen = acks_and_byes(&mut far, Duration::from_millis(300)).await;
        assert_eq!(seen, ["ACK fork2", "BYE fork2"], "{wire:?}");
    }
}

#[tokio::test]
async fn a_bye_whose_200_never_comes_cancels_the_invite() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, fast_timers()).await;
        phone.phone.dial("1002", false).unwrap();
        let invite = far.ringing().await;
        let (_, leg) = far.answer(&invite, "callee");
        let bye = far.build(&leg, Method::Bye, 1, "");
        far.send(bye);
        assert_ends(&mut phone, CallEnd::RemoteHangup).await;
        let cancel = far.request(Method::Cancel).await;
        assert_eq!(cancel.headers.call_id(), invite.headers.call_id());
    }
}

#[tokio::test]
async fn a_bye_for_another_call_or_without_our_tag_does_not_end_the_call_being_made() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, fast_timers()).await;
        phone.phone.dial("1002", false).unwrap();
        let invite = far.ringing().await;
        let (ok, leg) = far.answer(&invite, "callee");
        let other_call = Leg {
            call_id: "other".to_string(),
            ..leg.clone()
        };
        let other_tag = Leg {
            to: "<sip:1001@127.0.0.1>;tag=other".to_string(),
            ..leg.clone()
        };
        for stray in [other_call, other_tag] {
            let bye = far.build(&stray, Method::Bye, 1, "");
            far.send(bye);
            assert_eq!(far.response(Method::Bye).await.status, 481, "{wire:?}");
        }
        far.send(ok);
        far.request(Method::Ack).await;
        phone
            .until(|e| matches!(e, PhoneEvent::Answered { .. }))
            .await;
    }
}

/// On one thread the driver queues the 200 and what comes right behind it before the call sees
/// either: which of the two queues it looks at first was chance, so this makes many calls.
#[tokio::test]
async fn what_comes_right_behind_the_200_is_handled_after_it() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, fast_timers()).await;
        for n in 0..60 {
            phone.phone.dial("1002", false).unwrap();
            let invite = far.ringing().await;
            let (ok, leg) = far.answer(&invite, "callee");
            // A re-INVITE is taken as one in a call that is up, then the BYE ends it.
            let reinvite = far.build(&leg, Method::Invite, 1, SDP);
            far.send_together(&[ok, reinvite]);
            far.request(Method::Ack).await;
            assert_eq!(
                far.response(Method::Invite).await.status,
                200,
                "{wire:?}, call {n}: the re-INVITE"
            );
            let ack = far.build(&leg, Method::Ack, 1, "");
            let bye = far.build(&leg, Method::Bye, 2, "");
            far.send_together(&[ack, bye]);
            assert_eq!(far.response(Method::Bye).await.status, 200, "{wire:?}");
            assert_ends(&mut phone, CallEnd::RemoteHangup).await;
        }
    }
}

#[tokio::test]
async fn a_bye_right_behind_the_200_ends_a_call_that_was_answered() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, fast_timers()).await;
        for n in 0..60 {
            phone.phone.dial("1002", false).unwrap();
            let invite = far.ringing().await;
            let (ok, leg) = far.answer(&invite, "callee");
            let bye = far.build(&leg, Method::Bye, 1, "");
            // On UDP each comes twice, as if it had been retransmitted.
            match wire {
                Wire::Udp => far.send_together(&[ok.clone(), bye.clone(), ok, bye]),
                Wire::Tcp => far.send_together(&[ok, bye]),
            }
            assert_eq!(
                far.response(Method::Bye).await.status,
                200,
                "{wire:?}, call {n}"
            );
            let event = phone
                .within(HEARD, |e| {
                    matches!(e, PhoneEvent::Answered { .. } | PhoneEvent::Ended { .. })
                })
                .await;
            assert!(
                matches!(event, Some(PhoneEvent::Answered { .. })),
                "{wire:?}, call {n}: {event:?}"
            );
            assert_ends(&mut phone, CallEnd::RemoteHangup).await;
        }
    }
}

#[tokio::test]
async fn a_bye_after_the_callers_ack_ends_the_call_once_though_it_comes_twice() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, fast_timers()).await;
        phone.phone.dial("1002", false).unwrap();
        let invite = far.ringing().await;
        let (ok, leg) = far.answer(&invite, "callee");
        far.send(ok.clone());
        far.request(Method::Ack).await;
        // Our ACK was lost: the 200 again, then the BYE, twice.
        far.send(ok);
        far.request(Method::Ack).await;
        let bye = far.build(&leg, Method::Bye, 1, "");
        for _ in 0..wire.copies() {
            far.send(bye.clone());
            assert_eq!(far.response(Method::Bye).await.status, 200, "{wire:?}");
        }
        assert_ends(&mut phone, CallEnd::RemoteHangup).await;
    }
}

// ---- the callee ----------------------------------------------------------------------------

#[tokio::test]
async fn a_callee_that_hangs_up_before_the_ack_sends_its_bye_when_the_ack_comes() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
        phone.phone.answer(call, false).unwrap();
        phone.phone.hang_up(call).unwrap();
        far.answered(&mut leg).await;
        // RFC 3261 section 15: no BYE from the called side before the ACK.
        let early = far.labels(Duration::from_millis(200)).await;
        assert_eq!(early, Vec::<String>::new(), "{wire:?}");
        // The end is told once the far end knows of it, so that a call back does not find it busy.
        let told = phone
            .within(Duration::from_millis(50), |e| end_of(e).is_some())
            .await;
        assert_eq!(told, None, "{wire:?}");
        let ack = far.build(&leg, Method::Ack, 1, "");
        far.send(ack);
        let bye = far.request(Method::Bye).await;
        assert_eq!(bye.headers.get("From"), Some(leg.to.as_str()));
        far.respond(&bye, 200, "OK");
        assert_ends(&mut phone, CallEnd::LocalHangup).await;
    }
}

#[tokio::test]
async fn nothing_is_sent_after_the_hang_up_while_the_bye_waits_for_the_ack() {
    let mut sound = Stream::bind().await;
    let mut far = far(Wire::Udp).await;
    let mut phone = side(&far.user, far.addr, Wire::Udp, Timers::default()).await;
    let sdp = SDP.replace("30000", &sound.port().to_string());
    let (mut leg, _, call) = far.invite_with(&mut phone, "c1", &sdp, "").await;
    phone.phone.answer(call, false).unwrap();
    sound.from = far.answered(&mut leg).await[0];
    // Control: the phone sends audio.
    sound.runs("sound").await;
    phone.phone.hang_up(call).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    sound.sent_before_now();
    // No ACK has come, so the call is not told as over yet: 15 packets' time.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(sound.sent_before_now(), 0, "audio after the hang up");
}

#[tokio::test]
async fn the_200_is_repeated_after_the_hang_up_until_a_lost_ack_comes_again() {
    let mut far = far(Wire::Udp).await;
    // A BYE that is answered later than T1 would come again.
    let timers = Timers {
        t1: Duration::from_millis(100),
        ..fast_timers()
    };
    let mut phone = side(&far.user, far.addr, Wire::Udp, timers).await;
    let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
    phone.phone.answer(call, false).unwrap();
    phone.phone.hang_up(call).unwrap();
    far.answered(&mut leg).await;
    // The first ACK was lost: two more copies of the 200, and only then the ACK, twice.
    for _ in 0..2 {
        far.answered(&mut leg).await;
    }
    for _ in 0..2 {
        let ack = far.build(&leg, Method::Ack, 1, "");
        far.send(ack);
    }
    let bye = far.request(Method::Bye).await;
    far.respond(&bye, 200, "OK");
    assert_ends(&mut phone, CallEnd::LocalHangup).await;
    let rest = far
        .labels_besides(Some(&bye), Duration::from_millis(300))
        .await;
    assert_eq!(rest, Vec::<String>::new());
}

#[tokio::test]
async fn a_hang_up_that_never_gets_its_ack_still_sends_the_bye_in_the_end() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, timeout_timers()).await;
        let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
        phone.phone.answer(call, false).unwrap();
        phone.phone.hang_up(call).unwrap();
        far.answered(&mut leg).await;
        // 64*T1 is 1.28 s.
        assert!(
            !far.labels(HEARD).await.contains(&"BYE".to_string()),
            "{wire:?}: a BYE before the ACK"
        );
        let bye = far.request(Method::Bye).await;
        far.respond(&bye, 200, "OK");
        assert_ends(&mut phone, CallEnd::LocalHangup).await;
    }
}

#[tokio::test]
async fn a_call_that_falls_silent_before_its_ack_sends_its_bye_when_the_ack_comes() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side_with_media_timeout(
            &far.user,
            far.addr,
            wire,
            Timers::default(),
            Duration::from_millis(300),
        )
        .await;
        let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
        phone.phone.answer(call, false).unwrap();
        far.answered(&mut leg).await;
        let early = far.labels(Duration::from_millis(700)).await;
        assert!(!early.contains(&"BYE".to_string()), "{wire:?}: {early:?}");
        let ack = far.build(&leg, Method::Ack, 1, "");
        far.send(ack);
        let bye = far.request(Method::Bye).await;
        far.respond(&bye, 200, "OK");
        assert_ends(&mut phone, CallEnd::MediaTimeout).await;
    }
}

/// The phone does not wait for the ACK for ever, and by then another loop may be listening: the
/// ACK of the call that was hung up must still find it.
#[tokio::test]
async fn an_ack_that_comes_while_the_phone_makes_its_next_call_still_brings_the_bye() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (mut leg, invite, call) = far.invite(&mut phone, "c1").await;
        phone.phone.answer(call, false).unwrap();
        phone.phone.hang_up(call).unwrap();
        far.answered(&mut leg).await;
        phone.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
        // The same INVITE again is no new call.
        far.send(invite);
        far.answered(&mut leg).await;

        phone.phone.dial("1002", false).unwrap();
        let next = far.ringing().await;
        assert_ne!(next.headers.call_id(), Some("c1"));
        let ack = far.build(&leg, Method::Ack, 1, "");
        far.send(ack);
        let bye = far.request(Method::Bye).await;
        assert_eq!(bye.headers.call_id(), Some("c1"), "{wire:?}");
        far.respond(&bye, 200, "OK");
        // The next call goes on.
        let (ok, _) = far.answer(&next, "callee");
        far.send(ok);
        phone
            .until(|e| matches!(e, PhoneEvent::Answered { .. }))
            .await;
    }
}

#[tokio::test]
async fn a_phone_stopped_right_after_its_answer_sends_the_bye_when_the_ack_comes() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
        phone.phone.answer(call, false).unwrap();
        phone.phone.stop();
        far.answered(&mut leg).await;
        let ack = far.build(&leg, Method::Ack, 1, "");
        far.send(ack);
        let bye = far.request(Method::Bye).await;
        far.respond(&bye, 200, "OK");
        assert_ends(&mut phone, CallEnd::PhoneStopped).await;
        phone.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    }
}

#[tokio::test]
async fn a_hold_that_waits_for_the_ack_is_dropped_by_the_hang_up() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
        phone.phone.answer(call, false).unwrap();
        phone
            .until(|e| matches!(e, PhoneEvent::Answered { .. }))
            .await;
        far.answered(&mut leg).await;
        phone.phone.hold(call).unwrap();
        // It is tried, and waits: no re-INVITE goes out before the ACK.
        let early = far.labels(Duration::from_millis(150)).await;
        assert_eq!(early, Vec::<String>::new(), "{wire:?}");
        phone.phone.hang_up(call).unwrap();
        let ack = far.build(&leg, Method::Ack, 1, "");
        far.send(ack);
        assert_only_the_bye(&mut far, &mut phone, wire).await;
    }
}

/// A session of 1 s that the phone refreshes, so the refresh is due after half a second.
const REFRESHED: &str = "Supported: timer\r\nSession-Expires: 1;refresher=uas\r\n";

async fn refreshing_side(far: &Far, wire: Wire) -> Side {
    let setup = Setup {
        session_expires: Some(SessionTimerConfig {
            interval: 1,
            min_se: 1,
        }),
        ..Setup::default()
    };
    side_with(&far.user, far.addr, wire, Timers::default(), setup).await
}

#[tokio::test]
async fn a_refresh_that_falls_due_while_the_hang_up_waits_for_the_ack_is_not_sent() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = refreshing_side(&far, wire).await;
        let (mut leg, _, call) = far.invite_with(&mut phone, "c1", SDP, REFRESHED).await;
        phone.phone.answer(call, false).unwrap();
        phone.phone.hang_up(call).unwrap();
        far.answered(&mut leg).await;
        let early = far.labels(Duration::from_millis(800)).await;
        assert!(
            early.iter().all(|label| label == "200/INVITE"),
            "{wire:?}: {early:?}"
        );
        let ack = far.build(&leg, Method::Ack, 1, "");
        far.send(ack);
        assert_only_the_bye(&mut far, &mut phone, wire).await;
    }
}

#[tokio::test]
async fn a_hang_up_while_a_refresh_is_unanswered_sends_its_bye_at_once() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = refreshing_side(&far, wire).await;
        let (mut leg, _, call) = far.invite_with(&mut phone, "c1", SDP, REFRESHED).await;
        phone.phone.answer(call, false).unwrap();
        far.answered(&mut leg).await;
        let ack = far.build(&leg, Method::Ack, 1, "");
        far.send(ack);
        let refresh = far.request(Method::Invite).await;
        assert_eq!(refresh.headers.call_id(), Some("c1"));
        far.respond(&refresh, 100, "Trying");
        phone.phone.hang_up(call).unwrap();
        let bye = far.request(Method::Bye).await;
        far.respond(&bye, 200, "OK");
        far.respond(&refresh, 487, "Request Terminated");
        assert_ends(&mut phone, CallEnd::LocalHangup).await;
        // The ACK of the 487, and nothing more.
        let rest = far.labels(Duration::from_millis(300)).await;
        assert_eq!(rest, ["ACK"], "{wire:?}");
    }
}

/// What a Bridge asked of the call before its ACK came.
#[derive(Clone, Copy, Debug)]
enum Routed {
    Nothing,
    Hold,
    /// A hold, and the resume that replaces it.
    HoldAndFocus,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bridged_call_hung_up_before_its_ack_sends_no_sound_or_picture_and_no_reinvite() {
    for routed in [Routed::Nothing, Routed::Hold, Routed::HoldAndFocus] {
        let mut sound = Stream::bind().await;
        let mut pictures = Stream::bind().await;
        let sdp = format!(
            "{}m=video {} RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\n\
             a=fmtp:96 profile-level-id=42e01f;packetization-mode=1\r\n",
            SDP.replace("30000", &sound.port().to_string()),
            pictures.port()
        );
        let bridge = Bridge::new(Arc::new(|_| {}));
        let _clock = bridge.start_clock();
        let leg_of_bridge = bridge.add_leg();
        let mut far = far(Wire::Udp).await;
        let setup = Setup {
            media: PhoneMedia {
                audio_feed: leg_of_bridge.feed.clone(),
                audio_tap: Some(leg_of_bridge.tap.clone()),
                video_feed: VideoFeed::new(),
                video_tap: None,
            },
            ..Setup::default()
        };
        let Side { phone, events } =
            side_with(&far.user, far.addr, Wire::Udp, Timers::default(), setup).await;
        phone.set_inputs(AudioInput::Feed, VideoInput::Synthetic);
        let id = leg_of_bridge.id;
        bridge.attach(id, phone.clone());
        let events = forward_events(bridge.clone(), id, events).await;
        let mut phone = Side { phone, events };

        let (mut leg, _, call) = far.invite_with(&mut phone, "c1", &sdp, "").await;
        phone.phone.answer(call, true).unwrap();
        let ports = far.answered(&mut leg).await;
        (sound.from, pictures.from) = (ports[0], ports[1]);
        phone
            .until(|e| matches!(e, PhoneEvent::Answered { .. }))
            .await;
        assert_eq!(bridge.mode(id), Some(LegMode::Private));
        // Control: both streams run.
        sound.runs("sound").await;
        pictures.runs("picture").await;
        match routed {
            Routed::Nothing => {}
            Routed::Hold => drop(bridge.hold(id).unwrap()),
            Routed::HoldAndFocus => {
                bridge.hold(id).unwrap();
                bridge.focus(id).unwrap();
            }
        }
        phone.phone.hang_up(call).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        sound.sent_before_now();
        pictures.sent_before_now();
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(
            sound.sent_before_now(),
            0,
            "{routed:?}: sound after the hang up"
        );
        assert_eq!(
            pictures.sent_before_now(),
            0,
            "{routed:?}: a picture after the hang up"
        );
        let early = far.labels(Duration::from_millis(1)).await;
        assert!(
            early.iter().all(|label| label == "200/INVITE"),
            "{routed:?}: {early:?}"
        );
        let ack = far.build(&leg, Method::Ack, 1, "");
        far.send(ack);
        assert_only_the_bye(&mut far, &mut phone, Wire::Udp).await;
        assert_eq!(bridge.mode(id), Some(LegMode::Idle), "{routed:?}");
    }
}

/// The end has been told, so nothing but the stop is left to wait for the ACK.
#[tokio::test]
async fn a_stop_waits_for_the_bye_of_a_call_that_was_hung_up_before_its_ack() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
        phone.phone.answer(call, false).unwrap();
        phone.phone.hang_up(call).unwrap();
        far.answered(&mut leg).await;
        phone.until(|e| end_of(e).is_some()).await;
        phone.phone.stop();
        let stopped = phone
            .within(Duration::from_millis(300), |e| {
                matches!(e, PhoneEvent::Stopped)
            })
            .await;
        assert_eq!(stopped, None, "{wire:?}: stopped before the BYE");
        let ack = far.build(&leg, Method::Ack, 1, "");
        far.send(ack);
        let bye = far.request(Method::Bye).await;
        far.respond(&bye, 200, "OK");
        phone
            .within(HEARD, |e| matches!(e, PhoneEvent::Stopped))
            .await
            .unwrap_or_else(|| panic!("{wire:?}: not stopped after the BYE"));
    }
}

/// With no ACK a stop takes 2 s, whether it ends the call itself or comes after its end, or
/// halfway through the wait of a hang-up; and no BYE goes out before the ACK.
#[tokio::test]
async fn a_stop_waits_no_longer_than_2_s_for_an_ack_that_does_not_come() {
    for wire in WIRES {
        for hung_up_before in [None, Some(1000), Some(2500)] {
            let mut far = far(wire).await;
            let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
            let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
            phone.phone.answer(call, false).unwrap();
            far.answered(&mut leg).await;
            if let Some(ms) = hung_up_before {
                phone.phone.hang_up(call).unwrap();
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            let start = Instant::now();
            phone.phone.stop();
            phone.until(|e| matches!(e, PhoneEvent::Stopped)).await;
            let took = start.elapsed();
            assert!(
                took < Duration::from_millis(2600),
                "{wire:?}, {hung_up_before:?}: {took:?}"
            );
            let sent = far.labels(Duration::from_millis(1)).await;
            assert!(!sent.contains(&"BYE".to_string()), "{wire:?}: {sent:?}");
        }
    }
}

#[tokio::test]
async fn a_connection_lost_while_the_bye_waits_for_the_ack_ends_the_call_and_every_task() {
    let mut far = far(Wire::Tcp).await;
    let mut phone = side(&far.user, far.addr, Wire::Tcp, Timers::default()).await;
    let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
    phone.phone.answer(call, false).unwrap();
    phone.phone.hang_up(call).unwrap();
    far.answered(&mut leg).await;
    far.close();
    // Neither the 2 s of a hang-up without an ACK nor the 32 s until it is given up.
    assert_ends(&mut phone, CallEnd::LocalHangup).await;
    phone
        .within(HEARD, |e| matches!(e, PhoneEvent::Stopped))
        .await
        .expect("a phone without a connection stops");
    drop(phone);
    let tasks = || {
        tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
    };
    let deadline = Instant::now() + HEARD;
    while tasks() > 0 {
        assert!(Instant::now() < deadline, "{} tasks are left", tasks());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A request of a call that is over, close to the next INVITE: wherever the loop is, somebody
/// answers it. When it comes is varied, so this makes many calls.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_late_request_of_a_finished_call_is_answered_though_the_next_call_rings() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (mut leg, _, mut call) = far.invite(&mut phone, "c0").await;
        for n in 1..=150 {
            phone.phone.answer(call, false).unwrap();
            far.answered(&mut leg).await;
            let ack = far.build(&leg, Method::Ack, 1, "");
            let bye = far.build(&leg, Method::Bye, 2, "");
            far.send_together(&[ack, bye]);
            assert_eq!(far.response(Method::Bye).await.status, 200, "{wire:?}");
            assert_ends(&mut phone, CallEnd::RemoteHangup).await;
            let next = Leg {
                to: "<sip:1001@127.0.0.1>".to_string(),
                call_id: format!("c{n}"),
                ..leg.clone()
            };
            let invite = far.build(&next, Method::Invite, 1, SDP);
            let late = far.build(&leg, Method::Bye, 3, "");
            far.send(invite);
            let until = Instant::now() + Duration::from_micros(n % 50 * 20);
            while Instant::now() < until {
                std::hint::spin_loop();
            }
            far.send(late);
            assert_eq!(
                far.response(Method::Bye).await.status,
                481,
                "{wire:?}, call {n}"
            );
            (leg, call) = (next, phone.incoming().await.0);
        }
    }
}

#[tokio::test]
async fn a_callers_bye_that_crosses_the_late_bye_is_answered() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
        phone.phone.answer(call, false).unwrap();
        phone.phone.hang_up(call).unwrap();
        far.answered(&mut leg).await;
        let ack = far.build(&leg, Method::Ack, 1, "");
        far.send(ack);
        let ours = far.request(Method::Bye).await;
        let theirs = far.build(&leg, Method::Bye, 2, "");
        far.send(theirs);
        // Which final status it gets is not what this is about; `response` fails without one.
        far.response(Method::Bye).await;
        far.respond(&ours, 200, "OK");
        assert_ends(&mut phone, CallEnd::LocalHangup).await;
    }
}

/// Both hang up: the caller's BYE, or its CANCEL that crossed the 200, comes instead of the ACK.
#[tokio::test]
async fn a_callers_cancel_and_bye_that_cross_the_callees_hang_up_are_answered_and_end_it() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
        phone.phone.answer(call, false).unwrap();
        phone.phone.hang_up(call).unwrap();
        far.answered(&mut leg).await;
        let untagged = Leg {
            to: "<sip:1001@127.0.0.1>".to_string(),
            ..leg.clone()
        };
        let branch = far.invite_branch.clone();
        let cancel = far.build_on(&untagged, Method::Cancel, 1, "", &branch);
        far.send(cancel);
        assert_eq!(far.response(Method::Cancel).await.status, 200, "{wire:?}");
        let bye = far.build(&leg, Method::Bye, 2, "");
        for _ in 0..wire.copies() {
            far.send(bye.clone());
            assert_eq!(far.response(Method::Bye).await.status, 200, "{wire:?}");
        }
        assert_ends(&mut phone, CallEnd::LocalHangup).await;
        let rest = far.labels(Duration::from_millis(700)).await;
        assert_eq!(rest, Vec::<String>::new(), "{wire:?}");
    }
}

#[tokio::test]
async fn a_callers_bye_before_with_and_after_its_ack_ends_the_callees_call() {
    #[derive(Debug)]
    enum Order {
        ByeOnly,
        ByeThenAck,
        AckThenBye,
    }
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        for order in [Order::ByeOnly, Order::ByeThenAck, Order::AckThenBye] {
            let (mut leg, _, call) = far.invite(&mut phone, &format!("{order:?}")).await;
            phone.phone.answer(call, false).unwrap();
            far.answered(&mut leg).await;
            let ack = far.build(&leg, Method::Ack, 1, "");
            let bye = far.build(&leg, Method::Bye, 2, "");
            match order {
                Order::ByeOnly => far.send(bye.clone()),
                Order::ByeThenAck => far.send_together(&[bye.clone(), ack]),
                Order::AckThenBye => far.send_together(&[ack, bye.clone()]),
            }
            assert_eq!(
                far.response(Method::Bye).await.status,
                200,
                "{wire:?}, {order:?}"
            );
            assert_ends(&mut phone, CallEnd::RemoteHangup).await;
            if wire == Wire::Udp {
                far.send(bye);
                assert_eq!(far.response(Method::Bye).await.status, 200, "{order:?}");
            }
        }
    }
}

/// A caller that hangs up and calls again at once: the new call comes after the old one's end.
#[tokio::test]
async fn a_new_invite_right_behind_the_callers_bye_rings() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (mut leg, _, mut call) = far.invite(&mut phone, "c0").await;
        for n in 1..=60 {
            phone.phone.answer(call, false).unwrap();
            far.answered(&mut leg).await;
            let ack = far.build(&leg, Method::Ack, 1, "");
            let bye = far.build(&leg, Method::Bye, 2, "");
            let next = Leg {
                to: "<sip:1001@127.0.0.1>".to_string(),
                call_id: format!("c{n}"),
                ..leg
            };
            let invite = far.build(&next, Method::Invite, 1, SDP);
            far.send_together(&[ack, bye, invite]);
            assert_eq!(far.response(Method::Bye).await.status, 200, "{wire:?}");
            assert_ends(&mut phone, CallEnd::RemoteHangup).await;
            let rings = phone
                .within(HEARD, |e| matches!(e, PhoneEvent::Incoming { .. }))
                .await;
            let Some(PhoneEvent::Incoming { call: rung, .. }) = rings else {
                panic!("{wire:?}: call {n} did not ring");
            };
            (leg, call) = (next, rung);
        }
    }
}

// ---- the ACK of a re-INVITE that is lost ------------------------------------------------------

/// Which side of the call the phone that holds and resumes is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Role {
    Caller,
    Callee,
}

const ROLES: [Role; 2] = [Role::Caller, Role::Callee];

fn seq(request: &Request) -> u32 {
    request.headers.cseq().unwrap().seq
}

/// T1 is 100 ms: the 200 is repeated after that, and given up (with the call) after 6.4 s.
fn lost_ack_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(100),
        t2: Duration::from_millis(400),
        t4: Duration::from_millis(400),
    }
}

/// The ACK of a resume is lost, and the app holds again before the far end has repeated its 200.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_outlives_a_lost_ack_of_a_resume_and_can_be_held_again() {
    let runs = ROLES.map(|role| {
        tokio::spawn(async move {
            let proxy = proxy(Wire::Udp).await;
            let timers = lost_ack_timers();
            let [a_user, b_user] = ["1001", "1002"].map(unique);
            let mut a = side(&a_user, proxy.addr, Wire::Udp, timers).await;
            let mut b = side(&b_user, proxy.addr, Wire::Udp, timers).await;
            let a_call = a.phone.dial(&b_user, false).unwrap();
            let (b_call, _) = b.incoming().await;
            b.phone.answer(b_call, false).unwrap();
            for side in [&mut a, &mut b] {
                side.until(|e| matches!(e, PhoneEvent::Answered { .. }))
                    .await;
            }
            let (mut near, mut far, call, user) = match role {
                Role::Caller => (a, b, a_call, a_user),
                Role::Callee => (b, a, b_call, b_user),
            };
            // The ACK of the first INVITE may still be on its way to the callee.
            tokio::time::sleep(Duration::from_millis(200)).await;
            near.phone.hold(call).unwrap();
            near.until(|e| matches!(e, PhoneEvent::Held { .. })).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            *proxy.lost.lock().unwrap() = Some(LostAck {
                user,
                cseq: None,
                times: 0,
                over: false,
            });
            near.phone.resume(call).unwrap();
            near.until(|e| matches!(e, PhoneEvent::Resumed { .. }))
                .await;
            let given_up = tokio::time::Instant::now() + timers.t1 * 64 + HEARD;
            near.phone.hold(call).unwrap();
            let (mut held, mut refused) = (false, 0);
            loop {
                let event = tokio::select! {
                    event = near.events.recv() => event.expect("the phone runs"),
                    event = far.events.recv() => event.expect("the phone runs"),
                    () = tokio::time::sleep_until(given_up) => break,
                };
                match event {
                    PhoneEvent::Held { .. } => held = true,
                    PhoneEvent::HoldFailed { .. } => {
                        refused += 1;
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        let _ = near.phone.hold(call);
                    }
                    PhoneEvent::Ended { end, .. } => {
                        panic!("{role:?}: ended as {end:?} after {refused} refused holds")
                    }
                    _ => {}
                }
            }
            assert!(held, "{role:?}: not held; {refused} holds were refused");
            let lost = proxy.lost.lock().unwrap().take().unwrap();
            assert!(lost.times > 0 && lost.over, "{role:?}: no ACK was lost");
        })
    });
    for run in runs {
        run.await.unwrap();
    }
}

/// What a scripted call needs: the far end, the phone, and the phone's call.
struct Up {
    far: Far,
    phone: Side,
    call: CallId,
    bridge: Option<(Bridge, wisesip_core::LegId)>,
}

/// A call that is up between the phone, in `role`, and a scripted far end; on a Bridge when
/// `bridged`. With `refreshed` the phone refreshes a session of 2 s, so after each second.
async fn up(role: Role, bridged: bool, refreshed: bool) -> Up {
    let mut far = far(Wire::Udp).await;
    let mut setup = Setup {
        session_expires: refreshed.then_some(SessionTimerConfig {
            interval: 2,
            min_se: 1,
        }),
        ..Setup::default()
    };
    let bridge = bridged.then(|| {
        let bridge = Bridge::new(Arc::new(|_| {}));
        let leg = bridge.add_leg();
        setup.media.audio_feed = leg.feed.clone();
        setup.media.audio_tap = Some(leg.tap.clone());
        (bridge, leg.id)
    });
    let mut phone = side_with(&far.user, far.addr, Wire::Udp, Timers::default(), setup).await;
    if let Some((bridge, id)) = &bridge {
        bridge.attach(*id, phone.phone.clone());
        phone.events = forward_events(bridge.clone(), *id, phone.events).await;
    }
    let call = match role {
        Role::Caller => {
            let call = phone.phone.dial("1002", false).unwrap();
            let invite = far.ringing().await;
            let (ok, _) = far.answer(&invite, "callee");
            let ok = String::from_utf8(ok).unwrap();
            let timer = "Require: timer\r\nSession-Expires: 2;refresher=uac\r\nContact";
            let ok = match refreshed {
                true => ok.replacen("Contact", timer, 1),
                false => ok,
            };
            far.send(ok.into_bytes());
            far.acked(seq(&invite)).await;
            call
        }
        Role::Callee => {
            let timer = "Supported: timer\r\nSession-Expires: 2;refresher=uas\r\n";
            let headers = if refreshed { timer } else { "" };
            let (mut leg, _, call) = far.invite_with(&mut phone, "c1", SDP, headers).await;
            phone.phone.answer(call, false).unwrap();
            far.answered(&mut leg).await;
            let ack = far.build(&leg, Method::Ack, 1, "");
            far.send(ack);
            call
        }
    };
    phone
        .until(|e| matches!(e, PhoneEvent::Answered { .. }))
        .await;
    Up {
        far,
        phone,
        call,
        bridge,
    }
}

impl Up {
    /// The phone's next re-INVITE, accepted and acknowledged; returns the 200.
    async fn taken(&mut self) -> (u32, Response) {
        let request = self.far.request(Method::Invite).await;
        let ok = self.far.accept(&request);
        self.far.say(&ok);
        self.far.acked(seq(&request)).await;
        (seq(&request), ok)
    }

    /// Each 200 comes again, twice: each time it gets the ACK of its own INVITE.
    async fn repeated(&mut self, oks: &[&(u32, Response)]) {
        for (cseq, ok) in oks.iter().chain(oks) {
            self.far.say(ok);
            self.far.acked(*cseq).await;
        }
    }

    /// Nothing more comes, and the call is up.
    async fn quiet(mut self, what: &str) {
        let rest = self.far.labels(Duration::from_millis(200)).await;
        assert_eq!(rest, Vec::<String>::new(), "{what}");
        assert_eq!(self.phone.phone.current_call(), Some(self.call), "{what}");
    }
}

#[tokio::test]
async fn every_200_to_a_reinvite_gets_its_own_ack_again_whatever_came_after_it() {
    for role in ROLES {
        let mut up = up(role, false, false).await;
        up.phone.phone.hold(up.call).unwrap();
        let hold = up.taken().await;
        up.phone
            .until(|e| matches!(e, PhoneEvent::Held { .. }))
            .await;
        up.phone.phone.resume(up.call).unwrap();
        let resume = up.taken().await;
        assert!(resume.0 > hold.0);
        up.phone
            .until(|e| matches!(e, PhoneEvent::Resumed { .. }))
            .await;
        // With nothing behind them, behind one that is unanswered, and after it was refused.
        up.repeated(&[&hold, &resume]).await;
        up.phone.phone.hold(up.call).unwrap();
        let refused = up.far.request(Method::Invite).await;
        up.repeated(&[&hold, &resume]).await;
        up.far.respond(&refused, 500, "Server Internal Error");
        up.phone
            .until(|e| matches!(e, PhoneEvent::HoldFailed { .. }))
            .await;
        up.far.request(Method::Ack).await;
        up.repeated(&[&hold, &resume]).await;
        // And after the 200 of a newer one.
        up.phone.phone.hold(up.call).unwrap();
        let again = up.taken().await;
        up.phone
            .until(|e| matches!(e, PhoneEvent::Held { .. }))
            .await;
        up.repeated(&[&hold, &resume, &again]).await;
        up.quiet(&format!("{role:?}")).await;
    }
}

#[tokio::test]
async fn a_200_that_is_not_a_repeat_of_one_we_acknowledged_gets_no_ack() {
    for role in ROLES {
        let mut up = up(role, false, false).await;
        up.phone.phone.hold(up.call).unwrap();
        let hold = up.taken().await;
        up.phone
            .until(|e| matches!(e, PhoneEvent::Held { .. }))
            .await;
        up.phone.phone.resume(up.call).unwrap();
        let refused = up.far.request(Method::Invite).await;
        up.far.respond(&refused, 500, "Server Internal Error");
        up.phone
            .until(|e| matches!(e, PhoneEvent::HoldFailed { .. }))
            .await;
        up.far.request(Method::Ack).await;
        // A 200 after the refusal, and one on the hold's branch with another CSeq number.
        let late = up.far.accept(&refused);
        up.far.say(&late);
        let mut other = hold.1.clone();
        let mut headers = Headers::new();
        for (name, value) in other.headers.iter() {
            let number = format!("{} INVITE", hold.0 + 7);
            headers.push(name, if name == "CSeq" { &number } else { value });
        }
        other.headers = headers;
        up.far.say(&other);
        let rest = up.far.labels(Duration::from_millis(200)).await;
        assert_eq!(rest, Vec::<String>::new(), "{role:?}");
        up.repeated(&[&hold]).await;
        up.quiet(&format!("{role:?}")).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_200_of_a_refresh_gets_its_ack_again_after_the_hold_that_waited_for_it() {
    for role in ROLES {
        let mut up = up(role, true, true).await;
        let (bridge, leg) = up.bridge.clone().unwrap();
        tokio::time::sleep(Duration::from_millis(700)).await;
        let refresh = up.far.request(Method::Invite).await;
        bridge.hold(leg).unwrap();
        let early = up.far.labels(Duration::from_millis(100)).await;
        assert_eq!(early, Vec::<String>::new(), "{role:?}: the hold waits");
        let ok = (seq(&refresh), up.far.accept(&refresh));
        up.far.say(&ok.1);
        up.far.acked(ok.0).await;
        // The hold is out, and the ACK of the refresh was lost.
        let hold = up.far.request(Method::Invite).await;
        assert_eq!(seq(&hold), ok.0 + 1, "{role:?}");
        up.repeated(&[&ok]).await;
        let held = (seq(&hold), up.far.accept(&hold));
        up.far.say(&held.1);
        up.far.acked(held.0).await;
        up.phone
            .until(|e| matches!(e, PhoneEvent::Held { .. }))
            .await;
        up.repeated(&[&ok, &held]).await;
        assert_eq!(up.phone.phone.current_call(), Some(up.call), "{role:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_200_of_a_hold_gets_its_ack_again_after_the_resume_that_replaced_it() {
    for role in ROLES {
        let mut up = up(role, true, false).await;
        let (bridge, leg) = up.bridge.clone().unwrap();
        bridge.hold(leg).unwrap();
        let hold = up.far.request(Method::Invite).await;
        // The latest command wins once the hold has been answered.
        bridge.focus(leg).unwrap();
        let held = (seq(&hold), up.far.accept(&hold));
        up.far.say(&held.1);
        up.far.acked(held.0).await;
        let resume = up.far.request(Method::Invite).await;
        assert_eq!(seq(&resume), held.0 + 1, "{role:?}");
        up.repeated(&[&held]).await;
        let resumed = (seq(&resume), up.far.accept(&resume));
        up.far.say(&resumed.1);
        up.far.acked(resumed.0).await;
        up.phone
            .until(|e| matches!(e, PhoneEvent::Resumed { .. }))
            .await;
        up.repeated(&[&held, &resumed]).await;
        up.quiet(&format!("{role:?}")).await;
    }
}

// ---- a request while a call is wound down ---------------------------------------------------

impl Far {
    /// Our side of a new call to the phone.
    fn caller(&self, call_id: &str) -> Leg {
        Leg {
            from: "<sip:1002@127.0.0.1>;tag=back".to_string(),
            to: "<sip:1001@127.0.0.1>".to_string(),
            call_id: call_id.to_string(),
            target: Uri::new("sip:1001@127.0.0.1"),
        }
    }

    /// The INVITE of a new call, on the branch `z9hG4bK<call_id>`.
    fn call_back(&self, call_id: &str) -> Vec<u8> {
        let branch = format!("z9hG4bK{call_id}");
        self.build_on(&self.caller(call_id), Method::Invite, 1, SDP, &branch)
    }

    /// The first response above 100 to the INVITE of that call.
    async fn called_back(&mut self, call_id: &str) -> Response {
        self.next(&format!("response to the INVITE {call_id}"), |m| match m {
            SipMessage::Response(r)
                if r.status > 100
                    && r.headers.call_id() == Some(call_id)
                    && r.headers.cseq().is_ok_and(|c| c.method == Method::Invite) =>
            {
                Some(r.clone())
            }
            _ => None,
        })
        .await
    }

    /// The ACK of the refusal of that call.
    fn refused(&self, call_id: &str, refusal: &Response) {
        let leg = Leg {
            to: refusal.headers.get("To").unwrap().to_string(),
            ..self.caller(call_id)
        };
        let branch = format!("z9hG4bK{call_id}");
        self.send(self.build_on(&leg, Method::Ack, 1, "", &branch));
    }

    /// The final status that each of the requests `(method, Call-ID)` gets, in their order.
    async fn finals(&mut self, requests: &[(Method, &str)]) -> Vec<u16> {
        let mut got: Vec<Option<u16>> = vec![None; requests.len()];
        while got.contains(&None) {
            let missing = format!("{:?}: one of the answers {got:?}", requests);
            let (i, status) = self
                .next(&missing, |m| match m {
                    SipMessage::Response(r) if r.status >= 200 => {
                        let method = r.headers.cseq().ok()?.method;
                        let id = r.headers.call_id()?;
                        let i = requests.iter().position(|q| q.0 == method && q.1 == id)?;
                        Some((i, r.status))
                    }
                    _ => None,
                })
                .await;
            got[i].get_or_insert(status);
        }
        got.into_iter().flatten().collect()
    }
}

/// The end of the old call is told first, then the new one rings, with a later id; it can be
/// answered and hung up.
async fn assert_rings_after(
    far: &mut Far,
    phone: &mut Side,
    old: CallId,
    call_id: &str,
    end: CallEnd,
) {
    let told = phone
        .until(|e| matches!(e, PhoneEvent::Ended { .. } | PhoneEvent::Incoming { .. }))
        .await;
    assert!(
        matches!(&told, PhoneEvent::Ended { call, end: e, .. } if *call == old && *e == end),
        "{told:?}"
    );
    let (call, sip_call_id) = phone.incoming().await;
    assert!(call > old, "{call:?} after {old:?}");
    assert_eq!(sip_call_id, call_id);
    assert_eq!(phone.phone.state().calls.len(), 1);
    assert_eq!(far.called_back(call_id).await.status, 180);
    phone.phone.answer(call, false).unwrap();
    let ok = far.called_back(call_id).await;
    assert_eq!(ok.status, 200);
    let leg = Leg {
        to: ok.headers.get("To").unwrap().to_string(),
        ..far.caller(call_id)
    };
    let ack = far.build(&leg, Method::Ack, 1, "");
    let bye = far.build(&leg, Method::Bye, 2, "");
    far.send_together(&[ack, bye]);
    assert_eq!(far.finals(&[(Method::Bye, call_id)]).await, [200]);
    assert_ends(phone, CallEnd::RemoteHangup).await;
}

fn ok_to(request: &Request) -> Vec<u8> {
    SipMessage::Response(Response::for_request(request, 200, "OK")).to_bytes()
}

/// A call that the phone made, and our side of it.
async fn called(far: &mut Far, phone: &mut Side) -> (CallId, Leg) {
    let call = phone.phone.dial("1002", false).unwrap();
    let invite = far.ringing().await;
    let (ok, leg) = far.answer(&invite, "callee");
    far.send(ok);
    far.acked(seq(&invite)).await;
    phone
        .until(|e| matches!(e, PhoneEvent::Answered { .. }))
        .await;
    (call, leg)
}

/// The phone waits for the answer to its BYE, and reads nothing.
#[tokio::test]
async fn an_invite_during_the_hang_up_of_a_call_we_made_rings_after_its_end() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (call, _) = called(&mut far, &mut phone).await;
        phone.phone.hang_up(call).unwrap();
        let bye = far.request(Method::Bye).await;
        far.send(far.call_back("back"));
        // Not before the old call is over.
        let early = phone.within(Duration::from_millis(200), |_| true).await;
        assert_eq!(early, None, "{wire:?}");
        far.send(ok_to(&bye));
        assert_rings_after(&mut far, &mut phone, call, "back", CallEnd::LocalHangup).await;
    }
}

/// The far end's BYE ends the call: the INVITE behind it finds the phone stopping its media.
#[tokio::test]
async fn an_invite_behind_the_bye_of_a_call_we_made_rings_after_its_end() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (call, leg) = called(&mut far, &mut phone).await;
        let bye = far.build(&leg, Method::Bye, 1, "");
        far.send_together(&[bye, far.call_back("back")]);
        assert_rings_after(&mut far, &mut phone, call, "back", CallEnd::RemoteHangup).await;
    }
}

/// The phone goes from the dial that failed back to listening. Whether it has taken the INVITE
/// from its queue by then is chance, so this is done many times.
#[tokio::test]
async fn an_invite_behind_the_refusal_of_our_call_rings_after_its_end() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        for n in 0..60 {
            refused_and_called_back(&mut far, &mut phone, &format!("back{n}")).await;
        }
    }
}

async fn refused_and_called_back(far: &mut Far, phone: &mut Side, id: &str) {
    let call = phone.phone.dial("1002", false).unwrap();
    let invite = far.ringing().await;
    let busy = Response::for_request(&invite, 486, "Busy Here");
    far.send_together(&[SipMessage::Response(busy).to_bytes(), far.call_back(id)]);
    assert_rings_after(far, phone, call, id, CallEnd::Busy).await;
}

/// From the BYE of a call that the phone made until it listens again: whenever the next INVITE
/// comes, it rings. When it comes is varied, so this makes many calls.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_call_between_two_calls_of_a_phone_is_refused() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        for n in 0..300u64 {
            let (call, leg) = called(&mut far, &mut phone).await;
            let id = format!("between{n}");
            let bye = far.build(&leg, Method::Bye, 1, "");
            far.send(bye);
            let until = Instant::now() + Duration::from_micros(n % 100 * 5);
            while Instant::now() < until {
                std::hint::spin_loop();
            }
            far.send(far.call_back(&id));
            let first = far.called_back(&id).await;
            assert_eq!(first.status, 180, "{wire:?}, call {n}");
            let branch = format!("z9hG4bK{id}");
            let cancel = far.build_on(&far.caller(&id), Method::Cancel, 1, "", &branch);
            far.send(cancel);
            let terminated = far.called_back(&id).await;
            assert_eq!(terminated.status, 487, "{wire:?}, call {n}");
            far.refused(&id, &terminated);
            phone
                .until(|e| matches!(e, PhoneEvent::Ended { call: c, .. } if *c == call))
                .await;
            phone.until(|e| end_of(e) == Some(CallEnd::Missed)).await;
        }
    }
}

/// What a phone waits for when an INVITE comes, and then its connection is lost.
#[derive(Clone, Copy, Debug)]
enum Waiting {
    /// The answer to the BYE of a call it made.
    ForTheAnswerToItsBye,
    /// The same, for a call whose far end had fallen silent.
    AfterTheMediaTimeout,
    /// The same, for a call that was answered with nothing it can use.
    AfterAnUnusableAnswer,
    /// The same, for a call it took.
    ForTheAnswerToItsByeAsCallee,
    /// The ACK of a call it took and hung up.
    ForAnAck,
}

/// Nobody can answer a call whose connection is gone: the app is not told of one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_invite_whose_connection_is_lost_while_it_waits_does_not_ring() {
    let mut rang = Vec::new();
    for waiting in [
        Waiting::ForTheAnswerToItsBye,
        Waiting::AfterTheMediaTimeout,
        Waiting::AfterAnUnusableAnswer,
        Waiting::ForTheAnswerToItsByeAsCallee,
        Waiting::ForAnAck,
    ] {
        for n in 0..10 {
            let mut far = far(Wire::Tcp).await;
            let silent = matches!(waiting, Waiting::AfterTheMediaTimeout);
            let media_timeout = Duration::from_millis(if silent { 100 } else { 0 });
            let mut phone = side_with_media_timeout(
                &far.user,
                far.addr,
                Wire::Tcp,
                Timers::default(),
                media_timeout,
            )
            .await;
            let take = async |phone: &mut Side, far: &mut Far| {
                let (mut leg, _, call) = far.invite(phone, "c1").await;
                phone.phone.answer(call, false).unwrap();
                far.answered(&mut leg).await;
                (leg, call)
            };
            match waiting {
                Waiting::ForTheAnswerToItsBye => {
                    let (call, _) = called(&mut far, &mut phone).await;
                    phone.phone.hang_up(call).unwrap();
                    far.request(Method::Bye).await;
                }
                Waiting::AfterTheMediaTimeout => {
                    called(&mut far, &mut phone).await;
                    far.request(Method::Bye).await;
                }
                Waiting::AfterAnUnusableAnswer => {
                    unusable(&mut far, &mut phone).await;
                }
                Waiting::ForTheAnswerToItsByeAsCallee => {
                    let (leg, call) = take(&mut phone, &mut far).await;
                    let ack = far.build(&leg, Method::Ack, 1, "");
                    far.send(ack);
                    phone
                        .until(|e| matches!(e, PhoneEvent::Answered { .. }))
                        .await;
                    // The ACK came before this, over the same connection.
                    let options = far.build(&leg, Method::Options, 2, "");
                    far.send(options);
                    far.response(Method::Options).await;
                    phone.phone.hang_up(call).unwrap();
                    far.request(Method::Bye).await;
                }
                Waiting::ForAnAck => {
                    let (_, call) = take(&mut phone, &mut far).await;
                    phone.phone.hang_up(call).unwrap();
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
            far.send(far.call_back("back"));
            // The driver has it once it has sent the 100, and nothing reads it then.
            far.next("100", |m| match m {
                SipMessage::Response(r) if r.status == 100 => Some(()),
                _ => None,
            })
            .await;
            far.close();
            let mut told = Vec::new();
            let stopped = |e: &PhoneEvent| matches!(e, PhoneEvent::Stopped);
            while !told.last().is_some_and(stopped) {
                told.push(phone.until(|_| true).await);
            }
            let ends = told.iter().filter(|e| end_of(e).is_some()).count();
            let incoming = |e: &PhoneEvent| matches!(e, PhoneEvent::Incoming { .. });
            if told.iter().any(incoming) {
                rang.push((waiting, n));
            } else {
                assert_eq!(ends, 1, "{waiting:?}, {n}: {told:?}");
            }
        }
    }
    assert!(rang.is_empty(), "{} rang: {rang:?}", rang.len());
}

/// The phone's call is answered with a session description that it cannot use; returns its id
/// and the BYE it sends.
async fn unusable(far: &mut Far, phone: &mut Side) -> (CallId, Request) {
    let call = phone.phone.dial("1002", false).unwrap();
    let invite = far.ringing().await;
    let (ok, _) = far.answer(&invite, "callee");
    let ok = String::from_utf8(ok).unwrap();
    // G.722, which we do not have; as long as what it replaces.
    far.send(ok.replace("RTP/AVP 0", "RTP/AVP 9").into_bytes());
    far.acked(seq(&invite)).await;
    (call, far.request(Method::Bye).await)
}

/// The far end never answers the BYE: the call is over all the same, the BYE is still repeated
/// (on UDP), and what came meanwhile rings.
#[tokio::test]
async fn a_call_with_an_unusable_answer_ends_within_2_s_and_its_bye_goes_on() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let start = Instant::now();
        let (call, bye) = unusable(&mut far, &mut phone).await;
        far.send(far.call_back("back"));
        let ended = phone.until(|e| end_of(e).is_some()).await;
        assert!(
            matches!(&ended, PhoneEvent::Ended { call: c, end: CallEnd::Media, .. } if *c == call),
            "{wire:?}: {ended:?}"
        );
        let took = start.elapsed();
        assert!(took < Duration::from_millis(2600), "{wire:?}: {took:?}");
        let (_, sip_call_id) = phone.incoming().await;
        assert_eq!(sip_call_id, "back", "{wire:?}");
        if wire == Wire::Udp {
            // T1 is 500 ms: copies after 0.5, 1.5 and 3.5 s. The last one is after the end.
            let labels = far.labels(Duration::from_millis(2500)).await;
            let copies = labels.iter().filter(|label| *label == "BYE").count();
            assert_eq!(copies, 3, "{labels:?}");
            far.send(ok_to(&bye));
            let rest = far.labels(Duration::from_millis(300)).await;
            assert!(!rest.contains(&"BYE".to_string()), "{rest:?}");
        }
    }
}

#[tokio::test]
async fn a_stop_while_the_bye_after_an_unusable_answer_waits_takes_no_longer_than_2_s() {
    for wire in WIRES {
        for later in [0, 1500] {
            let mut far = far(wire).await;
            let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
            unusable(&mut far, &mut phone).await;
            tokio::time::sleep(Duration::from_millis(later)).await;
            let start = Instant::now();
            phone.phone.stop();
            far.send(far.call_back("back"));
            let told = phone
                .until(|e| matches!(e, PhoneEvent::Stopped | PhoneEvent::Incoming { .. }))
                .await;
            assert_eq!(told, PhoneEvent::Stopped, "{wire:?}, {later}");
            let took = start.elapsed();
            assert!(
                took < Duration::from_millis(2600),
                "{wire:?}, {later}: {took:?}"
            );
        }
    }
}

/// The caller gives up while its INVITE still waits: it rings, and the CANCEL behind it ends it.
#[tokio::test]
async fn an_invite_and_its_cancel_during_the_wind_down_are_both_answered_in_order() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (call, _) = called(&mut far, &mut phone).await;
        phone.phone.hang_up(call).unwrap();
        let bye = far.request(Method::Bye).await;
        let leg = far.caller("back");
        let cancel = far.build_on(&leg, Method::Cancel, 1, "", "z9hG4bKback");
        far.send_together(&[far.call_back("back"), cancel, ok_to(&bye)]);
        let finals = [(Method::Invite, "back"), (Method::Cancel, "back")];
        assert_eq!(far.finals(&finals).await, [487, 200], "{wire:?}");
        assert_ends(&mut phone, CallEnd::LocalHangup).await;
        assert_ends(&mut phone, CallEnd::Missed).await;
    }
}

#[tokio::test]
async fn every_other_request_during_the_wind_down_is_answered() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (call, leg) = called(&mut far, &mut phone).await;
        phone.phone.hang_up(call).unwrap();
        let bye = far.request(Method::Bye).await;
        let old = leg.call_id.clone();
        let info = || Method::Other("INFO".into());
        let stranger = far.caller("stranger");
        let mut messages = vec![
            far.build(&leg, Method::Bye, 1, ""),
            far.build(&leg, Method::Invite, 2, SDP),
            far.build(&leg, info(), 3, ""),
            far.build(&leg, Method::Options, 4, ""),
            far.build(&stranger, Method::Cancel, 1, ""),
            far.build(&stranger, Method::Options, 2, ""),
        ];
        messages.push(ok_to(&bye));
        far.send_together(&messages);
        let finals = far
            .finals(&[
                (Method::Bye, &old),
                (info(), &old),
                (Method::Options, &old),
                (Method::Cancel, "stranger"),
                (Method::Options, "stranger"),
                (Method::Invite, &old),
            ])
            .await;
        // The BYE of the call is the far end's BYE crossing ours: it gets its 200 (RFC 3261
        // section 15.1.2), the others as before.
        assert_eq!(finals[..5], [200, 405, 200, 481, 200], "{wire:?}");
        // A re-INVITE for a call that is over: which refusal it gets is not settled.
        assert!((400..500).contains(&finals[5]), "{wire:?}: {finals:?}");
        assert_ends(&mut phone, CallEnd::LocalHangup).await;
    }
}

/// A BYE with the call's Call-ID but another dialog's tags is not the far end's BYE crossing ours:
/// it is not answered 200 (RFC 3261 section 12.2.2 matches a request to a dialog by its tags).
#[tokio::test]
async fn a_bye_of_another_dialog_during_our_bye_is_not_taken_as_crossing_it() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (call, leg) = called(&mut far, &mut phone).await;
        phone.phone.hang_up(call).unwrap();
        let bye = far.request(Method::Bye).await;
        let forged = Leg {
            from: format!("{};tag=forged", leg.from.split(";tag=").next().unwrap()),
            to: leg.to.clone(),
            call_id: leg.call_id.clone(),
            target: leg.target.clone(),
        };
        let message = far.build(&forged, Method::Bye, 7, "");
        // It keeps its place until our BYE is answered, and is then a request for no dialog.
        far.send_together(&[message, ok_to(&bye)]);
        let finals = far.finals(&[(Method::Bye, &leg.call_id)]).await;
        assert_eq!(finals, [481], "{wire:?}");
        assert_ends(&mut phone, CallEnd::LocalHangup).await;
    }
}

/// With the far end's answer to the BYE, and without it: then the stop takes its 2 s.
#[tokio::test]
async fn a_phone_that_stops_takes_no_call_and_answers_everything() {
    for wire in WIRES {
        for answered in [true, false] {
            let mut far = far(wire).await;
            let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
            let (call, _) = called(&mut far, &mut phone).await;
            let start = Instant::now();
            // The hang-up ends the call's loop; the stop is still to be read then.
            phone.phone.hang_up(call).unwrap();
            phone.phone.stop();
            let bye = far.request(Method::Bye).await;
            let options = far.build(&far.caller("stranger"), Method::Options, 1, "");
            far.send_together(&[far.call_back("back"), options]);
            if answered {
                far.send(ok_to(&bye));
            } else {
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
            let finals = [(Method::Invite, "back"), (Method::Options, "stranger")];
            assert_eq!(
                far.finals(&finals).await,
                [480, 200],
                "{wire:?}, {answered}"
            );
            let told = phone
                .until(|e| matches!(e, PhoneEvent::Stopped | PhoneEvent::Incoming { .. }))
                .await;
            assert_eq!(told, PhoneEvent::Stopped, "{wire:?}, {answered}");
            let took = start.elapsed();
            assert!(
                took < Duration::from_millis(2600),
                "{wire:?}, {answered}: {took:?}"
            );
        }
    }
}

/// The phone that was called is hung up and told to stop at once: when the hang-up is done, the
/// stop and the INVITE are both there, and which it takes first is chance.
#[tokio::test]
async fn a_called_phone_that_stops_takes_no_call() {
    for wire in WIRES {
        for n in 0..10 {
            let mut far = far(wire).await;
            let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
            let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
            phone.phone.answer(call, false).unwrap();
            far.answered(&mut leg).await;
            let ack = far.build(&leg, Method::Ack, 1, "");
            far.send(ack);
            phone
                .until(|e| matches!(e, PhoneEvent::Answered { .. }))
                .await;
            phone.phone.hang_up(call).unwrap();
            phone.phone.stop();
            let bye = far.request(Method::Bye).await;
            far.send_together(&[far.call_back("back"), ok_to(&bye)]);
            let refused = far.finals(&[(Method::Invite, "back")]).await;
            assert_eq!(refused, [480], "{wire:?}, {n}");
            let told = phone
                .until(|e| matches!(e, PhoneEvent::Stopped | PhoneEvent::Incoming { .. }))
                .await;
            assert_eq!(told, PhoneEvent::Stopped, "{wire:?}, {n}");
        }
    }
}

/// A lost registration stops the phone, so it waits for a pending BYE as a stop does.
#[tokio::test]
async fn a_phone_that_loses_its_registration_waits_for_the_bye_of_a_call_it_left() {
    for wire in WIRES {
        // Lost after 2.7 s: the end of the call has been told (after 2 s).
        let mut far = far_leasing(wire, Some(3)).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let start = Instant::now();
        let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
        phone.phone.answer(call, false).unwrap();
        phone.phone.hang_up(call).unwrap();
        far.answered(&mut leg).await;
        phone.until(|e| end_of(e).is_some()).await;
        tokio::time::sleep(Duration::from_millis(3000).saturating_sub(start.elapsed())).await;
        let early = phone.within(Duration::from_millis(100), |_| true).await;
        assert_eq!(early, None, "{wire:?}: over before the BYE");
        let ack = far.build(&leg, Method::Ack, 1, "");
        far.send(ack);
        let bye = far.request(Method::Bye).await;
        far.send(ok_to(&bye));
        let told = phone.until(|_| true).await;
        assert!(
            matches!(told, PhoneEvent::RegistrationLost { .. }),
            "{wire:?}: {told:?}"
        );
        phone.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    }
}

/// With no ACK it takes 2 s from the loss, as a stop does: for a call that it ends because of the
/// loss, and for one that it had left.
#[tokio::test]
async fn a_lost_registration_waits_no_longer_than_2_s_for_an_ack_that_does_not_come() {
    for wire in WIRES {
        for left in [false, true] {
            // Lost after 0.9 s.
            let mut far = far_leasing(wire, Some(1)).await;
            let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
            let start = Instant::now();
            let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
            phone.phone.answer(call, false).unwrap();
            far.answered(&mut leg).await;
            if left {
                phone.phone.hang_up(call).unwrap();
            }
            phone.until(|e| matches!(e, PhoneEvent::Stopped)).await;
            let took = start.elapsed();
            // 2 s from the hang-up at once, then 2 s from the loss that is only read then.
            let most = if left { 4600 } else { 3600 };
            assert!(
                took < Duration::from_millis(most),
                "{wire:?}, left {left}: {took:?}"
            );
            let sent = far.labels(Duration::from_millis(1)).await;
            assert!(!sent.contains(&"BYE".to_string()), "{wire:?}: {sent:?}");
        }
    }
}

/// The same during a call that the phone made after that: its far end answers no BYE either, and
/// both waits are the same 2 s.
#[tokio::test]
async fn a_registration_lost_in_the_next_call_adds_no_wait_for_the_one_that_was_left() {
    for wire in WIRES {
        // Lost after 2.7 s.
        let mut far = far_leasing(wire, Some(3)).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let start = Instant::now();
        let (mut leg, _, left) = far.invite(&mut phone, "c1").await;
        phone.phone.answer(left, false).unwrap();
        phone.phone.hang_up(left).unwrap();
        far.answered(&mut leg).await;
        phone.until(|e| end_of(e).is_some()).await;
        called(&mut far, &mut phone).await;
        phone.until(|e| matches!(e, PhoneEvent::Stopped)).await;
        let took = start.elapsed();
        assert!(
            (Duration::from_millis(4400)..Duration::from_millis(5600)).contains(&took),
            "{wire:?}: {took:?}"
        );
    }
}

/// The stop waits for a BYE that waits for its ACK; whoever calls meanwhile is told at once.
#[tokio::test]
async fn a_call_during_the_wait_of_a_stop_is_refused_at_once() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
        phone.phone.answer(call, false).unwrap();
        phone.phone.hang_up(call).unwrap();
        far.answered(&mut leg).await;
        phone.until(|e| end_of(e).is_some()).await;
        phone.phone.stop();
        far.send(far.call_back("back"));
        let refused = far.finals(&[(Method::Invite, "back")]).await;
        assert_eq!(refused, [480], "{wire:?}");
        let ack = far.build(&leg, Method::Ack, 1, "");
        far.send(ack);
        let bye = far.request(Method::Bye).await;
        far.send(ok_to(&bye));
        let told = phone
            .until(|e| matches!(e, PhoneEvent::Stopped | PhoneEvent::Incoming { .. }))
            .await;
        assert_eq!(told, PhoneEvent::Stopped, "{wire:?}");
    }
}

/// An INVITE and a dial at once: the phone rings (and the dial is over), or it dials (and the
/// INVITE is refused). Which one it is is chance, so this is done many times.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_invite_that_meets_our_dial_is_always_answered() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (mut rang, mut dialled) = (0, 0);
        for n in 0..200u64 {
            let id = format!("glare{n}");
            far.send(far.call_back(&id));
            let until = Instant::now() + Duration::from_micros(n % 50 * 4);
            while Instant::now() < until {
                std::hint::spin_loop();
            }
            let call = phone.phone.dial("1002", false);
            // The phone's own INVITE may come before its answer to ours.
            let mut theirs = None;
            let first = tokio::time::timeout(HEARD, async {
                loop {
                    match far.messages.recv().await.expect("the far end runs") {
                        SipMessage::Request(r) if r.method == Method::Invite => theirs = Some(r),
                        SipMessage::Response(r)
                            if r.status > 100 && r.headers.call_id() == Some(&id) =>
                        {
                            return r;
                        }
                        _ => {}
                    }
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{wire:?}, {n}: the INVITE is not answered"));
            if first.status == 180 {
                rang += 1;
                let leg = far.caller(&id);
                let branch = format!("z9hG4bK{id}");
                let cancel = far.build_on(&leg, Method::Cancel, 1, "", &branch);
                far.send(cancel);
                let terminated = far.called_back(&id).await;
                assert_eq!(terminated.status, 487, "{wire:?}");
                far.refused(&id, &terminated);
                let dial_over = std::cell::Cell::new(call.is_err());
                phone
                    .until(|e| {
                        if matches!(e, PhoneEvent::Ended { call: c, .. } if Ok(*c) == call) {
                            dial_over.set(true);
                        }
                        end_of(e) == Some(CallEnd::Missed)
                    })
                    .await;
                // The phone may come to our dial only now, and then it dials: the next INVITE
                // is not to meet this one.
                let over = async {
                    while !dial_over.get() {
                        tokio::select! {
                            event = phone.events.recv() => {
                                let event = event.expect("the phone runs");
                                dial_over.set(matches!(event, PhoneEvent::Ended { call: c, .. } if Ok(c) == call));
                            }
                            message = far.messages.recv() => {
                                if let SipMessage::Request(r) = message.expect("the far end runs")
                                    && r.method == Method::Invite
                                {
                                    far.respond(&r, 486, "Busy Here");
                                }
                            }
                        }
                    }
                };
                tokio::time::timeout(WAIT, over)
                    .await
                    .unwrap_or_else(|_| panic!("{wire:?}, {n}: the dial has no end"));
            } else {
                dialled += 1;
                assert_eq!(first.status, 480, "{wire:?}, {n}");
                far.refused(&id, &first);
                let theirs = match theirs {
                    Some(invite) => invite,
                    None => far.request(Method::Invite).await,
                };
                far.respond(&theirs, 486, "Busy Here");
                far.request(Method::Ack).await;
                let call = call.expect("it was dialled");
                phone
                    .until(|e| matches!(e, PhoneEvent::Ended { call: c, .. } if *c == call))
                    .await;
            }
        }
        eprintln!("{wire:?}: {rang} rang, {dialled} dialled");
    }
}

/// A request in the channel of a call that was left, when the answer to its BYE comes: which the
/// call sees first is chance.
#[tokio::test]
async fn a_request_of_a_left_call_behind_the_answer_to_its_bye_is_answered() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        for n in 0..30 {
            let id = format!("left{n}");
            let (mut leg, _, call) = far.invite(&mut phone, &id).await;
            phone.phone.answer(call, false).unwrap();
            phone.phone.hang_up(call).unwrap();
            far.answered(&mut leg).await;
            let ack = far.build(&leg, Method::Ack, 1, "");
            far.send(ack);
            let bye = far.request(Method::Bye).await;
            let options = far.build(&leg, Method::Options, 2, "");
            let theirs = far.build(&leg, Method::Bye, 3, "");
            far.send_together(&[options, theirs, ok_to(&bye)]);
            let finals = [(Method::Options, id.as_str()), (Method::Bye, &id)];
            assert_eq!(far.finals(&finals).await.len(), 2, "{wire:?}, {n}");
            assert_ends(&mut phone, CallEnd::LocalHangup).await;
        }
    }
}

/// The call that waits for its ACK holds the line; the next one rings after its end.
#[tokio::test]
async fn an_invite_while_a_hang_up_waits_for_its_ack_rings_after_the_end() {
    for wire in WIRES {
        let mut far = far(wire).await;
        let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
        let (mut leg, _, call) = far.invite(&mut phone, "c1").await;
        phone.phone.answer(call, false).unwrap();
        phone
            .until(|e| matches!(e, PhoneEvent::Answered { .. }))
            .await;
        phone.phone.hang_up(call).unwrap();
        far.answered(&mut leg).await;
        far.send(far.call_back("back"));
        let early = phone.within(Duration::from_millis(200), |_| true).await;
        assert_eq!(early, None, "{wire:?}");
        let ack = far.build(&leg, Method::Ack, 1, "");
        far.send(ack);
        let bye = far.request(Method::Bye).await;
        far.send(ok_to(&bye));
        assert_rings_after(&mut far, &mut phone, call, "back", CallEnd::LocalHangup).await;
    }
}

// ---- a call back at once ---------------------------------------------------------------------

/// Two phones call each other in turn: each call is dialled by the phone that was called in the
/// last one, the moment it is told of that one's end. Who hangs up alternates too. Returns what
/// passed the proxy in each call that did not ring within a second.
async fn calls_back(wire: Wire, video: bool, calls: u32) -> Vec<String> {
    let proxy = proxy(wire).await;
    let users = ["1001", "1002"].map(unique);
    let mut caller = side(&users[0], proxy.addr, wire, Timers::default()).await;
    let mut callee = side(&users[1], proxy.addr, wire, Timers::default()).await;
    let (mut target, mut back) = (users[1].clone(), users[0].clone());
    // Both listen by then: what a phone does with a call before that is not what this is about.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut lost = Vec::new();
    for n in 0..calls {
        let call = caller.phone.dial(&target, video).unwrap();
        let rings = callee
            .within(HEARD, |e| matches!(e, PhoneEvent::Incoming { .. }))
            .await;
        let Some(PhoneEvent::Incoming { call: rung, .. }) = rings else {
            let state = caller.phone.state();
            let id = state.call(call).map(|c| c.sip_call_id.clone());
            let id = id.unwrap_or_default();
            lost.push(format!("call {n}, {id}: {:?}", proxy.call(&id)));
            let _ = caller.phone.hang_up(call);
            caller.until(|e| end_of(e).is_some()).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        };
        callee.phone.answer(rung, video).unwrap();
        for side in [&mut caller, &mut callee] {
            side.until(|e| matches!(e, PhoneEvent::Answered { .. }))
                .await;
        }
        if n % 4 < 2 {
            caller.phone.hang_up(call).unwrap();
        } else {
            callee.phone.hang_up(rung).unwrap();
        }
        // The one that was called calls back; the other may still be ending its own call.
        callee.until(|e| end_of(e).is_some()).await;
        std::mem::swap(&mut caller, &mut callee);
        std::mem::swap(&mut target, &mut back);
    }
    lost
}

async fn stress_calls_back(wire: Wire, video: bool) {
    let calls = stress_calls();
    let lost = calls_back(wire, video, calls).await;
    let what = format!("calls back, {wire:?}, video {video}");
    eprintln!("{what}: {} of {calls} calls lost", lost.len());
    assert!(
        lost.is_empty(),
        "{what}: {} of {calls} calls lost; the first: {}",
        lost.len(),
        lost[..lost.len().min(3)].join("\n")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress: 1000 calls"]
async fn stress_udp_calls_back() {
    stress_calls_back(Wire::Udp, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress: 1000 calls"]
async fn stress_tcp_calls_back() {
    stress_calls_back(Wire::Tcp, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress: 1000 calls"]
async fn stress_udp_video_calls_back() {
    stress_calls_back(Wire::Udp, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress: 1000 calls"]
async fn stress_tcp_video_calls_back() {
    stress_calls_back(Wire::Tcp, true).await;
}

// ---- a scripted callee, many times ---------------------------------------------------------

/// A far end that sends its 200 and its BYE back to back, in order or the BYE first, without
/// waiting for the ACK; counts the calls that did not end within a second, or whose BYE was
/// not answered 200.
async fn scripted(wire: Wire, bye_first: bool) {
    let calls = stress_calls();
    let mut far = far(wire).await;
    let mut phone = side(&far.user, far.addr, wire, Timers::default()).await;
    let mut missed = Vec::new();
    for n in 0..calls {
        let call = phone.phone.dial("1002", false).unwrap();
        let invite = far.ringing().await;
        let (ok, leg) = far.answer(&invite, "callee");
        let bye = far.build(&leg, Method::Bye, 1, "");
        if bye_first {
            far.send_together(&[bye, ok]);
        } else {
            far.send_together(&[ok, bye]);
        }
        let status = far.response(Method::Bye).await.status;
        let ended = phone
            .within(HEARD, |e| matches!(e, PhoneEvent::Ended { .. }))
            .await;
        if ended.is_none() || status != 200 {
            missed.push(format!("call {n}: the BYE got {status}, then {ended:?}"));
        }
        if ended.is_none() {
            let _ = phone.phone.hang_up(call);
            let ours = far.request(Method::Bye).await;
            far.respond(&ours, 200, "OK");
            phone.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
        }
    }
    assert_none_missed(
        &format!("scripted callee, {wire:?}, BYE first {bye_first}"),
        calls,
        &missed,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress: 1000 calls"]
async fn stress_udp_scripted_bye_behind_the_200() {
    scripted(Wire::Udp, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress: 1000 calls"]
async fn stress_tcp_scripted_bye_behind_the_200() {
    scripted(Wire::Tcp, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress: 1000 calls"]
async fn stress_udp_scripted_bye_before_the_200() {
    scripted(Wire::Udp, true).await;
}

// ---- an end stops the media first ----------------------------------------------------------

/// How a call ends.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ends {
    HangUp,
    /// The command reaches the loop of the call without the phone's own check.
    Command,
    Stop,
    /// The far end is silent for 600 ms.
    MediaTimeout,
    RegistrationLost,
    /// The far end does not refresh the session.
    Expired,
    /// The far end says 481 to our hold.
    Gone,
    /// The far end never acknowledges our 200 to its re-INVITE.
    NoAck,
    /// The far end hangs up.
    Bye,
}

impl Ends {
    /// The ends that wait for the answer to our BYE.
    const WAITING: [Ends; 6] = [
        Ends::HangUp,
        Ends::Command,
        Ends::Stop,
        Ends::MediaTimeout,
        Ends::RegistrationLost,
        Ends::Expired,
    ];
    const ALL: [Ends; 9] = [
        Ends::HangUp,
        Ends::Command,
        Ends::Stop,
        Ends::MediaTimeout,
        Ends::RegistrationLost,
        Ends::Expired,
        Ends::Gone,
        Ends::NoAck,
        Ends::Bye,
    ];

    fn end(self) -> CallEnd {
        match self {
            Ends::HangUp | Ends::Command | Ends::Gone => CallEnd::LocalHangup,
            Ends::Stop => CallEnd::PhoneStopped,
            Ends::MediaTimeout => CallEnd::MediaTimeout,
            Ends::RegistrationLost => CallEnd::RegistrationLost,
            Ends::Expired => CallEnd::SessionExpired,
            Ends::NoAck => CallEnd::NoAck,
            Ends::Bye => CallEnd::RemoteHangup,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Case {
    ends: Ends,
    caller: bool,
    bridged: bool,
    wire: Wire,
}

/// A call with sound and pictures, with a scripted far end that receives both.
struct LiveCall {
    far: Far,
    phone: Side,
    call: CallId,
    leg: Leg,
    sound: Stream,
    pictures: Stream,
    /// All the packets that have come, of sound and of pictures.
    total: [usize; 2],
    /// While set, the phone's audio tap does not return.
    blocked: Arc<AtomicBool>,
    _bridge: Option<(Bridge, wisesip_core::BridgeClock)>,
}

impl Drop for LiveCall {
    fn drop(&mut self) {
        self.blocked.store(false, Ordering::SeqCst);
    }
}

fn live_sdp(sound: &Stream, pictures: &Stream) -> String {
    format!(
        "{}m=video {} RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\n\
         a=fmtp:96 profile-level-id=42e01f;packetization-mode=1\r\n",
        SDP.replace("30000", &sound.port().to_string()),
        pictures.port()
    )
}

/// The ports of the streams of a session description of the phone's.
fn ports_of(body: &[u8]) -> Vec<u16> {
    let sdp = wisesip_sdp::parse(body).expect("a session description");
    sdp.media.iter().map(|media| media.port).collect()
}

/// While `blocked`, a task of a phone may block the worker that waits for the sockets and the
/// timers. Another takes that over only when it is woken: a thread outside the runtime does it.
fn keep_awake(blocked: &Arc<AtomicBool>) {
    let (runtime, blocked) = (tokio::runtime::Handle::current(), blocked.clone());
    std::thread::spawn(move || {
        while blocked.load(Ordering::SeqCst) {
            runtime.spawn(async {});
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}

/// Ends [`keep_awake`], however the test ends.
struct Awake(Arc<AtomicBool>);

impl Awake {
    fn keep() -> Awake {
        let awake = Awake(Arc::new(AtomicBool::new(true)));
        keep_awake(&awake.0);
        awake
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl LiveCall {
    /// The call is up, and both streams run. A callee's call has no ACK yet when not `acked`.
    async fn start(case: Case, acked: bool) -> LiveCall {
        let lease = (case.ends == Ends::RegistrationLost).then_some(2);
        let mut far = far_leasing(case.wire, lease).await;
        // However long it takes until the streams run, the registration is not lost before `end`.
        far.refuses.store(false, Ordering::SeqCst);
        let (mut sound, mut pictures) = (Stream::bind().await, Stream::bind().await);
        let sdp = live_sdp(&sound, &pictures);
        let blocked = Arc::new(AtomicBool::new(false));
        let bridge = case.bridged.then(|| Bridge::new(Arc::new(|_| {})));
        let bridge_leg = bridge.as_ref().map(Bridge::add_leg);
        let mut setup = Setup {
            session_expires: (case.ends == Ends::Expired).then_some(SessionTimerConfig {
                interval: 3,
                min_se: 1,
            }),
            ..Setup::default()
        };
        if case.ends == Ends::MediaTimeout {
            setup.media_timeout = Duration::from_millis(600);
        }
        let tap = bridge_leg.as_ref().map(|leg| leg.tap.clone());
        let block = blocked.clone();
        setup.media.audio_tap = Some(Arc::new(move |frame| {
            if let Some(tap) = &tap {
                tap(frame);
            }
            while block.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }));
        if let Some(leg) = &bridge_leg {
            setup.media.audio_feed = leg.feed.clone();
        }
        // 64 * T1, after which a missing ACK is given up, is 3.2 s; or 32 s where a registration is
        // to be lost, which must come before that.
        let timers = match case.ends {
            Ends::RegistrationLost => Timers::default(),
            _ => fast_timers(),
        };
        let mut phone = side_with(&far.user, far.addr, case.wire, timers, setup).await;
        phone
            .phone
            .set_inputs(AudioInput::Feed, VideoInput::Synthetic);
        let mut _bridge = None;
        if let (Some(bridge), Some(leg)) = (bridge, &bridge_leg) {
            bridge.attach(leg.id, phone.phone.clone());
            phone.events = forward_events(bridge.clone(), leg.id, phone.events).await;
            let clock = bridge.start_clock();
            _bridge = Some((bridge, clock));
        }
        let expired = case.ends == Ends::Expired;
        let (call, leg) = if case.caller {
            let call = phone.phone.dial("1002", true).unwrap();
            let invite = far.ringing().await;
            let ports = ports_of(&invite.body);
            (sound.from, pictures.from) = (ports[0], ports[1]);
            let (ok, leg) = far.answer(&invite, "callee");
            let length = format!("Content-Length: {}", SDP.len());
            let timer = "Require: timer\r\nSession-Expires: 3;refresher=uas\r\nContact: ";
            let mut ok = String::from_utf8(ok)
                .unwrap()
                .replace(&length, &format!("Content-Length: {}", sdp.len()))
                .replace(SDP, &sdp);
            if expired {
                ok = ok.replacen("Contact: ", timer, 1);
            }
            far.send(ok.into_bytes());
            far.acked(seq(&invite)).await;
            (call, leg)
        } else {
            let timer = "Supported: timer\r\nSession-Expires: 3;refresher=uac\r\n";
            let headers = if expired { timer } else { "" };
            let (mut leg, _, call) = far.invite_with(&mut phone, "c1", &sdp, headers).await;
            phone.phone.answer(call, true).unwrap();
            let ports = far.answered(&mut leg).await;
            (sound.from, pictures.from) = (ports[0], ports[1]);
            if acked {
                if case.ends == Ends::NoAck {
                    // Late, so that the 200 has come again: it is not the one to the re-INVITE.
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
                let ack = far.build(&leg, Method::Ack, 1, "");
                far.send(ack);
            }
            (call, leg)
        };
        phone
            .until(|e| matches!(e, PhoneEvent::Answered { .. }))
            .await;
        let mut live = LiveCall {
            far,
            phone,
            call,
            leg,
            sound,
            pictures,
            total: [0, 0],
            blocked,
            _bridge,
        };
        let deadline = Instant::now() + WAIT;
        let mut seq = 0;
        while live.total.contains(&0) {
            assert!(Instant::now() < deadline, "{case:?}: a stream does not run");
            // The far end falls silent only now: the limit of `Ends::MediaTimeout` counts from here
            // on, and not from an answer that the first picture comes long after.
            live.sound.speak(seq);
            seq += 1;
            live.arrived();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        live
    }

    /// How many packets of sound and of pictures have come since the last look, with all that
    /// was sent before this one.
    fn arrived(&mut self) -> [usize; 2] {
        let now = [
            self.sound.sent_before_now(),
            self.pictures.sent_before_now(),
        ];
        self.total = [self.total[0] + now[0], self.total[1] + now[1]];
        now
    }

    /// Wait for the 200 to the re-INVITE of [`Ends::NoAck`], which waits for the streams. That to
    /// the call's INVITE may have come again meanwhile.
    async fn reinvite_answered(&mut self) {
        let answered = async {
            loop {
                if let SipMessage::Response(r) =
                    self.far.messages.recv().await.expect("the far end runs")
                    && r.status >= 200
                    && r.headers.get("CSeq") == Some("2 INVITE")
                {
                    return r.status;
                }
            }
        };
        let status = tokio::time::timeout(WAIT, answered).await;
        assert_eq!(status.expect("an answer to the re-INVITE"), 200);
    }

    /// Both streams go on: a packet of each is sent after this was called.
    async fn go_on(&mut self, what: &str) {
        self.arrived();
        let deadline = Instant::now() + WAIT;
        let mut come = [0, 0];
        while come.contains(&0) {
            assert!(Instant::now() < deadline, "{what}: {come:?} packets");
            tokio::time::sleep(Duration::from_millis(5)).await;
            let now = self.arrived();
            come = [come[0] + now[0], come[1] + now[1]];
        }
    }

    /// Keep the audio task in the phone's tap.
    async fn block(&mut self) {
        self.blocked.store(true, Ordering::SeqCst);
        keep_awake(&self.blocked);
        // Its last packet comes before it, and is not one of the end.
        tokio::time::sleep(Duration::from_millis(100)).await;
        self.arrived();
    }

    /// Have the call end; the ends of `HangUp` and `Stop` begin before this returns.
    async fn end(&mut self, ends: Ends) {
        match ends {
            Ends::HangUp => self.phone.phone.hang_up(self.call).unwrap(),
            Ends::Command => self.phone.phone.hang_up_unchecked(self.call),
            Ends::Stop => self.phone.phone.stop(),
            // At the next refresh, within 1.8 s.
            Ends::RegistrationLost => self.far.refuses.store(true, Ordering::SeqCst),
            // By themselves.
            Ends::MediaTimeout | Ends::Expired => {}
            Ends::Gone => {
                self.phone.phone.hold(self.call).unwrap();
                let hold = self.far.request(Method::Invite).await;
                let gone = Response::for_request(&hold, 481, "Call/Transaction Does Not Exist");
                self.far.say(&gone);
            }
            Ends::NoAck => {
                let sdp = live_sdp(&self.sound, &self.pictures).replace("o=- 9 9", "o=- 9 10");
                let reinvite = self.far.build(&self.leg, Method::Invite, 2, &sdp);
                self.far.send(reinvite);
            }
            Ends::Bye => {
                let bye = self.far.build(&self.leg, Method::Bye, 2, "");
                self.far.send(bye);
            }
        }
    }

    /// Wait for what tells the far end of the end: our BYE, or our 200 to its own.
    async fn told(&mut self, case: Case) {
        let found = async {
            loop {
                match self.far.messages.recv().await.expect("the far end runs") {
                    SipMessage::Request(r) if r.method == Method::Bye => return,
                    SipMessage::Response(r)
                        if r.headers.cseq().is_ok_and(|c| c.method == Method::Bye) =>
                    {
                        assert_eq!(r.status, 200, "{case:?}");
                        return;
                    }
                    _ => {}
                }
            }
        };
        tokio::time::timeout(WAIT, found)
            .await
            .unwrap_or_else(|_| panic!("{case:?}: the far end is told nothing"));
    }

    /// Whether anything tells the far end of the end within this time.
    async fn told_within(&mut self, wait: Duration) -> bool {
        let labels = self.far.labels(wait).await;
        labels.iter().any(|l| l == "BYE" || l.ends_with("/BYE"))
    }
}

/// The end has begun: what has come until now was sent before it, and nothing comes any more.
/// Our BYE is never answered.
async fn nothing_is_sent_after(case: Case) -> Result<(), String> {
    let mut live = LiveCall::start(case, true).await;
    live.end(case.ends).await;
    if !matches!(case.ends, Ends::HangUp | Ends::Stop) {
        live.told(case).await;
    }
    live.arrived();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let late = live.arrived();
    let event = live.phone.until(|e| end_of(e).is_some()).await;
    let rest = live.arrived();
    let PhoneEvent::Ended {
        end,
        report: Some(report),
        ..
    } = event
    else {
        panic!("{case:?}: {event:?}");
    };
    assert_eq!(end, case.ends.end(), "{case:?}");
    let late = [late[0] + rest[0], late[1] + rest[1]];
    if late != [0, 0] {
        return Err(format!("{case:?}: {late:?} packets of sound and pictures"));
    }
    // The report counts what was sent. Of a picture that was cut off it counts all.
    assert_eq!(report.stats.sent, live.total[0] as u64, "{case:?}");
    let sent = report.video.as_ref().expect("video").stats.rtp_sent;
    let cut = sent.checked_sub(live.total[1] as u64);
    assert!(cut.is_some_and(|n| n < 40), "{case:?}: {sent} {cut:?}");
    Ok(())
}

async fn assert_nothing_is_sent_after(cases: Vec<Case>) {
    let mut wrong = Vec::new();
    // Not all at once: the picture threads need the processors.
    for some in cases.chunks(4) {
        let runs: Vec<_> = some
            .iter()
            .map(|case| tokio::spawn(nothing_is_sent_after(*case)))
            .collect();
        for run in runs {
            wrong.extend(run.await.unwrap().err());
        }
    }
    assert!(wrong.is_empty(), "after the end: {wrong:#?}");
}

/// Every end, of a caller and of a callee.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_sound_or_picture_is_sent_once_the_end_of_a_call_has_begun() {
    let cases = Ends::ALL.into_iter().flat_map(|ends| {
        [true, false].map(|caller| Case {
            ends,
            caller,
            bridged: false,
            wire: Wire::Udp,
        })
    });
    assert_nothing_is_sent_after(cases.collect()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_sound_or_picture_of_a_bridge_or_over_tcp_is_sent_once_an_end_has_begun() {
    let cases = Ends::WAITING.into_iter().flat_map(|ends| {
        [(true, true), (false, true), (true, false), (false, false)].map(|(caller, bridged)| Case {
            ends,
            caller,
            bridged,
            wire: if bridged { Wire::Udp } else { Wire::Tcp },
        })
    });
    assert_nothing_is_sent_after(cases.collect()).await;
}

/// The app's callback does not return: the far end is told of the end all the same, and gets no
/// picture after that. The call's end is told once the callback returns.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn an_end_does_not_wait_for_a_callback_before_it_stops_the_pictures_and_tells_the_far_end() {
    for ends in Ends::ALL {
        for caller in [true, false] {
            let case = Case {
                ends,
                caller,
                bridged: false,
                wire: Wire::Udp,
            };
            let mut live = LiveCall::start(case, true).await;
            if ends == Ends::NoAck {
                // The 200 that gets no ACK waits for the streams, so it comes first.
                live.end(ends).await;
                live.reinvite_answered().await;
                live.block().await;
            } else {
                live.block().await;
                live.end(ends).await;
            }
            live.told(case).await;
            live.arrived();
            tokio::time::sleep(Duration::from_millis(400)).await;
            assert_eq!(live.arrived(), [0, 0], "{case:?}: after the end");
            live.blocked.store(false, Ordering::SeqCst);
            let event = live.phone.until(|e| end_of(e).is_some()).await;
            assert_eq!(end_of(&event), Some(ends.end()), "{case:?}");
        }
    }
}

/// The loop of the call itself waits for the callback, so it reads no command: the sending
/// stops when the app ends the call, and not when the loop hears of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hang_up_or_a_stop_stops_the_pictures_though_the_loop_of_the_call_waits() {
    for ends in [Ends::HangUp, Ends::Stop] {
        for caller in [true, false] {
            let case = Case {
                ends,
                caller,
                bridged: false,
                wire: Wire::Udp,
            };
            let mut live = LiveCall::start(case, true).await;
            live.block().await;
            let (phone, call) = (live.phone.phone.clone(), live.call);
            let asking = tokio::spawn(async move { phone.snapshot(call).await });
            tokio::time::sleep(Duration::from_millis(100)).await;
            live.end(ends).await;
            live.arrived();
            tokio::time::sleep(Duration::from_millis(400)).await;
            assert_eq!(live.arrived(), [0, 0], "{case:?}");
            live.blocked.store(false, Ordering::SeqCst);
            let event = live.phone.until(|e| end_of(e).is_some()).await;
            assert_eq!(end_of(&event), Some(ends.end()), "{case:?}");
            let _ = asking.await;
        }
    }
}

/// The loop of the call waits for the callback, for a re-INVITE or for counters, so it does not
/// hear of the loss: the sending stops all the same, and only that phone's. What is told, once
/// the loop goes on, is as ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_lost_registration_stops_the_sending_though_the_loop_of_the_call_waits() {
    for (caller, bridged, reinvited) in [
        (true, false, true),
        (false, false, false),
        (false, true, true),
        (true, true, false),
    ] {
        let case = Case {
            ends: Ends::RegistrationLost,
            caller,
            bridged,
            wire: Wire::Udp,
        };
        let other = Case {
            ends: Ends::HangUp,
            ..case
        };
        let mut other = LiveCall::start(other, true).await;
        let mut live = LiveCall::start(case, true).await;
        live.block().await;
        let mut asking = None;
        if reinvited {
            live.end(Ends::NoAck).await;
        } else {
            let (phone, call) = (live.phone.phone.clone(), live.call);
            asking = Some(tokio::spawn(async move { phone.snapshot(call).await }));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        live.arrived();
        let deadline = Instant::now() + WAIT;
        while live.arrived()[1] == 0 {
            assert!(
                Instant::now() < deadline,
                "{case:?}: control: the pictures go on until then"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        live.end(Ends::RegistrationLost).await;
        while !live.far.refused.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline, "{case:?}: no refresh");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // The refusal is on its way to the phone: they stop at once, or never.
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            live.arrived();
            tokio::time::sleep(Duration::from_millis(400)).await;
            if live.arrived() == [0, 0] {
                break;
            }
            assert!(Instant::now() < deadline, "{case:?}: the pictures go on");
        }
        // For as long as the pictures of this one have been silent, and then some.
        other.go_on("the other phone's").await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        other.go_on("the other phone's, later").await;
        live.blocked.store(false, Ordering::SeqCst);
        let event = live.phone.until(|e| end_of(e).is_some()).await;
        let PhoneEvent::Ended {
            end: CallEnd::RegistrationLost,
            report: Some(report),
            ..
        } = event
        else {
            panic!("{case:?}: {event:?}");
        };
        live.arrived();
        assert_eq!(report.stats.sent, live.total[0] as u64, "{case:?}");
        let next = [
            live.phone.events.recv().await,
            live.phone.events.recv().await,
        ];
        assert!(
            matches!(
                next,
                [
                    Some(PhoneEvent::RegistrationLost { .. }),
                    Some(PhoneEvent::Stopped)
                ]
            ),
            "{case:?}: {next:?}"
        );
        if let Some(asking) = asking {
            let _ = asking.await;
        }
    }
}

/// The BYE waits for the ACK alone, and not for a callback of the app.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_callback_that_does_not_return_keeps_no_bye_back_that_waited_for_its_ack() {
    let case = Case {
        ends: Ends::HangUp,
        caller: false,
        bridged: false,
        wire: Wire::Udp,
    };
    let mut live = LiveCall::start(case, false).await;
    live.block().await;
    live.end(Ends::HangUp).await;
    live.arrived();
    assert!(!live.told_within(Duration::from_millis(300)).await);
    assert_eq!(live.arrived(), [0, 0]);
    let ack = live.far.build(&live.leg, Method::Ack, 1, "");
    live.far.send(ack);
    let bye = live.far.request(Method::Bye).await;
    live.far.respond(&bye, 200, "OK");
    live.blocked.store(false, Ordering::SeqCst);
    assert_ends(&mut live.phone, CallEnd::LocalHangup).await;
}

/// Whichever way a call ends, the far end hears of it only once the sending has stopped: not
/// while the test keeps it from stopping.
async fn the_far_end_is_told_after_the_sending_stopped(case: Case) {
    // Hung up before its ACK, a callee's call is left, and its BYE waits for the ACK too.
    let acked = case.ends != Ends::Command || case.caller || case.wire == Wire::Udp;
    let mut live = LiveCall::start(case, acked).await;
    if case.ends == Ends::NoAck {
        // The 200 that gets no ACK waits for the streams, so it comes first.
        live.end(case.ends).await;
        live.reinvite_answered().await;
    }
    // Its streams, and then its loop, wait on their workers for the gate that is held.
    let _awake = Awake::keep();
    let (held, is_held) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (phone, call) = (live.phone.phone.clone(), live.call);
    let holding = tokio::task::spawn_blocking(move || {
        phone.hold_sending(call, || {
            let _ = held.send(());
            let _ = released.recv();
        });
    });
    is_held.await.unwrap();
    let (phone, call) = (live.phone.phone.clone(), live.call);
    let mut ending = None;
    match case.ends {
        // These stop the sending themselves, and wait for it.
        Ends::HangUp | Ends::Stop => {
            let hang_up = case.ends == Ends::HangUp;
            ending = Some(tokio::task::spawn_blocking(move || match hang_up {
                true => phone.hang_up(call).unwrap(),
                false => phone.stop(),
            }));
        }
        Ends::NoAck => {}
        _ => live.end(case.ends).await,
    }
    if !acked {
        // Its loop has had the command, and waits.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let ack = live.far.build(&live.leg, Method::Ack, 1, "");
        live.far.send(ack);
    }
    // Longer than any of them takes to begin by itself: a missing ACK is given up after 3.2 s.
    let begins = match case.ends {
        Ends::RegistrationLost | Ends::Expired => Duration::from_millis(2500),
        Ends::NoAck => Duration::from_millis(3800),
        Ends::MediaTimeout => Duration::from_millis(1000),
        _ => Duration::from_millis(300),
    };
    assert!(!live.told_within(begins).await, "{case:?}: told too early");
    drop(release);
    holding.await.unwrap();
    if let Some(ending) = ending {
        ending.await.unwrap();
    }
    live.told(case).await;
    let event = live.phone.until(|e| end_of(e).is_some()).await;
    assert_eq!(end_of(&event), Some(case.ends.end()), "{case:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn the_far_end_is_told_of_an_end_only_after_the_sending_has_stopped() {
    for caller in [true, false] {
        for ends in Ends::ALL {
            the_far_end_is_told_after_the_sending_stopped(Case {
                ends,
                caller,
                bridged: false,
                wire: Wire::Udp,
            })
            .await;
        }
    }
    // Over TCP: before its ACK.
    the_far_end_is_told_after_the_sending_stopped(Case {
        ends: Ends::Command,
        caller: false,
        bridged: false,
        wire: Wire::Tcp,
    })
    .await;
}

/// With the connection nothing is left to tell the far end by, which may still receive: the
/// pictures stop, though a callback of the app does not return.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_connection_stops_the_pictures_though_a_callback_does_not_return() {
    for caller in [true, false] {
        let case = Case {
            // It comes over the connection that is lost.
            ends: Ends::Bye,
            caller,
            bridged: false,
            wire: Wire::Tcp,
        };
        let mut live = LiveCall::start(case, true).await;
        live.block().await;
        live.far.close();
        let deadline = Instant::now() + WAIT;
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if live.arrived() == [0, 0] {
                break;
            }
            assert!(Instant::now() < deadline, "{case:?}: the pictures go on");
        }
    }
}

/// Scripted calls, which no phone makes, end as those of a phone; and a recording is written.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scripted_call_sends_nothing_once_its_end_has_begun_and_writes_its_recording() {
    use wisesip_core::{
        AudioSinkSpec, AudioSourceSpec, CallOptions, CallReport, EndReason, ListenOptions,
        ListenProgress,
    };
    for caller in [true, false] {
        let mut far = far(Wire::Udp).await;
        let mut sound = Stream::bind().await;
        let sdp = SDP.replace("30000", &sound.port().to_string());
        let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
        let client = Client::new(Driver::start_with_timers(t, fast_timers()));
        let account = Account {
            outbound_proxy: None,
            user: far.user.clone(),
            password: "pw".into(),
            domain: "127.0.0.1".into(),
            port: far.addr.port(),
            transport: Transport::Udp,
        };
        let recording = std::env::temp_dir().join(format!("{}.wav", unique("recording")));
        let sink = AudioSinkSpec::File(recording.clone());
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let running: tokio::task::JoinHandle<CallReport> = if caller {
            let options = CallOptions {
                target: "1002".into(),
                duration: Duration::from_millis(500),
                audio_source: AudioSourceSpec::Tone(440),
                audio_sink: sink,
                media_timeout: Duration::ZERO,
                dtmf: String::new(),
                dtmf_at: Duration::ZERO,
                hold_at: None,
                hold_for: Duration::ZERO,
                session_expires: None,
                cancel_after: None,
                answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
            };
            let (progress, _told) = mpsc::unbounded_channel();
            tokio::spawn(async move { client.call(account, options, progress).await.unwrap() })
        } else {
            let options = ListenOptions {
                auto_answer: true,
                answer_after: Duration::ZERO,
                reject: None,
                reject_after: Duration::ZERO,
                max_calls: None,
                audio_source: AudioSourceSpec::Tone(440),
                audio_sink: sink,
                media_timeout: Duration::ZERO,
                dtmf: String::new(),
                dtmf_at: Duration::ZERO,
                hold_at: None,
                hold_for: Duration::ZERO,
                session_expires: None,
            };
            let (progress, mut told) = mpsc::unbounded_channel();
            let (listening, listens) = tokio::sync::oneshot::channel();
            let mut listening = Some(listening);
            let running = tokio::spawn(async move {
                let shutdown = async move { drop(stopped.await) };
                let listen = client.listen(account, options, shutdown, progress);
                let report = async {
                    while let Some(progress) = told.recv().await {
                        match progress {
                            ListenProgress::Listening => drop(listening.take().unwrap().send(())),
                            ListenProgress::Ended(report) => return report,
                            _ => {}
                        }
                    }
                    panic!("no end");
                };
                let (result, report) = tokio::join!(listen, report);
                result.unwrap();
                report
            });
            listens.await.unwrap();
            running
        };
        if caller {
            let invite = far.ringing().await;
            sound.from = ports_of(&invite.body)[0];
            let (ok, _) = far.answer(&invite, "callee");
            let length = |body: &str| format!("Content-Length: {}", body.len());
            let ok = String::from_utf8(ok).unwrap();
            let ok = ok.replace(&length(SDP), &length(&sdp)).replace(SDP, &sdp);
            far.send(ok.into_bytes());
            far.acked(seq(&invite)).await;
        } else {
            let mut leg = Leg {
                from: "<sip:1002@127.0.0.1>;tag=far".to_string(),
                to: "<sip:1001@127.0.0.1>".to_string(),
                call_id: "c1".to_string(),
                target: Uri::new("sip:1001@127.0.0.1"),
            };
            let invite = far.build(&leg, Method::Invite, 1, &sdp);
            far.send(invite);
            sound.from = far.answered(&mut leg).await[0];
            let ack = far.build(&leg, Method::Ack, 1, "");
            far.send(ack);
            // The answer to what comes behind the ACK: the ACK has been handled.
            let behind = far.build(&leg, Method::Options, 2, "");
            far.send(behind);
            far.response(Method::Options).await;
            sound.runs("sound").await;
            tokio::time::sleep(Duration::from_millis(500)).await;
            let _ = stop.send(());
        }
        let bye = far.request(Method::Bye).await;
        sound.sent_before_now();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(sound.sent_before_now(), 0, "caller {caller}: after the BYE");
        far.respond(&bye, 200, "OK");
        let report = tokio::time::timeout(WAIT, running).await.unwrap().unwrap();
        assert_eq!(report.reason, EndReason::LocalBye);
        // From the answer to the end: the wait for the BYE's answer is in it, as before.
        assert!(report.duration >= Duration::from_millis(500), "{report:?}");
        let written = std::fs::metadata(&recording).expect("the recording").len();
        std::fs::remove_file(&recording).unwrap();
        assert!(written > 8000, "caller {caller}: {written} bytes");
    }
}
