//! The public address in the descriptions of a call: a real `Client` with a STUN server that says
//! what the test wants, against a scripted far end.

mod scripted;

use scripted::*;
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{net::UdpSocket, sync::mpsc, task::JoinHandle};
use wisesip_core::{
    AudioFeed, Client, Ice, ListenOptions, MediaEncryption, Phone, PhoneConfig, PhoneMedia,
    Transport, TurnServer, VideoFeed, VideoOptions,
};
use wisesip_ice::{Builder, Class, Message, stun::attr};
use wisesip_sip::{Method, SipMessage};

/// How long the public address may hold a call up, and what a busy machine adds.
const GATHERING: Duration = Duration::from_secs(1);
const SLACK: Duration = Duration::from_millis(600);

/// A router's outside: port n of the client is seen as `203.0.113.5`, port n - 7 for RTP (even) and
/// n - 1000 for RTCP.
fn mapped(from: SocketAddr) -> SocketAddr {
    let less = if from.port().is_multiple_of(2) {
        7
    } else {
        1000
    };
    format!("203.0.113.5:{}", from.port() - less)
        .parse()
        .unwrap()
}

struct Stun {
    port: u16,
    /// What came: a request or an indication, from which port, and when.
    seen: Arc<Mutex<Vec<(Class, u16, Instant)>>>,
    task: JoinHandle<()>,
}

impl Stun {
    async fn new(answers: bool) -> Stun {
        Stun::that(answers.then_some(mapped as fn(SocketAddr) -> SocketAddr)).await
    }

    /// `answer` gives the address that a client on this one is told.
    async fn that(answer: Option<fn(SocketAddr) -> SocketAddr>) -> Stun {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = socket.local_addr().unwrap().port();
        let seen: Arc<Mutex<Vec<_>>> = Arc::default();
        let log = seen.clone();
        let task = tokio::spawn(async move {
            let mut buf = [0u8; 1500];
            loop {
                let (n, from) = socket.recv_from(&mut buf).await.unwrap();
                let message = Message::parse(&buf[..n]).unwrap();
                let entry = (message.class(), from.port(), Instant::now());
                log.lock().unwrap().push(entry);
                if let Some(told) = answer.filter(|_| message.class() == Class::Request) {
                    let answer = Builder::new(Class::Success, 1, message.transaction())
                        .xor_address(attr::XOR_MAPPED_ADDRESS, told(from))
                        .finish(None, true)
                        .unwrap();
                    socket.send_to(&answer, from).await.unwrap();
                }
            }
        });
        Stun { port, seen, task }
    }

    fn count(&self, class: Class) -> usize {
        let seen = self.seen.lock().unwrap();
        seen.iter().filter(|(c, ..)| *c == class).count()
    }
}

impl Drop for Stun {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn client(server: &Server, stun: &Stun) -> Client {
    let client = server.client_with(MediaEncryption::Off).await.0;
    client
        .with_ice(Ice::On)
        .with_stun_server("127.0.0.1", stun.port)
}

const PLAIN: [&str; 2] = ["m=audio PORT RTP/AVP 0", "a=sendrecv"];

/// What the client offers in a call, and how long after the start of the call it came.
async fn offer_of(server: &Server, client: Client) -> (String, Duration) {
    let (progress, _kept) = mpsc::unbounded_channel();
    let start = Instant::now();
    let came = async {
        while server.requests(Method::Invite).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        start.elapsed()
    };
    let call = client.call(server.account(), call_options(), progress);
    let (report, came) = both(call, came).await;
    report.unwrap();
    let offer = server.requests(Method::Invite).remove(0).body;
    (String::from_utf8(offer.to_vec()).unwrap(), came)
}

/// The base ports of the host candidates in `description`, RTP then RTCP.
fn hosts(description: &str) -> Vec<u16> {
    let candidates = description
        .lines()
        .filter(|l| l.starts_with("a=candidate") && l.ends_with("typ host"));
    candidates
        .map(|l| l.split(' ').nth(5).unwrap().parse().unwrap())
        .collect()
}

/// `description` has both kinds of candidate for each of `components`, and names the public ones.
fn names_the_public_address(description: &str, components: usize) {
    let hosts = hosts(description);
    assert_eq!(hosts.len(), components, "{description}");
    for (component, base) in (1..).zip(&hosts) {
        let public = mapped(SocketAddr::from(([127, 0, 0, 1], *base)));
        let line = format!(
            " {component} UDP {} {} {} typ srflx raddr 127.0.0.1 rport {base}\r\n",
            (100 << 24) + (65535 << 8) + 256 - component,
            public.ip(),
            public.port()
        );
        assert!(description.contains(&line), "{line:?} in {description}");
    }
    assert!(description.contains("\r\nc=IN IP4 203.0.113.5\r\n"));
    assert_eq!(port_of(description, "audio"), hosts[0] - 7);
}

#[tokio::test]
async fn an_offer_names_the_public_address() {
    let (server, stun) = (server(Some(&PLAIN), None).await, Stun::new(true).await);
    let client = client(&server, &stun).await;
    let (offer, _) = offer_of(&server, client).await;
    names_the_public_address(&offer, 2);
    let rtcp = hosts(&offer)[1] - 1000;
    assert!(offer.contains(&format!("a=rtcp:{rtcp}\r\n")), "{offer}");
}

/// Given up after a second in all, for RTP and RTCP together.
#[tokio::test]
async fn a_silent_stun_server_delays_the_offer_by_a_second_at_most() {
    let (server, stun) = (server(Some(&PLAIN), None).await, Stun::new(false).await);
    let client = client(&server, &stun).await;
    let (offer, came) = offer_of(&server, client).await;
    assert!(stun.count(Class::Request) >= 2, "nobody asked");
    assert!(came < GATHERING + SLACK, "{came:?}");
    assert_eq!(hosts(&offer).len(), 2);
    assert!(!offer.contains("srflx") && offer.contains("\r\nc=IN IP4 127.0.0.1\r\n"));
}

/// An address that would hold the call or refuse its audio is no public address; and the client's
/// own is no other candidate.
#[tokio::test]
async fn an_answer_of_no_use_leaves_the_offer_as_it_is() {
    let told: [fn(SocketAddr) -> SocketAddr; 3] = [
        |_| "0.0.0.0:4000".parse().unwrap(),
        |_| "203.0.113.5:0".parse().unwrap(),
        |from| from,
    ];
    for told in told {
        let (server, stun) = (
            server(Some(&PLAIN), None).await,
            Stun::that(Some(told)).await,
        );
        let client = client(&server, &stun).await;
        let (offer, _) = offer_of(&server, client).await;
        assert_eq!(stun.count(Class::Request), 2);
        assert_eq!(hosts(&offer).len(), 2);
        assert!(
            !offer.contains("srflx") && offer.contains("c=IN IP4 127.0.0.1"),
            "{offer}"
        );
    }
}

#[tokio::test]
async fn a_stun_server_without_an_address_delays_nothing_for_longer() {
    let server = server(Some(&PLAIN), None).await;
    let client = server.client_with(MediaEncryption::Off).await.0;
    let client = client
        .with_ice(Ice::On)
        .with_stun_server("stun.invalid", 3478);
    let (offer, came) = offer_of(&server, client).await;
    assert!(came < GATHERING + SLACK, "{came:?}");
    assert_eq!(hosts(&offer).len(), 2);
}

#[tokio::test]
async fn without_ice_nobody_is_asked() {
    for options in [VideoOptions::default(), camera()] {
        let (server, stun) = (server(Some(&PLAIN), None).await, Stun::new(true).await);
        let client = client(&server, &stun).await.with_ice(Ice::Off);
        let (progress, _kept) = mpsc::unbounded_channel();
        let call = client.call_with_video(server.account(), call_options(), options, progress);
        to_its_end(call).await.unwrap();
        let offer = server.requests(Method::Invite).remove(0).body;
        let offer = String::from_utf8(offer.to_vec()).unwrap();
        assert!(offer.contains("c=IN IP4 127.0.0.1") && !offer.contains("candidate"));
        assert_eq!(stun.count(Class::Request), 0);
    }
}

/// `description` from its line for the video on.
fn of_video(description: &str) -> &str {
    &description[description.find("m=video").expect("no video")..]
}

/// The line for the video in `description` names what the router shows of the video's own port.
fn names_the_videos_public_address(description: &str, components: usize) {
    let video = of_video(description);
    assert_eq!(video.matches("typ srflx").count(), components, "{video}");
    let hosts = hosts(video);
    assert_eq!(hosts.len(), components);
    assert_eq!(port_of(description, "video"), hosts[0] - 7);
    assert_ne!(hosts[0], self::hosts(description)[0]);
}

#[tokio::test]
async fn an_offer_with_video_names_a_public_address_for_each() {
    let (server, stun) = (server(Some(&PLAIN), None).await, Stun::new(true).await);
    let client = client(&server, &stun).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let call = client.call_with_video(server.account(), call_options(), camera(), progress);
    to_its_end(call).await.unwrap();
    let offer = server.requests(Method::Invite).remove(0).body;
    let offer = String::from_utf8(offer.to_vec()).unwrap();
    names_the_videos_public_address(&offer, 2);
    let audio = &offer[..offer.find("m=video").unwrap()];
    names_the_public_address(audio, 2);
}

/// The two streams ask at the same time, so that a call with video goes out as soon as one without.
#[tokio::test]
async fn a_silent_stun_server_delays_an_offer_with_video_no_longer() {
    let (server, stun) = (server(Some(&PLAIN), None).await, Stun::new(false).await);
    let client = client(&server, &stun).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let start = Instant::now();
    let came = async {
        while server.requests(Method::Invite).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        start.elapsed()
    };
    let call = client.call_with_video(server.account(), call_options(), camera(), progress);
    let (report, came) = both(call, came).await;
    report.unwrap();
    assert!(stun.count(Class::Request) >= 4, "not all were asked for");
    assert!(came < GATHERING + SLACK, "{came:?}");
}

/// `client` with a TURN server at `turn`, which answers nothing.
fn with_silent_turn(client: Client, turn: &Stun) -> Client {
    client.with_turn_server(TurnServer {
        host: "127.0.0.1".into(),
        port: turn.port,
        transport: Transport::Udp,
        username: "anna".into(),
        password: "word".into(),
    })
}

/// Nor do two silent servers.
#[tokio::test]
async fn silent_stun_and_turn_servers_delay_an_offer_with_video_no_longer() {
    let (server, stun) = (server(Some(&PLAIN), None).await, Stun::new(false).await);
    let turn = Stun::new(false).await;
    let client = with_silent_turn(client(&server, &stun).await, &turn);
    let (progress, _kept) = mpsc::unbounded_channel();
    let start = Instant::now();
    let came = async {
        while server.requests(Method::Invite).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        start.elapsed()
    };
    let call = client.call_with_video(server.account(), call_options(), camera(), progress);
    let (report, came) = both(call, came).await;
    report.unwrap();
    for asked in [&stun, &turn] {
        assert!(asked.count(Class::Request) >= 4, "not all were asked for");
    }
    assert!(came < GATHERING + SLACK, "{came:?}");
}

const WITH_ICE: [&str; 6] = [
    "m=audio PORT RTP/AVP 0",
    "a=ice-ufrag:farend",
    "a=ice-pwd:the/far/ends/password+22",
    "a=candidate:1 1 UDP 2000 127.0.0.1 PORT typ host",
    "a=rtcp-mux",
    "a=sendrecv",
];

fn body(response: &wisesip_sip::Response) -> String {
    String::from_utf8(response.body.to_vec()).unwrap()
}

#[tokio::test]
async fn an_answer_names_the_public_address() {
    let (server, stun) = (server(None, Some(&WITH_ICE)).await, Stun::new(true).await);
    let client = client(&server, &stun).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let ok = listen_with(&server, client, progress, server.final_response()).await;
    names_the_public_address(&body(&ok), 1);
}

/// It has no ICE to try both with; RTCP's port is not the next one.
#[tokio::test]
async fn an_answer_to_a_far_end_without_ice_names_the_public_address_too() {
    let (server, stun) = (server(None, Some(&PLAIN)).await, Stun::new(true).await);
    let client = client(&server, &stun).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let ok = listen_with(&server, client, progress, server.final_response()).await;
    let answer = body(&ok);
    assert!(answer.contains("c=IN IP4 203.0.113.5\r\n"), "{answer}");
    assert!(!answer.contains("candidate") && !answer.contains("ice-"));
    let rtp = port_of(&answer, "audio") + 7;
    assert!(answer.contains(&format!("a=rtcp:{}\r\n", rtp + 1 - 1000)));
}

/// ICE that begins again gets new credentials of ours; where we receive has not changed.
#[tokio::test]
async fn a_restart_of_ice_is_answered_with_the_public_address() {
    let (server, stun) = (server(None, Some(&WITH_ICE)).await, Stun::new(true).await);
    let client = client(&server, &stun).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let script = async {
        let ok = server.final_response().await;
        let to = ok.headers.get("To").unwrap();
        let ack = request(server.port, Method::Ack, 1, to, "");
        server.send.send(ack).unwrap();
        let port = server.media.local_addr().unwrap().port();
        let again = description(port, &WITH_ICE)
            .replace("o=- 5 5", "o=- 5 6")
            .replace("farend", "another");
        let again = request(server.port, Method::Invite, 2, to, &again);
        server.send.send(again).unwrap();
        (body(&ok), body(&server.final_response_to(2).await))
    };
    let (first, second) = listen_with(&server, client, progress, script).await;
    assert!(second.contains("c=IN IP4 203.0.113.5\r\n"), "{second}");
    assert_eq!(port_of(&second, "audio"), port_of(&first, "audio"));
    assert_eq!(
        lines_of(&second, "a=candidate"),
        lines_of(&first, "a=candidate")
    );
    for of in ["a=ice-ufrag", "a=ice-pwd"] {
        let [first, second] = [&first, &second].map(|body| lines_of(body, of));
        assert!(
            first.len() == 1 && second.len() == 1 && first != second,
            "{of}"
        );
    }
}

fn lines_of<'a>(body: &'a str, name: &str) -> Vec<&'a str> {
    body.lines().filter(|line| line.starts_with(name)).collect()
}

/// What the far end offers with ICE for both.
fn with_video() -> Vec<&'static str> {
    let video = [
        "m=video PORT RTP/AVP 96",
        H264[0],
        H264[1],
        "a=ice-ufrag:farcam",
        "a=ice-pwd:the/far/ends/password+22",
        "a=candidate:1 1 UDP 2000 127.0.0.1 PORT typ host",
        "a=rtcp-mux",
        "a=sendrecv",
    ];
    [&WITH_ICE[..], &video].concat()
}

#[tokio::test]
async fn an_answer_with_video_names_a_public_address_for_each() {
    let (server, stun) = (
        server(None, Some(&with_video())).await,
        Stun::new(true).await,
    );
    let client = client(&server, &stun).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let ok = listen_with(&server, client, progress, server.final_response()).await;
    let answer = body(&ok);
    names_the_videos_public_address(&answer, 1);
    names_the_public_address(&answer[..answer.find("m=video").unwrap()], 1);
}

/// ICE begins again for one of the two: that one gets new credentials, and the other keeps its own.
#[tokio::test]
async fn a_restart_of_ice_for_one_stream_leaves_the_other_its_own() {
    for (again, kept) in [("farend", "video"), ("farcam", "audio")] {
        let (server, stun) = (
            server(None, Some(&with_video())).await,
            Stun::new(true).await,
        );
        let client = client(&server, &stun).await;
        let (progress, _kept) = mpsc::unbounded_channel();
        let script = async {
            let ok = server.final_response().await;
            let to = ok.headers.get("To").unwrap();
            let ack = request(server.port, Method::Ack, 1, to, "");
            server.send.send(ack).unwrap();
            let port = server.media.local_addr().unwrap().port();
            let again = description(port, &with_video())
                .replace("o=- 5 5", "o=- 5 6")
                .replace(again, "another");
            let again = request(server.port, Method::Invite, 2, to, &again);
            server.send.send(again).unwrap();
            (body(&ok), body(&server.final_response_to(2).await))
        };
        let (first, second) = listen_with(&server, client, progress, script).await;
        for kind in ["audio", "video"] {
            assert_eq!(port_of(&second, kind), port_of(&first, kind));
            let [first, second] = [&first, &second].map(|body| {
                let part = match kind {
                    "video" => of_video(body),
                    _ => &body[..body.find("m=video").unwrap()],
                };
                lines_of(part, "a=ice-ufrag")
            });
            assert!(first.len() == 1 && second.len() == 1);
            assert_eq!(first == second, kind == kept, "{first:?} {second:?}");
        }
    }
}

/// When the client answered the INVITE with `status`, if it has.
fn answered(server: &Server, cseq: &str, status: u16) -> bool {
    let seen = server.seen.lock().unwrap();
    seen.iter().any(|m| {
        matches!(m, SipMessage::Response(r)
            if r.status == status && r.headers.get("CSeq") == Some(cseq))
    })
}

async fn until_answered(server: &Server, cseq: &str, status: u16) -> Instant {
    let come = async {
        while !answered(server, cseq, status) {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    let come = tokio::time::timeout(Duration::from_secs(10), come);
    come.await
        .unwrap_or_else(|_| panic!("no {status} to {cseq}"));
    Instant::now()
}

/// The first request of the STUN server's marks the start of gathering.
async fn until_asked(stun: &Stun) -> Instant {
    let asked = async {
        loop {
            if let Some((.., at)) = stun.seen.lock().unwrap().first() {
                return *at;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    let asked = tokio::time::timeout(Duration::from_secs(10), asked);
    asked.await.expect("nobody asked the STUN server")
}

#[tokio::test]
async fn the_phone_rings_before_it_asks_and_answers_within_a_second() {
    let (server, stun) = (server(None, Some(&WITH_ICE)).await, Stun::new(false).await);
    let client = client(&server, &stun).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let script = async {
        let rang = until_answered(&server, "1 INVITE", 180).await;
        assert!(!answered(&server, "1 INVITE", 200), "it did not wait");
        let asked = until_asked(&stun).await;
        assert!(rang < asked + Duration::from_millis(200));
        let ok = server.final_response().await;
        assert!(asked.elapsed() < GATHERING + SLACK, "{:?}", asked.elapsed());
        assert_eq!((ok.status, hosts(&body(&ok)).len()), (200, 1));
    };
    listen_with(&server, client, progress, script).await;
}

#[tokio::test]
async fn with_video_and_a_silent_turn_server_too_it_rings_and_answers_as_soon() {
    let (server, stun) = (
        server(None, Some(&with_video())).await,
        Stun::new(false).await,
    );
    let turn = Stun::new(false).await;
    let client = with_silent_turn(client(&server, &stun).await, &turn);
    let (progress, _kept) = mpsc::unbounded_channel();
    let script = async {
        let rang = until_answered(&server, "1 INVITE", 180).await;
        assert!(!answered(&server, "1 INVITE", 200), "it did not wait");
        let asked = until_asked(&stun).await;
        assert!(rang < asked + Duration::from_millis(200));
        let ok = server.final_response().await;
        assert!(asked.elapsed() < GATHERING + SLACK, "{:?}", asked.elapsed());
        assert_eq!(hosts(of_video(&body(&ok))).len(), 1);
    };
    listen_with(&server, client, progress, script).await;
    for asked in [&stun, &turn] {
        assert!(asked.count(Class::Request) >= 2, "not all were asked for");
    }
}

/// The listener goes on: what ends the call is answered at once, not when gathering ends.
#[tokio::test]
async fn a_caller_who_gives_up_meanwhile_is_answered_at_once() {
    for method in [Method::Cancel, Method::Bye] {
        let (server, stun) = (server(None, Some(&WITH_ICE)).await, Stun::new(false).await);
        let client = client(&server, &stun).await;
        let (progress, _kept) = mpsc::unbounded_channel();
        let script = async {
            until_answered(&server, "1 INVITE", 180).await;
            let asked = until_asked(&stun).await;
            let ringing = server.seen.lock().unwrap().iter().find_map(|m| match m {
                SipMessage::Response(r) if r.status == 180 => {
                    Some(r.headers.get("To").unwrap().to_string())
                }
                _ => None,
            });
            let (cseq, to) = match method {
                Method::Bye => (2, ringing.unwrap()),
                _ => (1, "<sip:1001@example.com>".to_string()),
            };
            let mut end = request(server.port, method.clone(), cseq, &to, "");
            if method == Method::Cancel {
                // The transaction of the INVITE.
                end = String::from_utf8(end)
                    .unwrap()
                    .replace("srv1Cancel", "srv1Invite")
                    .into_bytes();
            }
            server.send.send(end).unwrap();
            until_answered(&server, "1 INVITE", 487).await;
            assert!(asked.elapsed() < Duration::from_millis(700));
            until_answered(&server, &format!("{cseq} {}", method.as_str()), 200).await;
        };
        listen_with(&server, client, progress, script).await;
    }
}

fn phone(server: &Server, client: Client) -> (wisesip_core::PhoneHandle, Events) {
    let config = PhoneConfig {
        account: server.account(),
        media_timeout: Duration::ZERO,
        answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
        session_expires: None,
        message_types: wisesip_core::default_message_types(),
    };
    let media = PhoneMedia {
        audio_feed: AudioFeed::new(),
        audio_tap: None,
        video_feed: VideoFeed::new(),
        video_tap: None,
    };
    Phone::start(client, config, media)
}

type Events = mpsc::UnboundedReceiver<wisesip_core::PhoneEvent>;

async fn until_event<T>(
    events: &mut Events,
    mut wanted: impl FnMut(wisesip_core::PhoneEvent) -> Option<T>,
) -> T {
    let come = async {
        loop {
            if let Some(found) = wanted(events.recv().await.expect("the phone has stopped")) {
                return found;
            }
        }
    };
    let come = tokio::time::timeout(Duration::from_secs(10), come);
    come.await.expect("the event did not come")
}

/// The answer that a user gives while the phone still asks goes out once it has asked. This offer has
/// no video, so it is the same when the user would take that too.
#[tokio::test]
async fn an_answer_given_meanwhile_waits_for_the_public_address() {
    for with_video in [false, true] {
        let (server, stun) = (server(None, Some(&WITH_ICE)).await, Stun::new(false).await);
        let client = client(&server, &stun).await;
        let (phone, mut events) = phone(&server, client);
        let call = until_event(&mut events, |event| match event {
            wisesip_core::PhoneEvent::Incoming { call, .. } => Some(call),
            _ => None,
        })
        .await;
        let asked = until_asked(&stun).await;
        phone.answer(call, with_video).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!answered(&server, "1 INVITE", 200), "it did not wait");
        let ok = server.final_response().await;
        assert_eq!(ok.status, 200);
        assert!(asked.elapsed() < GATHERING + SLACK);
    }
}

/// So does the answer with video, for both streams together.
#[tokio::test]
async fn an_answer_with_video_given_meanwhile_waits_no_longer() {
    let (server, stun) = (
        server(None, Some(&with_video())).await,
        Stun::new(false).await,
    );
    let client = client(&server, &stun).await;
    let (phone, mut events) = phone(&server, client);
    let call = until_event(&mut events, |event| match event {
        wisesip_core::PhoneEvent::Incoming { call, .. } => Some(call),
        _ => None,
    })
    .await;
    let asked = until_asked(&stun).await;
    phone.answer(call, true).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!answered(&server, "1 INVITE", 200), "it did not wait");
    let answer = body(&server.final_response().await);
    assert!(asked.elapsed() < GATHERING + SLACK);
    assert_eq!(hosts(of_video(&answer)).len(), 1, "{answer}");
}

#[tokio::test]
async fn an_answer_without_the_ice_setting_asks_nobody() {
    let (server, stun) = (server(None, Some(&WITH_ICE)).await, Stun::new(true).await);
    let client = client(&server, &stun).await.with_ice(Ice::Off);
    let (progress, _kept) = mpsc::unbounded_channel();
    let ok = listen_with(&server, client, progress, server.final_response()).await;
    assert!(body(&ok).contains("c=IN IP4 127.0.0.1"));
    assert_eq!(stun.count(Class::Request), 0);
}

#[tokio::test]
async fn a_hang_up_or_a_stop_while_it_asks_ends_our_call_with_nothing_sent() {
    for stop in [false, true] {
        let (server, stun) = (server(Some(&PLAIN), None).await, Stun::new(false).await);
        let client = client(&server, &stun).await;
        let (phone, mut events) = phone(&server, client);
        until_event(&mut events, |event| {
            matches!(event, wisesip_core::PhoneEvent::Registered { .. }).then_some(())
        })
        .await;
        let call = phone.dial("1003", false).unwrap();
        let asked = until_asked(&stun).await;
        if stop {
            phone.stop();
        } else {
            phone.hang_up(call).unwrap();
        }
        until_event(&mut events, |event| {
            matches!(event, wisesip_core::PhoneEvent::Ended { .. }).then_some(())
        })
        .await;
        assert!(asked.elapsed() < Duration::from_millis(700));
        tokio::time::sleep(GATHERING).await;
        assert!(server.requests(Method::Invite).is_empty());
    }
}

/// A router forgets a flow that nothing goes through; 30 s is the least that is usual. From the
/// moment the address is known, through ringing and the call, something goes out every 15 s.
#[tokio::test]
async fn the_routers_mappings_are_kept_while_the_phone_rings() {
    let (server, stun) = (server(None, Some(&WITH_ICE)).await, Stun::new(true).await);
    let client = client(&server, &stun).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let options = ListenOptions {
        answer_after: Duration::from_millis(18_000),
        ..listen_options()
    };
    let script = async {
        let asked = until_asked(&stun).await;
        tokio::time::sleep_until((asked + Duration::from_millis(16_300)).into()).await;
        assert!(!answered(&server, "1 INVITE", 200));
        let seen = stun.seen.lock().unwrap().clone();
        let ports = |wanted: Class| {
            let mut ports: Vec<_> = seen
                .iter()
                .filter(|(class, ..)| *class == wanted)
                .map(|(_, port, _)| *port)
                .collect();
            ports.sort();
            ports.dedup();
            ports
        };
        assert_eq!(ports(Class::Request).len(), 2);
        assert_eq!(ports(Class::Indication), ports(Class::Request));
        let early = seen.iter().filter(|(class, _, at)| {
            *class == Class::Indication && *at < asked + Duration::from_secs(14)
        });
        assert_eq!(early.count(), 0, "more often than every 15 s");
    };
    listen_by(options, &server, client, progress, script).await;
    // The call is over: so are its sockets.
    let before = stun.count(Class::Indication);
    tokio::time::sleep(Duration::from_millis(16_000)).await;
    assert_eq!(stun.count(Class::Indication), before);
}
