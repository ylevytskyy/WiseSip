//! The driver over TLS, against a scripted server on a real loopback connection. The Core holds
//! no crypto, so the providers here are test doubles: one passes the TCP stream through
//! unencrypted, one fails the way a verifier rejecting the certificate would.

use bytes::Bytes;
use std::{
    future::Future,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Mutex,
};
use wisesip_core::{
    Account, Client, Driver, Incoming, TlsError, TlsErrorKind, TlsProvider, TlsStream,
    TlsTransport, Transport,
};
use wisesip_sip::{
    Headers, Method, Request, Response, SipMessage, Uri, framing::StreamFramer, parse,
    timers::Timers,
};

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

/// Hands the TCP stream back as the "TLS" stream, and remembers the name it was asked for.
#[derive(Default)]
struct Passthrough {
    names: Arc<StdMutex<Vec<String>>>,
}

impl TlsProvider for Passthrough {
    fn connect(
        &self,
        server_name: &str,
        tcp: TcpStream,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn TlsStream>, TlsError>> + Send>> {
        self.names.lock().unwrap().push(server_name.to_string());
        Box::pin(async move { Ok(Box::new(tcp) as Box<dyn TlsStream>) })
    }
}

struct Failing(TlsErrorKind);

impl TlsProvider for Failing {
    fn connect(
        &self,
        _server_name: &str,
        _tcp: TcpStream,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn TlsStream>, TlsError>> + Send>> {
        let kind = self.0;
        Box::pin(async move {
            Err(TlsError {
                kind,
                detail: "test".into(),
            })
        })
    }
}

fn ok(req: &Request) -> Vec<u8> {
    let mut r = Response::for_request(req, 200, "OK");
    r.headers.push("Expires", "300");
    SipMessage::Response(r).to_bytes()
}

fn invite(server: SocketAddr) -> Vec<u8> {
    let mut h = Headers::new();
    h.push("Via", format!("SIP/2.0/TLS {server};branch=z9hG4bKsrv"));
    h.push("From", "<sip:1003@example.com>;tag=abc");
    h.push("To", "<sip:1001@example.com>");
    h.push("Call-ID", "invite-1@test");
    h.push("CSeq", "1 INVITE");
    h.push("Max-Forwards", "70");
    h.push("Contact", format!("<sip:1003@{server};transport=tls>"));
    h.push("Content-Length", "0");
    SipMessage::Request(Request {
        method: Method::Invite,
        uri: Uri::new("sip:1001@127.0.0.1"),
        headers: h,
        body: Bytes::new(),
    })
    .to_bytes()
}

struct Server {
    addr: SocketAddr,
    /// Every message the server read, in order.
    seen: Arc<Mutex<Vec<SipMessage>>>,
}

async fn read_message(stream: &mut TcpStream, framer: &mut StreamFramer) -> Option<SipMessage> {
    let mut buf = [0u8; 4096];
    loop {
        if let Some(message) = framer.next_message() {
            return parse(&message.ok()?).ok();
        }
        let n = stream.read(&mut buf).await.ok()?;
        if n == 0 {
            return None;
        }
        framer.push(&buf[..n]);
    }
}

/// Answers each request 200 after 150 ms (many T1 at the test's timers); with `then_invite`,
/// sends an INVITE of its own on the same connection after the first answer.
async fn server(then_invite: bool) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut framer = StreamFramer::new(1 << 20);
        while let Some(message) = read_message(&mut stream, &mut framer).await {
            log.lock().await.push(message.clone());
            let SipMessage::Request(req) = message else {
                continue;
            };
            tokio::time::sleep(Duration::from_millis(150)).await;
            stream.write_all(&ok(&req)).await.unwrap();
            if then_invite && req.method == Method::Register {
                stream.write_all(&invite(addr)).await.unwrap();
            }
        }
    });
    Server { addr, seen }
}

fn account(server: &Server, transport: Transport) -> Account {
    Account {
        outbound_proxy: None,
        user: "1001".into(),
        password: "pw".into(),
        domain: "127.0.0.1".into(),
        port: server.addr.port(),
        transport,
    }
}

async fn client(server: &Server, provider: &Passthrough) -> Client {
    let transport = TlsTransport::connect_host("127.0.0.1", server.addr.port(), provider)
        .await
        .expect("connects through the provider");
    Client::new(Driver::start_tls_with_timers(transport, fast_timers()))
}

#[tokio::test]
async fn registering_over_tls_names_tls_in_via_and_contact_and_sends_once() {
    let server = server(false).await;
    let provider = Passthrough::default();
    let client = client(&server, &provider).await;
    let registered = client
        .register(account(&server, Transport::Tls))
        .await
        .unwrap();
    assert_eq!(registered.expires, 300);
    // Long enough for any retransmission to have arrived.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let seen = server.seen.lock().await;
    assert_eq!(seen.len(), 1, "no retransmission on a reliable transport");
    let SipMessage::Request(register) = &seen[0] else {
        panic!("expected a request");
    };
    let via = register.headers.get("Via").unwrap();
    assert!(via.starts_with("SIP/2.0/TLS "), "{via}");
    let contact = register.headers.get("Contact").unwrap();
    assert!(
        contact.starts_with("<sip:1001@127.0.0.1:") && contact.ends_with(";transport=tls>"),
        "{contact}"
    );
    // The certificate is checked for the host that was connected to.
    assert_eq!(*provider.names.lock().unwrap(), ["127.0.0.1"]);
}

#[tokio::test]
async fn an_account_whose_transport_is_not_the_connections_is_refused() {
    let server = server(false).await;
    let client = client(&server, &Passthrough::default()).await;
    for wrong in [Transport::Udp, Transport::Tcp] {
        let result = client.register(account(&server, wrong)).await;
        assert!(
            matches!(result, Err(wisesip_core::RegisterError::InvalidAccount(_))),
            "{wrong:?}: {result:?}"
        );
    }
}

#[tokio::test]
async fn an_invite_from_the_server_arrives_on_the_registered_connection() {
    let server = server(true).await;
    let transport =
        TlsTransport::connect_host("127.0.0.1", server.addr.port(), &Passthrough::default())
            .await
            .unwrap();
    let driver = Driver::start_tls_with_timers(transport, fast_timers());
    let mut incoming = driver.incoming();
    let client = Client::new(driver);
    client
        .register(account(&server, Transport::Tls))
        .await
        .unwrap();
    let arrived = tokio::time::timeout(Duration::from_secs(2), incoming.recv())
        .await
        .expect("the INVITE arrives")
        .expect("the driver is running");
    let Incoming::Request { request, .. } = arrived else {
        panic!("expected a request");
    };
    assert_eq!(request.method, Method::Invite);
}

#[tokio::test]
async fn a_provider_that_rejects_the_issuer_fails_the_connect_naming_it() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let error =
        TlsTransport::connect_host("127.0.0.1", port, &Failing(TlsErrorKind::UnknownIssuer))
            .await
            .expect_err("the handshake fails");
    assert!(error.to_string().contains("unknown issuer"), "{error}");
}

#[tokio::test]
async fn each_failure_kind_reads_as_its_own_sentence() {
    for (kind, word) in [
        (TlsErrorKind::Expired, "expired"),
        (TlsErrorKind::WrongName, "another name"),
        (TlsErrorKind::UnknownIssuer, "unknown issuer"),
    ] {
        let text = TlsError {
            kind,
            detail: String::new(),
        }
        .to_string();
        assert!(text.contains(word), "{kind:?}: {text}");
    }
}

#[test]
fn a_tls_account_without_a_port_defaults_to_5061() {
    let account = |transport, port, proxy: Option<&str>| Account {
        outbound_proxy: proxy.map(String::from),
        user: "1001".into(),
        password: "pw".into(),
        domain: "pbx.example".into(),
        port,
        transport,
    };
    assert_eq!(
        account(Transport::Tls, 0, None).server(),
        ("pbx.example".to_string(), 5061)
    );
    assert_eq!(
        account(Transport::Tls, 0, Some("proxy.example")).server(),
        ("proxy.example".to_string(), 5061)
    );
    assert_eq!(
        account(Transport::Tcp, 0, Some("proxy.example")).server(),
        ("proxy.example".to_string(), 5060)
    );
    assert_eq!(
        account(Transport::Tls, 5071, None).server(),
        ("pbx.example".to_string(), 5071)
    );
}
