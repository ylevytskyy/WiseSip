//! The driver over TCP, against a scripted server on a real loopback connection.

use bytes::Bytes;
use std::{
    future::Future,
    net::SocketAddr,
    sync::Arc,
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Mutex,
};
use wisesip_core::{Account, Client, Driver, RegisterError, TcpTransport, Transport, TxError};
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

fn request(method: Method, cseq: u32) -> Request {
    let mut h = Headers::new();
    h.push("From", "<sip:alice@example.com>;tag=abc");
    h.push("To", "<sip:alice@example.com>");
    h.push("Call-ID", format!("call-{cseq}@test"));
    h.push("CSeq", format!("{cseq} {method}"));
    h.push("Max-Forwards", "70");
    h.push("Content-Length", "0");
    Request {
        method,
        uri: Uri::new("sip:example.com"),
        headers: h,
        body: Bytes::new(),
    }
}

fn ok(req: &Request) -> Vec<u8> {
    let mut r = Response::for_request(req, 200, "OK");
    r.headers.push("Expires", "300");
    SipMessage::Response(r).to_bytes()
}

/// What the scripted server does with the requests it reads.
#[derive(Clone, Copy)]
enum Script {
    /// Answer each request 200 after 150 ms (many T1 at the test's timers).
    AnswerSlowly,
    /// Collect two requests, then answer both in one write, the second response cut in half
    /// across two writes.
    AnswerTwoTogether,
    /// Read one request and close the connection.
    Close,
    /// Answer the first request, then send an OPTIONS of its own and record the answer.
    AnswerThenAsk,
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

async fn server(script: Script) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut framer = StreamFramer::new(1 << 20);
        let mut held: Vec<Request> = Vec::new();
        while let Some(message) = read_message(&mut stream, &mut framer).await {
            log.lock().await.push(message.clone());
            let SipMessage::Request(req) = message else {
                continue;
            };
            match script {
                Script::AnswerSlowly => {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    stream.write_all(&ok(&req)).await.unwrap();
                }
                Script::AnswerTwoTogether => {
                    held.push(req);
                    if held.len() == 2 {
                        let (first, second) = (ok(&held[0]), ok(&held[1]));
                        let cut = second.len() / 2;
                        let mut together = first;
                        together.extend_from_slice(&second[..cut]);
                        stream.write_all(&together).await.unwrap();
                        stream.flush().await.unwrap();
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        stream.write_all(&second[cut..]).await.unwrap();
                    }
                }
                Script::Close => return,
                Script::AnswerThenAsk => {
                    stream.write_all(&ok(&req)).await.unwrap();
                    let mut options = request(Method::Options, 9);
                    options
                        .headers
                        .push("Via", format!("SIP/2.0/TCP {addr};branch=z9hG4bKsrv"));
                    stream
                        .write_all(&SipMessage::Request(options).to_bytes())
                        .await
                        .unwrap();
                }
            }
        }
    });
    Server { addr, seen }
}

async fn driver(server: &Server) -> Driver {
    let transport = TcpTransport::connect(server.addr).await.unwrap();
    Driver::start_tcp_with_timers(transport, fast_timers())
}

#[tokio::test]
async fn a_request_over_tcp_is_sent_once_however_long_the_answer_takes() {
    let server = server(Script::AnswerSlowly).await;
    let driver = driver(&server).await;
    assert!(driver.is_reliable());
    let response = driver
        .send_request(request(Method::Register, 1), server.addr)
        .await
        .expect("a response");
    assert_eq!(response.status, 200);
    // Long enough for any retransmission to have arrived.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let seen = server.seen.lock().await;
    assert_eq!(seen.len(), 1, "no retransmission on a reliable transport");
    let SipMessage::Request(sent) = &seen[0] else {
        panic!("expected a request");
    };
    let via = sent.headers.get("Via").unwrap();
    assert!(
        via.starts_with(&format!("SIP/2.0/TCP {}", driver.local_addr())),
        "{via}"
    );
}

#[tokio::test]
async fn responses_that_share_a_read_or_span_two_are_both_delivered() {
    let server = server(Script::AnswerTwoTogether).await;
    let driver = driver(&server).await;
    let first = driver.send_request(request(Method::Options, 1), server.addr);
    let second = driver.send_request(request(Method::Options, 2), server.addr);
    let (first, second) = tokio::join!(first, second);
    assert_eq!(first.unwrap().headers.get("CSeq"), Some("1 OPTIONS"));
    assert_eq!(second.unwrap().headers.get("CSeq"), Some("2 OPTIONS"));
}

#[tokio::test]
async fn a_closed_connection_fails_what_is_pending_and_whatever_is_sent_after() {
    let server = server(Script::Close).await;
    let driver = driver(&server).await;
    let pending = driver
        .send_request(request(Method::Register, 1), server.addr)
        .await;
    assert!(matches!(pending, Err(TxError::Transport(_))), "{pending:?}");
    let after = tokio::time::timeout(
        Duration::from_millis(500),
        driver.send_request(request(Method::Register, 2), server.addr),
    )
    .await
    .expect("fails at once, not after a transaction timeout");
    assert!(matches!(after, Err(TxError::Transport(_))), "{after:?}");
}

#[tokio::test]
async fn a_request_from_the_server_is_answered_on_the_same_connection() {
    let server = server(Script::AnswerThenAsk).await;
    let driver = driver(&server).await;
    driver
        .send_request(request(Method::Register, 1), server.addr)
        .await
        .unwrap();
    // Nobody is taking calls on this driver, so it answers the OPTIONS itself.
    for _ in 0..100 {
        if server.seen.lock().await.len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let seen = server.seen.lock().await;
    let SipMessage::Response(answer) = &seen[1] else {
        panic!("expected a response, got {:?}", seen.get(1));
    };
    assert_eq!(answer.status, 200);
    assert_eq!(answer.headers.get("CSeq"), Some("9 OPTIONS"));
}

#[tokio::test]
async fn registering_over_tcp_names_the_transport_in_the_contact() {
    let server = server(Script::AnswerSlowly).await;
    let client = Client::new(driver(&server).await);
    let account = |transport| Account {
        outbound_proxy: None,
        user: "1001".into(),
        password: "pw".into(),
        domain: "127.0.0.1".into(),
        port: server.addr.port(),
        transport,
    };
    // The account has to agree with the connection it is used on.
    let mismatch = client.register(account(Transport::Udp)).await;
    assert!(
        matches!(mismatch, Err(RegisterError::InvalidAccount(_))),
        "{mismatch:?}"
    );

    let registered = client.register(account(Transport::Tcp)).await.unwrap();
    assert_eq!(registered.expires, 300);
    let seen = server.seen.lock().await;
    let SipMessage::Request(register) = &seen[0] else {
        panic!("expected a request");
    };
    let contact = register.headers.get("Contact").unwrap();
    assert!(
        contact.starts_with("<sip:1001@127.0.0.1:") && contact.ends_with(";transport=tcp>"),
        "{contact}"
    );
}

#[tokio::test]
async fn a_peer_that_stops_reading_fails_the_requests_instead_of_stalling_the_driver() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    // The far end accepts the connection and never reads from it.
    let far_end = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(60)).await;
        drop(stream);
    });
    let transport = TcpTransport::connect(addr)
        .await
        .unwrap()
        .with_write_timeout(Duration::from_millis(200));
    let driver = Driver::start_tcp_with_timers(transport, fast_timers());

    // 32 MB in 1 MB bodies: more than the buffers of a loopback connection hold, so a write
    // blocks. Without a limit on the write the driver task stays in it: no timer fires and
    // no request ever gets an answer of any kind.
    let sends: Vec<_> = (0..32u32)
        .map(|i| {
            let driver = driver.clone();
            let mut big = request(Method::Options, 100 + i);
            big.body = Bytes::from(vec![b'x'; 1 << 20]);
            big.headers = Headers::new();
            big.headers.push("From", "<sip:alice@example.com>;tag=abc");
            big.headers.push("To", "<sip:alice@example.com>");
            big.headers.push("Call-ID", format!("big-{i}@test"));
            big.headers.push("CSeq", format!("{} OPTIONS", 100 + i));
            big.headers.push("Max-Forwards", "70");
            big.headers.push("Content-Length", (1 << 20).to_string());
            tokio::spawn(async move { driver.send_request(big, addr).await })
        })
        .collect();
    let mut results = Vec::new();
    for send in sends {
        let result = tokio::time::timeout(Duration::from_secs(5), send)
            .await
            .expect("every request ends, the driver is not stuck in a write")
            .unwrap();
        results.push(result);
    }
    assert!(
        results
            .iter()
            .any(|r| matches!(r, Err(TxError::Transport(_)))),
        "{results:?}"
    );
    // The connection is finished: a later request fails at once.
    let after = tokio::time::timeout(
        Duration::from_millis(500),
        driver.send_request(request(Method::Register, 2), addr),
    )
    .await
    .expect("fails at once");
    assert!(matches!(after, Err(TxError::Transport(_))), "{after:?}");
    far_end.abort();
}

#[tokio::test]
async fn a_stream_that_cannot_be_cut_into_messages_is_closed() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    // The far end sends a message without Content-Length, then reads until the end.
    let far_end = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        stream
            .write_all(b"OPTIONS sip:a@b SIP/2.0\r\nCall-ID: x\r\n\r\n")
            .await
            .unwrap();
        let mut buf = [0u8; 64];
        tokio::time::timeout(Duration::from_secs(2), stream.read(&mut buf)).await
    });
    let transport = TcpTransport::connect(addr).await.unwrap();
    let _driver = Driver::start_tcp_with_timers(transport, fast_timers());
    let read = far_end.await.unwrap();
    assert!(
        matches!(read, Ok(Ok(0))),
        "the far end sees the connection close, got {read:?}"
    );
}

#[tokio::test]
async fn listening_on_a_finished_connection_ends_at_once() {
    let server = server(Script::Close).await;
    let driver = driver(&server).await;
    let pending = driver
        .send_request(request(Method::Register, 1), server.addr)
        .await;
    assert!(matches!(pending, Err(TxError::Transport(_))), "{pending:?}");
    let next = tokio::time::timeout(Duration::from_millis(500), driver.incoming().recv())
        .await
        .expect("no request can arrive any more, so the stream of them ends");
    assert!(next.is_none());
}

/// Whoever waits for an answer is told of a lost connection, and may look at once whether calls
/// can still come: the listener is gone by then. A few threads look without a pause, so that
/// they see their own loss while the driver is still telling all the others theirs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_listener_of_a_lost_connection_is_gone_before_anybody_is_told_of_the_loss() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let transport = TcpTransport::connect(addr).await.unwrap();
    let driver = Driver::start_tcp(transport);
    let (mut server, _) = listener.accept().await.unwrap();
    let incoming = Arc::new(driver.incoming());
    let count = 1000;
    let mut waiting: Vec<_> = (1..=count)
        .map(|cseq| Box::pin(driver.send_request(request(Method::Options, cseq), addr)))
        .collect();
    // The driver waits for the answers to all of them.
    let mut framer = StreamFramer::new(1 << 20);
    for _ in 0..count {
        read_message(&mut server, &mut framer)
            .await
            .expect("a request");
    }
    let lookers: Vec<_> = waiting
        .split_off(count as usize - 4)
        .into_iter()
        .map(|mut answer| {
            let incoming = incoming.clone();
            std::thread::spawn(move || {
                let mut context = Context::from_waker(Waker::noop());
                let deadline = Instant::now() + Duration::from_secs(10);
                while Instant::now() < deadline {
                    if let Poll::Ready(answer) = answer.as_mut().poll(&mut context) {
                        return (answer.is_err(), incoming.is_closed());
                    }
                }
                panic!("not told of the loss");
            })
        })
        .collect();
    // They look by now.
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(server);
    let seen: Vec<_> = tokio::task::spawn_blocking(move || {
        let seen = lookers.into_iter().map(|looker| looker.join().unwrap());
        seen.collect()
    })
    .await
    .unwrap();
    assert_eq!(seen, [(true, true); 4], "(failed, listener gone)");
}
