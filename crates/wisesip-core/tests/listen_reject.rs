//! Ringing, refusal and To tags: `Response::for_request` and `Client::listen` against a scripted
//! registrar and caller over a real loopback UDP socket.
//!
//! The ringing wait and the refuse-after wait are held with an injected short duration (300 ms,
//! no paused clock) and a lower bound on the time between the 180 and the final response; a slow
//! machine only satisfies such a bound more easily, so it cannot make a correct listener fail.

use bytes::Bytes;
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::UdpSocket,
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use wisesip_core::{
    Account, Client, Driver, ListenError, ListenOptions, ListenProgress, Refusal, Transport,
    UdpTransport,
};
use wisesip_sip::{Headers, Method, Request, Response, SipMessage, Uri, parse, timers::Timers};

fn invite(call: &str, branch: &str, to: &str) -> Request {
    let mut h = Headers::new();
    h.push("Via", format!("SIP/2.0/UDP 127.0.0.1:5070;branch={branch}"));
    h.push("From", "<sip:1001@127.0.0.1>;tag=caller1");
    h.push("To", to);
    h.push("Call-ID", call);
    h.push("CSeq", "1 INVITE");
    Request {
        method: Method::Invite,
        uri: Uri::new("sip:1003@127.0.0.1"),
        headers: h,
        body: Bytes::new(),
    }
}

fn tag_of(r: &Response) -> Option<String> {
    r.headers.to().unwrap().tag().map(str::to_string)
}

#[test]
fn a_response_carries_a_to_tag_that_is_the_same_for_every_response_to_one_request() {
    let req = invite("c1", "z9hG4bKaaa", "<sip:1003@127.0.0.1>");
    let ringing = Response::for_request(&req, 180, "Ringing");
    let busy = Response::for_request(&req, 486, "Busy Here");
    let tag = tag_of(&busy).expect("a To tag on a final response");
    assert!(!tag.is_empty());
    assert_eq!(tag_of(&ringing), Some(tag.clone()));
    // A pure function of the request: asked again, the same tag.
    assert_eq!(
        tag_of(&Response::for_request(&req, 603, "Decline")),
        Some(tag.clone())
    );
    // Another call, or another attempt of the same call, gets another tag.
    let other_call = invite("c2", "z9hG4bKaaa", "<sip:1003@127.0.0.1>");
    let other_branch = invite("c1", "z9hG4bKbbb", "<sip:1003@127.0.0.1>");
    assert_ne!(
        tag_of(&Response::for_request(&other_call, 486, "Busy Here")),
        Some(tag.clone())
    );
    assert_ne!(
        tag_of(&Response::for_request(&other_branch, 486, "Busy Here")),
        Some(tag)
    );
}

#[test]
fn a_100_carries_no_to_tag() {
    let req = invite("c1", "z9hG4bKaaa", "<sip:1003@127.0.0.1>");
    let trying = Response::for_request(&req, 100, "Trying");
    assert_eq!(trying.headers.get("To"), Some("<sip:1003@127.0.0.1>"));
}

#[test]
fn a_request_that_arrives_with_a_to_tag_keeps_it() {
    let req = invite("c1", "z9hG4bKaaa", "<sip:1003@127.0.0.1>;tag=mine");
    for status in [100, 180, 200, 481] {
        let r = Response::for_request(&req, status, "X");
        assert_eq!(
            r.headers.get("To"),
            Some("<sip:1003@127.0.0.1>;tag=mine"),
            "{status}"
        );
    }
}

// ---- loopback ------------------------------------------------------------------------------

const LOOPBACK: &str = "127.0.0.1:0";
const OFFER: &str = "v=0\r\no=- 5 5 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 30000 RTP/AVP 0 8\r\n";
/// The injected wait: long enough to tell from none, short enough for a test.
const WAIT: Duration = Duration::from_millis(300);

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

/// The far end: registrar and caller in one socket.
struct Pbx {
    sock: Arc<UdpSocket>,
    addr: SocketAddr,
    listener: Arc<Mutex<Option<SocketAddr>>>,
    responses: Arc<Mutex<Vec<(Instant, Response)>>>,
}

async fn pbx() -> Pbx {
    let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
    let addr = sock.local_addr().unwrap();
    let listener = Arc::new(Mutex::new(None));
    let responses = Arc::new(Mutex::new(Vec::new()));
    let (s, l, rs) = (sock.clone(), listener.clone(), responses.clone());
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = s.recv_from(&mut buf).await.unwrap();
            match parse(&buf[..n]) {
                Ok(SipMessage::Request(req)) => {
                    if req.method == Method::Register {
                        *l.lock().await = Some(from);
                    }
                    if matches!(req.method, Method::Register | Method::Bye) {
                        let mut ok = Response::for_request(&req, 200, "OK");
                        let asked = req.headers.get("Expires").unwrap_or("300");
                        ok.headers.push("Expires", asked.min("300"));
                        s.send_to(&SipMessage::Response(ok).to_bytes(), from)
                            .await
                            .unwrap();
                    }
                }
                Ok(SipMessage::Response(r)) => rs.lock().await.push((Instant::now(), r)),
                Err(_) => {}
            }
        }
    });
    Pbx {
        sock,
        addr,
        listener,
        responses,
    }
}

impl Pbx {
    fn request(&self, method: Method, call: &str, cseq: u32, to_tag: Option<&str>) -> Vec<u8> {
        self.request_in(method.clone(), call, cseq, to_tag, method)
    }

    /// The ACK of a refusal: it belongs to the INVITE's transaction, so it has its branch.
    fn ack_refusal(&self, call: &str, cseq: u32, to_tag: &str) -> Vec<u8> {
        self.request_in(Method::Ack, call, cseq, Some(to_tag), Method::Invite)
    }

    /// A request whose Via branch is that of `branch_of`'s request number `cseq` of `call`.
    fn request_in(
        &self,
        method: Method,
        call: &str,
        cseq: u32,
        to_tag: Option<&str>,
        kind: Method,
    ) -> Vec<u8> {
        let mut h = Headers::new();
        h.push(
            "Via",
            format!("SIP/2.0/UDP {};branch=z9hG4bK{call}{kind}{cseq}", self.addr),
        );
        h.push("Max-Forwards", "70");
        h.push("From", "<sip:1001@127.0.0.1>;tag=caller1");
        h.push(
            "To",
            match to_tag {
                Some(tag) => format!("<sip:1003@127.0.0.1>;tag={tag}"),
                None => "<sip:1003@127.0.0.1>".to_string(),
            },
        );
        h.push("Call-ID", call);
        h.push("CSeq", format!("{cseq} {method}"));
        h.push("Contact", format!("<sip:1001@{}>", self.addr));
        let body = if method == Method::Invite { OFFER } else { "" };
        if !body.is_empty() {
            h.push("Content-Type", "application/sdp");
        }
        h.push("Content-Length", body.len().to_string());
        SipMessage::Request(Request {
            method,
            uri: Uri::new("sip:1003@127.0.0.1"),
            headers: h,
            body: Bytes::copy_from_slice(body.as_bytes()),
        })
        .to_bytes()
    }

    async fn send(&self, bytes: &[u8]) {
        let to = self.listener.lock().await.expect("the listener registered");
        self.sock.send_to(bytes, to).await.unwrap();
    }

    /// Wait until a response with `status` to `call` has arrived; returns when and what.
    async fn wait_for(&self, call: &str, status: u16) -> (Instant, Response) {
        for _ in 0..400 {
            let found = self
                .responses
                .lock()
                .await
                .iter()
                .find(|(_, r)| r.status == status && r.headers.call_id() == Some(call))
                .cloned();
            if let Some(found) = found {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no {status} for {call} within 2 s");
    }

    async fn statuses(&self, call: &str) -> Vec<u16> {
        let all = self.responses.lock().await;
        all.iter()
            .filter(|(_, r)| r.headers.call_id() == Some(call))
            .map(|(_, r)| r.status)
            .collect()
    }
}

struct Listener {
    task: JoinHandle<Result<(), ListenError>>,
    progress: mpsc::UnboundedReceiver<ListenProgress>,
}

/// Start `Client::listen` and wait until it reports `Listening`.
async fn listen(pbx: &Pbx, options: ListenOptions) -> Listener {
    listen_until(pbx, options, std::future::pending()).await
}

/// [`listen`], stopping when `shutdown` resolves.
async fn listen_until(
    pbx: &Pbx,
    options: ListenOptions,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> Listener {
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    let client = Client::new(Driver::start_with_timers(t, fast_timers()));
    let account = Account {
        outbound_proxy: None,
        user: "1003".into(),
        password: "secret".into(),
        domain: "127.0.0.1".into(),
        port: pbx.addr.port(),
        transport: Transport::Udp,
    };
    let (tx, mut progress) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move { client.listen(account, options, shutdown, tx).await });
    assert_eq!(
        progress.recv().await,
        Some(ListenProgress::Registered { expires: 300 })
    );
    assert_eq!(progress.recv().await, Some(ListenProgress::Listening));
    Listener { task, progress }
}

async fn finished(listener: Listener) -> (Result<(), ListenError>, Vec<ListenProgress>) {
    let Listener {
        task, mut progress, ..
    } = listener;
    let result = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("listen returns")
        .unwrap();
    let steps = std::iter::from_fn(|| progress.try_recv().ok()).collect();
    (result, steps)
}

fn refusing(refusal: Refusal, after: Duration, max_calls: Option<u32>) -> ListenOptions {
    ListenOptions {
        auto_answer: false,
        max_calls,
        answer_after: Duration::ZERO,
        reject: Some(refusal),
        reject_after: after,
        audio_source: wisesip_core::AudioSourceSpec::Null,
        audio_sink: wisesip_core::AudioSinkSpec::Null,
        media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: None,
        hold_for: Duration::from_secs(3),
        session_expires: None,
    }
}

#[tokio::test]
async fn a_listener_set_to_refuse_sends_180_then_603_with_one_tag_and_ends_after_its_one_call() {
    let pbx = pbx().await;
    let listener = listen(&pbx, refusing(Refusal::Decline, Duration::ZERO, Some(1))).await;
    pbx.send(&pbx.request(Method::Invite, "c1", 1, None)).await;
    let (_, declined) = pbx.wait_for("c1", 603).await;
    let (_, ringing) = pbx.wait_for("c1", 180).await;
    let tag = tag_of(&declined).expect("a To tag on the 603");
    assert_eq!(tag_of(&ringing), Some(tag.clone()));
    assert_eq!(pbx.statuses("c1").await, [100, 180, 603]);

    // The ACK ends the transaction: the 603 is not repeated afterwards.
    pbx.send(&pbx.ack_refusal("c1", 1, &tag)).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(pbx.statuses("c1").await, [100, 180, 603]);

    // The refused call counted: `--max-calls 1` ends the listener, with no error.
    let (result, steps) = finished(listener).await;
    result.expect("listen ends after its one refused call");
    assert_eq!(
        steps,
        [ListenProgress::Rejected {
            status: 603,
            from: "sip:1001@127.0.0.1".into()
        }]
    );
}

#[tokio::test]
async fn a_listener_set_to_refuse_with_486_does_so_and_takes_the_next_call() {
    let pbx = pbx().await;
    let listener = listen(&pbx, refusing(Refusal::Busy, Duration::ZERO, Some(2))).await;
    for call in ["c1", "c2"] {
        pbx.send(&pbx.request(Method::Invite, call, 1, None)).await;
        let (_, busy) = pbx.wait_for(call, 486).await;
        let tag = tag_of(&busy).expect("a To tag on the 486");
        assert_eq!(tag_of(&pbx.wait_for(call, 180).await.1), Some(tag.clone()));
        pbx.send(&pbx.ack_refusal(call, 1, &tag)).await;
    }
    let (result, steps) = finished(listener).await;
    result.expect("listen ends after its two refused calls");
    let statuses: Vec<u16> = steps
        .iter()
        .map(|s| match s {
            ListenProgress::Rejected { status, .. } => *status,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(statuses, [486, 486]);
}

#[tokio::test]
async fn the_refusal_waits_for_reject_after_once_the_180_is_out() {
    let pbx = pbx().await;
    let listener = listen(&pbx, refusing(Refusal::Decline, WAIT, Some(1))).await;
    pbx.send(&pbx.request(Method::Invite, "c1", 1, None)).await;
    let (ringing_at, _) = pbx.wait_for("c1", 180).await;
    assert!(
        !pbx.statuses("c1").await.contains(&603),
        "the 603 came with the 180"
    );
    let (declined_at, declined) = pbx.wait_for("c1", 603).await;
    assert!(
        declined_at.duration_since(ringing_at) >= WAIT - Duration::from_millis(30),
        "{:?} between the 180 and the 603",
        declined_at.duration_since(ringing_at)
    );
    pbx.send(&pbx.ack_refusal("c1", 1, &tag_of(&declined).unwrap()))
        .await;
    let (result, _) = finished(listener).await;
    result.expect("listen ends after its one refused call");
}

#[tokio::test]
async fn a_shutdown_while_a_call_rings_answers_it_480_and_listen_returns() {
    let pbx = pbx().await;
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    // The refusal is far off: only the shutdown can end the ringing.
    let options = refusing(Refusal::Decline, Duration::from_secs(30), None);
    let listener = listen_until(&pbx, options, async {
        let _ = stopped.await;
    })
    .await;
    pbx.send(&pbx.request(Method::Invite, "c1", 1, None)).await;
    let (_, ringing) = pbx.wait_for("c1", 180).await;
    stop.send(()).unwrap();
    let (_, refused) = pbx.wait_for("c1", 480).await;
    assert_eq!(tag_of(&refused), tag_of(&ringing));
    pbx.send(&pbx.ack_refusal("c1", 1, &tag_of(&refused).unwrap()))
        .await;
    let (result, _) = finished(listener).await;
    result.expect("listen returns at the shutdown");
    let statuses = pbx.statuses("c1").await;
    assert!(
        statuses.iter().all(|s| matches!(s, 100 | 180 | 480)),
        "{statuses:?}"
    );
}

#[tokio::test]
async fn an_answering_listener_rings_for_answer_after_then_answers_and_is_busy_meanwhile() {
    let pbx = pbx().await;
    let options = ListenOptions {
        auto_answer: true,
        answer_after: WAIT,
        ..refusing(Refusal::Busy, Duration::ZERO, Some(1))
    };
    let options = ListenOptions {
        reject: None,
        ..options
    };
    let listener = listen(&pbx, options).await;
    pbx.send(&pbx.request(Method::Invite, "c1", 1, None)).await;
    let (ringing_at, ringing) = pbx.wait_for("c1", 180).await;
    assert!(!pbx.statuses("c1").await.contains(&200));

    // A second call while the first rings is busy, with a tag, and the first goes on.
    pbx.send(&pbx.request(Method::Invite, "c2", 1, None)).await;
    let (_, busy) = pbx.wait_for("c2", 486).await;
    assert!(tag_of(&busy).is_some());
    assert!(!pbx.statuses("c1").await.contains(&200));

    let (answered_at, ok) = pbx.wait_for("c1", 200).await;
    assert!(
        answered_at.duration_since(ringing_at) >= WAIT - Duration::from_millis(30),
        "{:?} between the 180 and the 200",
        answered_at.duration_since(ringing_at)
    );
    let tag = tag_of(&ok).expect("a To tag on the 200");
    assert_eq!(tag_of(&ringing), Some(tag.clone()));
    pbx.send(&pbx.ack_refusal("c2", 1, &tag_of(&busy).unwrap()))
        .await;
    pbx.send(&pbx.request(Method::Ack, "c1", 1, Some(&tag)))
        .await;
    pbx.send(&pbx.request(Method::Bye, "c1", 2, Some(&tag)))
        .await;
    let (result, steps) = finished(listener).await;
    result.expect("listen ends after its one call");
    assert!(
        matches!(
            steps.as_slice(),
            [
                ListenProgress::Incoming { .. },
                ListenProgress::Answered { .. },
                ListenProgress::Ended(_)
            ]
        ),
        "{steps:?}"
    );
}

#[tokio::test]
async fn the_busy_486_and_the_200_to_options_carry_a_to_tag() {
    let pbx = pbx().await;
    let options = ListenOptions {
        reject: None,
        auto_answer: false,
        ..refusing(Refusal::Busy, Duration::ZERO, None)
    };
    // Neither answering nor refusing: every call is busy, at once and without a 180.
    let _listener = listen(&pbx, options).await;
    pbx.send(&pbx.request(Method::Options, "o1", 1, None)).await;
    let (_, ok) = pbx.wait_for("o1", 200).await;
    assert!(tag_of(&ok).is_some(), "{:?}", ok.headers);
    pbx.send(&pbx.request(Method::Invite, "c1", 1, None)).await;
    let (_, busy) = pbx.wait_for("c1", 486).await;
    assert!(tag_of(&busy).is_some());
    assert_eq!(pbx.statuses("c1").await, [100, 486]);
}
