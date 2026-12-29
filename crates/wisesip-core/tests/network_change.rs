//! A phone that goes on when the device moves to another network: it connects anew, registers from
//! there and takes its old address back. The far end is a registrar of the test's own.

mod scripted;

use bytes::Bytes;
use scripted::{
    PEER_KEY,
    far::{Far, ice_in, ice_of},
    required,
};
use std::{net::SocketAddr, pin::Pin, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::mpsc::UnboundedReceiver,
};
use wisesip_core::{
    Account, AudioFeed, AudioInput, Bridge, CallEnd, CallId, Client, CommandError, Driver, Ice,
    KeyExchange, Phone, PhoneConfig, PhoneEvent, PhoneHandle, PhoneMedia, TlsError, TlsProvider,
    TlsStream, TlsTransport, Transport, UdpTransport, VideoFeed, VideoInput,
};
use wisesip_ice::Role;
use wisesip_sip::{Headers, Method, Request, Response, SipMessage, parse};

const WAIT: Duration = Duration::from_secs(10);
/// Long enough to see that something does not happen.
const QUIET: Duration = Duration::from_millis(400);

type Connecting = Pin<Box<dyn Future<Output = Result<Box<dyn TlsStream>, TlsError>> + Send>>;

/// TLS without the encryption.
struct Passthrough;

impl TlsProvider for Passthrough {
    fn connect(&self, _: &str, tcp: TcpStream) -> Connecting {
        Box::pin(async move { Ok(Box::new(tcp) as Box<dyn TlsStream>) })
    }
}

/// One connection of the phone, seen from the registrar.
struct Conn {
    stream: TcpStream,
    got: Vec<u8>,
    from: SocketAddr,
}

impl Conn {
    async fn accept(listener: &TcpListener) -> Conn {
        let accepted = tokio::time::timeout(WAIT, listener.accept()).await;
        let (stream, from) = accepted.expect("the phone connects").unwrap();
        Conn {
            stream,
            got: Vec::new(),
            from,
        }
    }

    async fn message(&mut self) -> SipMessage {
        let mut buf = vec![0u8; 8192];
        loop {
            let head = self.got.windows(4).position(|w| w == b"\r\n\r\n");
            if let Some(end) = head.map(|at| at + 4) {
                let text = String::from_utf8_lossy(&self.got[..end]).to_string();
                let length = text
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-Length:"));
                let body = length.map_or(0, |v| v.trim().parse::<usize>().unwrap());
                if self.got.len() >= end + body {
                    let message = parse(&self.got[..end + body]).expect("a SIP message");
                    self.got.drain(..end + body);
                    return message;
                }
            }
            let read = tokio::time::timeout(WAIT, self.stream.read(&mut buf)).await;
            let n = read.expect("the phone sends something").expect("read");
            assert!(n > 0, "closed by the phone");
            self.got.extend_from_slice(&buf[..n]);
        }
    }

    /// Wait for up to `time` until there is something to read.
    async fn readable(&self, time: Duration) {
        if self.got.is_empty() {
            let readable = tokio::time::timeout(time, self.stream.readable()).await;
            readable.expect("the phone sends something").unwrap();
        }
    }

    /// The request that comes within `time`.
    async fn within(&mut self, time: Duration) -> Request {
        self.readable(time).await;
        let SipMessage::Request(request) = self.message().await else {
            panic!("not a request");
        };
        request
    }

    async fn request(&mut self, method: Method) -> Request {
        let SipMessage::Request(request) = self.message().await else {
            panic!("not a request");
        };
        assert_eq!(request.method, method);
        request
    }

    async fn send(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).await.unwrap();
    }

    /// Grant the REGISTER that comes, and return it.
    async fn registers(&mut self) -> Request {
        let register = self.request(Method::Register).await;
        let seen = format!(";received={};rport={}", self.from.ip(), self.from.port());
        self.send(&granted(&register, &seen)).await;
        register
    }
}

fn granted(register: &Request, seen: &str) -> Vec<u8> {
    let mut h = Headers::new();
    h.push(
        "Via",
        format!("{}{seen}", register.headers.get("Via").unwrap()),
    );
    for name in ["From", "Call-ID", "CSeq"] {
        h.push(name, register.headers.get(name).unwrap());
    }
    h.push(
        "To",
        format!("{};tag=reg", register.headers.get("To").unwrap()),
    );
    h.push("Expires", "3600");
    h.push("Content-Length", "0");
    let response = Response {
        status: 200,
        reason: "OK".into(),
        headers: h,
        body: Bytes::new(),
    };
    SipMessage::Response(response).to_bytes().to_vec()
}

fn contacts(request: &Request) -> Vec<String> {
    let all = request.headers.iter();
    all.filter(|(name, _)| name.eq_ignore_ascii_case("Contact"))
        .map(|(_, value)| value.to_string())
        .collect()
}

fn config(port: u16, transport: Transport) -> PhoneConfig {
    PhoneConfig {
        account: Account {
            outbound_proxy: None,
            user: "1001".into(),
            password: "secret".into(),
            domain: "127.0.0.1".into(),
            port,
            transport,
        },
        media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
        answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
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

async fn next(events: &mut UnboundedReceiver<PhoneEvent>) -> PhoneEvent {
    let event = tokio::time::timeout(WAIT, events.recv()).await;
    event.expect("an event").expect("the phone is still there")
}

/// A phone over TLS that is registered over `Conn`.
async fn registered(
    listener: &TcpListener,
    follow: impl FnOnce(Client) -> Client,
) -> (PhoneHandle, UnboundedReceiver<PhoneEvent>, Conn, Request) {
    let port = listener.local_addr().unwrap().port();
    let connecting = TlsTransport::connect_host("127.0.0.1", port, &Passthrough);
    let client = follow(Client::new(Driver::start_tls(connecting.await.unwrap())));
    let (phone, mut events) = Phone::start(client, config(port, Transport::Tls), media());
    let mut conn = Conn::accept(listener).await;
    let register = conn.registers().await;
    let event = next(&mut events).await;
    assert!(matches!(event, PhoneEvent::Registered { .. }), "{event:?}");
    (phone, events, conn, register)
}

fn following(client: Client) -> Client {
    client.with_network_changes(Some(Arc::new(Passthrough)))
}

#[tokio::test]
async fn a_phone_that_lost_its_connection_registers_again_from_the_new_network() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (phone, mut events, conn, first) = registered(&listener, following).await;
    let old = conn.from;
    drop(conn);
    let told = tokio::time::timeout(QUIET, events.recv()).await;
    assert!(told.is_err(), "told of the loss: {told:?}");

    phone.network_changed().unwrap();
    let mut conn = Conn::accept(&listener).await;
    let again = conn.registers().await;
    assert_ne!(conn.from, old);
    assert_eq!(first.headers.call_id(), again.headers.call_id());
    // The new address, and the old one taken back.
    assert_eq!(
        contacts(&again),
        [
            format!("<sip:1001@{};transport=tls>", conn.from),
            format!("<sip:1001@{old};transport=tls>;expires=0"),
        ]
    );
    let event = next(&mut events).await;
    assert!(matches!(event, PhoneEvent::Registered { .. }), "{event:?}");
}

/// The description of a far end that takes audio at 127.0.0.1:`port`.
fn audio_at(port: u16) -> String {
    format!(
        "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
         m=audio {port} RTP/AVP 0\r\na=rtpmap:0 PCMU/8000\r\n"
    )
}

/// An INVITE from a caller at 127.0.0.1:`port` with audio at `audio`.
fn invite(port: u16, audio: u16) -> Vec<u8> {
    offering(port, &audio_at(audio))
}

fn offering(port: u16, sdp: &str) -> Vec<u8> {
    format!(
        "INVITE sip:1001@127.0.0.1 SIP/2.0\r\n\
         Via: SIP/2.0/TLS 127.0.0.1:{port};branch=z9hG4bKnew\r\n\
         Max-Forwards: 70\r\n\
         From: <sip:1002@127.0.0.1>;tag=far\r\n\
         To: <sip:1001@127.0.0.1>\r\n\
         Call-ID: after-the-move\r\n\
         CSeq: 1 INVITE\r\n\
         Contact: <sip:1002@127.0.0.1:{port};transport=tls>\r\n\
         Content-Type: application/sdp\r\n\
         Content-Length: {}\r\n\r\n{sdp}",
        sdp.len()
    )
    .into_bytes()
}

#[tokio::test]
async fn a_phone_on_the_new_network_takes_a_new_call() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (phone, mut events, conn, _) = registered(&listener, following).await;
    drop(conn);
    phone.network_changed().unwrap();
    let mut conn = Conn::accept(&listener).await;
    conn.registers().await;
    let event = next(&mut events).await;
    assert!(matches!(event, PhoneEvent::Registered { .. }), "{event:?}");

    conn.send(&invite(port, 40000)).await;
    let event = next(&mut events).await;
    assert!(matches!(event, PhoneEvent::Incoming { .. }), "{event:?}");
}

#[tokio::test]
async fn a_phone_that_is_told_of_no_network_in_time_stops() {
    let limit = Duration::from_millis(600);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let short = |client| following(client).with_network_limit(limit);
    let (phone, mut events, conn, _) = registered(&listener, short).await;
    let lost = tokio::time::Instant::now();
    drop(conn);
    let event = next(&mut events).await;
    assert!(
        matches!(event, PhoneEvent::RegistrationFailed { status: None, .. }),
        "{event:?}"
    );
    assert!(lost.elapsed() >= limit, "after {:?}", lost.elapsed());
    let event = next(&mut events).await;
    assert!(matches!(event, PhoneEvent::Stopped), "{event:?}");
    assert_eq!(phone.network_changed(), Err(CommandError::Stopped));
}

#[tokio::test]
async fn each_network_that_is_told_gives_the_phone_the_whole_time_again() {
    let limit = Duration::from_millis(1500);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let short = |client| following(client).with_network_limit(limit);
    let (phone, mut events, conn, _) = registered(&listener, short).await;
    drop((conn, listener));
    phone.network_changed().unwrap();
    tokio::time::sleep(limit * 2 / 3).await;
    phone.network_changed().unwrap();
    // Over the limit since the first, within it since the second.
    tokio::time::sleep(limit * 2 / 3).await;
    let listener = TcpListener::bind(at).await.unwrap();
    Conn::accept(&listener).await.registers().await;
    let event = next(&mut events).await;
    assert!(matches!(event, PhoneEvent::Registered { .. }), "{event:?}");
}

#[tokio::test]
async fn a_phone_that_does_not_follow_the_device_says_so() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (phone, _events, _conn, _) = registered(&listener, |client| client).await;
    assert_eq!(phone.network_changed(), Err(CommandError::WrongState));
}

#[tokio::test]
async fn a_phone_over_udp_registers_from_a_new_socket() {
    let registrar = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = registrar.local_addr().unwrap().port();
    let wire = UdpTransport::bind_toward("127.0.0.1", port).await.unwrap();
    let client = Client::new(Driver::start(wire)).with_network_changes(None);
    let (phone, mut events) = Phone::start(client, config(port, Transport::Udp), media());
    let mut froms = Vec::new();
    let mut last = Vec::new();
    for told in [false, true] {
        if told {
            phone.network_changed().unwrap();
        }
        let mut buf = [0u8; 8192];
        let got = tokio::time::timeout(WAIT, registrar.recv_from(&mut buf)).await;
        let (n, from) = got.expect("a REGISTER").unwrap();
        let SipMessage::Request(register) = parse(&buf[..n]).unwrap() else {
            panic!("not a request");
        };
        assert_eq!(register.method, Method::Register);
        let seen = format!(";received={}", from.ip());
        registrar
            .send_to(&granted(&register, &seen), from)
            .await
            .unwrap();
        let event = next(&mut events).await;
        assert!(matches!(event, PhoneEvent::Registered { .. }), "{event:?}");
        froms.push(from);
        last = contacts(&register);
    }
    assert_ne!(froms[0], froms[1]);
    assert_eq!(
        last,
        [
            format!("<sip:1001@{}>", froms[1]),
            format!("<sip:1001@{}>;expires=0", froms[0]),
        ]
    );
}

/// The port at which `sdp` takes audio.
fn audio_port(sdp: &[u8]) -> u16 {
    let sdp = String::from_utf8_lossy(sdp);
    let line = sdp.lines().find_map(|line| line.strip_prefix("m=audio "));
    let port = line.and_then(|rest| rest.split(' ').next());
    port.expect("an audio line").parse().unwrap()
}

/// Wait until audio comes to `far` from `port`.
async fn heard_from(far: &UdpSocket, port: u16) {
    let mut buf = [0u8; 2048];
    let hearing = async { while far.recv_from(&mut buf).await.unwrap().1.port() != port {} };
    let heard = tokio::time::timeout(WAIT, hearing).await;
    heard.unwrap_or_else(|_| panic!("nothing comes from port {port}"));
}

/// The 200 to `invite`, whose sender takes audio at `audio`, from a server at `port`.
fn accepted(invite: &Request, port: u16, audio: u16) -> Vec<u8> {
    answered(invite, port, 200, &audio_at(audio))
}

/// The response `status` to `invite` with `sdp`, from a server at `port`.
fn answered(invite: &Request, port: u16, status: u16, sdp: &str) -> Vec<u8> {
    let mut h = Headers::new();
    for name in ["Via", "From", "Call-ID", "CSeq"] {
        h.push(name, invite.headers.get(name).unwrap());
    }
    let to = invite.headers.get("To").unwrap();
    let tag = if to.contains("tag=") { "" } else { ";tag=far" };
    h.push("To", format!("{to}{tag}"));
    h.push(
        "Contact",
        format!("<sip:1002@127.0.0.1:{port};transport=tls>"),
    );
    h.push("Content-Type", "application/sdp");
    h.push("Content-Length", sdp.len().to_string());
    let response = Response {
        status,
        reason: "So".into(),
        headers: h,
        body: Bytes::from(sdp.to_string()),
    };
    SipMessage::Response(response).to_bytes().to_vec()
}

/// A call that the phone has taken, and what it answered.
struct Taken {
    phone: PhoneHandle,
    events: UnboundedReceiver<PhoneEvent>,
    conn: Conn,
    call: CallId,
    answer: Bytes,
    answered: PhoneEvent,
}

/// Call the phone with `sdp`; it takes the call.
async fn taken(
    listener: &TcpListener,
    follow: impl FnOnce(Client) -> Client,
    sdp: &str,
    video: bool,
) -> Taken {
    let port = listener.local_addr().unwrap().port();
    let (phone, mut events, mut conn, _) = registered(listener, follow).await;
    phone.set_inputs(AudioInput::Tone(440), VideoInput::Synthetic);
    conn.send(&offering(port, sdp)).await;
    let PhoneEvent::Incoming { call, .. } = next(&mut events).await else {
        panic!("no call");
    };
    phone.answer(call, video).unwrap();
    let ok = loop {
        match conn.message().await {
            SipMessage::Response(ok) if ok.status == 200 => break ok,
            _ => {}
        }
    };
    let ack = format!(
        "ACK sip:1001@{} SIP/2.0\r\n\
         Via: SIP/2.0/TLS 127.0.0.1:{port};branch=z9hG4bKack\r\n\
         Max-Forwards: 70\r\n\
         From: <sip:1002@127.0.0.1>;tag=far\r\n\
         To: {}\r\n\
         Call-ID: after-the-move\r\n\
         CSeq: 1 ACK\r\n\
         Content-Length: 0\r\n\r\n",
        conn.from,
        ok.headers.get("To").unwrap()
    );
    conn.send(ack.as_bytes()).await;
    let answered = next(&mut events).await;
    assert!(
        matches!(answered, PhoneEvent::Answered { .. }),
        "{answered:?}"
    );
    Taken {
        phone,
        events,
        conn,
        call,
        answer: ok.body,
        answered,
    }
}

impl Taken {
    /// The connection is lost, and the phone is told of another network.
    async fn moves(&mut self, listener: &TcpListener) {
        self.lose().await;
        self.phone.network_changed().unwrap();
        self.conn = Conn::accept(listener).await;
    }

    async fn lose(&mut self) {
        // Again when it is lost already: that is no matter.
        let _ = self.conn.stream.shutdown().await;
    }

    /// The next request of this method, or `None` when none comes for `time`. Registrations are
    /// granted, and what else comes is passed over.
    async fn asked(&mut self, method: Method, time: Duration) -> Option<Request> {
        let conn = &mut self.conn;
        let asked = async {
            loop {
                conn.readable(time + WAIT).await;
                let SipMessage::Request(request) = conn.message().await else {
                    continue;
                };
                if request.method == Method::Register {
                    let seen = format!(";received=127.0.0.1;rport={}", conn.from.port());
                    conn.send(&granted(&request, &seen)).await;
                } else if request.method == method {
                    return request;
                }
            }
        };
        tokio::time::timeout(time, asked).await.ok()
    }

    /// The next event that is no registration.
    async fn told(&mut self) -> PhoneEvent {
        loop {
            match next(&mut self.events).await {
                PhoneEvent::Registered { .. } => {}
                event => return event,
            }
        }
    }

    fn goes_on(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            let over = matches!(event, PhoneEvent::Ended { .. } | PhoneEvent::Stopped);
            assert!(!over, "{event:?}");
        }
    }
}

/// A far end's audio, and the port that takes it.
async fn ear() -> (UdpSocket, u16) {
    let far = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = far.local_addr().unwrap().port();
    (far, port)
}

fn said_in(request: &Request, line: &str) -> bool {
    String::from_utf8_lossy(&request.body).contains(line)
}

#[tokio::test]
async fn a_call_that_was_taken_goes_on_from_the_new_network() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (far, audio) = ear().await;
    let mut call = taken(&listener, following, &audio_at(audio), false).await;
    let before = audio_port(&call.answer);
    heard_from(&far, before).await;

    call.moves(&listener).await;
    let moved = call.asked(Method::Invite, WAIT).await.expect("a re-INVITE");
    assert_eq!(moved.headers.call_id(), Some("after-the-move"));
    assert_eq!(
        contacts(&moved),
        [format!("<sip:1001@{};transport=tls>", call.conn.from)]
    );
    let after = audio_port(&moved.body);
    assert_ne!(after, before);
    call.conn.send(&accepted(&moved, port, audio)).await;
    heard_from(&far, after).await;
    call.goes_on();
}

#[tokio::test]
async fn a_call_that_was_made_goes_on_from_the_new_network() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (far, audio) = ear().await;
    let (phone, mut events, mut conn, _) = registered(&listener, following).await;
    phone.set_inputs(AudioInput::Tone(440), VideoInput::Synthetic);
    phone.dial("1002", false).unwrap();
    let first = conn.request(Method::Invite).await;
    conn.send(&accepted(&first, port, audio)).await;
    conn.request(Method::Ack).await;
    let before = audio_port(&first.body);
    heard_from(&far, before).await;

    drop(conn);
    phone.network_changed().unwrap();
    let mut conn = Conn::accept(&listener).await;
    let moved = loop {
        let SipMessage::Request(request) = conn.message().await else {
            panic!("not a request");
        };
        if request.method == Method::Invite {
            break request;
        }
        conn.send(&granted(&request, "")).await;
    };
    assert_eq!(moved.headers.call_id(), first.headers.call_id());
    assert!(moved.headers.get("To").unwrap().contains(";tag=far"));
    assert_eq!(
        contacts(&moved),
        [format!("<sip:1001@{};transport=tls>", conn.from)]
    );
    let after = audio_port(&moved.body);
    assert_ne!(after, before);
    conn.send(&accepted(&moved, port, audio)).await;
    heard_from(&far, after).await;
    while let Ok(event) = events.try_recv() {
        let over = matches!(event, PhoneEvent::Ended { .. } | PhoneEvent::Stopped);
        assert!(!over, "{event:?}");
    }
}

/// The description of a far end with ICE.
fn with_ice(streams: &[&Far]) -> String {
    let mut sdp =
        "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n".to_string();
    for far in streams {
        let port = scripted::far::port(&far.rtp).to_string();
        for line in far.lines(far.ufrag, false) {
            sdp += &line.replace("PORT", &port);
            sdp += "\r\n";
        }
    }
    sdp
}

#[tokio::test]
async fn ice_begins_again_in_the_new_network_for_sound_and_pictures() {
    const TALK: Duration = Duration::from_secs(3);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let far = [Far::new(true).await, Far::video(true).await];
    let with = |client| following(client).with_ice(Ice::On);
    let mut call = taken(&listener, with, &with_ice(&[&far[0], &far[1]]), true).await;
    let theirs = ["audio", "video"].map(|kind| ice_of(&call.answer, kind));
    let [sound, pictures] = theirs.clone();
    let heard = tokio::join!(
        far[0].talk(Role::Controlling, sound, None, TALK),
        far[1].talk(Role::Controlling, pictures, None, TALK),
    );
    assert!(heard.0.rtp > 50 && heard.1.rtp > 10, "{heard:?}");

    call.moves(&listener).await;
    let moved = call.asked(Method::Invite, WAIT).await.expect("a re-INVITE");
    let now = ["audio", "video"].map(|kind| ice_of(&moved.body, kind));
    for (before, now) in theirs.iter().zip(&now) {
        assert_ne!(before.ufrag, now.ufrag);
        assert_ne!(before.password, now.password);
        for old in &before.candidates {
            assert!(!now.candidates.iter().any(|c| c.address == old.address));
        }
    }
    let far = [
        Far {
            ufrag: "farnew",
            ..Far::new(true).await
        },
        Far {
            ufrag: "camnew",
            ..Far::video(true).await
        },
    ];
    let sdp = with_ice(&[&far[0], &far[1]]);
    call.conn.send(&answered(&moved, port, 200, &sdp)).await;
    let [sound, pictures] = now;
    let heard = tokio::join!(
        far[0].talk(Role::Controlling, sound, None, TALK),
        far[1].talk(Role::Controlling, pictures, None, TALK),
    );
    assert!(heard.0.rtp > 50 && heard.1.rtp > 10, "{heard:?}");
    call.goes_on();
}

#[tokio::test]
async fn ice_does_not_begin_again_while_it_looks_for_a_way() {
    const LONG: Duration = Duration::from_secs(60);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    // It checks, and hears nothing.
    let far = Far {
        deaf: Duration::ZERO..LONG,
        ..Far::new(true).await
    };
    let with = |client| following(client).with_ice(Ice::On);
    let mut call = taken(&listener, with, &with_ice(&[&far]), false).await;
    let before = ice_in(&call.answer);
    let began = tokio::time::Instant::now();
    let moving = async {
        // Two networks, one after the other: the first is told to nobody.
        call.moves(&listener).await;
        assert!(call.asked(Method::Invite, QUIET).await.is_none());
        call.moves(&listener).await;
        let moved = call.asked(Method::Invite, LONG).await;
        let after = began.elapsed();
        let moved = moved.expect("a re-INVITE");
        assert_ne!(ice_in(&moved.body).ufrag, before.ufrag);
        assert_eq!(
            contacts(&moved),
            [format!("<sip:1001@{};transport=tls>", call.conn.from)]
        );
        assert!(call.asked(Method::Invite, QUIET).await.is_none(), "another");
        after
    };
    let after = tokio::select! {
        after = moving => after,
        _ = far.talk(Role::Controlling, before.clone(), None, LONG) => panic!("too long"),
    };
    // Not until ICE has given up: the call would be over by then.
    assert!((14..18).contains(&after.as_secs()), "{after:?}");
}

#[tokio::test]
async fn a_network_that_is_lost_before_the_answer_gives_way_to_the_next() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (far, audio) = ear().await;
    let mut call = taken(&listener, following, &audio_at(audio), false).await;
    call.moves(&listener).await;
    let unanswered = call.asked(Method::Invite, WAIT).await.expect("a re-INVITE");
    call.moves(&listener).await;
    let moved = call.asked(Method::Invite, WAIT).await.expect("another");
    assert_eq!(
        contacts(&moved),
        [format!("<sip:1001@{};transport=tls>", call.conn.from)]
    );
    let after = audio_port(&moved.body);
    assert_ne!(after, audio_port(&unanswered.body));
    call.conn.send(&accepted(&moved, port, audio)).await;
    heard_from(&far, after).await;
    call.goes_on();
}

#[tokio::test]
async fn a_move_that_meets_a_change_of_the_far_end_is_told_again() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (far, audio) = ear().await;
    let mut call = taken(&listener, following, &audio_at(audio), false).await;
    call.moves(&listener).await;
    let first = call.asked(Method::Invite, WAIT).await.expect("a re-INVITE");
    call.conn.send(&answered(&first, port, 491, "")).await;
    let moved = call.asked(Method::Invite, WAIT).await.expect("another");
    let after = audio_port(&moved.body);
    assert_eq!(after, audio_port(&first.body));
    call.conn.send(&accepted(&moved, port, audio)).await;
    heard_from(&far, after).await;
    call.goes_on();
}

#[tokio::test]
async fn a_hold_that_is_asked_for_between_the_networks_comes_after_the_move() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (_far, audio) = ear().await;
    let mut call = taken(&listener, following, &audio_at(audio), false).await;
    call.lose().await;
    tokio::time::sleep(QUIET).await;
    call.phone.hold(call.call).unwrap();
    assert!(
        tokio::time::timeout(QUIET, call.events.recv())
            .await
            .is_err()
    );
    call.moves(&listener).await;
    let moved = call.asked(Method::Invite, WAIT).await.expect("a re-INVITE");
    assert!(!said_in(&moved, "a=sendonly"));
    let after = audio_port(&moved.body);
    call.conn.send(&accepted(&moved, port, audio)).await;
    let hold = call.asked(Method::Invite, WAIT).await.expect("the hold");
    assert!(said_in(&hold, "a=sendonly"));
    assert_eq!(audio_port(&hold.body), after);
    let sdp = audio_at(audio) + "a=recvonly\r\n";
    call.conn.send(&answered(&hold, port, 200, &sdp)).await;
    let event = call.told().await;
    assert!(matches!(event, PhoneEvent::Held { .. }), "{event:?}");

    // A held call says so in the next network too.
    call.moves(&listener).await;
    let moved = call.asked(Method::Invite, WAIT).await.expect("a re-INVITE");
    assert!(said_in(&moved, "a=sendonly"));
}

#[tokio::test]
async fn a_hold_that_the_loss_cut_short_is_sent_again() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (_far, audio) = ear().await;
    let mut call = taken(&listener, following, &audio_at(audio), false).await;
    call.phone.hold(call.call).unwrap();
    let hold = call.asked(Method::Invite, WAIT).await.expect("the hold");
    assert!(said_in(&hold, "a=sendonly"));
    call.moves(&listener).await;
    let moved = call.asked(Method::Invite, WAIT).await.expect("a re-INVITE");
    assert!(!said_in(&moved, "a=sendonly"));
    call.conn.send(&accepted(&moved, port, audio)).await;
    let hold = call
        .asked(Method::Invite, WAIT)
        .await
        .expect("the hold again");
    assert!(said_in(&hold, "a=sendonly"));
    call.goes_on();
}

#[tokio::test]
async fn a_call_that_is_hung_up_between_the_networks_says_goodbye_in_the_next() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (_far, audio) = ear().await;
    let mut call = taken(&listener, following, &audio_at(audio), false).await;
    call.lose().await;
    tokio::time::sleep(QUIET).await;
    call.phone.hang_up(call.call).unwrap();
    let event = call.told().await;
    assert!(
        matches!(
            event,
            PhoneEvent::Ended {
                end: CallEnd::LocalHangup,
                ..
            }
        ),
        "{event:?}"
    );
    call.moves(&listener).await;
    let bye = call.asked(Method::Bye, WAIT).await.expect("a BYE");
    assert_eq!(bye.headers.call_id(), Some("after-the-move"));
}

#[tokio::test]
async fn a_call_that_is_made_between_the_networks_fails_at_once() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (phone, mut events, conn, _) = registered(&listener, following).await;
    drop(conn);
    tokio::time::sleep(QUIET).await;
    phone.dial("1002", false).unwrap();
    let ended = async {
        loop {
            if let PhoneEvent::Ended { end, .. } = next(&mut events).await {
                break end;
            }
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(2), ended).await;
    assert_eq!(ended.expect("it ends"), CallEnd::Network);

    phone.network_changed().unwrap();
    let mut conn = Conn::accept(&listener).await;
    conn.registers().await;
    phone.dial("1002", false).unwrap();
    conn.request(Method::Invite).await;
}

#[tokio::test]
async fn a_call_that_rings_is_missed_when_its_connection_is_lost() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (phone, mut events, mut conn, _) = registered(&listener, following).await;
    conn.send(&invite(port, 40000)).await;
    let event = next(&mut events).await;
    assert!(matches!(event, PhoneEvent::Incoming { .. }), "{event:?}");
    drop(conn);
    let event = next(&mut events).await;
    assert!(
        matches!(
            event,
            PhoneEvent::Ended {
                end: CallEnd::Missed,
                ..
            }
        ),
        "{event:?}"
    );

    phone.network_changed().unwrap();
    let mut conn = Conn::accept(&listener).await;
    conn.registers().await;
    conn.send(&invite(port, 40000)).await;
    let event = next(&mut events).await;
    assert!(matches!(event, PhoneEvent::Registered { .. }), "{event:?}");
    let event = next(&mut events).await;
    assert!(matches!(event, PhoneEvent::Incoming { .. }), "{event:?}");
    let event = tokio::time::timeout(QUIET, events.recv()).await;
    assert!(event.is_err(), "{event:?}");
}

#[tokio::test]
async fn a_call_whose_far_end_refuses_the_move_ends_by_its_silence() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (_far, audio) = ear().await;
    let mut call = taken(&listener, following, &audio_at(audio), false).await;
    call.moves(&listener).await;
    let moved = call.asked(Method::Invite, WAIT).await.expect("a re-INVITE");
    call.conn.send(&answered(&moved, port, 488, "")).await;
    assert!(call.asked(Method::Bye, QUIET).await.is_none());
    call.goes_on();
    let limit = wisesip_core::DEFAULT_MEDIA_TIMEOUT + Duration::from_secs(5);
    let bye = call.conn.within(limit).await;
    assert_eq!(bye.method, Method::Bye);
    let event = call.told().await;
    assert!(
        matches!(
            event,
            PhoneEvent::Ended {
                end: CallEnd::MediaTimeout,
                ..
            }
        ),
        "{event:?}"
    );
}

#[tokio::test]
async fn a_call_over_udp_goes_on_from_a_new_socket() {
    let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let (far, audio) = ear().await;
    let wire = UdpTransport::bind_toward("127.0.0.1", port).await.unwrap();
    let client = Client::new(Driver::start(wire)).with_network_changes(None);
    let (phone, mut events) = Phone::start(client, config(port, Transport::Udp), media());
    phone.set_inputs(AudioInput::Tone(440), VideoInput::Synthetic);
    // Registrations are granted; the next INVITE counts.
    let invited = async || {
        let mut buf = [0u8; 8192];
        loop {
            let got = tokio::time::timeout(WAIT, server.recv_from(&mut buf)).await;
            let (n, from) = got.expect("an INVITE").unwrap();
            match parse(&buf[..n]) {
                Ok(SipMessage::Request(request)) if request.method == Method::Register => {
                    let granted = granted(&request, "");
                    server.send_to(&granted, from).await.unwrap();
                }
                Ok(SipMessage::Request(request)) if request.method == Method::Invite => {
                    let ok = accepted(&request, port, audio);
                    server.send_to(&ok, from).await.unwrap();
                    return (request, from);
                }
                _ => {}
            }
        }
    };
    let calling = async {
        let event = next(&mut events).await;
        assert!(matches!(event, PhoneEvent::Registered { .. }), "{event:?}");
        phone.dial("1002", false).unwrap();
    };
    let ((first, old), ()) = tokio::join!(invited(), calling);
    heard_from(&far, audio_port(&first.body)).await;

    // Nothing is lost that the phone could see: only the signal says so.
    phone.network_changed().unwrap();
    let (moved, new) = invited().await;
    assert_ne!(new, old);
    assert_eq!(moved.headers.call_id(), first.headers.call_id());
    assert_eq!(contacts(&moved), [format!("<sip:1001@{new}>")]);
    let after = audio_port(&moved.body);
    assert_ne!(after, audio_port(&first.body));
    heard_from(&far, after).await;
}

#[tokio::test]
async fn a_call_over_udp_goes_on_when_the_server_has_another_address_there() {
    // The server is at both addresses of `localhost`; the phone begins with the IPv6 one.
    let (six, four) = loop {
        let six = UdpSocket::bind("[::1]:0").await.unwrap();
        let port = six.local_addr().unwrap().port();
        if let Ok(four) = UdpSocket::bind(("127.0.0.1", port)).await {
            break (six, four);
        }
    };
    let port = six.local_addr().unwrap().port();
    let (_far, audio) = ear().await;
    let wire = UdpTransport::bind_toward("::1", port).await.unwrap();
    let client = Client::new(Driver::start(wire)).with_network_changes(None);
    let mut config = config(port, Transport::Udp);
    config.account.domain = "localhost".into();
    let (phone, mut events) = Phone::start(client, config, media());
    let invited = async |server: &UdpSocket| {
        let mut buf = [0u8; 8192];
        loop {
            let got = tokio::time::timeout(WAIT, server.recv_from(&mut buf)).await;
            let (n, from) = got.expect("an INVITE").unwrap();
            match parse(&buf[..n]) {
                Ok(SipMessage::Request(request)) if request.method == Method::Register => {
                    let granted = granted(&request, "");
                    server.send_to(&granted, from).await.unwrap();
                }
                Ok(SipMessage::Request(request)) if request.method == Method::Invite => {
                    let ok = accepted(&request, port, audio);
                    server.send_to(&ok, from).await.unwrap();
                    return (request, from);
                }
                _ => {}
            }
        }
    };
    let calling = async {
        let event = next(&mut events).await;
        assert!(matches!(event, PhoneEvent::Registered { .. }), "{event:?}");
        phone.dial("1002", false).unwrap();
        loop {
            if let PhoneEvent::Answered { .. } = next(&mut events).await {
                break;
            }
        }
    };
    let ((first, _), ()) = tokio::join!(invited(&six), calling);

    phone.network_changed().unwrap();
    let (moved, from) = invited(&four).await;
    assert_eq!(moved.headers.call_id(), first.headers.call_id());
    assert_eq!(contacts(&moved), [format!("<sip:1001@{from}>")]);
}

/// The far end agrees to the move, and then to the hold that has waited for it.
async fn moves_and_then_holds(call: &mut Taken, moved: &Request, port: u16, audio: u16) {
    let early = call.asked(Method::Invite, QUIET).await;
    assert!(early.is_none(), "before the answer to the move");
    call.conn.send(&accepted(moved, port, audio)).await;
    let hold = call.asked(Method::Invite, WAIT).await.expect("the hold");
    assert!(said_in(&hold, "a=sendonly"));
    let sdp = audio_at(audio) + "a=recvonly\r\n";
    call.conn.send(&answered(&hold, port, 200, &sdp)).await;
    let event = call.told().await;
    assert!(matches!(event, PhoneEvent::Held { .. }), "{event:?}");
}

#[tokio::test]
async fn a_hold_that_is_asked_for_before_the_move_is_answered_comes_after_it() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (_far, audio) = ear().await;
    let mut call = taken(&listener, following, &audio_at(audio), false).await;
    call.moves(&listener).await;
    let moved = call.asked(Method::Invite, WAIT).await.expect("a re-INVITE");
    call.phone.hold(call.call).unwrap();
    moves_and_then_holds(&mut call, &moved, port, audio).await;
}

#[tokio::test]
async fn a_bridge_that_holds_a_call_before_its_move_is_answered_gets_the_hold() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (_far, audio) = ear().await;
    let mut call = taken(&listener, following, &audio_at(audio), false).await;
    let bridge = Bridge::new(Arc::new(|_| {}));
    let (leg, other) = (bridge.add_leg(), bridge.add_leg());
    bridge.attach(leg.id, call.phone.clone());
    bridge.phone_event(leg.id, &call.answered);
    call.moves(&listener).await;
    let moved = call.asked(Method::Invite, WAIT).await.expect("a re-INVITE");
    // Another call has the user now.
    bridge.call_active(other.id);
    moves_and_then_holds(&mut call, &moved, port, audio).await;
}

#[tokio::test]
async fn a_phone_that_is_stopped_between_the_networks_ends_its_call_and_stops() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (_far, audio) = ear().await;
    let mut call = taken(&listener, following, &audio_at(audio), false).await;
    call.lose().await;
    tokio::time::sleep(QUIET).await;
    call.phone.stop();
    let ended = call.told().await;
    assert!(matches!(ended, PhoneEvent::Ended { .. }), "{ended:?}");
    let stopped = call.told().await;
    assert!(matches!(stopped, PhoneEvent::Stopped), "{stopped:?}");
}

#[tokio::test]
async fn a_message_between_the_networks_fails_at_once_and_a_stop_ends_the_phone() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (phone, mut events, conn, _) = registered(&listener, following).await;
    drop(conn);
    tokio::time::sleep(QUIET).await;
    phone.send_message("1002", "text/plain", b"hello").unwrap();
    let event = tokio::time::timeout(Duration::from_secs(2), events.recv()).await;
    let event = event.expect("at once").unwrap();
    assert!(
        matches!(event, PhoneEvent::MessageFailed { .. }),
        "{event:?}"
    );

    phone.stop();
    let event = tokio::time::timeout(Duration::from_secs(5), events.recv()).await;
    let event = event.expect("it stops").unwrap();
    assert!(matches!(event, PhoneEvent::Stopped), "{event:?}");
}

#[tokio::test]
async fn an_encrypted_call_keeps_its_keys_in_the_new_network() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (far, audio) = ear().await;
    let crypto = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_KEY}\r\n");
    let sdp = audio_at(audio).replace("RTP/AVP", "RTP/SAVP") + &crypto;
    let encrypting = |client| required(following(client), KeyExchange::Sdes).unwrap();
    let mut call = taken(&listener, encrypting, &sdp, false).await;
    let key = |sdp: &[u8]| {
        let sdp = String::from_utf8_lossy(sdp);
        let line = sdp.lines().find(|line| line.starts_with("a=crypto:"));
        line.expect("a key").to_string()
    };
    let ours = key(&call.answer);
    call.moves(&listener).await;
    let moved = call.asked(Method::Invite, WAIT).await.expect("a re-INVITE");
    assert_eq!(key(&moved.body), ours);
    assert!(said_in(&moved, "RTP/SAVP"));
    call.conn.send(&answered(&moved, port, 200, &sdp)).await;
    heard_from(&far, audio_port(&moved.body)).await;
    call.goes_on();
}
