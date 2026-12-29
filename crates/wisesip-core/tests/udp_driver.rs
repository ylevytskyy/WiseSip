//! Integration tests over real loopback UDP sockets with a small in-test responder.

use bytes::Bytes;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{net::UdpSocket, sync::Mutex};
use wisesip_core::{Driver, Incoming, TxError, UdpTransport};
use wisesip_sip::{Headers, Method, Request, Response, SipMessage, Uri, parse, timers::Timers};

const LOOPBACK: &str = "127.0.0.1:0";

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

fn register() -> Request {
    let mut h = Headers::new();
    h.push("From", "<sip:alice@example.com>;tag=abc");
    h.push("To", "<sip:alice@example.com>");
    h.push("Call-ID", "call-1@test");
    h.push("CSeq", "1 REGISTER");
    h.push("Max-Forwards", "70");
    Request {
        method: Method::Register,
        uri: Uri::new("sip:example.com"),
        headers: h,
        body: Bytes::new(),
    }
}

/// Build a response to `req`, copying the headers a UAS must echo (RFC 3261 8.2.6.2).
fn response_to(req: &Request, status: u16, reason: &str, to_tag: &str) -> Vec<u8> {
    let mut h = Headers::new();
    for name in ["Via", "From", "Call-ID", "CSeq"] {
        for v in req.headers.get_all(name) {
            h.push(name, v);
        }
    }
    h.push(
        "To",
        format!("{};tag={to_tag}", req.headers.get("To").unwrap()),
    );
    SipMessage::Response(Response {
        status,
        reason: reason.into(),
        headers: h,
        body: Bytes::new(),
    })
    .to_bytes()
}

struct Responder {
    addr: SocketAddr,
    received: Arc<Mutex<Vec<Vec<u8>>>>,
}

/// Spawn a responder. `drop_first` datagrams are swallowed; `stray_first` makes it send a
/// 486 with an unknown branch before the real 200.
async fn responder(drop_first: usize, stray_first: bool) -> Responder {
    let sock = UdpSocket::bind(LOOPBACK).await.unwrap();
    let addr = sock.local_addr().unwrap();
    let received = Arc::new(Mutex::new(Vec::new()));
    let log = received.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        let mut seen = 0;
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.unwrap();
            log.lock().await.push(buf[..n].to_vec());
            seen += 1;
            if seen <= drop_first {
                continue;
            }
            let Ok(SipMessage::Request(req)) = parse(&buf[..n]) else {
                continue;
            };
            if stray_first {
                let mut stray = req.clone();
                let via = req
                    .headers
                    .get("Via")
                    .unwrap()
                    .replace("branch=", "branch=z9hG4bKstray");
                let mut h = Headers::new();
                for (k, v) in stray.headers.iter() {
                    if !k.eq_ignore_ascii_case("Via") {
                        h.push(k, v);
                    }
                }
                h.push("Via", via);
                stray.headers = h;
                sock.send_to(&response_to(&stray, 486, "Busy Here", "stray"), from)
                    .await
                    .unwrap();
            }
            sock.send_to(&response_to(&req, 200, "OK", "real"), from)
                .await
                .unwrap();
        }
    });
    Responder { addr, received }
}

async fn driver() -> Driver {
    driver_with(fast_timers()).await
}

async fn driver_with(timers: Timers) -> Driver {
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    Driver::start_with_timers(t, timers)
}

#[tokio::test]
async fn resolves_to_the_200_the_responder_sends() {
    let r = responder(0, false).await;
    let d = driver().await;
    let resp = d.send_request(register(), r.addr).await.unwrap();
    assert_eq!(resp.status, 200);
    assert_eq!(resp.headers.to().unwrap().tag(), Some("real"));

    // The driver filled in Via with our sent-by and a fresh RFC 3261 branch.
    let sent = r.received.lock().await[0].clone();
    let SipMessage::Request(req) = parse(&sent).unwrap() else {
        panic!()
    };
    let via = &req.headers.via().unwrap()[0];
    assert_eq!(via.transport, "UDP");
    assert_eq!(via.port, Some(d.local_addr().port()));
    assert!(via.branch().unwrap().starts_with("z9hG4bK"));
}

#[tokio::test]
async fn retransmits_when_the_first_two_datagrams_are_dropped() {
    let r = responder(2, false).await;
    let d = driver().await;
    let resp = d.send_request(register(), r.addr).await.unwrap();
    assert_eq!(resp.status, 200);
    let got = r.received.lock().await;
    assert_eq!(got.len(), 3, "original plus two retransmissions");
    assert_eq!(got[0], got[1]);
    assert_eq!(got[0], got[2]);
}

#[tokio::test]
async fn drops_a_stray_response_with_an_unknown_branch() {
    let r = responder(0, true).await;
    let d = driver().await;
    let resp = d.send_request(register(), r.addr).await.unwrap();
    assert_eq!(
        resp.status, 200,
        "the 486 stray must not complete the request"
    );
    assert_eq!(resp.headers.to().unwrap().tag(), Some("real"));
}

#[tokio::test]
async fn times_out_when_nobody_answers() {
    let r = responder(usize::MAX, false).await;
    // Timer F = 64 * T1 = 320 ms.
    let d = driver_with(Timers {
        t1: Duration::from_millis(5),
        t2: Duration::from_millis(20),
        t4: Duration::from_millis(10),
    })
    .await;
    let started = std::time::Instant::now();
    let err = d.send_request(register(), r.addr).await.unwrap_err();
    assert!(matches!(err, TxError::Timeout), "got {err:?}");
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[tokio::test]
async fn concurrent_requests_get_their_own_responses() {
    let r = responder(0, false).await;
    let d = driver().await;
    let mut a = register();
    let mut b = register();
    a.headers = {
        let mut h = Headers::new();
        for (k, v) in a.headers.iter() {
            h.push(k, if k == "Call-ID" { "call-a@test" } else { v });
        }
        h
    };
    b.headers = {
        let mut h = Headers::new();
        for (k, v) in b.headers.iter() {
            h.push(k, if k == "Call-ID" { "call-b@test" } else { v });
        }
        h
    };
    let (ra, rb) = tokio::join!(d.send_request(a, r.addr), d.send_request(b, r.addr));
    assert_eq!(ra.unwrap().headers.call_id(), Some("call-a@test"));
    assert_eq!(rb.unwrap().headers.call_id(), Some("call-b@test"));
}

/// The far end of a driver that takes requests: it sends them, and reads what they get.
struct Asker {
    sock: UdpSocket,
    to: SocketAddr,
}

impl Asker {
    async fn ask(&self, method: Method, call_id: &str) {
        let mut h = Headers::new();
        let from = self.sock.local_addr().unwrap();
        h.push(
            "Via",
            format!("SIP/2.0/UDP {from};branch=z9hG4bK{call_id}{method}"),
        );
        h.push("From", "<sip:bob@example.com>;tag=bob");
        h.push("To", "<sip:alice@example.com>");
        h.push("Call-ID", call_id);
        h.push("CSeq", format!("1 {method}"));
        h.push("Max-Forwards", "70");
        h.push("Content-Length", "0");
        let request = Request {
            method,
            uri: Uri::new("sip:alice@example.com"),
            headers: h,
            body: Bytes::new(),
        };
        let bytes = SipMessage::Request(request).to_bytes();
        self.sock.send_to(&bytes, self.to).await.unwrap();
    }

    /// The final statuses that come within 200 ms, with their Call-IDs.
    async fn finals(&self) -> Vec<(String, u16)> {
        let mut buf = vec![0u8; 65535];
        let mut finals = Vec::new();
        let until = tokio::time::Instant::now() + Duration::from_millis(200);
        while let Ok(got) = tokio::time::timeout_at(until, self.sock.recv_from(&mut buf)).await {
            let (n, _) = got.unwrap();
            if let Ok(SipMessage::Response(r)) = parse(&buf[..n])
                && r.status >= 200
            {
                finals.push((r.headers.call_id().unwrap().to_string(), r.status));
            }
        }
        finals.sort();
        finals
    }
}

async fn asked() -> (Driver, Asker) {
    let transport = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    // T1 is 500 ms: nothing is sent twice within the test's waits.
    let driver = Driver::start(transport);
    let sock = UdpSocket::bind(LOOPBACK).await.unwrap();
    let to = driver.local_addr();
    (driver, Asker { sock, to })
}

async fn next(
    incoming: &mut tokio::sync::mpsc::UnboundedReceiver<Incoming>,
) -> (Request, wisesip_core::ServerTx) {
    let item = tokio::time::timeout(Duration::from_secs(1), incoming.recv()).await;
    match item.expect("a request in time").expect("the driver runs") {
        Incoming::Request { request, tx, .. } => (request, tx),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_request_that_is_dropped_unanswered_is_refused_as_when_nobody_listens() {
    // A driver each: the refusal of an INVITE comes again until its ACK.
    for (method, status) in [
        (Method::Invite, 480),
        (Method::Bye, 481),
        (Method::Options, 200),
    ] {
        let (driver, asker) = asked().await;
        let mut incoming = driver.incoming();
        let call_id = format!("dropped-{method}");
        asker.ask(method, &call_id).await;
        drop(next(&mut incoming).await);
        assert_eq!(asker.finals().await, [(call_id, status)]);
    }
    // A provisional response is no answer.
    let (driver, asker) = asked().await;
    let mut incoming = driver.incoming();
    asker.ask(Method::Invite, "ringing").await;
    let (request, tx) = next(&mut incoming).await;
    tx.respond(Response::for_request(&request, 180, "Ringing"));
    drop(tx);
    assert_eq!(asker.finals().await, [("ringing".to_string(), 480)]);
}

#[tokio::test]
async fn requests_that_nobody_has_read_are_refused_when_their_channel_is_dropped() {
    let (driver, asker) = asked().await;
    let incoming = driver.incoming();
    for call_id in ["first", "second"] {
        asker.ask(Method::Invite, call_id).await;
    }
    asker.ask(Method::Ack, "ack").await;
    assert_eq!(asker.finals().await, [], "they wait");
    assert_eq!(incoming.len(), 3);
    drop(incoming);
    let refused = [("first".to_string(), 480), ("second".to_string(), 480)];
    assert_eq!(asker.finals().await, refused);
}

#[tokio::test]
async fn a_request_that_was_answered_gets_nothing_more_when_it_is_dropped() {
    for (method, status, reason) in [
        (Method::Invite, 486, "Busy Here"),
        (Method::Options, 405, "Method Not Allowed"),
    ] {
        let (driver, asker) = asked().await;
        let mut incoming = driver.incoming();
        let call_id = format!("answered-{method}");
        asker.ask(method, &call_id).await;
        let (request, tx) = next(&mut incoming).await;
        tx.respond(Response::for_request(&request, 100, "Trying"));
        tx.respond(Response::for_request(&request, status, reason));
        drop(tx);
        assert_eq!(asker.finals().await, [(call_id, status)]);
    }
    let (driver, asker) = asked().await;
    let mut incoming = driver.incoming();
    asker.ask(Method::Invite, "taken").await;
    let (request, tx) = next(&mut incoming).await;
    tx.respond(Response::for_request(&request, 200, "OK"));
    drop(tx);
    assert_eq!(asker.finals().await, [("taken".to_string(), 200)]);
}

/// Behind a NAT the address in our Via is not where the answer has to go (RFC 3581).
#[tokio::test]
async fn a_request_asks_for_its_answer_where_it_came_from() {
    let responder = responder(0, false).await;
    let driver = Driver::start(UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap());
    let sent = driver.send_request(register(), responder.addr);
    sent.await.unwrap();
    let request = responder.received.lock().await.remove(0);
    let SipMessage::Request(request) = parse(&request).unwrap() else {
        panic!("not a request");
    };
    let via = request.headers.via().unwrap().remove(0);
    assert!(via.params.contains(&("rport".into(), None)), "{via:?}");
}
