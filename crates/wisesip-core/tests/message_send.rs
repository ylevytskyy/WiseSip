//! `Client::send_message` against a scripted server on a real loopback socket (UDP and TCP).

use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::Mutex,
};
use wisesip_core::{Account, Client, Driver, TcpTransport, Transport, UdpTransport};
use wisesip_sip::{
    Request, Response, SipMessage, framing::StreamFramer, pager::MediaType, parse, timers::Timers,
};

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

/// What the server does with the n-th request it reads.
#[derive(Clone)]
enum Reply {
    Status(u16, Vec<(&'static str, &'static str)>),
    Silence,
}

fn status(code: u16) -> Reply {
    Reply::Status(code, Vec::new())
}

const CHALLENGE: &str = "Digest realm=\"pbx\", nonce=\"abc123\", algorithm=MD5, qop=\"auth\"";

struct Server {
    addr: SocketAddr,
    /// Every request the server read, in order.
    seen: Arc<Mutex<Vec<Request>>>,
}

fn answer(request: &Request, reply: &Reply) -> Option<Vec<u8>> {
    let Reply::Status(code, headers) = reply else {
        return None;
    };
    let mut response = Response::for_request(request, *code, "Scripted");
    for (name, value) in headers {
        response.headers.push(*name, *value);
    }
    Some(SipMessage::Response(response).to_bytes())
}

async fn server(transport: Transport, replies: Vec<Reply>) -> Server {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let next = move |index: usize| replies.get(index).cloned().unwrap_or(Reply::Silence);
    let addr = match transport {
        Transport::Udp => {
            let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let addr = socket.local_addr().unwrap();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65535];
                loop {
                    let (n, from) = socket.recv_from(&mut buf).await.unwrap();
                    let Ok(SipMessage::Request(request)) = parse(&buf[..n]) else {
                        continue;
                    };
                    let mut seen = log.lock().await;
                    let reply = next(seen.len());
                    seen.push(request.clone());
                    if let Some(bytes) = answer(&request, &reply) {
                        socket.send_to(&bytes, from).await.unwrap();
                    }
                }
            });
            addr
        }
        Transport::Tcp => {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut framer = StreamFramer::new(1 << 20);
                while let Some(SipMessage::Request(request)) =
                    read_message(&mut stream, &mut framer).await
                {
                    let mut seen = log.lock().await;
                    let reply = next(seen.len());
                    seen.push(request.clone());
                    if let Some(bytes) = answer(&request, &reply) {
                        stream.write_all(&bytes).await.unwrap();
                    }
                }
            });
            addr
        }
        Transport::Tls => unreachable!("TLS is not scripted here"),
    };
    Server { addr, seen }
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

/// A client on `transport`, and the account that reaches `server`.
async fn client_for(transport: Transport, server: &Server) -> (Client, Account) {
    let driver = match transport {
        Transport::Udp => {
            let socket = UdpTransport::bind("127.0.0.1:0".parse().unwrap())
                .await
                .unwrap();
            Driver::start_with_timers(socket, fast_timers())
        }
        _ => {
            let socket = TcpTransport::connect(server.addr).await.unwrap();
            Driver::start_tcp_with_timers(socket, fast_timers())
        }
    };
    let account = Account {
        user: "1201".into(),
        password: "test1201".into(),
        domain: "127.0.0.1".into(),
        port: server.addr.port(),
        transport,
        outbound_proxy: None,
    };
    (Client::new(driver), account)
}

fn plain() -> MediaType {
    MediaType::parse("text/plain; charset=UTF-8").unwrap()
}

#[tokio::test]
async fn a_202_answer_is_accepted_and_the_request_carries_the_body_exactly() {
    for transport in [Transport::Udp, Transport::Tcp] {
        let server = server(transport, vec![status(202)]).await;
        let (client, account) = client_for(transport, &server).await;
        let body = "привіт 👋".as_bytes();
        let sent = client.send_message(&account, "1202", &plain(), body).await;
        assert_eq!(sent.map(|a| a.status), Ok(202), "{transport:?}");
        let seen = server.seen.lock().await;
        assert_eq!(seen.len(), 1, "{transport:?}");
        let request = &seen[0];
        assert_eq!(request.method.as_str(), "MESSAGE");
        assert_eq!(request.uri.as_str(), "sip:1202@127.0.0.1");
        assert_eq!(&request.body[..], body, "{transport:?}");
    }
}

#[tokio::test]
async fn a_401_is_answered_with_one_authorized_retry() {
    for (code, challenge, answer) in [
        (401, "WWW-Authenticate", "Authorization"),
        (407, "Proxy-Authenticate", "Proxy-Authorization"),
    ] {
        let replies = vec![
            Reply::Status(code, vec![(challenge, CHALLENGE)]),
            status(200),
        ];
        let server = server(Transport::Udp, replies).await;
        let (client, account) = client_for(Transport::Udp, &server).await;
        let sent = client.send_message(&account, "1202", &plain(), b"hi").await;
        assert_eq!(sent.map(|a| a.status), Ok(200), "{code}");
        let seen = server.seen.lock().await;
        assert_eq!(seen.len(), 2, "one retry, no more ({code})");
        assert!(seen[0].headers.get(answer).is_none(), "{code}");
        let auth = seen[1]
            .headers
            .get(answer)
            .expect("the retry is authorized");
        assert!(auth.contains("username=\"1201\""), "{auth}");
        assert!(auth.contains("uri=\"sip:1202@127.0.0.1\""), "{auth}");
        assert_eq!(seen[0].headers.call_id(), seen[1].headers.call_id());
        assert_eq!(
            seen[0].headers.cseq().unwrap().seq + 1,
            seen[1].headers.cseq().unwrap().seq
        );
        assert_eq!(&seen[1].body[..], b"hi");
    }
}

#[tokio::test]
async fn a_refusal_is_an_error_with_its_status_also_after_a_second_challenge() {
    let challenge = |code| Reply::Status(code, vec![("WWW-Authenticate", CHALLENGE)]);
    for (replies, want, sent) in [
        (vec![status(404)], 404, 1),
        (vec![challenge(401), challenge(401)], 401, 2),
    ] {
        let server = server(Transport::Udp, replies).await;
        let (client, account) = client_for(Transport::Udp, &server).await;
        let err = client
            .send_message(&account, "1202", &plain(), b"hi")
            .await
            .unwrap_err();
        assert_eq!(err.status, Some(want));
        assert!(err.to_string().contains(&want.to_string()), "{err}");
        assert_eq!(server.seen.lock().await.len(), sent, "requests for {want}");
    }
}

#[tokio::test]
async fn no_answer_is_an_error_without_a_status_after_timer_f() {
    for transport in [Transport::Udp, Transport::Tcp] {
        let server = server(transport, vec![Reply::Silence]).await;
        let (client, account) = client_for(transport, &server).await;
        let started = std::time::Instant::now();
        let err = client
            .send_message(&account, "1202", &plain(), b"hi")
            .await
            .unwrap_err();
        assert_eq!(err.status, None, "{transport:?}");
        assert!(err.to_string().contains("timed out"), "{err}");
        // Timer F is 64 * T1 = 1.28 s at the test's timers.
        assert!(
            started.elapsed() >= Duration::from_millis(1200),
            "{:?}",
            started.elapsed()
        );
    }
}

#[tokio::test]
async fn an_oversize_body_is_an_error_and_nothing_is_sent() {
    for (transport, size) in [(Transport::Udp, 1301), (Transport::Tcp, 16385)] {
        let server = server(transport, vec![status(200)]).await;
        let (client, account) = client_for(transport, &server).await;
        let err = client
            .send_message(&account, "1202", &plain(), &vec![b'x'; size])
            .await
            .unwrap_err();
        assert_eq!(err.status, None, "{transport:?}");
        assert!(err.reason.contains("larger than"), "{err}");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(server.seen.lock().await.is_empty(), "{transport:?}");
    }
}

#[tokio::test]
async fn a_field_that_cannot_go_on_the_wire_is_an_error_naming_it_and_nothing_is_sent() {
    let bad_targets = [
        "1202\r\nX: 1",
        "12\u{0}02",
        "12\u{7f}02",
        "a<b",
        "a>b",
        "a b",
        "a\tb",
    ];
    let server = server(Transport::Udp, vec![status(200)]).await;
    let (client, account) = client_for(Transport::Udp, &server).await;
    let with_user = |user: &str| Account {
        user: user.into(),
        ..account.clone()
    };
    let with_domain = |domain: &str| Account {
        domain: domain.into(),
        ..account.clone()
    };
    let mut tries: Vec<(&str, Account, String)> = Vec::new();
    for target in bad_targets {
        tries.push(("target", account.clone(), target.to_string()));
    }
    tries.push(("user", with_user("12\r\n01"), "1202".into()));
    tries.push(("domain", with_domain("127.0.0.1\r\nX: 1"), "1202".into()));
    for (field, account, target) in tries {
        let err = client
            .send_message(&account, &target, &plain(), b"hi")
            .await
            .unwrap_err();
        assert_eq!(err.status, None, "{field} {target:?}");
        assert!(err.reason.contains(field), "{field} {target:?}: {err}");
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(server.seen.lock().await.is_empty(), "nothing was sent");
}
