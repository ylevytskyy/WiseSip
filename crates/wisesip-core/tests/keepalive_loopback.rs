//! The keep-alive of a registered client (`\r\n\r\n` from its SIP socket to the registrar) and
//! the silent handling of line-end datagrams, against a scripted registrar on loopback.

use bytes::Bytes;
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UdpSocket},
    sync::Mutex,
};
use wisesip_core::{Account, Client, Driver, Incoming, TcpTransport, Transport, UdpTransport};
use wisesip_sip::{Headers, Response, SipMessage, parse};

const LOOPBACK: &str = "127.0.0.1:0";
const KEEP_ALIVE: &[u8] = b"\r\n\r\n";

type Others = Arc<Mutex<Vec<(Instant, SocketAddr, Vec<u8>)>>>;

struct Registrar {
    sock: Arc<UdpSocket>,
    addr: SocketAddr,
    /// When the first 200 to a REGISTER went out.
    granted: Arc<Mutex<Option<Instant>>>,
    /// Every datagram that is not a REGISTER request: arrival, sender, bytes.
    others: Others,
}

fn ok_to(req: &wisesip_sip::Request) -> SipMessage {
    let mut h = Headers::new();
    for name in ["Via", "From", "Call-ID", "CSeq"] {
        h.push(name, req.headers.get(name).unwrap());
    }
    h.push("To", format!("{};tag=reg", req.headers.get("To").unwrap()));
    let asked = req.headers.get("Expires").unwrap_or("3600");
    h.push("Expires", if asked == "0" { "0" } else { "3600" });
    h.push("Content-Length", "0");
    SipMessage::Response(Response {
        status: 200,
        reason: "OK".into(),
        headers: h,
        body: Bytes::new(),
    })
}

async fn registrar() -> Registrar {
    let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
    let addr = sock.local_addr().unwrap();
    let granted = Arc::new(Mutex::new(None));
    let others: Others = Arc::new(Mutex::new(Vec::new()));
    let (s, g, o) = (sock.clone(), granted.clone(), others.clone());
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = s.recv_from(&mut buf).await.unwrap();
            let at = Instant::now();
            match parse(&buf[..n]) {
                Ok(SipMessage::Request(req)) if req.method.as_str() == "REGISTER" => {
                    s.send_to(&ok_to(&req).to_bytes(), from).await.unwrap();
                    g.lock().await.get_or_insert(at);
                }
                _ => o.lock().await.push((at, from, buf[..n].to_vec())),
            }
        }
    });
    Registrar {
        sock,
        addr,
        granted,
        others,
    }
}

fn account(port: u16, transport: Transport) -> Account {
    Account {
        outbound_proxy: None,
        user: "1001".into(),
        password: "secret".into(),
        domain: "127.0.0.1".into(),
        port,
        transport,
    }
}

/// A UDP client with the given keep-alive interval, and the address of its SIP socket.
async fn client(interval: Duration) -> (Client, SocketAddr) {
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    let local = t.local_addr().unwrap();
    (
        Client::new(Driver::start(t)).with_keepalive_interval(interval),
        local,
    )
}

#[tokio::test]
async fn a_registered_client_sends_keep_alives_from_its_sip_port_but_none_before_the_200() {
    let registrar = registrar().await;
    let (client, local) = client(Duration::from_millis(150)).await;
    let handle = client
        .keep_registered(account(registrar.addr.port(), Transport::Udp))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1000)).await;

    let granted = registrar.granted.lock().await.expect("the 200 was sent");
    let others = registrar.others.lock().await;
    let keep_alives: Vec<_> = others.iter().filter(|(_, _, b)| b == KEEP_ALIVE).collect();
    assert!(
        keep_alives.len() >= 3,
        "{} keep-alives in 1 s",
        keep_alives.len()
    );
    assert!(keep_alives.iter().all(|(at, _, _)| *at >= granted));
    assert!(keep_alives.iter().all(|(_, from, _)| *from == local));
    assert_eq!(others.len(), keep_alives.len(), "nothing else was sent");
    drop(handle);
}

async fn keep_alives(registrar: &Registrar) -> usize {
    let others = registrar.others.lock().await;
    others.iter().filter(|(_, _, b)| b == KEEP_ALIVE).count()
}

#[tokio::test]
async fn no_keep_alive_arrives_after_the_client_unregisters() {
    let registrar = registrar().await;
    let (client, _) = client(Duration::from_millis(150)).await;
    let handle = client
        .keep_registered(account(registrar.addr.port(), Transport::Udp))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    handle.unregister().await.expect("unregister");
    let sent = keep_alives(&registrar).await;
    assert!(sent >= 1, "the keep-alive was running");

    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(keep_alives(&registrar).await, sent);
}

#[tokio::test]
async fn no_keep_alive_arrives_after_the_handle_is_dropped() {
    let registrar = registrar().await;
    let (client, _) = client(Duration::from_millis(150)).await;
    let handle = client
        .keep_registered(account(registrar.addr.port(), Transport::Udp))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    drop(handle);
    // A datagram already queued when the handle went may still land.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let sent = keep_alives(&registrar).await;
    assert!(sent >= 1, "the keep-alive was running");

    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(keep_alives(&registrar).await, sent);
}

#[tokio::test]
async fn nothing_but_the_register_is_sent_over_tcp() {
    let listener = TcpListener::bind(LOOPBACK).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let registrar = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut buf = vec![0u8; 8192];
        let mut got = Vec::new();
        // The REGISTER has no body: it ends at the first blank line.
        while !got.windows(4).any(|w| w == KEEP_ALIVE) {
            let n = conn.read(&mut buf).await.unwrap();
            assert!(n > 0, "closed before the REGISTER");
            got.extend_from_slice(&buf[..n]);
        }
        let end = got.windows(4).position(|w| w == KEEP_ALIVE).unwrap() + 4;
        let Ok(SipMessage::Request(req)) = parse(&got[..end]) else {
            panic!("not a request: {:?}", String::from_utf8_lossy(&got));
        };
        conn.write_all(&ok_to(&req).to_bytes()).await.unwrap();
        // Whatever follows the REGISTER.
        let mut extra = got[end..].to_vec();
        let _ = tokio::time::timeout(Duration::from_millis(500), async {
            loop {
                match conn.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => extra.extend_from_slice(&buf[..n]),
                }
            }
        })
        .await;
        extra
    });
    let t = TcpTransport::connect(format!("127.0.0.1:{port}").parse().unwrap())
        .await
        .unwrap();
    let client =
        Client::new(Driver::start_tcp(t)).with_keepalive_interval(Duration::from_millis(100));
    let handle = client
        .keep_registered(account(port, Transport::Tcp))
        .await
        .unwrap();
    let extra = registrar.await.unwrap();
    assert!(extra.is_empty(), "sent over TCP: {extra:?}");
    drop(handle);
}

#[tokio::test]
async fn line_end_datagrams_get_no_answer_and_the_next_request_is_still_answered() {
    let registrar = registrar().await;
    // The default interval: no keep-alive of ours gets in the way.
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    let local = t.local_addr().unwrap();
    let driver = Driver::start(t);
    let mut incoming = driver.incoming();
    let client = Client::new(driver);
    let _handle = client
        .keep_registered(account(registrar.addr.port(), Transport::Udp))
        .await
        .unwrap();

    registrar.sock.send_to(b"\r\n\r\n", local).await.unwrap();
    registrar.sock.send_to(b"\r\n", local).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        registrar.others.lock().await.is_empty(),
        "something was sent back"
    );
    assert!(
        incoming.try_recv().is_err(),
        "something reached the listener"
    );

    let options = format!(
        "OPTIONS sip:1001@{local} SIP/2.0\r\nVia: SIP/2.0/UDP {}\
         ;branch=z9hG4bKopt1\r\nFrom: <sip:pbx@127.0.0.1>;tag=p\r\nTo: <sip:1001@127.0.0.1>\r\n\
         Call-ID: opt1@test\r\nCSeq: 1 OPTIONS\r\nMax-Forwards: 70\r\nContent-Length: 0\r\n\r\n",
        registrar.addr
    );
    registrar
        .sock
        .send_to(options.as_bytes(), local)
        .await
        .unwrap();
    let Some(Incoming::Request { request, tx, .. }) =
        tokio::time::timeout(Duration::from_secs(2), incoming.recv())
            .await
            .expect("the request reached the listener")
    else {
        panic!("not a request");
    };
    let mut h = Headers::new();
    for name in ["Via", "From", "To", "Call-ID", "CSeq"] {
        h.push(name, request.headers.get(name).unwrap());
    }
    h.push("Content-Length", "0");
    tx.respond(Response {
        status: 200,
        reason: "OK".into(),
        headers: h,
        body: Bytes::new(),
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let others = registrar.others.lock().await;
    assert_eq!(others.len(), 1, "one answer to the OPTIONS");
    assert!(matches!(parse(&others[0].2), Ok(SipMessage::Response(r)) if r.status == 200));
}
