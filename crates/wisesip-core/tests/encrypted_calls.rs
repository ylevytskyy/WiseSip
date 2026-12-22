//! What a client that requires media encryption offers, takes and refuses, against a scripted
//! server. The SRTP provider here is a double: the real one is tested in its own crate.

use bytes::Bytes;
use std::{
    future::Future,
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::mpsc,
};
use wisesip_core::{
    Account, AudioSinkSpec, AudioSourceSpec, CallError, CallOptions, Client, Driver, EndReason,
    KeyExchange, ListenOptions, MediaEncryption, MediaEncryptionError, SrtpError, SrtpKeys,
    SrtpProvider, SrtpSession, SrtpSuite, TcpTransport, TlsError, TlsProvider, TlsStream,
    TlsTransport, Transport, UdpTransport, VideoOptions, VideoSource,
};
use wisesip_sdp::NegotiateError;
use wisesip_sip::{
    Headers, Method, Request, Response, SipMessage, Uri, framing::StreamFramer, parse,
};

const PEER_KEY: &str = "ISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0+";

struct Passthrough;
impl TlsProvider for Passthrough {
    fn connect(
        &self,
        _server_name: &str,
        tcp: TcpStream,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn TlsStream>, TlsError>> + Send>> {
        Box::pin(async move { Ok(Box::new(tcp) as Box<dyn TlsStream>) })
    }
}

/// Key n of a client is n sixteen times, then n + 100 fourteen times. Packets go out as they
/// are, and none that comes in is authentic.
#[derive(Default)]
struct FakeSrtp(AtomicU8);
/// Keys 1 and 2 as `base64` prints them.
const OUR_KEYS: [&str; 2] = [
    "AQEBAQEBAQEBAQEBAQEBAWVlZWVlZWVlZWVlZWVl",
    "AgICAgICAgICAgICAgICAmZmZmZmZmZmZmZmZmZm",
];
struct Through;
impl SrtpProvider for FakeSrtp {
    fn session(&self, _keys: &SrtpKeys) -> Box<dyn SrtpSession> {
        Box::new(Through)
    }
    fn generate_keys(&self, suite: SrtpSuite) -> io::Result<SrtpKeys> {
        let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(SrtpKeys {
            suite,
            master_key: [n; 16],
            master_salt: [n + 100; 14],
        })
    }
}
impl SrtpSession for Through {
    fn protect_rtp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
        Ok(())
    }
    fn unprotect_rtp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
        Err(SrtpError::AuthFailed)
    }
    fn protect_rtcp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
        Ok(())
    }
    fn unprotect_rtcp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
        Err(SrtpError::AuthFailed)
    }
}

fn required(client: Client, key_exchange: KeyExchange) -> Result<Client, MediaEncryptionError> {
    client.with_media_encryption(
        MediaEncryption::Required,
        key_exchange,
        Arc::new(FakeSrtp::default()),
    )
}

/// The server's side: it registers anyone, answers an INVITE with `answer`, and sends an INVITE
/// with `offer` once a client has registered.
struct Server {
    port: u16,
    seen: Arc<Mutex<Vec<SipMessage>>>,
    /// Where the descriptions of the server say that it receives RTP.
    media: UdpSocket,
    /// What is put in here goes to the client.
    send: mpsc::UnboundedSender<Vec<u8>>,
}

fn description(port: u16, media: &[&str]) -> String {
    let mut text =
        String::from("v=0\r\no=- 5 5 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n");
    for line in media {
        text.push_str(&line.replace("PORT", &port.to_string()));
        text.push_str("\r\n");
    }
    text
}

async fn server(answer: Option<&[&str]>, offer: Option<&[&str]>) -> Server {
    let media = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let media_port = media.local_addr().unwrap().port();
    let answer = answer.map(|lines| description(media_port, lines));
    let offer = offer.map(|lines| description(media_port, lines));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let (send, mut to_send) = mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut framer = StreamFramer::new(1 << 20);
        let mut buf = [0u8; 4096];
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
                match (&request.method, &answer) {
                    (Method::Register, _) => ok.headers.push("Expires", "300"),
                    (Method::Invite, Some(answer)) => {
                        ok.headers.push(
                            "Contact",
                            format!("<sip:1003@127.0.0.1:{port};transport=tls>"),
                        );
                        ok.headers.push("Content-Type", "application/sdp");
                        let mut headers = Headers::new();
                        for (name, value) in
                            ok.headers.iter().filter(|(n, _)| *n != "Content-Length")
                        {
                            headers.push(name, value);
                        }
                        headers.push("Content-Length", answer.len().to_string());
                        ok.headers = headers;
                        ok.body = Bytes::from(answer.clone());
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
        port,
        seen,
        media,
        send,
    }
}

fn invite(port: u16, offer: &str) -> Vec<u8> {
    request(port, Method::Invite, 1, "<sip:1001@example.com>", offer)
}

/// A request of the server's call; `to` has the client's tag once there is one.
fn request(port: u16, method: Method, cseq: u32, to: &str, body: &str) -> Vec<u8> {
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
        format!("<sip:1003@127.0.0.1:{port};transport=tls>"),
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
    fn account(&self) -> Account {
        Account {
            outbound_proxy: None,
            user: "1001".into(),
            password: "pw".into(),
            domain: "127.0.0.1".into(),
            port: self.port,
            transport: Transport::Tls,
        }
    }

    async fn client(&self) -> Client {
        let transport = TlsTransport::connect_host("127.0.0.1", self.port, &Passthrough)
            .await
            .unwrap();
        required(Client::new(Driver::start_tls(transport)), KeyExchange::Sdes).unwrap()
    }

    fn requests(&self, method: Method) -> Vec<Request> {
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .filter_map(|m| match m {
                SipMessage::Request(r) if r.method == method => Some(r.clone()),
                _ => None,
            })
            .collect()
    }

    /// The final answer to the server's own INVITE.
    async fn final_response(&self) -> Response {
        self.final_response_to(1).await
    }

    async fn final_response_to(&self, cseq: u32) -> Response {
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

    async fn heard_media(&self) -> bool {
        let mut buf = [0u8; 2048];
        let heard = self.media.recv_from(&mut buf);
        tokio::time::timeout(Duration::from_millis(300), heard)
            .await
            .is_ok()
    }
}

fn call_options() -> CallOptions {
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

fn camera() -> VideoOptions {
    VideoOptions {
        source: VideoSource::Camera,
        ..VideoOptions::default()
    }
}

/// Answer the server's INVITE, taking video if that is offered.
async fn listen(server: &Server) -> Response {
    listen_while(server, server.final_response()).await
}

async fn listen_while<T>(server: &Server, script: impl Future<Output = T>) -> T {
    let client = server.client().await;
    let options = ListenOptions {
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
    };
    let (progress, _kept) = mpsc::unbounded_channel();
    let listening = client.listen_with_video(
        server.account(),
        options,
        camera(),
        std::future::pending(),
        progress,
    );
    tokio::select! {
        ended = listening => panic!("stopped listening: {ended:?}"),
        done = script => done,
    }
}

#[tokio::test]
async fn encryption_without_tls_is_refused_at_setup() {
    let udp = || async {
        let any = "127.0.0.1:0".parse().unwrap();
        Client::new(Driver::start(UdpTransport::bind(any).await.unwrap()))
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let tcp = TcpTransport::connect_host("127.0.0.1", port).await.unwrap();
    let tcp = Client::new(Driver::start_tcp(tcp));
    for client in [udp().await, tcp] {
        assert_eq!(
            required(client, KeyExchange::Sdes).unwrap_err(),
            MediaEncryptionError::NeedsTls
        );
    }
    // Off is what every client is.
    let off = udp().await.with_media_encryption(
        MediaEncryption::Off,
        KeyExchange::Sdes,
        Arc::new(FakeSrtp::default()),
    );
    assert!(off.is_ok());
}

#[tokio::test]
async fn dtls_is_refused_by_name() {
    let server = server(None, None).await;
    let transport = TlsTransport::connect_host("127.0.0.1", server.port, &Passthrough)
        .await
        .unwrap();
    let error = required(Client::new(Driver::start_tls(transport)), KeyExchange::Dtls).unwrap_err();
    assert_eq!(error.to_string(), "DTLS-SRTP not supported yet");
}

#[tokio::test]
async fn the_offer_is_encrypted_audio_only_and_its_answer_is_taken() {
    let crypto = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_KEY}");
    let server = server(Some(&["m=audio PORT RTP/SAVP 0", &crypto]), None).await;
    let client = server.client().await;
    let (progress, _kept) = mpsc::unbounded_channel();
    client
        .call_with_video(server.account(), call_options(), camera(), progress)
        .await
        .unwrap();
    let invites = server.requests(Method::Invite);
    let offer = String::from_utf8(invites[0].body.to_vec()).unwrap();
    assert!(offer.contains(" RTP/SAVP "), "{offer}");
    assert!(
        !offer.contains("RTP/AVP") && !offer.contains("m=video"),
        "{offer}"
    );
    assert_eq!(offer.matches("a=crypto:").count(), 1);
    assert!(
        offer.contains(&format!("inline:{}\r\n", OUR_KEYS[0])),
        "{offer}"
    );
    assert!(server.heard_media().await);
}

#[tokio::test]
async fn a_plain_answer_ends_the_call_and_nothing_is_sent() {
    let server = server(Some(&["m=audio PORT RTP/AVP 0"]), None).await;
    let client = server.client().await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let result = client
        .call(server.account(), call_options(), progress)
        .await;
    assert!(
        matches!(result, Err(CallError::Media(NegotiateError::NoAudioStream))),
        "{result:?}"
    );
    assert_eq!(server.requests(Method::Bye).len(), 1);
    assert!(!server.heard_media().await);
}

#[tokio::test]
async fn a_plain_offer_is_refused_with_488() {
    let server = server(None, Some(&["m=audio PORT RTP/AVP 0"])).await;
    assert_eq!(listen(&server).await.status, 488);
    assert!(!server.heard_media().await);
}

#[tokio::test]
async fn an_encrypted_offer_is_answered_with_our_key_and_its_plain_video_declined() {
    let crypto = format!("a=crypto:3 AES_CM_128_HMAC_SHA1_80 inline:{PEER_KEY}");
    let server = server(
        None,
        Some(&[
            "m=audio PORT RTP/SAVP 0",
            &crypto,
            "m=video PORT RTP/AVP 99",
            "a=rtpmap:99 H264/90000",
            "a=fmtp:99 profile-level-id=42C01E;packetization-mode=1",
        ]),
    )
    .await;
    let response = listen(&server).await;
    assert_eq!(response.status, 200);
    let answer = String::from_utf8(response.body.to_vec()).unwrap();
    assert!(answer.contains(" RTP/SAVP "), "{answer}");
    assert!(
        answer.contains("a=crypto:3 AES_CM_128_HMAC_SHA1_80 inline:"),
        "{answer}"
    );
    assert!(
        answer.contains(&format!("inline:{}\r\n", OUR_KEYS[0])),
        "{answer}"
    );
    assert!(answer.contains("m=video 0 "), "{answer}");
}

/// Every call has a key of its own, and a message shown by `Debug` has none.
#[tokio::test]
async fn the_next_call_has_another_key_and_debug_shows_neither() {
    let crypto = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_KEY}");
    let server = server(Some(&["m=audio PORT RTP/SAVP 0", &crypto]), None).await;
    let client = server.client().await;
    for _ in 0..2 {
        let (progress, _kept) = mpsc::unbounded_channel();
        client
            .call(server.account(), call_options(), progress)
            .await
            .unwrap();
    }
    let invites = server.requests(Method::Invite);
    let shown = format!("{invites:?}");
    assert_eq!(invites.len(), 2);
    for (invite, key) in invites.iter().zip(OUR_KEYS) {
        let offer = String::from_utf8(invite.body.to_vec()).unwrap();
        assert!(offer.contains(key), "{offer}");
        assert!(!shown.contains(key), "{shown}");
    }
}

/// A re-INVITE in an encrypted call: the same keys are taken, and plain RTP, other keys and
/// another suite are refused, which leaves the call as it was.
#[tokio::test]
async fn a_reinvite_keeps_the_keys_or_is_refused() {
    let line = |suite: &str, key: &str| format!("a=crypto:1 {suite} inline:{key}");
    let (s80, s32) = ("AES_CM_128_HMAC_SHA1_80", "AES_CM_128_HMAC_SHA1_32");
    let same = line(s80, PEER_KEY);
    let server = server(None, Some(&["m=audio PORT RTP/SAVP 0", &same])).await;
    let port = server.media.local_addr().unwrap().port();
    let script = async {
        let answered = server.final_response().await;
        let to = answered.headers.get("To").unwrap().to_string();
        let send = |method, cseq, body: &str| {
            let bytes = request(server.port, method, cseq, &to, body);
            server.send.send(bytes).unwrap();
        };
        send(Method::Ack, 1, "");
        let offers: [(&[&str], u16); 5] = [
            (&["m=audio PORT RTP/AVP 0"], 488),
            (&["m=audio PORT RTP/SAVP 0", &line(s80, OUR_KEYS[1])], 488),
            (&["m=audio PORT RTP/SAVP 0", &line(s32, PEER_KEY)], 488),
            (&["m=audio PORT RTP/SAVP 0", &same, "a=sendonly"], 200),
            (&["m=audio PORT RTP/SAVP 0", &same], 200),
        ];
        for (cseq, (offer, status)) in (2..).zip(offers) {
            send(Method::Invite, cseq, &description(port, offer));
            let response = server.final_response_to(cseq).await;
            assert_eq!(response.status, status, "{offer:?}");
            send(Method::Ack, cseq, "");
            if status == 200 {
                let answer = String::from_utf8(response.body.to_vec()).unwrap();
                assert!(answer.contains(" RTP/SAVP "), "{answer}");
                assert!(answer.contains(OUR_KEYS[0]), "{answer}");
            }
        }
    };
    listen_while(&server, script).await;
}

/// Packets that do not authenticate do not keep a dead call alive.
#[tokio::test]
async fn unauthentic_packets_are_not_a_sign_of_life() {
    let crypto = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_KEY}");
    let server = server(Some(&["m=audio PORT RTP/SAVP 0", &crypto]), None).await;
    let client = server.client().await;
    let options = CallOptions {
        duration: Duration::from_secs(5),
        media_timeout: Duration::from_millis(500),
        ..call_options()
    };
    let (progress, _kept) = mpsc::unbounded_channel();
    let call = client.call(server.account(), options, progress);
    let junk = async {
        let mut buf = [0u8; 2048];
        let (_, rtp) = server.media.recv_from(&mut buf).await.unwrap();
        let rtcp = SocketAddr::new(rtp.ip(), rtp.port() + 1);
        let mut packet = vec![0x80, 0, 0, 1, 0, 0, 0, 1, 9, 9, 9, 9];
        packet.resize(182, 0x55);
        loop {
            server.media.send_to(&packet, rtp).await.unwrap();
            let report = [0x80, 201, 0, 1, 9, 9, 9, 9];
            server.media.send_to(&report, rtcp).await.unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let report = tokio::select! {
        report = call => report.unwrap(),
        () = junk => unreachable!(),
    };
    assert_eq!(report.reason, EndReason::MediaTimeout);
}
