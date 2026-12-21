//! A call that comes before the phone listens: the registrar can route it as soon as it has
//! accepted the REGISTER, so the phone reads its requests from before the REGISTER goes out.
//! The scripted far end here is registrar and caller in one socket; it sends the call at the
//! earliest moment and never retries after a 480.

use bytes::Bytes;
use std::{collections::VecDeque, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UdpSocket},
    sync::{Notify, mpsc},
};
use wisesip_core::{
    Account, AudioFeed, CallId, Client, Driver, ListenOptions, ListenProgress, Phone, PhoneConfig,
    PhoneEvent, PhoneHandle, PhoneMedia, Refusal, TcpTransport, Transport, UdpTransport, VideoFeed,
};
use wisesip_sip::{Headers, Method, Request, Response, SipMessage, Uri, parse, timers::Timers};

const LOOPBACK: &str = "127.0.0.1:0";
const OFFER: &str = "v=0\r\no=- 5 5 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 30000 RTP/AVP 107 0 8\r\na=rtpmap:107 opus/48000/2\r\n";
const WAIT: Duration = Duration::from_secs(5);

fn info() -> Method {
    Method::Other("INFO".into())
}

/// The far end: it receives everything the phone sends and sends what the test says, when the
/// test says it.
struct Pbx {
    sock: Arc<UdpSocket>,
    addr: SocketAddr,
    phone: Option<SocketAddr>,
    inbox: mpsc::UnboundedReceiver<SipMessage>,
    /// What came and was not asked for yet, in order.
    kept: VecDeque<SipMessage>,
}

async fn pbx() -> Pbx {
    let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
    let addr = sock.local_addr().unwrap();
    let (tx, inbox) = mpsc::unbounded_channel();
    let reader = sock.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        while let Ok((n, _)) = reader.recv_from(&mut buf).await {
            if let Ok(message) = parse(&buf[..n]) {
                let _ = tx.send(message);
            }
        }
    });
    Pbx {
        sock,
        addr,
        phone: None,
        inbox,
        kept: VecDeque::new(),
    }
}

fn request(
    addr: SocketAddr,
    method: Method,
    call: &str,
    cseq: u32,
    to_tag: Option<&str>,
    body: &str,
) -> Request {
    let mut h = Headers::new();
    // The INVITE and its CANCEL share the branch; every other request has its own.
    let branch = match method {
        Method::Cancel => format!("{call}INVITE{cseq}"),
        _ => format!("{call}{method}{cseq}"),
    };
    h.push("Via", format!("SIP/2.0/UDP {addr};branch=z9hG4bK{branch}"));
    h.push("Max-Forwards", "70");
    h.push("From", "<sip:1001@127.0.0.1>;tag=caller1");
    h.push(
        "To",
        match to_tag {
            Some(tag) => format!("<sip:1003@127.0.0.1>;tag={tag}"),
            None => "<sip:1003@127.0.0.1>".to_string(),
        },
    );
    h.push("Call-ID", call);
    h.push("CSeq", format!("{cseq} {method}"));
    h.push("Contact", format!("<sip:1001@{addr}>"));
    if !body.is_empty() {
        h.push("Content-Type", "application/sdp");
    }
    h.push("Content-Length", body.len().to_string());
    Request {
        method,
        uri: Uri::new("sip:1003@127.0.0.1"),
        headers: h,
        body: Bytes::copy_from_slice(body.as_bytes()),
    }
}

impl Pbx {
    fn invite(&self, call: &str) -> Request {
        request(self.addr, Method::Invite, call, 1, None, OFFER)
    }

    fn plain(&self, method: Method, call: &str) -> Request {
        request(self.addr, method, call, 2, None, "")
    }

    async fn send(&self, request: Request) {
        let to = self.phone.expect("the phone has sent its REGISTER");
        let bytes = SipMessage::Request(request).to_bytes();
        self.sock.send_to(&bytes, to).await.unwrap();
    }

    /// The first message that wanted picks; what comes before it stays for later asks.
    async fn take(&mut self, what: &str, wanted: impl Fn(&SipMessage) -> bool) -> SipMessage {
        if let Some(at) = self.kept.iter().position(&wanted) {
            return self.kept.remove(at).unwrap();
        }
        let found = async {
            loop {
                let message = self.inbox.recv().await.expect("the socket is open");
                if wanted(&message) {
                    return message;
                }
                self.kept.push_back(message);
            }
        };
        tokio::time::timeout(WAIT, found)
            .await
            .unwrap_or_else(|_| panic!("no {what} within {WAIT:?}"))
    }

    /// The phone's REGISTER, unanswered.
    async fn register(&mut self, from: SocketAddr) -> Request {
        let SipMessage::Request(register) = self
            .take(
                "REGISTER",
                |m| matches!(m, SipMessage::Request(r) if r.method == Method::Register),
            )
            .await
        else {
            unreachable!()
        };
        self.phone = Some(from);
        register
    }

    async fn answer_register(&self, register: &Request, status: u16) {
        let mut answer = Response::for_request(register, status, "x");
        if status == 200 {
            answer.headers.push("Expires", "300");
        }
        let to = self.phone.unwrap();
        self.sock
            .send_to(&SipMessage::Response(answer).to_bytes(), to)
            .await
            .unwrap();
    }

    /// The first response to the request of that method of that call with this status.
    async fn response(&mut self, call: &str, method: Method, status: u16) -> Response {
        let call = call.to_string();
        let message = self
            .take(&format!("{status} for {call}"), |m| match m {
                SipMessage::Response(r) => {
                    r.status == status
                        && r.headers.call_id() == Some(call.as_str())
                        && r.headers.cseq().is_ok_and(|c| c.method == method)
                }
                SipMessage::Request(_) => false,
            })
            .await;
        match message {
            SipMessage::Response(r) => r,
            SipMessage::Request(_) => unreachable!(),
        }
    }

    /// The status of the final response to the INVITE of a call.
    async fn final_of_invite(&mut self, call: &str) -> u16 {
        let call = call.to_string();
        let message = self
            .take(&format!("a final response for {call}"), |m| match m {
                SipMessage::Response(r) => {
                    r.status >= 200
                        && r.headers.call_id() == Some(call.as_str())
                        && r.headers.cseq().is_ok_and(|c| c.method == Method::Invite)
                }
                SipMessage::Request(_) => false,
            })
            .await;
        match message {
            SipMessage::Response(r) => r.status,
            SipMessage::Request(_) => unreachable!(),
        }
    }

    /// Every response to the INVITE of a call that has come so far, as statuses.
    fn statuses(&mut self, call: &str) -> Vec<u16> {
        while let Ok(message) = self.inbox.try_recv() {
            self.kept.push_back(message);
        }
        self.kept
            .iter()
            .filter_map(|m| match m {
                SipMessage::Response(r)
                    if r.headers.call_id() == Some(call)
                        && r.headers.cseq().is_ok_and(|c| c.method == Method::Invite) =>
                {
                    Some(r.status)
                }
                _ => None,
            })
            .collect()
    }
}

/// The call is kept: after a round trip of another request, it has had no final response.
async fn is_kept(pbx: &mut Pbx, call: &str) {
    static PINGS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let ping = format!(
        "ping{}",
        PINGS.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    );
    pbx.send(pbx.plain(Method::Options, &ping)).await;
    pbx.response(&ping, Method::Options, 200).await;
    let finals: Vec<u16> = pbx
        .statuses(call)
        .into_iter()
        .filter(|s| *s >= 200)
        .collect();
    assert_eq!(finals, [], "{call} is kept");
}

fn config(port: u16, transport: Transport) -> PhoneConfig {
    PhoneConfig {
        account: Account {
            outbound_proxy: None,
            user: "1003".into(),
            password: "secret".into(),
            domain: "127.0.0.1".into(),
            port,
            transport,
        },
        media_timeout: Duration::ZERO,
        answer_timeout: Duration::from_secs(60),
        session_expires: None,
        message_types: wisesip_core::default_message_types(),
    }
}

fn media() -> PhoneMedia {
    PhoneMedia {
        audio_feed: AudioFeed::new(),
        audio_tap: None,
        video_feed: VideoFeed::new(),
        video_tap: None,
    }
}

type Events = mpsc::UnboundedReceiver<PhoneEvent>;

/// A phone that has sent its REGISTER (not answered yet), and the REGISTER.
async fn registering(pbx: &mut Pbx, timers: Timers) -> (PhoneHandle, Events, Request) {
    let transport = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    let from = transport.local_addr().unwrap();
    let client = Client::new(Driver::start_with_timers(transport, timers));
    let (phone, events) = Phone::start(client, config(pbx.addr.port(), Transport::Udp), media());
    let register = pbx.register(from).await;
    (phone, events, register)
}

async fn event(events: &mut Events) -> PhoneEvent {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("an event within 5 s")
        .expect("the phone is running")
}

/// The events up to and including the first one that wanted picks.
async fn until(events: &mut Events, wanted: impl Fn(&PhoneEvent) -> bool) -> Vec<PhoneEvent> {
    let mut seen = Vec::new();
    loop {
        let next = event(events).await;
        let done = wanted(&next);
        seen.push(next);
        if done {
            return seen;
        }
    }
}

fn is_incoming(e: &PhoneEvent) -> bool {
    matches!(e, PhoneEvent::Incoming { .. })
}

fn incoming_of(events: &[PhoneEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            PhoneEvent::Incoming { sip_call_id, .. } => Some(sip_call_id.clone()),
            _ => None,
        })
        .collect()
}

fn incoming_call(events: &[PhoneEvent]) -> CallId {
    events
        .iter()
        .find_map(|e| match e {
            PhoneEvent::Incoming { call, .. } => Some(*call),
            _ => None,
        })
        .expect("an incoming call")
}

/// A probe that ends what came before it: the REGISTER is answered, and then the call probe
/// comes. Returns the events up to its ring.
async fn registered_and_probed(
    pbx: &mut Pbx,
    events: &mut Events,
    register: &Request,
    probe: &str,
) -> Vec<PhoneEvent> {
    pbx.answer_register(register, 200).await;
    assert!(matches!(event(events).await, PhoneEvent::Registered { .. }));
    pbx.send(pbx.invite(probe)).await;
    until(
        events,
        |e| matches!(e, PhoneEvent::Incoming { sip_call_id, .. } if sip_call_id == probe),
    )
    .await
}

#[tokio::test]
async fn a_call_that_comes_before_the_200_of_the_register_rings() {
    let mut pbx = pbx().await;
    let (phone, mut events, register) = registering(&mut pbx, Timers::default()).await;
    pbx.send(pbx.invite("c1")).await;
    // The 100 Trying comes at once, with the REGISTER still open, and has no To tag.
    let trying = pbx.response("c1", Method::Invite, 100).await;
    assert_eq!(trying.headers.to().unwrap().tag(), None);

    pbx.answer_register(&register, 200).await;
    assert!(matches!(
        event(&mut events).await,
        PhoneEvent::Registered { .. }
    ));
    let seen = until(&mut events, is_incoming).await;
    assert_eq!(incoming_of(&seen), ["c1"]);
    pbx.response("c1", Method::Invite, 180).await;
    phone.decline(incoming_call(&seen)).unwrap();
    assert_eq!(pbx.final_of_invite("c1").await, 603);
    assert!(!pbx.statuses("c1").contains(&480));
    phone.stop();
}

#[tokio::test]
async fn the_retransmissions_of_one_invite_are_one_call() {
    let mut pbx = pbx().await;
    let (phone, mut events, register) = registering(&mut pbx, Timers::default()).await;
    for _ in 0..3 {
        pbx.send(pbx.invite("c1")).await;
    }
    pbx.response("c1", Method::Invite, 100).await;
    pbx.answer_register(&register, 200).await;
    let seen = until(&mut events, is_incoming).await;
    assert_eq!(incoming_of(&seen), ["c1"]);
    // A second entry of c1 would ring after it, or be refused as busy: the probe comes after
    // all that, and is busy, and nothing but c1 has rung.
    pbx.send(pbx.invite("probe")).await;
    assert_eq!(pbx.final_of_invite("probe").await, 486);
    assert!(events.try_recv().is_err(), "a second ring");
    phone.decline(incoming_call(&seen)).unwrap();
    assert_eq!(pbx.final_of_invite("c1").await, 603);
    phone.stop();
}

#[tokio::test]
async fn only_a_few_calls_are_kept_and_the_rest_get_480_at_once() {
    let mut pbx = pbx().await;
    let (phone, mut events, register) = registering(&mut pbx, Timers::default()).await;
    for call in ["c1", "c2", "c3", "c4", "c5"] {
        pbx.send(pbx.invite(call)).await;
    }
    // The fifth is answered while the REGISTER is still open; the others wait.
    assert_eq!(pbx.final_of_invite("c5").await, 480);
    for call in ["c1", "c2", "c3", "c4"] {
        assert_eq!(pbx.statuses(call), [100], "{call} is kept");
    }
    pbx.answer_register(&register, 200).await;
    let seen = until(&mut events, is_incoming).await;
    assert_eq!(incoming_of(&seen), ["c1"]);
    // One phone, one call: the kept ones that follow are busy, as at any other time.
    for call in ["c2", "c3", "c4"] {
        assert_eq!(pbx.final_of_invite(call).await, 486);
    }
    phone.stop();
}

#[tokio::test]
async fn a_call_that_waits_too_long_gets_480_and_never_rings() {
    let mut pbx = pbx().await;
    let slow = Timers {
        t1: Duration::from_millis(100),
        t2: Duration::from_millis(400),
        t4: Duration::from_millis(200),
    };
    let (phone, mut events, register) = registering(&mut pbx, slow).await;
    let sent = std::time::Instant::now();
    pbx.send(pbx.invite("old")).await;
    pbx.response("old", Method::Invite, 100).await;
    is_kept(&mut pbx, "old").await;
    // Half way to the 16 * T1 (1.6 s) it is still kept: not given up at 2 T1.
    tokio::time::sleep(Duration::from_millis(800)).await;
    is_kept(&mut pbx, "old").await;
    // And it is given up soon after 16 T1, not at 30.
    let left = Duration::from_millis(2400).saturating_sub(sent.elapsed());
    let given_up = tokio::time::timeout(left, pbx.final_of_invite("old")).await;
    assert_eq!(given_up, Ok(480));
    let seen = registered_and_probed(&mut pbx, &mut events, &register, "fresh").await;
    assert_eq!(incoming_of(&seen), ["fresh"]);
    phone.stop();
}

#[tokio::test]
async fn other_requests_are_answered_at_once_while_the_phone_registers() {
    let mut pbx = pbx().await;
    let (phone, mut events, register) = registering(&mut pbx, Timers::default()).await;
    pbx.send(pbx.invite("c1")).await;
    pbx.response("c1", Method::Invite, 100).await;
    pbx.send(pbx.plain(Method::Options, "o1")).await;
    pbx.send(pbx.plain(Method::Bye, "b1")).await;
    pbx.send(pbx.plain(info(), "i1")).await;
    // Whatever is asked of the call that waits has no dialog to go to.
    pbx.send(request(pbx.addr, Method::Bye, "c1", 3, Some("x"), ""))
        .await;
    pbx.send(request(pbx.addr, Method::Invite, "d1", 4, Some("x"), OFFER))
        .await;
    pbx.send(pbx.plain(Method::Cancel, "nobody")).await;
    assert_eq!(pbx.response("o1", Method::Options, 200).await.status, 200);
    pbx.response("b1", Method::Bye, 481).await;
    pbx.response("i1", info(), 405).await;
    pbx.response("c1", Method::Bye, 481).await;
    pbx.response("d1", Method::Invite, 481).await;
    pbx.response("nobody", Method::Cancel, 481).await;
    // Meanwhile the call still waits, and rings when the phone is registered.
    is_kept(&mut pbx, "c1").await;
    pbx.answer_register(&register, 200).await;
    let seen = until(&mut events, is_incoming).await;
    assert_eq!(incoming_of(&seen), ["c1"]);
    phone.stop();
}

#[tokio::test]
async fn a_cancel_of_a_call_that_waits_ends_it_and_it_never_rings() {
    let mut pbx = pbx().await;
    let (phone, mut events, register) = registering(&mut pbx, Timers::default()).await;
    pbx.send(pbx.invite("c1")).await;
    pbx.response("c1", Method::Invite, 100).await;
    pbx.send(request(pbx.addr, Method::Cancel, "c1", 1, None, ""))
        .await;
    let ok = pbx.response("c1", Method::Cancel, 200).await;
    assert!(ok.headers.to().unwrap().tag().is_some());
    assert_eq!(pbx.final_of_invite("c1").await, 487);
    let seen = registered_and_probed(&mut pbx, &mut events, &register, "probe").await;
    assert_eq!(incoming_of(&seen), ["probe"], "c1 never rang");
    phone.stop();
}

#[tokio::test]
async fn a_registration_that_fails_answers_what_it_held_and_nothing_rings() {
    let mut pbx = pbx().await;
    let (_phone, mut events, register) = registering(&mut pbx, Timers::default()).await;
    pbx.send(pbx.invite("c1")).await;
    pbx.response("c1", Method::Invite, 100).await;
    is_kept(&mut pbx, "c1").await;
    pbx.answer_register(&register, 403).await;
    let seen = until(&mut events, |e| matches!(e, PhoneEvent::Stopped)).await;
    assert!(
        matches!(
            seen[0],
            PhoneEvent::RegistrationFailed {
                status: Some(403),
                ..
            }
        ),
        "{seen:?}"
    );
    assert!(incoming_of(&seen).is_empty());
    assert_eq!(pbx.final_of_invite("c1").await, 480);
}

#[tokio::test]
async fn a_stop_while_the_phone_registers_answers_what_it_held() {
    let mut pbx = pbx().await;
    let (phone, mut events, _register) = registering(&mut pbx, Timers::default()).await;
    pbx.send(pbx.invite("c1")).await;
    pbx.response("c1", Method::Invite, 100).await;
    is_kept(&mut pbx, "c1").await;
    phone.stop();
    let seen = until(&mut events, |e| matches!(e, PhoneEvent::Stopped)).await;
    assert!(incoming_of(&seen).is_empty());
    assert_eq!(pbx.final_of_invite("c1").await, 480);
}

#[tokio::test]
async fn a_connection_that_is_lost_while_the_phone_registers_leaves_no_call() {
    let server = TcpListener::bind(LOOPBACK).await.unwrap();
    let addr = server.local_addr().unwrap();
    let transport = TcpTransport::connect(addr).await.unwrap();
    let client = Client::new(Driver::start_tcp(transport));
    let (_phone, mut events) = Phone::start(client, config(addr.port(), Transport::Tcp), media());
    let (mut stream, from) = server.accept().await.unwrap();
    // The REGISTER, then a call over the same connection, then the end of the connection.
    let mut seen = Vec::new();
    let mut buf = vec![0u8; 4096];
    while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buf).await.unwrap();
        seen.extend_from_slice(&buf[..n]);
    }
    let mut invite = request(from, Method::Invite, "c1", 1, None, OFFER);
    invite.headers = {
        let mut h = Headers::new();
        for (name, value) in invite.headers.iter() {
            if name == "Via" {
                h.push(name, format!("SIP/2.0/TCP {from};branch=z9hG4bKc1"));
            } else {
                h.push(name, value);
            }
        }
        h
    };
    stream
        .write_all(&SipMessage::Request(invite).to_bytes())
        .await
        .unwrap();
    // Its 100 Trying comes back: the call is kept.
    let mut answer = Vec::new();
    while !answer.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buf).await.unwrap();
        assert_ne!(n, 0);
        answer.extend_from_slice(&buf[..n]);
    }
    assert!(String::from_utf8_lossy(&answer).contains("100 Trying"));
    // Kept: nothing more comes before the connection ends.
    let more = tokio::time::timeout(Duration::from_millis(300), stream.read(&mut buf)).await;
    assert!(more.is_err(), "an answer to a call that is kept: {more:?}");
    assert!(!String::from_utf8_lossy(&answer).contains("480"));
    drop(stream);
    let told = until(&mut events, |e| matches!(e, PhoneEvent::Stopped)).await;
    assert!(
        matches!(told[0], PhoneEvent::RegistrationFailed { .. }),
        "{told:?}"
    );
    assert!(incoming_of(&told).is_empty());
}

/// The CLI's listen: the same, with its own options and no commands.
#[tokio::test]
async fn the_listen_of_the_cli_rings_a_call_that_came_before_the_200() {
    let mut pbx = pbx().await;
    let transport = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    let from = transport.local_addr().unwrap();
    let client = Client::new(Driver::start_with_timers(transport, Timers::default()));
    let options = ListenOptions {
        auto_answer: false,
        answer_after: Duration::ZERO,
        reject: Some(Refusal::Decline),
        reject_after: Duration::ZERO,
        max_calls: Some(1),
        audio_source: wisesip_core::AudioSourceSpec::Null,
        audio_sink: wisesip_core::AudioSinkSpec::Null,
        media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: None,
        hold_for: Duration::ZERO,
        session_expires: None,
    };
    let (tx, mut progress) = mpsc::unbounded_channel();
    let stop = Arc::new(Notify::new());
    let stopped = stop.clone();
    let account = config(pbx.addr.port(), Transport::Udp).account;
    let task = tokio::spawn(async move {
        client
            .listen(
                account,
                options,
                async move { stopped.notified().await },
                tx,
            )
            .await
    });
    let register = pbx.register(from).await;
    pbx.send(pbx.invite("c1")).await;
    pbx.response("c1", Method::Invite, 100).await;
    pbx.answer_register(&register, 200).await;
    assert_eq!(pbx.final_of_invite("c1").await, 603);
    assert!(!pbx.statuses("c1").contains(&480));
    // It rang: the listen was told of the call.
    let mut steps = Vec::new();
    while let Ok(Some(step)) = tokio::time::timeout(WAIT, progress.recv()).await {
        steps.push(step);
        if matches!(
            steps.last(),
            Some(ListenProgress::Ended(_) | ListenProgress::Cancelled { .. })
        ) {
            break;
        }
    }
    assert!(
        steps.iter().any(
            |s| matches!(s, ListenProgress::Rejected { status: 603, from } if from == "sip:1001@127.0.0.1")
        ),
        "{steps:?}"
    );
    stop.notify_one();
    let _ = tokio::time::timeout(WAIT, task).await;
}

/// Nobody reads the queue of the CLI's listen while it waits for the answer to its unregister:
/// the queue is let go first, and what comes is answered at once, as by a client with no call.
#[tokio::test]
async fn the_listen_of_the_cli_answers_requests_while_it_waits_for_its_unregister() {
    let mut pbx = pbx().await;
    let transport = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    let from = transport.local_addr().unwrap();
    let client = Client::new(Driver::start_with_timers(transport, Timers::default()));
    let options = ListenOptions {
        auto_answer: false,
        answer_after: Duration::ZERO,
        reject: Some(Refusal::Decline),
        reject_after: Duration::ZERO,
        max_calls: None,
        audio_source: wisesip_core::AudioSourceSpec::Null,
        audio_sink: wisesip_core::AudioSinkSpec::Null,
        media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: None,
        hold_for: Duration::ZERO,
        session_expires: None,
    };
    let (tx, mut progress) = mpsc::unbounded_channel();
    let stop = Arc::new(Notify::new());
    let stopped = stop.clone();
    let account = config(pbx.addr.port(), Transport::Udp).account;
    let task = tokio::spawn(async move {
        client
            .listen(
                account,
                options,
                async move { stopped.notified().await },
                tx,
            )
            .await
    });
    let register = pbx.register(from).await;
    pbx.answer_register(&register, 200).await;
    while !matches!(progress.recv().await, Some(ListenProgress::Listening)) {}
    stop.notify_one();
    // The unregister is out, and not answered: the registrar is slow.
    let SipMessage::Request(unregister) = pbx
        .take("the unregister", |m| {
            matches!(m, SipMessage::Request(r)
                if r.method == Method::Register && r.headers.get("Expires") == Some("0"))
        })
        .await
    else {
        unreachable!()
    };
    pbx.send(pbx.plain(Method::Options, "o1")).await;
    pbx.send(pbx.invite("c1")).await;
    let soon = Duration::from_secs(1);
    let options_answer = tokio::time::timeout(soon, pbx.response("o1", Method::Options, 200)).await;
    assert!(options_answer.is_ok(), "OPTIONS waits for the unregister");
    assert!(
        tokio::time::timeout(soon, pbx.final_of_invite("c1")).await == Ok(480),
        "an INVITE waits for the unregister"
    );
    pbx.answer_register(&unregister, 200).await;
    let _ = tokio::time::timeout(WAIT, task).await;
}

#[tokio::test]
async fn a_cancel_of_another_transaction_does_not_end_a_kept_call() {
    let mut pbx = pbx().await;
    let (phone, mut events, register) = registering(&mut pbx, Timers::default()).await;
    pbx.send(pbx.invite("c1")).await;
    pbx.response("c1", Method::Invite, 100).await;
    // The same Call-ID, and a branch that is not the INVITE's: it cancels nothing (RFC 3261
    // section 9.2).
    pbx.send(request(pbx.addr, Method::Cancel, "c1", 7, None, ""))
        .await;
    pbx.response("c1", Method::Cancel, 481).await;
    is_kept(&mut pbx, "c1").await;
    pbx.answer_register(&register, 200).await;
    let seen = until(&mut events, is_incoming).await;
    assert_eq!(incoming_of(&seen), ["c1"]);
    phone.stop();
}
