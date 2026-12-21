//! Messages of a type other than text/plain go in the WSENV/1 envelope: a phone wraps what it
//! sends and unwraps what it takes. A scripted registrar on loopback registers the phones and
//! forwards their MESSAGEs (as it would be a proxy), keeping a copy of each as it went.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::UdpSocket, sync::mpsc};
use wisesip_core::{
    Account, AudioFeed, Client, CommandError, Driver, Phone, PhoneConfig, PhoneEvent, PhoneHandle,
    PhoneMedia, Transport, UdpTransport, VideoFeed, default_message_types,
};
use wisesip_sip::{
    Address, Method, Request, Response, SipMessage, Uri,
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

fn types(list: &[&str]) -> Vec<MediaType> {
    list.iter().map(|t| MediaType::parse(t).unwrap()).collect()
}

/// A registrar that is also a proxy: it forwards every request to the registered user it names.
struct Registrar {
    sock: Arc<UdpSocket>,
    users: Arc<Mutex<HashMap<String, SocketAddr>>>,
    /// The MESSAGEs that went through it.
    taken: Arc<Mutex<Vec<Request>>>,
}

impl Registrar {
    async fn start() -> Registrar {
        let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
        let users: Arc<Mutex<HashMap<String, SocketAddr>>> = Arc::default();
        let taken: Arc<Mutex<Vec<Request>>> = Arc::default();
        let (task_sock, task_taken, task_users) = (sock.clone(), taken.clone(), users.clone());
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
                        let mut ok = Response::for_request(&req, 200, "OK");
                        ok.headers.push("Expires", "300");
                        task_sock
                            .send_to(&SipMessage::Response(ok).to_bytes(), from)
                            .await
                            .unwrap();
                    }
                    SipMessage::Request(req) => {
                        if req.method == Method::Message {
                            task_taken.lock().unwrap().push(req.clone());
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
                        let via = &response.headers.via().unwrap()[0];
                        let to: SocketAddr = format!("{}:{}", via.host, via.port.unwrap_or(5060))
                            .parse()
                            .unwrap();
                        task_sock.send_to(&buf[..n], to).await.unwrap();
                    }
                }
            }
        });
        Registrar { sock, users, taken }
    }

    /// Send a MESSAGE as written (no wrapping) from the registrar's address to the phone of
    /// `to_user`, and return the status of the answer, read on a socket of its own.
    async fn inject(&self, to_user: &str, content_type: &str, body: &[u8]) -> u16 {
        let probe = UdpSocket::bind(LOOPBACK).await.unwrap();
        let from = Address {
            display_name: None,
            uri: Uri::new("sip:1201@127.0.0.1"),
            params: Vec::new(),
        };
        let mut request = message_request(
            &from,
            &format!("sip:{to_user}@127.0.0.1"),
            "inject@probe",
            1,
            &MediaType::parse(content_type).unwrap(),
            body,
            true,
        )
        .unwrap();
        request.headers.push(
            "Via",
            format!(
                "SIP/2.0/UDP {};branch=z9hG4bKinject",
                probe.local_addr().unwrap()
            ),
        );
        let to = self.users.lock().unwrap()[to_user];
        self.sock
            .send_to(&SipMessage::Request(request).to_bytes(), to)
            .await
            .unwrap();
        let mut buf = vec![0u8; 65535];
        let (n, _) = tokio::time::timeout(WAIT, probe.recv_from(&mut buf))
            .await
            .expect("no answer")
            .unwrap();
        match parse(&buf[..n]).unwrap() {
            SipMessage::Response(r) => r.status,
            other => panic!("not a response: {other:?}"),
        }
    }

    fn taken(&self) -> Vec<Request> {
        self.taken.lock().unwrap().clone()
    }
}

struct Side {
    phone: PhoneHandle,
    events: mpsc::UnboundedReceiver<PhoneEvent>,
    log: Vec<PhoneEvent>,
}

impl Side {
    async fn start(user: &str, registrar: &Registrar, message_types: Vec<MediaType>) -> Side {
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
                    port: registrar.sock.local_addr().unwrap().port(),
                    transport: Transport::Udp,
                },
                media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
                answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
                session_expires: None,
                message_types,
            },
            media,
        );
        let mut side = Side {
            phone,
            events,
            log: Vec::new(),
        };
        side.until(|e| matches!(e, PhoneEvent::Registered { .. }))
            .await;
        side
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

    /// No message is received within a short while.
    async fn no_message(&mut self) {
        let waited = tokio::time::timeout(
            Duration::from_millis(300),
            self.until(|e| matches!(e, PhoneEvent::MessageReceived { .. })),
        )
        .await;
        assert!(waited.is_err(), "a message came: {waited:?}");
    }
}

const JSON: &[u8] = b"{\"text\":\"\xd0\xbf\xd1\x80\xd0\xb8\xd0\xb2\xd1\x96\xd1\x82\"}";

#[tokio::test]
async fn a_json_message_goes_as_text_plain_and_arrives_as_json_with_the_exact_bytes() {
    let registrar = Registrar::start().await;
    let mut a = Side::start("1201", &registrar, default_message_types()).await;
    let mut b = Side::start("1202", &registrar, types(&["application/json"])).await;

    let id = a
        .phone
        .send_message("1202", "application/json", JSON)
        .unwrap();

    let sent = a
        .until(|e| matches!(e, PhoneEvent::MessageSent { .. }))
        .await;
    assert!(matches!(sent, PhoneEvent::MessageSent { message, status: 200 } if message == id));
    let got = b
        .until(|e| matches!(e, PhoneEvent::MessageReceived { .. }))
        .await;
    let PhoneEvent::MessageReceived {
        content_type, body, ..
    } = got
    else {
        unreachable!()
    };
    assert_eq!(content_type, "application/json");
    assert_eq!(body, JSON);
    let wire = registrar.taken();
    assert_eq!(wire.len(), 1);
    assert_eq!(
        wire[0].headers.get("Content-Type"),
        Some("text/plain; charset=UTF-8")
    );
    assert!(wire[0].body.starts_with(b"WSENV/1\n"));
}

#[tokio::test]
async fn a_receiver_that_allows_only_text_plain_answers_415_to_an_enveloped_json_and_tells_nothing()
{
    let registrar = Registrar::start().await;
    let mut a = Side::start("1201", &registrar, default_message_types()).await;
    let mut b = Side::start("1202", &registrar, default_message_types()).await;

    a.phone
        .send_message("1202", "application/json", JSON)
        .unwrap();

    let failed = a
        .until(|e| matches!(e, PhoneEvent::MessageFailed { .. }))
        .await;
    assert!(matches!(
        failed,
        PhoneEvent::MessageFailed {
            status: Some(415),
            ..
        }
    ));
    b.no_message().await;
}

#[tokio::test]
async fn a_broken_envelope_gets_400_and_tells_nothing() {
    let registrar = Registrar::start().await;
    let _a = Side::start("1201", &registrar, default_message_types()).await;
    let mut b = Side::start(
        "1202",
        &registrar,
        types(&["application/json", "text/plain"]),
    )
    .await;

    // A phone wraps any text that looks like an envelope, so these are sent from the registrar.
    for body in [
        &b"WSENV/1\nContent-Type: application/json\n\nnot*base64"[..],
        b"WSENV/1\n\neyJhIjoxfQ==",
    ] {
        assert_eq!(
            registrar
                .inject("1202", "text/plain; charset=UTF-8", body)
                .await,
            400
        );
    }
    b.no_message().await;
}

#[tokio::test]
async fn a_raw_body_that_wraps_to_more_than_the_udp_cap_is_an_invalid_argument() {
    let registrar = Registrar::start().await;
    let a = Side::start("1201", &registrar, default_message_types()).await;

    let raw = vec![0xA5u8; 1000];
    assert_eq!(
        a.phone
            .send_message("1202", "application/octet-stream", &raw),
        Err(CommandError::InvalidArgument)
    );
    // 900 raw bytes wrap to under 1300 and are accepted.
    assert!(
        a.phone
            .send_message("1202", "application/octet-stream", &raw[..900])
            .is_ok()
    );
}

#[tokio::test]
async fn a_text_that_looks_like_an_envelope_arrives_as_the_same_text_plain() {
    let registrar = Registrar::start().await;
    let a = Side::start("1201", &registrar, default_message_types()).await;
    let mut b = Side::start(
        "1202",
        &registrar,
        types(&["text/plain", "application/json"]),
    )
    .await;
    for text in [
        &b"WSENV/1\nContent-Type: application/json\n\neyJhIjoxfQ=="[..],
        b"WSENV/1\r\nContent-Type: application/json\r\n\r\neyJhIjoxfQ==",
    ] {
        a.phone.send_message("1202", "text/plain", text).unwrap();
        let got = b
            .until(|e| matches!(e, PhoneEvent::MessageReceived { .. }))
            .await;
        let PhoneEvent::MessageReceived {
            content_type, body, ..
        } = got
        else {
            unreachable!()
        };
        assert_eq!(content_type, "text/plain");
        assert_eq!(body, text);
    }
}
