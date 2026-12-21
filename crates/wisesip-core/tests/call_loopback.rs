//! An outgoing call against a scripted peer over real loopback UDP sockets.

use bytes::Bytes;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    net::UdpSocket,
    sync::{Mutex, mpsc},
};
use wisesip_core::{
    Account, CallError, CallOptions, CallProgress, Client, Driver, EndReason, Transport,
    UdpTransport,
};
use wisesip_sdp::AudioFormat;
use wisesip_sip::{Headers, Method, Request, Response, SipMessage, parse, timers::Timers};

const LOOPBACK: &str = "127.0.0.1:0";
const ANSWER: &str = "v=0\r\no=- 9 9 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 30000 RTP/AVP 0\r\n";

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

/// What the scripted peer does with an INVITE.
#[derive(Clone, Copy, PartialEq)]
enum Script {
    /// 100, 180, 200, and the 200 once more 60 ms later (as if our ACK was lost).
    AnswerTwice,
    /// 401 to the first INVITE, 200 to the second.
    ChallengeThenAnswer,
    /// 486 Busy Here.
    Busy,
    /// 200, then 100 ms later: a BYE for some other call, an OPTIONS, and the real BYE twice.
    AnswerThenHangUp,
}

struct Peer {
    addr: SocketAddr,
    /// Every request received, in order.
    requests: Arc<Mutex<Vec<Request>>>,
    /// Every response received, in order.
    responses: Arc<Mutex<Vec<Response>>>,
}

/// A request from the peer inside the dialog that `invite` and the peer's 200 created.
fn in_dialog(
    invite: &Request,
    peer: SocketAddr,
    method: Method,
    cseq: u32,
    branch: &str,
) -> Vec<u8> {
    let mut h = Headers::new();
    h.push("Via", format!("SIP/2.0/UDP {peer};branch=z9hG4bK{branch}"));
    h.push("Max-Forwards", "70");
    h.push(
        "From",
        format!("{};tag=peer1", invite.headers.get("To").unwrap()),
    );
    h.push("To", invite.headers.get("From").unwrap());
    h.push("Call-ID", invite.headers.get("Call-ID").unwrap());
    h.push("CSeq", format!("{cseq} {method}"));
    h.push("Content-Length", "0");
    let contact = invite.headers.contact().unwrap().remove(0).uri;
    SipMessage::Request(Request {
        method,
        uri: contact,
        headers: h,
        body: Bytes::new(),
    })
    .to_bytes()
}

fn response(
    req: &Request,
    status: u16,
    reason: &str,
    extra: &[(&str, &str)],
    body: &str,
) -> Vec<u8> {
    let mut h = Headers::new();
    for name in ["Via", "From", "Call-ID", "CSeq"] {
        for v in req.headers.get_all(name) {
            h.push(name, v);
        }
    }
    let to = req.headers.get("To").unwrap();
    if status == 100 || to.contains("tag=") {
        h.push("To", to);
    } else {
        h.push("To", format!("{to};tag=peer1"));
    }
    for (name, value) in extra {
        h.push(*name, *value);
    }
    h.push("Content-Length", body.len().to_string());
    SipMessage::Response(Response {
        status,
        reason: reason.into(),
        headers: h,
        body: Bytes::copy_from_slice(body.as_bytes()),
    })
    .to_bytes()
}

async fn peer(script: Script) -> Peer {
    let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
    let addr = sock.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let responses = Arc::new(Mutex::new(Vec::new()));
    let log = requests.clone();
    let response_log = responses.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        let mut invites = 0;
        let contact = format!("<sip:peer@{addr}>");
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.unwrap();
            let req = match parse(&buf[..n]) {
                Ok(SipMessage::Request(req)) => req,
                Ok(SipMessage::Response(r)) => {
                    response_log.lock().await.push(r);
                    continue;
                }
                Err(_) => continue,
            };
            log.lock().await.push(req.clone());
            let ok = response(&req, 200, "OK", &[("Contact", &contact)], ANSWER);
            match req.method {
                Method::Register => {
                    let r = response(&req, 200, "OK", &[("Expires", "300")], "");
                    sock.send_to(&r, from).await.unwrap();
                }
                Method::Invite => {
                    invites += 1;
                    match script {
                        Script::AnswerTwice => {
                            for (status, reason) in [(100, "Trying"), (180, "Ringing")] {
                                let r = response(&req, status, reason, &[], "");
                                sock.send_to(&r, from).await.unwrap();
                            }
                            sock.send_to(&ok, from).await.unwrap();
                            let (sock, ok) = (sock.clone(), ok.clone());
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(60)).await;
                                sock.send_to(&ok, from).await.unwrap();
                            });
                        }
                        Script::ChallengeThenAnswer if invites == 1 => {
                            let challenge = (
                                "WWW-Authenticate",
                                r#"Digest realm="test", nonce="abc", algorithm=MD5, qop="auth""#,
                            );
                            let r = response(&req, 401, "Unauthorized", &[challenge], "");
                            sock.send_to(&r, from).await.unwrap();
                        }
                        Script::ChallengeThenAnswer => {
                            sock.send_to(&ok, from).await.unwrap();
                        }
                        Script::Busy => {
                            let r = response(&req, 486, "Busy Here", &[], "");
                            sock.send_to(&r, from).await.unwrap();
                        }
                        Script::AnswerThenHangUp => {
                            sock.send_to(&ok, from).await.unwrap();
                            let sock = sock.clone();
                            let invite = req.clone();
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(100)).await;
                                let other = String::from_utf8(in_dialog(
                                    &invite,
                                    addr,
                                    Method::Bye,
                                    1,
                                    "other",
                                ))
                                .unwrap()
                                .replace("Call-ID: ", "Call-ID: not-");
                                sock.send_to(other.as_bytes(), from).await.unwrap();
                                let options = in_dialog(&invite, addr, Method::Options, 1, "opt");
                                sock.send_to(&options, from).await.unwrap();
                                tokio::time::sleep(Duration::from_millis(30)).await;
                                let bye = in_dialog(&invite, addr, Method::Bye, 2, "bye");
                                sock.send_to(&bye, from).await.unwrap();
                                tokio::time::sleep(Duration::from_millis(30)).await;
                                sock.send_to(&bye, from).await.unwrap();
                            });
                        }
                    }
                }
                Method::Bye => {
                    let r = response(&req, 200, "OK", &[], "");
                    sock.send_to(&r, from).await.unwrap();
                }
                _ => {}
            }
        }
    });
    Peer {
        addr,
        requests,
        responses,
    }
}

async fn client() -> Client {
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    Client::new(Driver::start_with_timers(t, fast_timers()))
}

fn account(peer: &Peer) -> Account {
    Account {
        outbound_proxy: None,
        user: "1001".into(),
        password: "secret".into(),
        domain: "127.0.0.1".into(),
        port: peer.addr.port(),
        transport: Transport::Udp,
    }
}

fn options(ms: u64) -> CallOptions {
    CallOptions {
        target: "1003".into(),
        duration: Duration::from_millis(ms),
        audio_source: wisesip_core::AudioSourceSpec::Null,
        audio_sink: wisesip_core::AudioSinkSpec::Null,
        media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: None,
        hold_for: Duration::from_secs(3),
        session_expires: None,
        cancel_after: None,
        answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
    }
}

fn branch(r: &Request) -> String {
    r.headers.via().unwrap()[0].branch().unwrap().to_string()
}

async fn of(peer: &Peer, method: Method) -> Vec<Request> {
    let all = peer.requests.lock().await;
    all.iter().filter(|r| r.method == method).cloned().collect()
}

fn drain(rx: &mut mpsc::UnboundedReceiver<CallProgress>) -> Vec<CallProgress> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

#[tokio::test]
async fn an_answered_call_is_acknowledged_per_200_and_ends_with_our_bye() {
    let peer = peer(Script::AnswerTwice).await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let report = client()
        .await
        .call(account(&peer), options(200), tx)
        .await
        .expect("call");
    assert_eq!(report.reason, EndReason::LocalBye);
    assert!(report.duration >= Duration::from_millis(200));
    let invite = of(&peer, Method::Invite).await;
    let sip_call_id = invite[0].headers.call_id().unwrap().to_string();
    assert_eq!(
        drain(&mut rx),
        [
            CallProgress::Registered { expires: 300 },
            CallProgress::Calling { sip_call_id },
            CallProgress::Ringing,
            CallProgress::Answered {
                format: AudioFormat::Pcmu
            },
        ]
    );

    let invites = of(&peer, Method::Invite).await;
    assert_eq!(invites.len(), 1);
    let invite = &invites[0];
    assert_eq!(invite.uri.as_str(), "sip:1003@127.0.0.1");
    let offer = wisesip_sdp::parse(&invite.body).expect("the INVITE carries an SDP offer");
    assert_eq!(offer.media[0].formats, ["0", "8", "101"]);
    assert_ne!(offer.media[0].port, 0);

    // One ACK per 200, each to the 200's Contact, each outside the INVITE transaction.
    let acks = of(&peer, Method::Ack).await;
    assert_eq!(acks.len(), 2);
    for ack in &acks {
        assert_eq!(ack.uri.as_str(), format!("sip:peer@{}", peer.addr));
        assert_eq!(ack.headers.get("CSeq"), Some("1 ACK"));
        assert_ne!(branch(ack), branch(invite));
        assert!(branch(ack).starts_with("z9hG4bK"));
    }

    let byes = of(&peer, Method::Bye).await;
    assert_eq!(byes.len(), 1);
    assert_eq!(byes[0].headers.get("CSeq"), Some("2 BYE"));
    assert_eq!(byes[0].uri.as_str(), format!("sip:peer@{}", peer.addr));
    assert_eq!(
        byes[0].headers.get("To"),
        Some("<sip:1003@127.0.0.1>;tag=peer1")
    );
}

#[tokio::test]
async fn a_challenged_invite_is_sent_again_with_credentials_exactly_once() {
    let peer = peer(Script::ChallengeThenAnswer).await;
    let (tx, _rx) = mpsc::unbounded_channel();
    client()
        .await
        .call(account(&peer), options(50), tx)
        .await
        .expect("call");
    let invites = of(&peer, Method::Invite).await;
    assert_eq!(invites.len(), 2);
    assert_eq!(invites[0].headers.get("Authorization"), None);
    assert!(invites[1].headers.get("Authorization").is_some());
    assert_eq!(invites[1].headers.get("CSeq"), Some("2 INVITE"));
    assert_ne!(branch(&invites[0]), branch(&invites[1]));

    // The 401 is acknowledged inside the first INVITE's transaction, the 200 outside.
    let acks = of(&peer, Method::Ack).await;
    assert_eq!(acks.len(), 2);
    assert_eq!(branch(&acks[0]), branch(&invites[0]));
    assert_eq!(acks[0].headers.get("CSeq"), Some("1 ACK"));
    assert_eq!(acks[1].headers.get("CSeq"), Some("2 ACK"));
}

#[tokio::test]
async fn a_busy_peer_fails_the_call_with_its_status() {
    let peer = peer(Script::Busy).await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let err = client()
        .await
        .call(account(&peer), options(50), tx)
        .await
        .expect_err("busy");
    assert!(
        matches!(&err, CallError::Rejected { status: 486, reason } if reason == "Busy Here"),
        "{err:?}"
    );
    assert!(
        !drain(&mut rx)
            .iter()
            .any(|p| matches!(p, CallProgress::Answered { .. }))
    );
    assert_eq!(of(&peer, Method::Bye).await.len(), 0);
}

#[tokio::test]
async fn a_bye_from_the_peer_ends_the_call_early_and_is_answered_each_time_it_arrives() {
    let peer = peer(Script::AnswerThenHangUp).await;
    let (tx, _rx) = mpsc::unbounded_channel();
    let started = std::time::Instant::now();
    // Kept alive past the call, so that the repeated BYE still finds the socket.
    let client = client().await;
    let report = client
        .call(account(&peer), options(5000), tx)
        .await
        .expect("call");
    assert_eq!(report.reason, EndReason::RemoteBye);
    assert!(
        started.elapsed() < Duration::from_millis(2000),
        "the call ended when the peer hung up, not after its 5 s"
    );
    // We did not send a BYE of our own.
    assert_eq!(of(&peer, Method::Bye).await.len(), 0);

    // Let the retransmitted BYE be answered too.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let responses = peer.responses.lock().await;
    let answers: Vec<(u16, String)> = responses
        .iter()
        .filter(|r| r.headers.get("CSeq") != Some("1 REGISTER"))
        .map(|r| (r.status, r.headers.get("CSeq").unwrap().to_string()))
        .collect();
    assert_eq!(
        answers,
        [
            (481, "1 BYE".to_string()),
            (200, "1 OPTIONS".to_string()),
            (200, "2 BYE".to_string()),
            (200, "2 BYE".to_string()),
        ]
    );
}

#[tokio::test]
async fn a_request_that_arrives_when_no_call_is_up_is_refused_not_ignored() {
    // A client that only registered: nobody takes incoming requests.
    let peer = peer(Script::Busy).await;
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    let driver = Driver::start_with_timers(t, fast_timers());
    let local = driver.local_addr();
    let _client = Client::new(driver);

    let sock = UdpSocket::bind(LOOPBACK).await.unwrap();
    let mut h = Headers::new();
    h.push(
        "Via",
        format!(
            "SIP/2.0/UDP {};branch=z9hG4bKlone",
            sock.local_addr().unwrap()
        ),
    );
    h.push("From", "<sip:x@example.com>;tag=x1");
    h.push("To", "<sip:1001@example.com>");
    h.push("Call-ID", "lone-1");
    h.push("CSeq", "1 INVITE");
    h.push("Content-Length", "0");
    let invite = SipMessage::Request(Request {
        method: Method::Invite,
        uri: wisesip_sip::Uri::new("sip:1001@127.0.0.1"),
        headers: h,
        body: Bytes::new(),
    })
    .to_bytes();
    sock.send_to(&invite, local).await.unwrap();
    let mut buf = vec![0u8; 65535];
    let mut statuses = Vec::new();
    for _ in 0..2 {
        let (n, _) = tokio::time::timeout(Duration::from_secs(2), sock.recv_from(&mut buf))
            .await
            .expect("a response")
            .unwrap();
        let Ok(SipMessage::Response(r)) = parse(&buf[..n]) else {
            panic!("expected a response");
        };
        statuses.push(r.status);
    }
    assert_eq!(statuses, [100, 480]);
    drop(peer);
}
