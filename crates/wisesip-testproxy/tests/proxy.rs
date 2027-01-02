//! The test proxy with two Core `Phone`s over real loopback sockets.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{sync::mpsc, task::JoinHandle};
use wisesip_core::{
    Account, AudioFeed, AudioTap, Client, Driver, Phone, PhoneConfig, PhoneEvent, PhoneHandle,
    PhoneMedia, Transport, UdpTransport, VideoFeed, VideoTap,
};
use wisesip_testproxy::TestProxy;
use wisesip_video::Camera;

const WAIT: Duration = Duration::from_secs(10);

struct Side {
    phone: PhoneHandle,
    events: mpsc::UnboundedReceiver<PhoneEvent>,
    log: Vec<PhoneEvent>,
    audio: AudioFeed,
    video: VideoFeed,
    heard: Arc<AtomicUsize>,
    seen: Arc<AtomicUsize>,
}

async fn start(user: &str, domain: &str, port: u16) -> Side {
    let t = UdpTransport::bind("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let client = Client::new(Driver::start(t));
    let heard = Arc::new(AtomicUsize::new(0));
    let seen = Arc::new(AtomicUsize::new(0));
    let (h, s) = (heard.clone(), seen.clone());
    let audio_tap: AudioTap = Arc::new(move |frame| {
        h.fetch_add(frame.len(), Ordering::SeqCst);
    });
    let video_tap: VideoTap = Arc::new(move |_| {
        s.fetch_add(1, Ordering::SeqCst);
    });
    let media = PhoneMedia {
        audio_feed: AudioFeed::new(),
        audio_tap: Some(audio_tap),
        video_feed: VideoFeed::new(),
        video_tap: Some(video_tap),
    };
    let (audio, video) = (media.audio_feed.clone(), media.video_feed.clone());
    let (phone, events) = Phone::start(
        client,
        PhoneConfig {
            account: Account {
                outbound_proxy: None,
                user: user.into(),
                password: "secret".into(),
                domain: domain.into(),
                port,
                transport: Transport::Udp,
            },
            media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
            answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
            session_expires: None,
            message_types: wisesip_core::default_message_types(),
        },
        media,
    );
    Side {
        phone,
        events,
        log: Vec::new(),
        audio,
        video,
        heard,
        seen,
    }
}

impl Side {
    async fn until(&mut self, done: impl Fn(&PhoneEvent) -> bool) -> PhoneEvent {
        self.until_within(WAIT, done).await
    }

    async fn until_within(
        &mut self,
        within: Duration,
        done: impl Fn(&PhoneEvent) -> bool,
    ) -> PhoneEvent {
        loop {
            let event = tokio::time::timeout(within, self.events.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out; saw {:?}", self.log))
                .unwrap_or_else(|| panic!("closed; saw {:?}", self.log));
            self.log.push(event.clone());
            if done(&event) {
                return event;
            }
        }
    }

    /// Push a microphone and a camera into the phone until the returned guard is dropped.
    fn pump(&self) -> Pump {
        let (audio, video) = (self.audio.clone(), self.video.clone());
        Pump(vec![
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_millis(20));
                loop {
                    tick.tick().await;
                    audio.push(&[1000; 160]);
                }
            }),
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_micros(66_667));
                for counter in 0..=u32::MAX {
                    tick.tick().await;
                    video.push(Camera::frame(counter));
                }
            }),
        ])
    }
}

struct Pump(Vec<JoinHandle<()>>);

impl Drop for Pump {
    fn drop(&mut self) {
        self.0.iter().for_each(JoinHandle::abort);
    }
}

async fn registered(user: &str, proxy: &TestProxy) -> Side {
    let mut side = start(user, "127.0.0.1", proxy.addr().port()).await;
    side.until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    side
}

async fn wait_for(what: &str, condition: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !condition() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn two_registered_phones_make_a_video_call_with_media_and_the_proxy_saw_both_registers_before_the_invite()
 {
    let proxy = TestProxy::start(0).unwrap();
    let mut a = registered("1001", &proxy).await;
    let mut b = registered("1002", &proxy).await;
    let (_pa, _pb) = (a.pump(), b.pump());

    a.phone.dial("1002", true).unwrap();
    let PhoneEvent::Incoming { call, .. } =
        b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await
    else {
        unreachable!()
    };
    b.phone.answer(call, true).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    wait_for("media at both taps", || {
        [&a, &b]
            .iter()
            .all(|s| s.heard.load(Ordering::SeqCst) > 1600 && s.seen.load(Ordering::SeqCst) > 3)
    })
    .await;

    let got = proxy.received();
    let register_of = |user: &str| {
        got.iter()
            .position(|m| m.starts_with("REGISTER ") && m.contains(&format!("To: <sip:{user}@")))
    };
    let invite = got
        .iter()
        .position(|m| m.starts_with("INVITE "))
        .expect("an INVITE was received");
    assert!(register_of("1001").expect("REGISTER of 1001") < invite);
    assert!(register_of("1002").expect("REGISTER of 1002") < invite);
}

#[tokio::test]
async fn a_user_whose_name_starts_with_nine_is_refused_with_403() {
    let proxy = TestProxy::start(0).unwrap();
    let mut phone = start("9001", "127.0.0.1", proxy.addr().port()).await;
    let failed = phone
        .until(|e| {
            matches!(
                e,
                PhoneEvent::Registered { .. } | PhoneEvent::RegistrationFailed { .. }
            )
        })
        .await;
    assert!(
        matches!(
            failed,
            PhoneEvent::RegistrationFailed {
                status: Some(403),
                ..
            }
        ),
        "got {failed:?}"
    );
}

fn ended_not_found(event: &PhoneEvent) -> bool {
    matches!(
        event,
        PhoneEvent::Ended {
            end: wisesip_core::CallEnd::NotFound,
            ..
        }
    )
}

#[tokio::test]
async fn a_dial_to_a_user_nobody_registered_or_who_has_stopped_ends_with_not_found_within_two_seconds()
 {
    let proxy = TestProxy::start(0).unwrap();
    let mut a = registered("1001", &proxy).await;
    let mut b = registered("1002", &proxy).await;

    a.phone.dial("4040", false).unwrap();
    a.until_within(Duration::from_secs(2), ended_not_found)
        .await;

    b.phone.stop();
    b.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    a.phone.dial("1002", false).unwrap();
    a.until_within(Duration::from_secs(2), ended_not_found)
        .await;
}

#[tokio::test]
async fn the_program_prints_the_port_it_listens_on_as_its_first_line_and_a_phone_registers_there() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    struct Kill(std::process::Child);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut child = Kill(
        Command::new(env!("CARGO_BIN_EXE_wisesip-testproxy"))
            .args(["--port", "0"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(child.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port: u16 = line
        .trim_end()
        .strip_prefix("LISTENING ")
        .unwrap_or_else(|| panic!("first line was {line:?}"))
        .parse()
        .unwrap();
    assert_ne!(port, 0);

    let mut phone = start("1001", "127.0.0.1", port).await;
    phone
        .until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
}

#[tokio::test]
async fn a_deaf_proxy_drops_everything_and_keeps_nothing_until_it_hears_again() {
    let proxy = TestProxy::start(0).unwrap();
    proxy.set_deaf(true);
    let mut phone = start("1001", "127.0.0.1", proxy.addr().port()).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(phone.log.is_empty() && phone.events.try_recv().is_err());
    assert!(proxy.received().is_empty());

    proxy.set_deaf(false);
    phone
        .until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    assert!(!proxy.received().is_empty());
}

/// Send one request from `socket` and return the text of the answer.
fn exchange(socket: &std::net::UdpSocket, to: std::net::SocketAddr, request: &str) -> String {
    socket.send_to(request.as_bytes(), to).unwrap();
    let mut buf = [0u8; 2048];
    let (n, _) = socket.recv_from(&mut buf).expect("an answer");
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

fn raw(method: &str, uri: &str, to_line: Option<&str>, extra: &str, port: u16) -> String {
    let to = to_line.map_or(String::new(), |t| format!("To: {t}\r\n"));
    format!(
        "{method} {uri} SIP/2.0\r\nVia: SIP/2.0/UDP 127.0.0.1:{port};branch=z9hG4bKraw{port}\r\n\
         Max-Forwards: 70\r\nFrom: <sip:1001@x>;tag=1\r\n{to}Call-ID: raw{port}@x\r\n\
         CSeq: 1 {method}\r\nContact: <sip:1001@127.0.0.1:{port}>\r\n{extra}Content-Length: 0\r\n\r\n"
    )
}

#[test]
fn the_asked_expiry_is_answered_as_a_number_capped_at_300_and_zero_removes_the_binding() {
    let proxy = TestProxy::start(0).unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let port = socket.local_addr().unwrap().port();
    let register = |expires: &str| {
        let request = raw(
            "REGISTER",
            "sip:x",
            Some("<sip:1001@x>"),
            &format!("Expires: {expires}\r\n"),
            port,
        );
        exchange(&socket, proxy.addr(), &request)
    };
    let answered = |answer: &str| -> String {
        answer
            .lines()
            .find_map(|l| l.strip_prefix("Expires:"))
            .unwrap_or_else(|| panic!("no Expires in {answer:?}"))
            .trim()
            .to_string()
    };
    for (asked, expected) in [
        ("60", "60"),
        ("3600", "300"),
        ("1000", "300"),
        ("abc", "300"),
    ] {
        assert_eq!(answered(&register(asked)), expected, "asked {asked}");
    }

    // A REGISTER without a usable To is dropped; the proxy lives on.
    socket
        .send_to(
            raw("REGISTER", "sip:x", None, "Expires: 60\r\n", port).as_bytes(),
            proxy.addr(),
        )
        .unwrap();

    let options = raw("OPTIONS", "sip:1001@x", Some("<sip:1001@x>"), "", port);
    // While bound, the request is passed on to the binding, which is this socket.
    socket.send_to(options.as_bytes(), proxy.addr()).unwrap();
    let mut buf = [0u8; 2048];
    let (n, _) = socket.recv_from(&mut buf).expect("the OPTIONS passed on");
    assert!(buf[..n].starts_with(b"OPTIONS "));

    assert_eq!(answered(&register("0")), "0");
    let gone = exchange(&socket, proxy.addr(), &options);
    assert!(gone.starts_with("SIP/2.0 404"), "got {gone:?}");
}

#[test]
fn a_route_added_by_hand_sends_requests_for_that_user_to_the_given_address() {
    let proxy = TestProxy::start(0).unwrap();
    let target = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    target
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let sender = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    sender
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let port = sender.local_addr().unwrap().port();
    proxy.add_route("routed", target.local_addr().unwrap());
    let options = raw("OPTIONS", "sip:routed@x", Some("<sip:routed@x>"), "", port);
    sender.send_to(options.as_bytes(), proxy.addr()).unwrap();
    let mut buf = [0u8; 2048];
    let (n, _) = target
        .recv_from(&mut buf)
        .expect("the OPTIONS passed on to the route");
    assert!(buf[..n].starts_with(b"OPTIONS "));
}

/// A client behind a NAT cannot be reached at the address in its Via. With `rport` there, the
/// answer goes to where the request came from; without, to the Via's address, as before.
#[test]
fn an_answer_goes_back_to_where_a_request_with_rport_came_from() {
    let proxy = TestProxy::start(0).unwrap();
    let new = || std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let (caller, named, callee) = (new(), new(), new());
    proxy.add_route("callee", callee.local_addr().unwrap());
    let port = named.local_addr().unwrap().port();
    let options = raw("OPTIONS", "sip:callee@x", Some("<sip:callee@x>"), "", port);
    // What must come may take long on a busy machine.
    let wait = |socket: &std::net::UdpSocket, ms| {
        let time = Some(Duration::from_millis(ms));
        socket.set_read_timeout(time).unwrap();
    };
    wait(&callee, 10_000);
    let mut buf = [0u8; 2048];
    for rport in [true, false] {
        let request = match rport {
            true => options.replacen(";branch=", ";rport;branch=", 1),
            false => options.replacen("z9hG4bKraw", "z9hG4bKother", 1),
        };
        caller.send_to(request.as_bytes(), proxy.addr()).unwrap();
        let (n, from) = callee.recv_from(&mut buf).unwrap();
        let Ok(wisesip_sip::SipMessage::Request(got)) = wisesip_sip::parse(&buf[..n]) else {
            panic!("no request");
        };
        let ok = wisesip_sip::Response::for_request(&got, 200, "OK");
        let ok = wisesip_sip::SipMessage::Response(ok).to_bytes();
        callee.send_to(&ok, from).unwrap();
        let (gets, not) = match rport {
            true => (&caller, &named),
            false => (&named, &caller),
        };
        wait(gets, 10_000);
        wait(not, 500);
        assert!(gets.recv_from(&mut buf).is_ok(), "rport: {rport}");
        assert!(not.recv_from(&mut buf).is_err(), "rport: {rport}");
    }
}
