//! A registration made from HA1 alone, against a registrar that checks the digest.

use bytes::Bytes;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{net::UdpSocket, sync::Mutex};
use wisesip_core::{Account, Client, Driver, Transport, UdpTransport};
use wisesip_sip::{Headers, Response, SipMessage, parse, timers::Timers};

// md5("1001:asterisk:test1001"), and md5(HA1:abc123nonce:md5("REGISTER:sip:127.0.0.1")).
const HA1: &str = "412898282ea0345029780a1cf9cbdee3";
const RESPONSE: &str = "66ee7473c8ca983b4bbba64f3cbb995d";

/// Challenges every REGISTER without credentials; accepts the one whose digest is right.
/// Returns its address and the Contact headers it accepted.
async fn registrar() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = sock.local_addr().unwrap();
    let accepted = Arc::new(Mutex::new(Vec::new()));
    let log = accepted.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.unwrap();
            let Ok(SipMessage::Request(req)) = parse(&buf[..n]) else {
                continue;
            };
            let mut h = Headers::new();
            for name in ["Via", "From", "Call-ID", "CSeq"] {
                h.push(name, req.headers.get(name).unwrap());
            }
            h.push("To", format!("{};tag=reg", req.headers.get("To").unwrap()));
            h.push("Content-Length", "0");
            let right = req
                .headers
                .get("Authorization")
                .is_some_and(|a| a.contains(&format!("response=\"{RESPONSE}\"")));
            let (status, reason) = if right {
                log.lock()
                    .await
                    .push(req.headers.get("Contact").unwrap().to_string());
                h.push("Expires", "2");
                (200, "OK")
            } else {
                h.push(
                    "WWW-Authenticate",
                    "Digest realm=\"asterisk\", nonce=\"abc123nonce\", algorithm=MD5",
                );
                (401, "Unauthorized")
            };
            let reply = SipMessage::Response(Response {
                status,
                reason: reason.into(),
                headers: h,
                body: Bytes::new(),
            });
            sock.send_to(&reply.to_bytes(), from).await.unwrap();
        }
    });
    (addr, accepted)
}

#[tokio::test]
async fn an_account_registers_from_ha1_with_the_contact_it_is_given() {
    let (addr, accepted) = registrar().await;
    let t = UdpTransport::bind("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let timers = Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    };
    let client = Client::new(Driver::start_with_timers(t, timers));
    let account = Account {
        outbound_proxy: None,
        user: "1001".into(),
        password: String::new(),
        domain: "127.0.0.1".into(),
        port: addr.port(),
        transport: Transport::Udp,
    };
    let handle = client
        .keep_registered_with_ha1(account, HA1.into(), Some("192.0.2.7:5090".into()))
        .await;
    assert!(handle.is_ok(), "{:?}", handle.err());
    let contacts = accepted.lock().await.clone();
    assert_eq!(contacts.len(), 1, "{contacts:?}");
    assert!(contacts[0].contains("192.0.2.7:5090"), "{contacts:?}");
}
