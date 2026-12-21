//! MESSAGEs that come to a registered Phone: answered by the receive checks of the plan
//! (source, size, type, rate) in every state of the phone, and told as `MessageReceived`.
//! A scripted registrar on loopback registers the phones, forwards their calls, and sends the
//! MESSAGEs under test from its own address; a probe socket reads the answers.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{net::UdpSocket, sync::mpsc};
use wisesip_core::{
    Account, AudioFeed, Client, Driver, Phone, PhoneConfig, PhoneEvent, PhoneHandle, PhoneMedia,
    Transport, UdpTransport, VideoFeed, default_message_types,
};
use wisesip_sip::{
    Address, Method, Response, SipMessage, Uri,
    pager::{MediaType, message_request},
    parse,
    timers::Timers,
};

const LOOPBACK: &str = "127.0.0.1:0";
const WAIT: Duration = Duration::from_secs(10);

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

fn user_of(uri: &str) -> &str {
    let rest = uri.split_once(':').map_or(uri, |(_, rest)| rest);
    rest.split('@').next().unwrap_or(rest)
}

/// A registrar that is also a proxy (as in phone_loopback.rs), that can also send from its own
/// socket to a registered user.
struct Registrar {
    sock: Arc<UdpSocket>,
    users: Arc<Mutex<HashMap<String, SocketAddr>>>,
    /// While set, a REGISTER is noted and not answered.
    held: Arc<AtomicBool>,
    /// The last INVITE that went through, and its 200.
    dialog: Arc<Mutex<Dialog>>,
}

/// The headers that name the dialog of the last call through the registrar.
#[derive(Default, Clone)]
struct Dialog {
    call_id: String,
    /// The caller's From, with its tag.
    from: String,
    /// The callee's To, with its tag once the 200 has gone through.
    to: String,
}

impl Registrar {
    async fn start() -> Registrar {
        Registrar::start_holding(false).await
    }

    /// A registrar that answers no REGISTER until [`release`](Self::release) when `held`.
    async fn start_holding(held: bool) -> Registrar {
        let held = Arc::new(AtomicBool::new(held));
        let dialog: Arc<Mutex<Dialog>> = Arc::default();
        let (task_held, task_dialog) = (held.clone(), dialog.clone());
        let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
        let users: Arc<Mutex<HashMap<String, SocketAddr>>> = Arc::default();
        let (task_sock, task_users) = (sock.clone(), users.clone());
        tokio::spawn(async move {
            let mut buf = vec![0u8; 65535];
            loop {
                let (n, from) = task_sock.recv_from(&mut buf).await.unwrap();
                let Ok(message) = parse(&buf[..n]) else {
                    continue;
                };
                match message {
                    SipMessage::Request(req) if req.method == Method::Register => {
                        let to = req.headers.to().unwrap();
                        task_users
                            .lock()
                            .unwrap()
                            .insert(user_of(to.uri.as_str()).to_string(), from);
                        if task_held.load(Ordering::SeqCst) {
                            continue;
                        }
                        let mut ok = Response::for_request(&req, 200, "OK");
                        ok.headers.push("Expires", "300");
                        task_sock
                            .send_to(&SipMessage::Response(ok).to_bytes(), from)
                            .await
                            .unwrap();
                    }
                    SipMessage::Request(req) => {
                        if req.method == Method::Invite {
                            let mut d = task_dialog.lock().unwrap();
                            d.call_id = req.headers.call_id().unwrap_or_default().to_string();
                            d.from = req.headers.get("From").unwrap_or_default().to_string();
                        }
                        let to = task_users
                            .lock()
                            .unwrap()
                            .get(user_of(req.uri.as_str()))
                            .copied();
                        if let Some(to) = to {
                            task_sock.send_to(&buf[..n], to).await.unwrap();
                        }
                    }
                    SipMessage::Response(response) => {
                        if response.status == 200
                            && response
                                .headers
                                .get("CSeq")
                                .is_some_and(|c| c.ends_with("INVITE"))
                        {
                            task_dialog.lock().unwrap().to =
                                response.headers.get("To").unwrap_or_default().to_string();
                        }
                        let via = &response.headers.via().unwrap()[0];
                        let to: SocketAddr = format!("{}:{}", via.host, via.port.unwrap_or(5060))
                            .parse()
                            .unwrap();
                        task_sock.send_to(&buf[..n], to).await.unwrap();
                    }
                }
            }
        });
        Registrar {
            sock,
            users,
            held,
            dialog,
        }
    }

    fn release(&self) {
        self.held.store(false, Ordering::SeqCst);
    }

    /// The dialog of the last call, once its 200 has gone through.
    async fn dialog(&self) -> Dialog {
        for _ in 0..500 {
            let dialog = self.dialog.lock().unwrap().clone();
            if dialog.to.contains("tag=") {
                return dialog;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the 200 of the call did not go through the registrar");
    }

    /// Wait until the phone of `user` has sent its REGISTER.
    async fn seen(&self, user: &str) {
        for _ in 0..500 {
            if self.users.lock().unwrap().contains_key(user) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no REGISTER of {user}");
    }

    fn addr(&self) -> SocketAddr {
        self.sock.local_addr().unwrap()
    }

    fn address_of(&self, user: &str) -> SocketAddr {
        self.users.lock().unwrap()[user]
    }
}

struct Side {
    phone: PhoneHandle,
    events: mpsc::UnboundedReceiver<PhoneEvent>,
    log: Vec<PhoneEvent>,
}

impl Side {
    async fn start(user: &str, registrar: &Registrar, message_types: Vec<MediaType>) -> Side {
        let mut side = Side::begin(user, registrar, message_types).await;
        side.until(|e| matches!(e, PhoneEvent::Registered { .. }))
            .await;
        side
    }

    /// Start the phone and do not wait for its registration.
    async fn begin(user: &str, registrar: &Registrar, message_types: Vec<MediaType>) -> Side {
        let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
        let client = Client::new(Driver::start_with_timers(t, fast_timers()));
        let media = PhoneMedia {
            audio_feed: AudioFeed::new(),
            audio_tap: None,
            video_feed: VideoFeed::new(),
            video_tap: None,
        };
        let (phone, events) = Phone::start(
            client,
            PhoneConfig {
                account: Account {
                    outbound_proxy: None,
                    user: user.into(),
                    password: "secret".into(),
                    domain: "127.0.0.1".into(),
                    port: registrar.addr().port(),
                    transport: Transport::Udp,
                },
                media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
                answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
                session_expires: None,
                message_types,
            },
            media,
        );
        Side {
            phone,
            events,
            log: Vec::new(),
        }
    }

    async fn until(&mut self, done: impl Fn(&PhoneEvent) -> bool) -> PhoneEvent {
        loop {
            let event = tokio::time::timeout(WAIT, self.events.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out; saw {:?}", self.log))
                .unwrap_or_else(|| panic!("closed; saw {:?}", self.log));
            self.log.push(event.clone());
            if done(&event) {
                return event;
            }
        }
    }

    /// No message event arrives within a short while.
    async fn no_message(&mut self) {
        let waited = tokio::time::timeout(
            Duration::from_millis(300),
            self.until(|e| matches!(e, PhoneEvent::MessageReceived { .. })),
        )
        .await;
        assert!(waited.is_err(), "a message came: {waited:?}");
    }
}

/// What a test sends as a MESSAGE.
struct Msg {
    display_name: Option<&'static str>,
    content_type: &'static str,
    body: Vec<u8>,
    date: Option<&'static str>,
}

impl Msg {
    fn text(body: &str) -> Msg {
        Msg {
            display_name: Some("Alice"),
            content_type: "text/plain; charset=UTF-8",
            body: body.as_bytes().to_vec(),
            date: Some("Sat, 05 Dec 2026 10:00:00 GMT"),
        }
    }

    fn bytes(&self, to_user: &str, from_uri: &str, via: SocketAddr, call_id: &str) -> Vec<u8> {
        let from = Address {
            display_name: self.display_name.map(str::to_string),
            uri: Uri::new(from_uri),
            params: Vec::new(),
        };
        let mut request = message_request(
            &from,
            &format!("sip:{to_user}@127.0.0.1"),
            call_id,
            1,
            &MediaType::parse(self.content_type).unwrap(),
            &self.body,
            // The cap is the phone's to check, not the builder's.
            true,
        )
        .unwrap();
        request
            .headers
            .push("Via", format!("SIP/2.0/UDP {via};branch=z9hG4bK{call_id}"));
        if let Some(date) = self.date {
            request.headers.push("Date", date);
        }
        SipMessage::Request(request).to_bytes()
    }
}

/// Sends MESSAGEs to a phone and reads the answers on a socket of its own: the Via of every
/// request names that socket.
struct Probe {
    sock: UdpSocket,
    to: SocketAddr,
    from_registrar: Arc<UdpSocket>,
    count: u32,
}

impl Probe {
    async fn new(registrar: &Registrar, to_user: &str) -> Probe {
        Probe {
            sock: UdpSocket::bind(LOOPBACK).await.unwrap(),
            to: registrar.address_of(to_user),
            from_registrar: registrar.sock.clone(),
            count: 0,
        }
    }

    /// Send `msg` to `to_user` from the registrar's address (or, when `registrar` is false, from the
    /// probe's own) and return the answer.
    async fn send(&mut self, msg: &Msg, to_user: &str, registrar: bool) -> Response {
        self.count += 1;
        let call_id = format!("msg{}@probe", self.count);
        let bytes = msg.bytes(
            to_user,
            "sip:1201@127.0.0.1",
            self.sock.local_addr().unwrap(),
            &call_id,
        );
        self.exchange(bytes, registrar).await
    }

    /// Send the MESSAGE of an active call's dialog: the Call-ID and tags of the call that went
    /// through the registrar, from the registrar's address.
    async fn send_in_dialog(&mut self, msg: &Msg, dialog: &Dialog) -> Response {
        let bytes = msg.bytes(
            "1002",
            "sip:1001@127.0.0.1",
            self.sock.local_addr().unwrap(),
            &dialog.call_id,
        );
        let text = String::from_utf8(bytes).unwrap();
        let lines: Vec<String> = text
            .split("\r\n")
            .map(|line| {
                if line.starts_with("From:") {
                    format!("From: {}", dialog.from)
                } else if line.starts_with("To:") {
                    format!("To: {}", dialog.to)
                } else {
                    line.to_string()
                }
            })
            .collect();
        self.exchange(lines.join("\r\n").into_bytes(), true).await
    }

    async fn exchange(&mut self, bytes: Vec<u8>, registrar: bool) -> Response {
        if registrar {
            self.from_registrar.send_to(&bytes, self.to).await.unwrap();
        } else {
            self.sock.send_to(&bytes, self.to).await.unwrap();
        }
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, _) = tokio::time::timeout(WAIT, self.sock.recv_from(&mut buf))
                .await
                .expect("no answer")
                .unwrap();
            if let Ok(SipMessage::Response(r)) = parse(&buf[..n])
                && r.status >= 200
            {
                return r;
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum State {
    Idle,
    Ringing,
    InCall,
    /// This phone dialled and the far end rings: the INVITE is not answered.
    Calling,
    /// This phone dialled and the far end answered.
    InOutgoingCall,
}

/// A phone `1002` in `state` (a call from 1001 rings or runs), and a probe aimed at it.
async fn phone_in(state: State, registrar: &Registrar) -> (Side, Side, Probe) {
    let mut b = Side::start("1002", registrar, default_message_types()).await;
    let a = Side::start("1001", registrar, default_message_types()).await;
    let mut a = a;
    if matches!(state, State::Calling | State::InOutgoingCall) {
        b.phone.dial("1001", false).unwrap();
        let PhoneEvent::Incoming { call, .. } =
            a.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await
        else {
            unreachable!()
        };
        b.until(|e| matches!(e, PhoneEvent::Ringing { .. })).await;
        if matches!(state, State::InOutgoingCall) {
            a.phone.answer(call, false).unwrap();
            b.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
        }
    } else if !matches!(state, State::Idle) {
        a.phone.dial("1002", false).unwrap();
        let PhoneEvent::Incoming { call, .. } =
            b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await
        else {
            unreachable!()
        };
        if matches!(state, State::InCall) {
            b.phone.answer(call, false).unwrap();
            b.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
        }
    }
    let probe = Probe::new(registrar, "1002").await;
    (a, b, probe)
}

#[tokio::test]
async fn an_allowed_message_from_the_registrar_gets_200_and_one_event_with_the_exact_bytes_whether_the_phone_is_idle_ringing_or_in_a_call()
 {
    for state in [
        State::Idle,
        State::Ringing,
        State::InCall,
        State::Calling,
        State::InOutgoingCall,
    ] {
        let registrar = Registrar::start().await;
        let (_a, mut b, mut probe) = phone_in(state, &registrar).await;
        let answer = probe.send(&Msg::text("привіт 👋"), "1002", true).await;
        assert_eq!(answer.status, 200, "{state:?}: {answer:?}");
        let event = b
            .until(|e| matches!(e, PhoneEvent::MessageReceived { .. }))
            .await;
        assert_eq!(
            event,
            PhoneEvent::MessageReceived {
                from: "sip:1201@127.0.0.1".into(),
                display_name: Some("Alice".into()),
                content_type: "text/plain; charset=UTF-8".into(),
                body: "привіт 👋".as_bytes().to_vec(),
                date: Some("Sat, 05 Dec 2026 10:00:00 GMT".into()),
            },
            "{state:?}"
        );
        let saw = |f: fn(&PhoneEvent) -> bool| b.log.iter().any(f);
        let rings = saw(|e| matches!(e, PhoneEvent::Incoming { .. }));
        let runs = saw(|e| matches!(e, PhoneEvent::Answered { .. }));
        let dials = saw(|e| matches!(e, PhoneEvent::Calling { .. }));
        assert_eq!(
            (rings, dials, runs),
            match state {
                State::Idle => (false, false, false),
                State::Ringing => (true, false, false),
                State::InCall => (true, false, true),
                State::Calling => (false, true, false),
                State::InOutgoingCall => (false, true, true),
            },
            "the phone was not in {state:?}"
        );
        let count = b
            .log
            .iter()
            .filter(|e| matches!(e, PhoneEvent::MessageReceived { .. }))
            .count();
        assert_eq!(count, 1, "{state:?}");
    }
}

#[tokio::test]
async fn a_message_from_an_address_that_is_not_the_registrars_gets_403_and_no_event() {
    let registrar = Registrar::start().await;
    let (_a, mut b, mut probe) = phone_in(State::Idle, &registrar).await;
    let answer = probe.send(&Msg::text("hello"), "1002", false).await;
    assert_eq!(answer.status, 403, "{answer:?}");
    b.no_message().await;
}

#[tokio::test]
async fn a_type_that_is_not_allowed_gets_415_with_accept_and_a_body_over_the_cap_gets_413_and_neither_gives_an_event()
 {
    let registrar = Registrar::start().await;
    let (_a, mut b, mut probe) = phone_in(State::Idle, &registrar).await;
    let refused = |content_type, body: Vec<u8>| Msg {
        content_type,
        body,
        ..Msg::text("")
    };
    for (msg, status) in [
        (refused("application/octet-stream", vec![1, 2, 3]), 415),
        (
            refused("text/plain; charset=latin1", b"caf\xe9".to_vec()),
            415,
        ),
        (refused("text/plain", vec![b'x'; 1301]), 413),
    ] {
        let answer = probe.send(&msg, "1002", true).await;
        assert_eq!(answer.status, status, "{}: {answer:?}", msg.content_type);
        if status == 415 {
            assert_eq!(answer.headers.get("Accept"), Some("text/plain"));
        }
    }
    b.no_message().await;
}

#[tokio::test]
async fn the_31st_message_of_a_sender_in_a_minute_gets_503_with_retry_after_and_no_event() {
    let registrar = Registrar::start().await;
    let (_a, mut b, mut probe) = phone_in(State::Idle, &registrar).await;
    for n in 1..=30 {
        let answer = probe.send(&Msg::text(&format!("m{n}")), "1002", true).await;
        assert_eq!(answer.status, 200, "message {n}: {answer:?}");
    }
    let answer = probe.send(&Msg::text("m31"), "1002", true).await;
    assert_eq!(answer.status, 503, "{answer:?}");
    assert_eq!(answer.headers.get("Retry-After"), Some("2"));
    let mut told = 0;
    while told < 30 {
        b.until(|e| matches!(e, PhoneEvent::MessageReceived { .. }))
            .await;
        told += 1;
    }
    b.no_message().await;
}

/// An E2E MESSAGE as it goes on the wire: the envelope under text/plain.
fn e2e_msg(content_type: &str, body: &[u8]) -> Msg {
    let inner = MediaType::parse(content_type).unwrap();
    Msg {
        display_name: None,
        content_type: "text/plain; charset=UTF-8",
        body: wisesip_sip::envelope::wrap(&inner, body),
        date: None,
    }
}

fn e2e_allowlist() -> Vec<MediaType> {
    let mut types = default_message_types();
    types.extend(
        wisesip_core::E2E_MESSAGE_TYPES
            .iter()
            .map(|t| MediaType::parse(t).unwrap()),
    );
    types
}

// 50 texts each way make about 105 MESSAGEs to a phone (texts, receipts, key messages).
#[tokio::test]
async fn a_sender_may_send_120_e2e_messages_at_once_where_text_plain_stops_at_30() {
    let registrar = Registrar::start().await;
    let mut b = Side::start("1002", &registrar, e2e_allowlist()).await;
    let _a = Side::start("1001", &registrar, default_message_types()).await;
    let mut probe = Probe::new(&registrar, "1002").await;
    for n in 1..=120 {
        let (ct, body) = if n % 2 == 0 {
            ("application/vnd.wisesip.olm", format!("olm{n}"))
        } else {
            ("application/vnd.wisesip.keys+json", format!("keys{n}"))
        };
        let answer = probe
            .send(&e2e_msg(ct, body.as_bytes()), "1002", true)
            .await;
        assert_eq!(answer.status, 200, "e2e message {n}: {answer:?}");
    }
    let mut told = 0;
    while told < 120 {
        b.until(|e| matches!(e, PhoneEvent::MessageReceived { .. }))
            .await;
        told += 1;
    }
}

#[tokio::test]
async fn the_e2e_bucket_is_bounded_and_does_not_touch_the_text_plain_bucket() {
    let registrar = Registrar::start().await;
    let _b = Side::start("1002", &registrar, e2e_allowlist()).await;
    let _a = Side::start("1001", &registrar, default_message_types()).await;
    let mut probe = Probe::new(&registrar, "1002").await;
    let mut first_503 = None;
    for n in 1..=400 {
        let answer = probe
            .send(&e2e_msg("application/vnd.wisesip.olm", b"x"), "1002", true)
            .await;
        if answer.status == 503 {
            first_503 = Some(n);
            break;
        }
        assert_eq!(answer.status, 200, "e2e message {n}: {answer:?}");
    }
    let at = first_503.expect("the E2E bucket runs dry");
    assert!((201..=230).contains(&at), "first 503 at message {at}");
    // The text/plain bucket of the same sender is untouched: it still has its 30.
    for n in 1..=30 {
        let answer = probe.send(&Msg::text(&format!("t{n}")), "1002", true).await;
        assert_eq!(answer.status, 200, "text {n}: {answer:?}");
    }
    let answer = probe.send(&Msg::text("t31"), "1002", true).await;
    assert_eq!(answer.status, 503, "{answer:?}");
}

#[tokio::test]
async fn a_display_name_with_a_control_character_arrives_with_a_question_mark_in_its_place() {
    let registrar = Registrar::start().await;
    let (_a, mut b, mut probe) = phone_in(State::Idle, &registrar).await;
    let msg = Msg {
        display_name: Some("Al\x07ice"),
        ..Msg::text("hi")
    };
    let answer = probe.send(&msg, "1002", true).await;
    assert_eq!(answer.status, 200, "{answer:?}");
    let PhoneEvent::MessageReceived { display_name, .. } = b
        .until(|e| matches!(e, PhoneEvent::MessageReceived { .. }))
        .await
    else {
        unreachable!()
    };
    assert_eq!(display_name.as_deref(), Some("Al?ice"));
}

/// A MESSAGE that comes while the phone registers is answered 200 at once, and its event is
/// told before `Registered`: the queue that reads the requests during the REGISTER hands the
/// MESSAGE to the same receiver, and the phone's task tells it as it comes.
#[tokio::test]
async fn a_message_that_comes_while_the_phone_registers_gets_200_and_its_event_comes_before_registered()
 {
    let registrar = Registrar::start_holding(true).await;
    let mut b = Side::begin("1002", &registrar, default_message_types()).await;
    registrar.seen("1002").await;
    let mut probe = Probe::new(&registrar, "1002").await;
    let answer = probe.send(&Msg::text("early"), "1002", true).await;
    assert_eq!(answer.status, 200, "{answer:?}");
    registrar.release();
    b.until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    let told: Vec<&'static str> = b
        .log
        .iter()
        .map(|e| match e {
            PhoneEvent::MessageReceived { .. } => "message",
            PhoneEvent::Registered { .. } => "registered",
            _ => "other",
        })
        .collect();
    assert_eq!(told, ["message", "registered"]);
}

#[tokio::test]
async fn a_message_inside_the_dialog_of_an_active_call_gets_200_and_its_event_and_the_call_stays_active()
 {
    let registrar = Registrar::start().await;
    let (_a, mut b, mut probe) = phone_in(State::InCall, &registrar).await;
    let dialog = registrar.dialog().await;
    let answer = probe
        .send_in_dialog(&Msg::text("in the call"), &dialog)
        .await;
    assert_eq!(answer.status, 200, "{answer:?}");
    let PhoneEvent::MessageReceived { body, from, .. } = b
        .until(|e| matches!(e, PhoneEvent::MessageReceived { .. }))
        .await
    else {
        unreachable!()
    };
    assert_eq!(body, b"in the call");
    assert_eq!(from, "sip:1001@127.0.0.1");
    assert!(b.phone.current_call().is_some(), "the call is not active");
    assert!(
        !b.log.iter().any(|e| matches!(e, PhoneEvent::Ended { .. })),
        "{:?}",
        b.log
    );
}

#[tokio::test]
async fn an_empty_body_and_an_envelope_with_an_empty_payload_get_400_and_no_event() {
    let registrar = Registrar::start().await;
    let mut b = Side::start(
        "1002",
        &registrar,
        ["text/plain", "application/json"]
            .iter()
            .map(|t| MediaType::parse(t).unwrap())
            .collect(),
    )
    .await;
    let mut probe = Probe::new(&registrar, "1002").await;
    // The builder refuses an empty body, so the request is built with one byte and cut.
    let bytes = Msg::text("x").bytes(
        "1002",
        "sip:1201@127.0.0.1",
        probe.sock.local_addr().unwrap(),
        "empty@probe",
    );
    let text = String::from_utf8(bytes).unwrap();
    let empty = text
        .replace("Content-Length: 1\r\n", "Content-Length: 0\r\n")
        .strip_suffix('x')
        .unwrap()
        .to_string();
    let answer = probe.exchange(empty.into_bytes(), true).await;
    assert_eq!(answer.status, 400, "empty body: {answer:?}");
    let envelope = Msg {
        content_type: "text/plain; charset=UTF-8",
        body: b"WSENV/1\nContent-Type: application/json\n\n".to_vec(),
        ..Msg::text("")
    };
    let answer = probe.send(&envelope, "1002", true).await;
    assert_eq!(answer.status, 400, "empty envelope: {answer:?}");
    b.no_message().await;
}

#[tokio::test]
async fn a_phone_with_an_empty_allowlist_refuses_every_message_with_415_and_no_event() {
    let registrar = Registrar::start().await;
    let mut b = Side::start("1002", &registrar, Vec::new()).await;
    let mut probe = Probe::new(&registrar, "1002").await;
    let answer = probe.send(&Msg::text("hello"), "1002", true).await;
    assert_eq!(answer.status, 415, "{answer:?}");
    b.no_message().await;
}
