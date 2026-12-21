//! Messages a Phone sends: one task per message, one outcome event per id, whatever the phone
//! is doing. A scripted registrar on loopback registers the phones, forwards their calls, and
//! answers the MESSAGEs under test by a script (a status per target, and a delay).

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
use wisesip_sip::{Method, Request, Response, SipMessage, parse, timers::Timers};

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

/// What the registrar does with a MESSAGE to one target user.
#[derive(Clone, Copy)]
struct Script {
    status: u16,
    /// How long the answer is held back; `None` never answers.
    delay: Option<Duration>,
}

/// A registrar that is also a proxy, and that answers a MESSAGE itself, as scripted.
struct Registrar {
    sock: Arc<UdpSocket>,
    scripts: Arc<Mutex<HashMap<String, Script>>>,
    /// The MESSAGEs it has taken.
    taken: Arc<Mutex<Vec<Request>>>,
}

impl Registrar {
    async fn start() -> Registrar {
        let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
        let users: Arc<Mutex<HashMap<String, SocketAddr>>> = Arc::default();
        let scripts: Arc<Mutex<HashMap<String, Script>>> = Arc::default();
        let taken: Arc<Mutex<Vec<Request>>> = Arc::default();
        let (task_sock, task_scripts, task_taken) = (sock.clone(), scripts.clone(), taken.clone());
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
                        users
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
                    SipMessage::Request(req) if req.method == Method::Message => {
                        let script = task_scripts
                            .lock()
                            .unwrap()
                            .get(user_of(req.uri.as_str()))
                            .copied()
                            .unwrap_or(Script {
                                status: 200,
                                delay: Some(Duration::ZERO),
                            });
                        task_taken.lock().unwrap().push(req.clone());
                        let Some(delay) = script.delay else {
                            continue;
                        };
                        let sock = task_sock.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(delay).await;
                            let answer = Response::for_request(&req, script.status, "Scripted");
                            let _ = sock
                                .send_to(&SipMessage::Response(answer).to_bytes(), from)
                                .await;
                        });
                    }
                    SipMessage::Request(req) => {
                        let to = users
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
        Registrar {
            sock,
            scripts,
            taken,
        }
    }

    fn script(&self, user: &str, status: u16, delay: Option<Duration>) {
        self.scripts
            .lock()
            .unwrap()
            .insert(user.to_string(), Script { status, delay });
    }

    fn taken(&self) -> Vec<Request> {
        self.taken.lock().unwrap().clone()
    }

    fn addr(&self) -> SocketAddr {
        self.sock.local_addr().unwrap()
    }
}

struct Side {
    phone: PhoneHandle,
    events: mpsc::UnboundedReceiver<PhoneEvent>,
    log: Vec<PhoneEvent>,
}

impl Side {
    async fn start(user: &str, registrar: &Registrar) -> Side {
        let mut side = Side::begin(user, registrar).await;
        side.until(|e| matches!(e, PhoneEvent::Registered { .. }))
            .await;
        side
    }

    /// Start the phone and do not wait for its registration.
    async fn begin(user: &str, registrar: &Registrar) -> Side {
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
                message_types: default_message_types(),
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
}

#[tokio::test]
async fn a_message_the_far_end_takes_with_200_is_told_as_sent_with_the_id_send_message_returned() {
    let registrar = Registrar::start().await;
    let mut a = Side::start("1201", &registrar).await;
    let id = a
        .phone
        .send_message("1202", "text/plain; charset=UTF-8", "привіт 👋".as_bytes())
        .unwrap();
    let event = a
        .until(|e| {
            matches!(
                e,
                PhoneEvent::MessageSent { .. } | PhoneEvent::MessageFailed { .. }
            )
        })
        .await;
    assert_eq!(
        event,
        PhoneEvent::MessageSent {
            message: id,
            status: 200
        }
    );
    let taken = registrar.taken();
    assert_eq!(taken.len(), 1);
    assert_eq!(taken[0].body.as_ref(), "привіт 👋".as_bytes());
    assert_eq!(
        taken[0].headers.get("Content-Type"),
        Some("text/plain; charset=UTF-8")
    );
}

#[tokio::test]
async fn a_message_the_far_end_refuses_with_480_is_told_as_failed_with_that_status() {
    let registrar = Registrar::start().await;
    registrar.script("1202", 480, Some(Duration::ZERO));
    let mut a = Side::start("1201", &registrar).await;
    let id = a
        .phone
        .send_message("1202", "text/plain", b"hello")
        .unwrap();
    let event = a
        .until(|e| {
            matches!(
                e,
                PhoneEvent::MessageSent { .. } | PhoneEvent::MessageFailed { .. }
            )
        })
        .await;
    let PhoneEvent::MessageFailed {
        message,
        status,
        reason,
    } = event
    else {
        panic!("not a failure: {event:?}");
    };
    assert_eq!((message, status), (id, Some(480)));
    assert_eq!(reason, "Scripted");
}

#[tokio::test]
async fn a_message_sent_during_a_call_leaves_the_call_active_and_is_told_as_sent() {
    let registrar = Registrar::start().await;
    let mut a = Side::start("1201", &registrar).await;
    let mut b = Side::start("1202", &registrar).await;
    a.phone.dial("1202", false).unwrap();
    let PhoneEvent::Incoming { call, .. } =
        b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await
    else {
        unreachable!()
    };
    b.phone.answer(call, false).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    let id = a
        .phone
        .send_message("1203", "text/plain", b"in a call")
        .unwrap();
    let event = a
        .until(|e| {
            matches!(
                e,
                PhoneEvent::MessageSent { .. } | PhoneEvent::MessageFailed { .. }
            )
        })
        .await;
    assert_eq!(
        event,
        PhoneEvent::MessageSent {
            message: id,
            status: 200
        }
    );
    assert!(a.phone.current_call().is_some(), "the call is not active");
    assert!(
        !a.log.iter().any(|e| matches!(e, PhoneEvent::Ended { .. })),
        "{:?}",
        a.log
    );
}

#[tokio::test]
async fn a_message_still_in_flight_when_the_phone_stops_fails_before_stopped() {
    let registrar = Registrar::start().await;
    registrar.script("1202", 200, None);
    let mut a = Side::start("1201", &registrar).await;
    let id = a
        .phone
        .send_message("1202", "text/plain", b"never answered")
        .unwrap();
    // The registrar has the MESSAGE and is silent.
    while registrar.taken().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    a.phone.stop();
    a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    let outcomes: Vec<&PhoneEvent> = a
        .log
        .iter()
        .filter(|e| {
            matches!(
                e,
                PhoneEvent::MessageSent { .. } | PhoneEvent::MessageFailed { .. }
            )
        })
        .collect();
    assert!(
        matches!(outcomes[..], [PhoneEvent::MessageFailed { message, status: None, .. }] if *message == id),
        "{:?}",
        a.log
    );
    let at = |f: fn(&PhoneEvent) -> bool| a.log.iter().position(f).unwrap();
    assert!(
        at(|e| matches!(e, PhoneEvent::MessageFailed { .. }))
            < at(|e| matches!(e, PhoneEvent::Stopped))
    );
}

#[tokio::test]
async fn several_messages_in_flight_each_get_exactly_one_outcome_in_the_order_the_far_end_answers()
{
    let registrar = Registrar::start().await;
    registrar.script("slow", 200, Some(Duration::from_millis(400)));
    registrar.script("quick", 486, Some(Duration::ZERO));
    let mut a = Side::start("1201", &registrar).await;
    let slow = a.phone.send_message("slow", "text/plain", b"one").unwrap();
    let quick = a.phone.send_message("quick", "text/plain", b"two").unwrap();
    assert_ne!(slow, quick);
    let is_outcome = |e: &PhoneEvent| {
        matches!(
            e,
            PhoneEvent::MessageSent { .. } | PhoneEvent::MessageFailed { .. }
        )
    };
    let first = a.until(is_outcome).await;
    let second = a.until(is_outcome).await;
    assert!(
        matches!(first, PhoneEvent::MessageFailed { message, status: Some(486), .. } if message == quick),
        "{first:?}"
    );
    assert_eq!(
        second,
        PhoneEvent::MessageSent {
            message: slow,
            status: 200
        }
    );
    a.phone.stop();
    a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    assert_eq!(a.log.iter().filter(|e| is_outcome(e)).count(), 2);
}

#[tokio::test]
async fn a_message_the_phone_cannot_take_is_refused_at_once_and_no_packet_goes_out() {
    let registrar = Registrar::start().await;
    registrar.script("1202", 200, None);
    let mut a = Side::start("1201", &registrar).await;
    let send = |target: &str, content_type: &str, body: &[u8]| {
        a.phone.send_message(target, content_type, body)
    };
    assert_eq!(
        send("1202", "text", b"x"),
        Err(CommandError::InvalidArgument)
    );
    assert_eq!(
        send("1202", "text/plain", b""),
        Err(CommandError::InvalidArgument)
    );
    assert_eq!(
        send("", "text/plain", b"x"),
        Err(CommandError::InvalidArgument)
    );
    assert_eq!(
        send("1202", "text/plain", &[b'x'; 1301]),
        Err(CommandError::InvalidArgument)
    );
    assert!(send("1202", "text/plain", &[b'x'; 1300]).is_ok());
    a.phone.stop();
    a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    assert_eq!(
        a.phone.send_message("1202", "text/plain", b"x"),
        Err(CommandError::Stopped)
    );
    // Only the one that was fine went out.
    assert_eq!(registrar.taken().len(), 1);
}

#[tokio::test]
async fn a_phone_that_is_not_registered_yet_refuses_a_message() {
    let registrar = Registrar::start().await;
    let a = Side::begin("1201", &registrar).await;
    assert_eq!(
        a.phone.send_message("1202", "text/plain", b"x"),
        Err(CommandError::NotRegistered)
    );
    assert!(registrar.taken().is_empty());
}
