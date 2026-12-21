//! The enrolment API as a target: attempts are limited and the PBX is protected from them.

mod common;

use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use common::{TempDir, http};
use wisesip_gateway::{Gateway, GatewayConfig};
use wisesip_sip::{Response, SipMessage, parse};

fn enrol_body(user: &str) -> String {
    format!(
        "{{\"user\":\"{user}\",\"password\":\"x\",\"platform\":\"webhook\",\"token\":\"t\",\"topic\":null,\"sandbox\":false}}"
    )
}

/// A PBX that counts the datagrams it gets and, when `answer` is set, refuses each one with 403.
async fn counting_pbx(answer: bool) -> (SocketAddr, Arc<AtomicUsize>) {
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let seen = Arc::new(AtomicUsize::new(0));
    let count = seen.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            let Ok((n, from)) = socket.recv_from(&mut buf).await else {
                continue;
            };
            count.fetch_add(1, Ordering::SeqCst);
            if let (true, Ok(SipMessage::Request(request))) = (answer, parse(&buf[..n])) {
                let reply = Response::for_request(&request, 403, "Forbidden");
                let _ = socket
                    .send_to(&SipMessage::Response(reply).to_bytes(), from)
                    .await;
            }
        }
    });
    (addr, seen)
}

async fn gateway_at(pbx: SocketAddr, dir: &TempDir) -> Gateway {
    Gateway::start(GatewayConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_host: "127.0.0.1".into(),
        pbx: pbx.to_string(),
        state_dir: dir.0.clone(),
        http_listen: "127.0.0.1:0".parse().unwrap(),
        push_url: None,
        wake_timeout: 25,
        trusted_proxies: None,
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn the_sixth_attempt_for_one_user_in_the_window_is_refused_with_429_and_no_register_leaves() {
    let (pbx, seen) = counting_pbx(true).await;
    let dir = TempDir::new();
    let gateway = gateway_at(pbx, &dir).await;
    for _ in 0..5 {
        let (status, _) = http(
            gateway.http_addr(),
            "POST",
            "/v1/devices",
            &[],
            &enrol_body("1001"),
        )
        .await;
        assert_ne!(status, 429);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let before = seen.load(Ordering::SeqCst);
    assert!(before > 0, "the PBX was never asked");
    let (status, _) = http(
        gateway.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        &enrol_body("1001"),
    )
    .await;
    assert_eq!(status, 429);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        seen.load(Ordering::SeqCst),
        before,
        "a REGISTER left for a refused attempt"
    );
    let (status, _) = http(
        gateway.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        &enrol_body("1002"),
    )
    .await;
    assert_ne!(status, 429, "another user is locked out too");
}

#[tokio::test]
async fn the_thirty_first_attempt_from_one_source_in_the_window_is_refused_whoever_the_user_is() {
    let (pbx, seen) = counting_pbx(true).await;
    let dir = TempDir::new();
    let gateway = gateway_at(pbx, &dir).await;
    for n in 0..30 {
        let (status, _) = http(
            gateway.http_addr(),
            "POST",
            "/v1/devices",
            &[],
            &enrol_body(&format!("u{n}")),
        )
        .await;
        assert_ne!(status, 429, "attempt {n}");
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let before = seen.load(Ordering::SeqCst);
    let (status, _) = http(
        gateway.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        &enrol_body("fresh"),
    )
    .await;
    assert_eq!(status, 429);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(seen.load(Ordering::SeqCst), before);
}

#[tokio::test]
async fn with_sixteen_enrolments_in_flight_the_next_is_refused_with_503_at_once() {
    let (pbx, _seen) = counting_pbx(false).await;
    let dir = TempDir::new();
    let gateway = gateway_at(pbx, &dir).await;
    let addr = gateway.http_addr();
    let waiting: Vec<_> = (0..16)
        .map(|n| {
            tokio::spawn(async move {
                http(
                    addr,
                    "POST",
                    "/v1/devices",
                    &[],
                    &enrol_body(&format!("w{n}")),
                )
                .await
                .0
            })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let started = std::time::Instant::now();
    let (status, _) = http(addr, "POST", "/v1/devices", &[], &enrol_body("late")).await;
    assert_eq!(status, 503);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    for task in waiting {
        assert_eq!(task.await.unwrap(), 504);
    }
}
