//! A scripted far end for calls of a client that encrypts, and SRTP and DTLS doubles for the
//! client. The real ones are tested in their own crates.
#![allow(dead_code)]

pub mod far;
pub mod log;
pub mod relay;

use bytes::Bytes;
use std::{
    cell::RefCell,
    collections::HashSet,
    future::Future,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::mpsc,
};
use wisesip_core::{
    Account, AudioSinkSpec, AudioSourceSpec, CallOptions, Client, Driver, DtlsError, DtlsHandshake,
    DtlsKeys, DtlsProvider, DtlsRole, DtlsStep, Family, Fingerprint, KeyExchange, ListenOptions,
    ListenProgress, MediaEncryption, MediaEncryptionError, Network, SrtpError, SrtpKeys,
    SrtpProvider, SrtpSession, SrtpSuite, TlsError, TlsProvider, TlsStream, TlsTransport,
    Transport, VideoOptions, VideoSource,
};
use wisesip_sip::{
    Headers, Method, Request, Response, SipMessage, Uri, framing::StreamFramer, parse,
};

pub const PEER_KEY: &str = "ISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0+";

thread_local! {
    /// What goes on while the client, on this thread, seals a packet.
    pub static MEANWHILE: RefCell<Box<dyn FnMut()>> = RefCell::new(Box::new(|| ()));
}

/// How the media of a call gets to the far end that answers it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Way {
    /// The phone has nothing else.
    Ipv4,
    /// The phone has both, and SIP goes over IPv4, but nothing answers media there.
    Ipv6,
    /// The other way around.
    Ipv4BesideIpv6,
    /// The phone has only IPv6, and its network a NAT64. On the loopback interface that is done by a
    /// socket that takes IPv4 too, with the prefix that the system has for it.
    Nat64,
    /// The phone has only IPv4, and the media of the far end only IPv6: a relay is between them.
    Ipv4ToIpv6,
}

const IPV4: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const IPV6: IpAddr = IpAddr::V6(Ipv6Addr::LOCALHOST);

impl Way {
    /// Where SIP goes.
    pub fn sip(self) -> IpAddr {
        match self {
            Way::Ipv4 | Way::Ipv6 | Way::Ipv4ToIpv6 => IPV4,
            Way::Ipv4BesideIpv6 | Way::Nat64 => IPV6,
        }
    }

    /// Where the descriptions of the server say that it is.
    pub fn described(self) -> IpAddr {
        match self {
            Way::Ipv4 | Way::Ipv6 | Way::Nat64 => IPV4,
            Way::Ipv4BesideIpv6 | Way::Ipv4ToIpv6 => IPV6,
        }
    }

    /// Where the far end is that answers.
    pub fn works(self) -> IpAddr {
        match self {
            Way::Ipv4 | Way::Ipv4BesideIpv6 | Way::Nat64 => IPV4,
            Way::Ipv6 | Way::Ipv4ToIpv6 => IPV6,
        }
    }

    pub fn network(self) -> Network {
        match self {
            Way::Ipv4 | Way::Ipv4ToIpv6 => Network {
                without: Some(Family::V6),
                ..Network::default()
            },
            Way::Ipv6 | Way::Ipv4BesideIpv6 => Network::default(),
            Way::Nat64 => only_ipv6(Duration::ZERO, &["::ffff:192.0.0.170"]),
        }
    }
}

/// The network of a phone that has no IPv4, where the DNS has these addresses for `ipv4only.arpa`
/// after `time`.
pub fn only_ipv6(time: Duration, ipv4_only: &[&str]) -> Network {
    let known = ipv4_only.iter().map(|ip| ip.parse().unwrap()).collect();
    Network {
        without: Some(Family::V4),
        ipv4_only: Some((time, known)),
    }
}

pub struct Passthrough;
impl TlsProvider for Passthrough {
    fn connect(
        &self,
        _server_name: &str,
        tcp: TcpStream,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn TlsStream>, TlsError>> + Send>> {
        Box::pin(async move { Ok(Box::new(tcp) as Box<dyn TlsStream>) })
    }
}

/// An SRTP double. Key n of a client is n sixteen times, then n + 100 fourteen times. A packet
/// goes out with the start of its master key as the tag, and one that comes in is authentic when
/// it ends with the start of the peer's.
#[derive(Default)]
pub struct FakeSrtp {
    keys: AtomicU8,
    /// The first byte of the key of every session made.
    pub sessions: Mutex<Vec<u8>>,
    /// Each session that went on from another: the first bytes of both keys, as `1>3`.
    pub rekeyed: Arc<Mutex<Vec<String>>>,
    /// Every packet that a session was given to open, authentic or not.
    read: Arc<Mutex<HashSet<Vec<u8>>>>,
}
impl FakeSrtp {
    /// Wait until the client has read `packet`, and so those that came to the same socket before
    /// it. A thread that has read a packet is done with it before it does anything else.
    pub async fn has_read(&self, packet: &[u8]) {
        let read = async {
            while !self.read.lock().unwrap().contains(packet) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let read = within(Duration::from_secs(10), read).await;
        read.expect("the client does not read a packet");
    }
}
/// Keys 1 and 2 as `base64` prints them.
pub const OUR_KEYS: [&str; 2] = [
    "AQEBAQEBAQEBAQEBAQEBAWVlZWVlZWVlZWVlZWVl",
    "AgICAgICAgICAgICAgICAmZmZmZmZmZmZmZmZmZm",
];
pub struct Tagging {
    tag: [u8; TAG],
    rekeyed: Arc<Mutex<Vec<String>>>,
    read: Arc<Mutex<HashSet<Vec<u8>>>>,
}
pub const TAG: usize = 10;
impl Tagging {
    fn seal(&self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        MEANWHILE.with_borrow_mut(|meanwhile| meanwhile());
        packet.extend(self.tag);
        Ok(())
    }
    fn open(&self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        self.read.lock().unwrap().insert(packet.clone());
        let end = packet.len().saturating_sub(TAG);
        if packet[end..] != self.tag {
            return Err(SrtpError::AuthFailed);
        }
        packet.truncate(end);
        Ok(())
    }
}
impl SrtpProvider for FakeSrtp {
    fn session(&self, keys: &SrtpKeys) -> Box<dyn SrtpSession> {
        self.sessions.lock().unwrap().push(keys.master_key[0]);
        Box::new(Tagging {
            tag: keys.master_key[..TAG].try_into().unwrap(),
            rekeyed: self.rekeyed.clone(),
            read: self.read.clone(),
        })
    }
    fn generate_keys(&self, suite: SrtpSuite) -> io::Result<SrtpKeys> {
        let n = self.keys.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(SrtpKeys {
            suite,
            master_key: [n; 16],
            master_salt: [n + 100; 14],
        })
    }
}
impl SrtpSession for Tagging {
    fn rekeyed(&self, keys: &SrtpKeys) -> Box<dyn SrtpSession> {
        let step = format!("{}>{}", self.tag[0], keys.master_key[0]);
        self.rekeyed.lock().unwrap().push(step);
        Box::new(Tagging {
            tag: keys.master_key[..TAG].try_into().unwrap(),
            rekeyed: self.rekeyed.clone(),
            read: self.read.clone(),
        })
    }
    fn protect_rtp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        self.seal(packet)
    }
    fn unprotect_rtp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        self.open(packet)
    }
    fn protect_rtcp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        self.seal(packet)
    }
    fn unprotect_rtcp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        self.open(packet)
    }
}

/// The fingerprints of the client's certificate and the far end's.
pub const OUR_PRINT: Fingerprint = [0xA1; 32];
pub const THEIR_PRINT: Fingerprint = [0xB2; 32];

/// A DTLS double of two datagrams: the hello `[22, 'C', n, fingerprint]` and its answer
/// `[22, 'S', n, fingerprint]`. Handshake `n` gives the key [`client_key`] of n and [`server_key`]
/// of n. A client of ours counts them from 1, over all its streams.
#[derive(Default)]
pub struct FakeDtls(AtomicU8);
struct FakeHandshake {
    role: DtlsRole,
    n: u8,
    peer: Fingerprint,
    said: Option<Instant>,
    done: bool,
    anew: u32,
}
pub const fn client_key(n: u8) -> u8 {
    50 + 2 * n
}
pub const fn server_key(n: u8) -> u8 {
    51 + 2 * n
}
pub fn hello(kind: u8, n: u8, print: Fingerprint) -> Vec<u8> {
    [&[22, kind, n][..], &print].concat()
}
impl DtlsProvider for FakeDtls {
    fn fingerprint(&self) -> Fingerprint {
        OUR_PRINT
    }
    fn handshake(&self, role: DtlsRole, peer: &Fingerprint) -> io::Result<Box<dyn DtlsHandshake>> {
        let n = match role {
            DtlsRole::Client => self.0.fetch_add(1, Ordering::SeqCst) + 1,
            DtlsRole::Server => 0,
        };
        Ok(Box::new(FakeHandshake {
            role,
            n,
            peer: *peer,
            said: None,
            done: false,
            anew: 0,
        }))
    }
}
impl DtlsHandshake for FakeHandshake {
    fn may_begin_anew(&mut self) {
        self.anew += 1;
    }

    fn step(&mut self, datagram: Option<&[u8]>) -> DtlsStep {
        let mut step = DtlsStep::default();
        let (ours, theirs) = match self.role {
            DtlsRole::Client => (b'C', b'S'),
            DtlsRole::Server => (b'S', b'C'),
        };
        if let Some([22, kind, n, print @ ..]) = datagram
            && *kind == theirs
            && (!self.done || self.n == *n || self.anew > 0)
        {
            if self.role == DtlsRole::Server {
                step.outgoing.push(hello(ours, *n, OUR_PRINT));
            }
            let anew = self.role == DtlsRole::Server && self.n != *n && *print == self.peer;
            self.anew -= u32::from(self.done && anew);
            self.n = *n;
            if !std::mem::replace(&mut self.done, true) || anew {
                let keys = |n: u8| SrtpKeys {
                    suite: SrtpSuite::AesCm128HmacSha1_80,
                    master_key: [n; 16],
                    master_salt: [n; 14],
                };
                let (client, server) = (keys(client_key(*n)), keys(server_key(*n)));
                let (ours, theirs) = match self.role {
                    DtlsRole::Client => (client, server),
                    DtlsRole::Server => (server, client),
                };
                step.outcome = Some(match *print == self.peer {
                    true => Ok(DtlsKeys { ours, theirs }),
                    false => Err(DtlsError::WrongFingerprint),
                });
            }
        }
        let due = self
            .said
            .is_none_or(|at| at.elapsed() > Duration::from_millis(50));
        if self.role == DtlsRole::Client && !self.done && due {
            self.said = Some(Instant::now());
            step.outgoing.push(hello(ours, self.n, OUR_PRINT));
        }
        step
    }
}

/// The far end's `a=` lines for DTLS, with this fingerprint.
pub fn dtls_lines(setup: &str, print: Fingerprint) -> Vec<String> {
    let hex: Vec<String> = print.iter().map(|b| format!("{b:02X}")).collect();
    vec![
        format!("a=setup:{setup}"),
        format!("a=fingerprint:SHA-256 {}", hex.join(":")),
        "a=rtcp-mux".into(),
    ]
}

/// What `future` gives while this process runs for `time`. A while in which it stood still counts for
/// one step only: the client under test, which is in it too, could do nothing then either.
pub async fn within<T>(time: Duration, future: impl Future<Output = T>) -> Option<T> {
    const STEP: Duration = Duration::from_millis(10);
    let mut future = std::pin::pin!(future);
    for _ in 0..time.div_duration_f32(STEP).ceil() as u32 {
        if let Ok(given) = tokio::time::timeout(STEP, &mut future).await {
            return Some(given);
        }
    }
    None
}

/// The call and its far end, both to their end.
pub async fn both<A, B>(call: impl Future<Output = A>, far: impl Future<Output = B>) -> (A, B) {
    let (call, far) = (Box::pin(call), Box::pin(far));
    to_its_end(async { tokio::join!(call, far) }).await
}

/// What `call` gives at its end, which must come.
pub async fn to_its_end<T>(call: impl Future<Output = T>) -> T {
    // On the heap: a debug build would copy a whole call to the thread's small stack each time.
    let ended = within(Duration::from_secs(20), Box::pin(call)).await;
    ended.expect("the call has no end")
}

/// Where the client says in the offer of `invite` that it receives `kind`.
fn receives(invite: &Request, kind: &str) -> SocketAddr {
    let offer = String::from_utf8(invite.body.to_vec()).unwrap();
    SocketAddr::from(([127, 0, 0, 1], port_of(&offer, kind)))
}

/// The next datagram on `socket`, within a second.
pub async fn next_on(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let mut buf = [0u8; 2048];
    let read = within(Duration::from_secs(1), socket.recv_from(&mut buf));
    let (n, from) = read.await.expect("nothing came").unwrap();
    (buf[..n].to_vec(), from)
}

/// Be the server of the handshake that the client begins on `socket`; whatever comes before it
/// must be a hello. Returns its number and where the client is, once something else came: until
/// our answer is there, the client says its hello again.
pub async fn shake_as_server(socket: &UdpSocket) -> (u8, SocketAddr) {
    let (datagram, from) = next_on(socket).await;
    assert_eq!(datagram[..2], [22, b'C'], "not a hello: {datagram:?}");
    assert_eq!(datagram[3..], OUR_PRINT);
    let answer = hello(b'S', datagram[2], THEIR_PRINT);
    socket.send_to(&answer, from).await.unwrap();
    let mut next = [0u8; 2048];
    loop {
        let read = within(Duration::from_secs(1), socket.peek_from(&mut next));
        let (n, _) = read.await.expect("nothing after the handshake").unwrap();
        if next[..n] != datagram {
            return (datagram[2], from);
        }
        next_on(socket).await;
    }
}

/// Be the client of handshake `n` with the client under test, which is at `to`. Skips media that
/// was still on the way.
pub async fn shake_as_client(socket: &UdpSocket, to: SocketAddr, n: u8) {
    let ours = hello(b'C', n, THEIR_PRINT);
    socket.send_to(&ours, to).await.unwrap();
    loop {
        let (datagram, from) = next_on(socket).await;
        if datagram[0] == 22 {
            assert_eq!(datagram, hello(b'S', n, OUR_PRINT));
            assert_eq!(from, to);
            return;
        }
    }
}

/// A receiver report of the far end, under key `n` if there is one.
pub fn report_packet(n: Option<u8>) -> Vec<u8> {
    let mut packet = vec![0x80, 201, 0, 1, 7, 7, 7, 7];
    packet.extend(n.into_iter().flat_map(|n| [n; TAG]));
    packet
}

pub fn required(client: Client, key_exchange: KeyExchange) -> Result<Client, MediaEncryptionError> {
    client.with_media_encryption(
        MediaEncryption::Required,
        key_exchange,
        Arc::new(FakeSrtp::default()),
        None,
    )
}

/// What the server says to an INVITE with this description: a status, and the lines of its own.
pub type Answer = Box<dyn FnMut(&str) -> (u16, Vec<String>) + Send>;

/// The server's side: it registers anyone, answers an INVITE with `answer`, and sends an INVITE
/// with `offer` once a client has registered.
pub struct Server {
    /// Where it takes SIP.
    at: IpAddr,
    /// Of its clients.
    pub network: Network,
    pub port: u16,
    pub seen: Arc<Mutex<Vec<SipMessage>>>,
    /// The client's INVITE of this number, and those after it, get no answer as long as this stands.
    pub waits: Arc<AtomicUsize>,
    /// Where the descriptions of the server say that it receives RTP.
    pub media: Arc<UdpSocket>,
    /// The port above that one, where the client's reports go unless both share a port. If it were
    /// free, it could be the `media` of another test.
    pub reports: UdpSocket,
    /// What is put in here goes to the client.
    pub send: mpsc::UnboundedSender<Vec<u8>>,
    /// How many milliseconds the server takes to answer an INVITE.
    pub thinks: Arc<AtomicU64>,
}

pub fn description(port: u16, media: &[&str]) -> String {
    description_at(IPV4, port, media)
}

/// `PORT` in the lines is `port`, and `HOST` is `address`.
pub fn description_at(address: IpAddr, port: u16, media: &[&str]) -> String {
    let host = address.to_string();
    let address = match address {
        IpAddr::V4(ip) => format!("IP4 {ip}"),
        IpAddr::V6(ip) => format!("IP6 {ip}"),
    };
    let mut text = format!("v=0\r\no=- 5 5 IN {address}\r\ns=-\r\nc=IN {address}\r\nt=0 0\r\n");
    for line in media {
        let line = line.replace("PORT", &port.to_string());
        text.push_str(&line.replace("HOST", &host));
        text.push_str("\r\n");
    }
    text
}

/// Two sockets of the far end for one stream, the second on the port above the first.
pub async fn pair() -> (UdpSocket, UdpSocket) {
    pair_at(IPV4).await
}

pub async fn pair_at(address: IpAddr) -> (UdpSocket, UdpSocket) {
    loop {
        let rtp = UdpSocket::bind((address, 0)).await.unwrap();
        let port = rtp.local_addr().unwrap().port();
        if let Ok(rtcp) = UdpSocket::bind((address, port.wrapping_add(1))).await {
            return (rtp, rtcp);
        }
    }
}

pub async fn server(answer: Option<&[&str]>, offer: Option<&[&str]>) -> Server {
    let lines = answer.map(|lines| lines.iter().map(|l| l.to_string()).collect::<Vec<_>>());
    let answer = lines.map(|lines| Box::new(move |_: &str| (200u16, lines.clone())) as Answer);
    server_that(answer, offer).await
}

pub async fn server_that(answer: Option<Answer>, offer: Option<&[&str]>) -> Server {
    server_on(Way::Ipv4, answer, offer).await
}

/// One whose clients have this way.
pub async fn server_on(way: Way, mut answer: Option<Answer>, offer: Option<&[&str]>) -> Server {
    let (at, media_at) = (way.sip(), way.described());
    let (media, reports) = pair_at(media_at).await;
    let media_port = media.local_addr().unwrap().port();
    let offer = offer.map(|lines| description_at(media_at, media_port, lines));
    let listener = TcpListener::bind((at, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let thinks = Arc::new(AtomicU64::new(0));
    let thinking = thinks.clone();
    let waits = Arc::new(AtomicUsize::new(usize::MAX));
    let waiting = waits.clone();
    let (send, mut to_send) = mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut framer = StreamFramer::new(1 << 20);
        let mut buf = [0u8; 4096];
        let mut invites = 0;
        loop {
            while let Some(message) = framer.next_message() {
                let message = parse(&message.unwrap()).unwrap();
                log.lock().unwrap().push(message.clone());
                let SipMessage::Request(request) = message else {
                    continue;
                };
                if request.method == Method::Ack {
                    continue;
                }
                let mut ok = Response::for_request(&request, 200, "OK");
                match (&request.method, &mut answer) {
                    (Method::Register, _) => ok.headers.push("Expires", "300"),
                    (Method::Invite, Some(answer)) => {
                        let offer = String::from_utf8(request.body.to_vec()).unwrap();
                        let (status, lines) = answer(&offer);
                        let time = thinking.load(Ordering::Relaxed);
                        tokio::time::sleep(Duration::from_millis(time)).await;
                        invites += 1;
                        while waiting.load(Ordering::Relaxed) <= invites {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                        if status != 200 {
                            ok = Response::for_request(&request, status, "No");
                        }
                        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
                        let answer = match status {
                            200 => description_at(media_at, media_port, &lines),
                            _ => String::new(),
                        };
                        ok.headers.push(
                            "Contact",
                            format!("<sip:1003@localhost:{port};transport=tls>"),
                        );
                        // The client refreshes the session, if it asked for a timer.
                        if let Some(interval) = request.headers.get("Session-Expires") {
                            let interval = interval.split(';').next().unwrap();
                            ok.headers
                                .push("Session-Expires", format!("{interval};refresher=uac"));
                        }
                        ok.headers.push("Content-Type", "application/sdp");
                        let mut headers = Headers::new();
                        for (name, value) in
                            ok.headers.iter().filter(|(n, _)| *n != "Content-Length")
                        {
                            headers.push(name, value);
                        }
                        headers.push("Content-Length", answer.len().to_string());
                        ok.headers = headers;
                        ok.body = Bytes::from(answer);
                    }
                    _ => {}
                }
                stream
                    .write_all(&SipMessage::Response(ok).to_bytes())
                    .await
                    .unwrap();
                if let (Method::Register, Some(offer)) = (&request.method, &offer) {
                    stream.write_all(&invite(port, offer)).await.unwrap();
                }
            }
            tokio::select! {
                read = stream.read(&mut buf) => match read {
                    Ok(n) if n > 0 => framer.push(&buf[..n]),
                    _ => return,
                },
                Some(bytes) = to_send.recv() => stream.write_all(&bytes).await.unwrap(),
            }
        }
    });
    Server {
        at,
        network: way.network(),
        port,
        seen,
        thinks,
        waits,
        media: Arc::new(media),
        reports,
        send,
    }
}

pub fn invite(port: u16, offer: &str) -> Vec<u8> {
    request(port, Method::Invite, 1, "<sip:1001@example.com>", offer)
}

/// A request of the server's call; `to` has the client's tag once there is one.
pub fn request(port: u16, method: Method, cseq: u32, to: &str, body: &str) -> Vec<u8> {
    let mut h = Headers::new();
    h.push(
        "Via",
        format!("SIP/2.0/TLS 127.0.0.1:{port};branch=z9hG4bKsrv{cseq}{method:?}"),
    );
    h.push("From", "<sip:1003@example.com>;tag=abc");
    h.push("To", to);
    h.push("Call-ID", "invite-1@test");
    h.push("CSeq", format!("{cseq} {}", method.as_str()));
    h.push("Max-Forwards", "70");
    h.push(
        "Contact",
        format!("<sip:1003@localhost:{port};transport=tls>"),
    );
    h.push("Content-Type", "application/sdp");
    h.push("Content-Length", body.len().to_string());
    SipMessage::Request(Request {
        method,
        uri: Uri::new("sip:1001@127.0.0.1"),
        headers: h,
        body: Bytes::from(body.to_string()),
    })
    .to_bytes()
}

impl Server {
    pub fn account(&self) -> Account {
        Account {
            outbound_proxy: None,
            user: "1001".into(),
            password: "pw".into(),
            // Of either family.
            domain: "localhost".into(),
            port: self.port,
            transport: Transport::Tls,
        }
    }

    pub async fn client(&self) -> Client {
        self.client_with(MediaEncryption::Required).await.0
    }

    pub async fn client_with(&self, encryption: MediaEncryption) -> (Client, Arc<FakeSrtp>) {
        let srtp = Arc::new(FakeSrtp::default());
        let client = self.plain_client().await;
        let client = client
            .with_media_encryption(encryption, KeyExchange::Sdes, srtp.clone(), None)
            .unwrap();
        (client, srtp)
    }

    /// A client that does not encrypt.
    pub async fn plain_client(&self) -> Client {
        let transport = TlsTransport::connect_host(&self.at.to_string(), self.port, &Passthrough)
            .await
            .unwrap();
        Client::new(Driver::start_tls(transport)).with_network(self.network.clone())
    }

    /// A client that can do DTLS, and offers keys by `offers`.
    pub async fn dtls_client(
        &self,
        encryption: MediaEncryption,
        offers: KeyExchange,
    ) -> (Client, Arc<FakeSrtp>) {
        let srtp = Arc::new(FakeSrtp::default());
        let dtls = Arc::new(FakeDtls::default());
        let client = self.plain_client().await;
        let client = client
            .with_media_encryption(encryption, offers, srtp.clone(), Some(dtls))
            .unwrap();
        (client, srtp)
    }

    pub fn requests(&self, method: Method) -> Vec<Request> {
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .filter_map(|m| match m {
                SipMessage::Request(r) if r.method == method => Some(r.clone()),
                _ => None,
            })
            .collect()
    }

    /// Where the client says, in the last offer that it made, that it receives `kind`; waits until
    /// that has been answered with 200 and acknowledged.
    pub async fn answered_offer(&self, kind: &str) -> SocketAddr {
        while self.requests(Method::Ack).is_empty() || !self.is_settled() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        receives(&self.requests(Method::Invite).pop().unwrap(), kind)
    }

    /// The same for the first offer, though the client may have made another since.
    pub async fn first_answered_offer(&self, kind: &str) -> SocketAddr {
        while self.requests(Method::Ack).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        receives(&self.requests(Method::Invite)[0], kind)
    }

    /// Whether the last INVITE has its ACK.
    fn is_settled(&self) -> bool {
        let number = |r: &Request| {
            let cseq = r.headers.get("CSeq").unwrap();
            cseq.split(' ').next().unwrap().to_string()
        };
        let last = |method| self.requests(method).last().map(number);
        last(Method::Invite) == last(Method::Ack)
    }

    /// The final answer to the server's own INVITE.
    pub async fn final_response(&self) -> Response {
        self.final_response_to(1).await
    }

    pub async fn final_response_to(&self, cseq: u32) -> Response {
        let cseq = format!("{cseq} INVITE");
        for _ in 0..500 {
            let found = self.seen.lock().unwrap().iter().find_map(|m| match m {
                SipMessage::Response(r)
                    if r.status >= 200 && r.headers.get("CSeq") == Some(cseq.as_str()) =>
                {
                    Some(r.clone())
                }
                _ => None,
            });
            if let Some(response) = found {
                return response;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no final response");
    }

    /// End the call that the client made.
    pub fn hang_up(&self) {
        let ack = self.requests(Method::Ack).pop().expect("a call");
        let ours = |name: &str| ack.headers.get(name).unwrap().to_string();
        let bye = request(self.port, Method::Bye, 1, &ours("From"), "");
        let bye = String::from_utf8(bye).unwrap();
        let bye = bye
            .replace("<sip:1003@example.com>;tag=abc", &ours("To"))
            .replace("invite-1@test", &ours("Call-ID"));
        self.send.send(bye.into_bytes()).unwrap();
    }

    pub async fn heard_media(&self) -> bool {
        let mut buf = [0u8; 2048];
        let heard = self.media.recv_from(&mut buf);
        tokio::time::timeout(Duration::from_millis(300), heard)
            .await
            .is_ok()
    }
}

pub fn call_options() -> CallOptions {
    CallOptions {
        target: "1003".into(),
        duration: Duration::from_millis(300),
        audio_source: AudioSourceSpec::Tone(440),
        audio_sink: AudioSinkSpec::Null,
        media_timeout: Duration::ZERO,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: None,
        hold_for: Duration::ZERO,
        cancel_after: None,
        answer_timeout: Duration::from_secs(5),
        session_expires: None,
    }
}

pub fn camera() -> VideoOptions {
    VideoOptions {
        source: VideoSource::Camera,
        ..VideoOptions::default()
    }
}

/// Answer the server's INVITE, taking video if that is offered.
pub async fn listen(server: &Server) -> Response {
    listen_while(server, server.final_response()).await
}

pub async fn listen_while<T>(server: &Server, script: impl Future<Output = T>) -> T {
    let (progress, _kept) = mpsc::unbounded_channel();
    listen_with(server, server.client().await, progress, script).await
}

/// `client` answers every INVITE of the server, with video, until `script` is done.
pub async fn listen_with<T>(
    server: &Server,
    client: Client,
    progress: mpsc::UnboundedSender<ListenProgress>,
    script: impl Future<Output = T>,
) -> T {
    listen_by(listen_options(), server, client, progress, script).await
}

pub fn listen_options() -> ListenOptions {
    ListenOptions {
        auto_answer: true,
        answer_after: Duration::ZERO,
        reject: None,
        reject_after: Duration::ZERO,
        max_calls: None,
        audio_source: AudioSourceSpec::Tone(440),
        audio_sink: AudioSinkSpec::Null,
        media_timeout: Duration::ZERO,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: None,
        hold_for: Duration::ZERO,
        session_expires: None,
    }
}

/// [`listen_with`], by other options than the usual.
pub async fn listen_by<T>(
    options: ListenOptions,
    server: &Server,
    client: Client,
    progress: mpsc::UnboundedSender<ListenProgress>,
    script: impl Future<Output = T>,
) -> T {
    let listening = Box::pin(client.listen_with_video(
        server.account(),
        options,
        camera(),
        std::future::pending(),
        progress,
    ));
    tokio::select! {
        ended = listening => panic!("stopped listening: {ended:?}"),
        done = script => done,
    }
}

pub const H264: [&str; 2] = [
    "a=rtpmap:96 H264/90000",
    "a=fmtp:96 profile-level-id=42C01E;packetization-mode=1",
];
/// 30 bytes of 9, as `base64` prints them.
pub const PEER_VIDEO_KEY: &str = "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJ";

/// Key `n` of a client, as `base64` prints it.
pub fn our_key(n: u8) -> String {
    // 16 bytes n and 14 bytes n + 100: five groups of n, one mixed, four of n + 100.
    let mixed = [n, n + 100, n + 100];
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bits = u32::from_be_bytes([0, mixed[0], mixed[1], mixed[2]]);
    let group = [18, 12, 6, 0].map(|shift| char::from(alphabet[(bits >> shift) as usize & 63]));
    let mixed: String = group.iter().collect();
    format!("{}{mixed}{}", &key(n)[..20], &key(n + 100)[..16])
}

/// The key that is `n` thirty times, as `base64` prints it. Its tag is `[n; TAG]`.
pub fn key(n: u8) -> String {
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bits = u32::from_be_bytes([0, n, n, n]);
    let group = [18, 12, 6, 0].map(|shift| char::from(alphabet[(bits >> shift) as usize & 63]));
    group.iter().collect::<String>().repeat(10)
}

pub fn crypto(n: u8) -> String {
    format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{}", key(n))
}

/// A G.711 packet of the far end, under key `n` if there is one.
pub fn audio_packet(seq: u16, n: Option<u8>) -> Vec<u8> {
    let mut packet = vec![0x80, 0];
    packet.extend(seq.to_be_bytes());
    packet.extend((u32::from(seq) * 160).to_be_bytes());
    packet.extend([7, 7, 7, 7]);
    packet.resize(172, 0xD5);
    packet.extend(n.into_iter().flat_map(|n| [n; TAG]));
    packet
}

/// The port of the client's media line that begins with `m=<kind> `.
pub fn port_of(description: &str, kind: &str) -> u16 {
    let (_, line) = description.split_once(&format!("m={kind} ")).unwrap();
    line.split(' ').next().unwrap().parse().unwrap()
}

/// Offer `lines` in the call that `ok` began, and give the answer.
pub async fn offer_again(server: &Server, ok: &Response, cseq: u32, lines: &[String]) -> String {
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let offer = description(server.media.local_addr().unwrap().port(), &lines)
        .replace("o=- 5 5", &format!("o=- 5 {}", 5 + cseq));
    let to = ok.headers.get("To").unwrap();
    server
        .send
        .send(request(server.port, Method::Invite, cseq, to, &offer))
        .unwrap();
    let answer = server.final_response_to(cseq).await;
    assert_eq!(answer.status, 200);
    server
        .send
        .send(request(server.port, Method::Ack, cseq, to, ""))
        .unwrap();
    String::from_utf8(answer.body.to_vec()).unwrap()
}
