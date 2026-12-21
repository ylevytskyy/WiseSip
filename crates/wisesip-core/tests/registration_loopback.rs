//! A registration that is kept alive, lost, and removed, against a scripted registrar over a
//! real loopback UDP socket.

use bytes::Bytes;
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::UdpSocket, sync::Mutex};
use wisesip_core::{Account, Client, Driver, RegisterError, Transport, UdpTransport};
use wisesip_sip::{Headers, Request, Response, SipMessage, parse, timers::Timers};

const LOOPBACK: &str = "127.0.0.1:0";

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

struct Registrar {
    addr: SocketAddr,
    /// Every REGISTER received, with its arrival time.
    seen: Arc<Mutex<Vec<(Instant, Request)>>>,
}

/// A registrar that grants 2 seconds and answers only the first `answers` requests.
async fn registrar(answers: usize) -> Registrar {
    let sock = UdpSocket::bind(LOOPBACK).await.unwrap();
    let addr = sock.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        let mut branches: Vec<String> = Vec::new();
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.unwrap();
            let Ok(SipMessage::Request(req)) = parse(&buf[..n]) else {
                continue;
            };
            // Count each request once, not its retransmissions.
            let branch = req.headers.via().unwrap()[0].branch().unwrap().to_string();
            if !branches.contains(&branch) {
                branches.push(branch);
                log.lock().await.push((Instant::now(), req.clone()));
            }
            if branches.len() > answers {
                continue;
            }
            let mut h = Headers::new();
            for name in ["Via", "From", "Call-ID", "CSeq"] {
                h.push(name, req.headers.get(name).unwrap());
            }
            h.push("To", format!("{};tag=reg", req.headers.get("To").unwrap()));
            let asked = req.headers.get("Expires").unwrap_or("2");
            h.push("Expires", if asked == "0" { "0" } else { "2" });
            h.push("Content-Length", "0");
            let ok = SipMessage::Response(Response {
                status: 200,
                reason: "OK".into(),
                headers: h,
                body: Bytes::new(),
            });
            sock.send_to(&ok.to_bytes(), from).await.unwrap();
        }
    });
    Registrar { addr, seen }
}

async fn client() -> Client {
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    Client::new(Driver::start_with_timers(t, fast_timers()))
}

fn account(registrar: &Registrar) -> Account {
    Account {
        outbound_proxy: None,
        user: "1001".into(),
        password: "secret".into(),
        domain: "127.0.0.1".into(),
        port: registrar.addr.port(),
        transport: Transport::Udp,
    }
}

fn cseq(r: &Request) -> u32 {
    r.headers.cseq().unwrap().seq
}

#[tokio::test]
async fn the_registration_is_refreshed_at_90_percent_of_its_lifetime() {
    let registrar = registrar(usize::MAX).await;
    let client = client().await;
    let started = Instant::now();
    let handle = client.keep_registered(account(&registrar)).await.unwrap();
    assert_eq!(handle.expires(), 2);

    // 90% of 2 s is 1.8 s.
    tokio::time::sleep(Duration::from_millis(2300)).await;
    let seen = registrar.seen.lock().await;
    assert_eq!(seen.len(), 2, "one registration and one refresh");
    let (at, refresh) = &seen[1];
    let after = at.duration_since(started);
    assert!(
        (Duration::from_millis(1700)..Duration::from_millis(2100)).contains(&after),
        "refresh after {after:?}"
    );
    assert_eq!(refresh.headers.call_id(), seen[0].1.headers.call_id());
    assert_eq!(cseq(refresh), cseq(&seen[0].1) + 1);
    assert_eq!(
        refresh.headers.get("Expires"),
        seen[0].1.headers.get("Expires")
    );
    drop(handle);
}

#[tokio::test]
async fn unregistering_sends_expires_0_in_the_same_registration() {
    let registrar = registrar(usize::MAX).await;
    let client = client().await;
    let handle = client.keep_registered(account(&registrar)).await.unwrap();
    handle.unregister().await.expect("unregister");

    let seen = registrar.seen.lock().await;
    assert_eq!(seen.len(), 2);
    let (first, last) = (&seen[0].1, &seen[1].1);
    assert_eq!(last.headers.get("Expires"), Some("0"));
    assert_eq!(last.headers.call_id(), first.headers.call_id());
    assert_eq!(cseq(last), cseq(first) + 1);
    drop(seen);

    // The registration is gone: no refresh follows.
    tokio::time::sleep(Duration::from_millis(2300)).await;
    assert_eq!(registrar.seen.lock().await.len(), 2);
}

#[tokio::test]
async fn a_registrar_that_stops_answering_is_reported_as_a_lost_registration() {
    let registrar = registrar(1).await;
    let client = client().await;
    let mut handle = client.keep_registered(account(&registrar)).await.unwrap();
    // The refresh goes out at 1.8 s and times out 64*T1 (1.28 s) later.
    let lost = tokio::time::timeout(Duration::from_secs(5), handle.lost())
        .await
        .expect("the loss is reported");
    assert!(matches!(lost, RegisterError::Timeout), "{lost:?}");
}

#[tokio::test]
async fn dropping_the_handle_stops_the_refreshes() {
    let registrar = registrar(usize::MAX).await;
    let client = client().await;
    let handle = client.keep_registered(account(&registrar)).await.unwrap();
    drop(handle);
    tokio::time::sleep(Duration::from_millis(2300)).await;
    assert_eq!(registrar.seen.lock().await.len(), 1);
}
