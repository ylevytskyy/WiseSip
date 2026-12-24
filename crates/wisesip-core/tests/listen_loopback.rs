//! `Client::listen` against a scripted registrar and caller over a real loopback UDP socket.

use bytes::Bytes;
use std::{
    collections::HashSet,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    net::UdpSocket,
    sync::{Mutex, Notify, mpsc},
    task::JoinHandle,
};
use wisesip_core::{
    Account, CallReport, Client, Driver, EndReason, ListenError, ListenOptions, ListenProgress,
    Transport, UdpTransport,
};
use wisesip_sdp::AudioFormat;
use wisesip_sip::{Headers, Method, Request, Response, SipMessage, Uri, parse, timers::Timers};

const LOOPBACK: &str = "127.0.0.1:0";
const OFFER: &str = "v=0\r\no=- 5 5 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 30000 RTP/AVP 107 0 8\r\na=rtpmap:107 opus/48000/2\r\n";
const OPUS_ONLY: &str = "v=0\r\no=- 5 5 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 30000 RTP/AVP 107\r\na=rtpmap:107 opus/48000/2\r\n";

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

/// How late the far end answers a BYE and acknowledges a 200: after T1 (20 ms here), as a loaded one
/// does, so that the listener has sent it again by then, as it must over UDP (RFC 3261 sections
/// 17.1.2.2 and 13.3.1.4).
const LATE: Duration = Duration::from_millis(30);

/// The far end: registrar and caller in one socket. It answers REGISTER and BYE with 200, the BYE
/// [`LATE`], and records everything; the test sends the calls.
struct Pbx {
    sock: Arc<UdpSocket>,
    addr: SocketAddr,
    /// The listener made for it. It hears no other: ports are used again, and a phone of another
    /// test that is still leaving may write to this one.
    listener: Arc<Mutex<Option<SocketAddr>>>,
    requests: Arc<Mutex<Vec<Request>>>,
    responses: Arc<Mutex<Vec<(Instant, Response)>>>,
    /// While set, a REGISTER gets no answer: the registration is lost at its next refresh.
    mute_register: Arc<AtomicBool>,
}

async fn pbx() -> Pbx {
    pbx_leasing(None).await
}

/// A far end that grants `lease` seconds to a registration, or what is asked when `None`.
async fn pbx_leasing(lease: Option<u32>) -> Pbx {
    let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
    let addr = sock.local_addr().unwrap();
    let listener = Arc::new(Mutex::new(None));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let responses = Arc::new(Mutex::new(Vec::new()));
    let mute_register = Arc::new(AtomicBool::new(false));
    let (s, l, rq, rs, mute) = (
        sock.clone(),
        listener.clone(),
        requests.clone(),
        responses.clone(),
        mute_register.clone(),
    );
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = s.recv_from(&mut buf).await.unwrap();
            if *l.lock().await != Some(from) {
                // Shown when the test fails.
                let text = String::from_utf8_lossy(&buf[..n]);
                println!("a stranger, {from}: {}", text.escape_debug());
                continue;
            }
            match parse(&buf[..n]) {
                Ok(SipMessage::Request(req)) => {
                    rq.lock().await.push(req.clone());
                    let muted = req.method == Method::Register && mute.load(Ordering::SeqCst);
                    if matches!(req.method, Method::Register | Method::Bye) && !muted {
                        let mut ok = Response::for_request(&req, 200, "OK");
                        let asked = req.headers.get("Expires").unwrap_or("300");
                        match lease {
                            Some(secs) if asked != "0" => {
                                ok.headers.push("Expires", secs.to_string());
                            }
                            _ => ok.headers.push("Expires", asked.min("300")),
                        }
                        if req.method == Method::Bye {
                            tokio::time::sleep(LATE).await;
                        }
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
        requests,
        responses,
        mute_register,
    }
}

impl Pbx {
    fn request(
        &self,
        method: Method,
        call: &str,
        cseq: u32,
        to_tag: Option<&str>,
        body: &str,
    ) -> Vec<u8> {
        let mut h = Headers::new();
        // An ACK for a 2xx and every later request has a branch of its own.
        h.push(
            "Via",
            format!(
                "SIP/2.0/UDP {};branch=z9hG4bK{call}{method}{cseq}",
                self.addr
            ),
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
        let to = self.listener.lock().await.expect("a listener");
        self.sock.send_to(bytes, to).await.unwrap();
    }

    /// Wait until a response with `status` to `call` has arrived; returns it.
    async fn wait_for(&self, call: &str, status: u16) -> Response {
        for _ in 0..400 {
            let found = self
                .responses
                .lock()
                .await
                .iter()
                .find(|(_, r)| r.status == status && r.headers.call_id() == Some(call))
                .map(|(_, r)| r.clone());
            if let Some(r) = found {
                return r;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no {status} for {call} within 2 s");
    }

    /// Wait until `status` is among the responses to `call` after the first `before`.
    async fn wait_for_more(&self, call: &str, status: u16, before: usize) {
        for _ in 0..400 {
            if self.datagrams(call).await[before..].contains(&status) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no other {status} for {call} within 2 s");
    }

    /// The status of every datagram with a response to `call`, the repeated ones too.
    async fn datagrams(&self, call: &str) -> Vec<u16> {
        let all = self.responses.lock().await;
        all.iter()
            .filter(|(_, r)| r.headers.call_id() == Some(call))
            .map(|(_, r)| r.status)
            .collect()
    }

    /// The statuses of the responses to `call`, a final one once: to an INVITE it is sent again
    /// until its ACK arrives, and that is not another response.
    async fn statuses(&self, call: &str) -> Vec<u16> {
        let mut seen = HashSet::new();
        let all = self.responses.lock().await;
        all.iter()
            .filter(|(_, r)| r.headers.call_id() == Some(call))
            .filter(|(_, r)| {
                let new = seen.insert((r.status, r.headers.get("CSeq").map(str::to_string)));
                new || r.status < 200
            })
            .map(|(_, r)| r.status)
            .collect()
    }

    /// Wait until no response to `call` has come for longer than the longest pause between two
    /// copies of one (T2, 80 ms): nothing is being sent again.
    async fn until_quiet(&self, call: &str) {
        let mut had = self.datagrams(call).await.len();
        loop {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let has = self.datagrams(call).await.len();
            if has == had {
                return;
            }
            had = has;
        }
    }

    /// The requests of `method`, each once: a retransmission (the same top Via branch) is not
    /// another. All of them have been answered, and the client has taken the answers.
    async fn requests_of(&self, method: Method) -> Vec<Request> {
        let mut seen = HashSet::new();
        let mut all = self.requests.lock().await.clone();
        all.retain(|r| r.method == method);
        assert_answer_taken(&all);
        all.retain(|r| seen.insert(top_branch(r)));
        all
    }
}

/// A client may send a request again until it has read the answer, but no more often than this: one
/// that never takes the answer sends it about 17 times (at T1, 3*T1, 7*T1, then every T2 up to
/// 64*T1).
const COPIES: usize = 14;

fn assert_answer_taken(copies: &[Request]) {
    for request in copies {
        let branch = top_branch(request);
        let sent = copies.iter().filter(|r| top_branch(r) == branch).count();
        assert!(sent <= COPIES, "sent {sent} times: {request:?}");
    }
}

fn top_branch(request: &Request) -> Option<String> {
    let vias = request.headers.via().ok()?;
    vias.first()?.branch().map(str::to_string)
}

fn to_tag(r: &Response) -> String {
    r.headers.to().unwrap().tag().expect("a To tag").to_string()
}

struct Listener {
    task: JoinHandle<Result<(), ListenError>>,
    progress: mpsc::UnboundedReceiver<ListenProgress>,
    stop: Arc<Notify>,
}

/// Start `Client::listen` and wait until it reports `Listening`.
async fn listen(pbx: &Pbx, max_calls: Option<u32>) -> Listener {
    listen_expecting(pbx, max_calls, 300).await
}

/// [`listen`], for a far end that grants `lease` seconds.
async fn listen_expecting(pbx: &Pbx, max_calls: Option<u32>, lease: u32) -> Listener {
    listen_ringing(pbx, max_calls, lease, Duration::ZERO).await
}

/// [`listen_expecting`], answering a call after it has rung for `answer_after`.
async fn listen_ringing(
    pbx: &Pbx,
    max_calls: Option<u32>,
    lease: u32,
    answer_after: Duration,
) -> Listener {
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    *pbx.listener.lock().await = Some(t.local_addr().unwrap());
    let client = Client::new(Driver::start_with_timers(t, fast_timers()));
    let account = Account {
        outbound_proxy: None,
        user: "1003".into(),
        password: "secret".into(),
        domain: "127.0.0.1".into(),
        port: pbx.addr.port(),
        transport: Transport::Udp,
    };
    let options = ListenOptions {
        auto_answer: true,
        answer_after,
        reject: None,
        reject_after: Duration::ZERO,
        max_calls,
        audio_source: wisesip_core::AudioSourceSpec::Null,
        audio_sink: wisesip_core::AudioSinkSpec::Null,
        media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: None,
        hold_for: Duration::from_secs(3),
        session_expires: None,
    };
    let (tx, mut progress) = mpsc::unbounded_channel();
    let stop = Arc::new(Notify::new());
    let stopped = stop.clone();
    let task = tokio::spawn(async move {
        client
            .listen(
                account,
                options,
                async move { stopped.notified().await },
                tx,
            )
            .await
    });
    assert_eq!(
        progress.recv().await,
        Some(ListenProgress::Registered { expires: lease })
    );
    assert_eq!(progress.recv().await, Some(ListenProgress::Listening));
    Listener {
        task,
        progress,
        stop,
    }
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

fn reasons(steps: &[ListenProgress]) -> Vec<EndReason> {
    steps
        .iter()
        .filter_map(|s| match s {
            ListenProgress::Ended(CallReport { reason, .. }) => Some(*reason),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn an_incoming_call_is_answered_and_ends_when_the_caller_hangs_up() {
    let pbx = pbx().await;
    let listener = listen(&pbx, Some(1)).await;
    pbx.send(&pbx.request(Method::Invite, "c1", 1, None, OFFER))
        .await;
    let ok = pbx.wait_for("c1", 200).await;
    assert_eq!(pbx.statuses("c1").await, [100, 180, 200]);

    // The answer takes PCMU (the first offered format we support) and names a Contact.
    let answer = wisesip_sdp::parse(&ok.body).expect("an SDP answer");
    assert_eq!(answer.media[0].formats, ["0"]);
    assert_ne!(answer.media[0].port, 0);
    assert_eq!(ok.headers.get("Content-Type"), Some("application/sdp"));
    let contact = ok.headers.contact().unwrap().remove(0).uri;
    assert!(
        contact.as_str().starts_with("sip:1003@127.0.0.1:"),
        "{contact:?}"
    );
    let tag = to_tag(&ok);
    assert_eq!(to_tag(&pbx.wait_for("c1", 180).await), tag);

    tokio::time::sleep(LATE).await;
    pbx.send(&pbx.request(Method::Ack, "c1", 1, Some(&tag), ""))
        .await;
    // Acknowledged: the 200 is not repeated any more. (If it were, the call would end as `NoAck`.)
    pbx.until_quiet("c1").await;
    assert_eq!(pbx.statuses("c1").await, [100, 180, 200]);
    pbx.send(&pbx.request(Method::Bye, "c1", 2, Some(&tag), ""))
        .await;

    let (result, steps) = finished(listener).await;
    result.expect("listen ends after its one call");
    assert!(
        matches!(
            steps.as_slice(),
            [
                ListenProgress::Incoming { from },
                ListenProgress::Answered { format: AudioFormat::Pcmu },
                ListenProgress::Ended(CallReport { reason: EndReason::RemoteBye, .. }),
            ] if from == "sip:1001@127.0.0.1"
        ),
        "{steps:?}"
    );
    assert_eq!(pbx.statuses("c1").await.last(), Some(&200));
    // It unregistered on the way out.
    let registers = pbx.requests_of(Method::Register).await;
    assert_eq!(registers.last().unwrap().headers.get("Expires"), Some("0"));
}

#[tokio::test]
async fn a_call_that_is_never_acknowledged_gets_the_200_again_and_then_a_bye() {
    let pbx = pbx().await;
    let listener = listen(&pbx, Some(1)).await;
    let sent = Instant::now();
    pbx.send(&pbx.request(Method::Invite, "c1", 1, None, OFFER))
        .await;

    let (result, steps) = finished(listener).await;
    result.expect("listen ends after its one call");
    assert_eq!(reasons(&steps), [EndReason::NoAck]);

    // The 200 at once, then at T1 (20 ms), 3*T1, 7*T1, then every T2 (80 ms).
    let all = pbx.responses.lock().await;
    let oks: Vec<Duration> = all
        .iter()
        .filter(|(_, r)| r.status == 200 && r.headers.get("CSeq") == Some("1 INVITE"))
        .map(|(at, _)| at.duration_since(sent))
        .collect();
    assert!(oks.len() >= 10, "{} copies of the 200", oks.len());
    assert!(oks[1] >= Duration::from_millis(15), "{oks:?}");
    assert!(oks[3] >= Duration::from_millis(130), "{oks:?}");
    drop(all);

    // After 64*T1 (1.28 s) the listener hangs up.
    let byes = pbx.requests_of(Method::Bye).await;
    assert_eq!(byes.len(), 1);
    assert_eq!(byes[0].headers.call_id(), Some("c1"));
    assert_eq!(byes[0].uri.as_str(), format!("sip:1001@{}", pbx.addr));
    assert!(sent.elapsed() >= Duration::from_millis(1200));
}

#[tokio::test]
async fn offers_we_cannot_answer_get_488_and_the_listener_keeps_listening() {
    let pbx = pbx().await;
    let listener = listen(&pbx, Some(1)).await;
    pbx.send(&pbx.request(Method::Invite, "none", 1, None, ""))
        .await;
    pbx.wait_for("none", 488).await;
    pbx.send(&pbx.request(Method::Invite, "opus", 1, None, OPUS_ONLY))
        .await;
    let refused = pbx.wait_for("opus", 488).await;
    // Rejections are acknowledged inside the INVITE transaction (same branch).
    let tag = to_tag(&refused);
    let mut ack = String::from_utf8(pbx.request(Method::Ack, "opus", 1, Some(&tag), "")).unwrap();
    ack = ack.replace("opusACK1", "opusINVITE1");
    pbx.send(ack.as_bytes()).await;

    // A usable call still gets through, and only that one counts towards `max_calls`.
    pbx.send(&pbx.request(Method::Invite, "good", 1, None, OFFER))
        .await;
    let ok = pbx.wait_for("good", 200).await;
    let tag = to_tag(&ok);
    pbx.send(&pbx.request(Method::Ack, "good", 1, Some(&tag), ""))
        .await;
    pbx.send(&pbx.request(Method::Bye, "good", 2, Some(&tag), ""))
        .await;
    let (result, steps) = finished(listener).await;
    result.unwrap();
    assert_eq!(reasons(&steps), [EndReason::RemoteBye]);
}

#[tokio::test]
async fn a_second_call_during_a_call_is_busy_and_the_first_goes_on() {
    let pbx = pbx().await;
    let listener = listen(&pbx, Some(1)).await;
    pbx.send(&pbx.request(Method::Invite, "first", 1, None, OFFER))
        .await;
    let ok = pbx.wait_for("first", 200).await;
    let tag = to_tag(&ok);
    pbx.send(&pbx.request(Method::Ack, "first", 1, Some(&tag), ""))
        .await;

    pbx.send(&pbx.request(Method::Invite, "second", 1, None, OFFER))
        .await;
    pbx.wait_for("second", 486).await;
    assert!(!listener.task.is_finished(), "the first call is still up");

    pbx.send(&pbx.request(Method::Bye, "first", 2, Some(&tag), ""))
        .await;
    let (result, steps) = finished(listener).await;
    result.unwrap();
    assert_eq!(reasons(&steps), [EndReason::RemoteBye]);
}

#[tokio::test]
async fn the_invite_arriving_again_after_the_answer_gets_the_200_not_a_second_call() {
    let pbx = pbx().await;
    let listener = listen(&pbx, Some(1)).await;
    let invite = pbx.request(Method::Invite, "c1", 1, None, OFFER);
    pbx.send(&invite).await;
    let ok = pbx.wait_for("c1", 200).await;
    let tag = to_tag(&ok);
    tokio::time::sleep(LATE).await;
    pbx.send(&pbx.request(Method::Ack, "c1", 1, Some(&tag), ""))
        .await;
    pbx.until_quiet("c1").await;
    let before = pbx.datagrams("c1").await.len();
    // The INVITE transaction ended with the 200, so this starts a new one.
    pbx.send(&invite).await;
    pbx.wait_for_more("c1", 200, before).await;
    pbx.until_quiet("c1").await;
    let again = pbx.datagrams("c1").await.split_off(before);
    assert_eq!(again, [100, 200]);

    pbx.send(&pbx.request(Method::Bye, "c1", 2, Some(&tag), ""))
        .await;
    let (result, steps) = finished(listener).await;
    result.unwrap();
    assert_eq!(reasons(&steps), [EndReason::RemoteBye]);
}

#[tokio::test]
async fn stopping_an_idle_listener_unregisters_it() {
    let pbx = pbx().await;
    let listener = listen(&pbx, None).await;
    listener.stop.notify_one();
    let (result, steps) = finished(listener).await;
    result.unwrap();
    assert_eq!(steps, []);
    let registers = pbx.requests_of(Method::Register).await;
    assert_eq!(registers.len(), 2);
    assert_eq!(registers[1].headers.get("Expires"), Some("0"));
}

#[tokio::test]
async fn stopping_during_a_call_hangs_up_first() {
    let pbx = pbx().await;
    let listener = listen(&pbx, None).await;
    pbx.send(&pbx.request(Method::Invite, "c1", 1, None, OFFER))
        .await;
    let ok = pbx.wait_for("c1", 200).await;
    pbx.send(&pbx.request(Method::Ack, "c1", 1, Some(&to_tag(&ok)), ""))
        .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    listener.stop.notify_one();
    let (result, steps) = finished(listener).await;
    result.unwrap();
    assert_eq!(reasons(&steps), [EndReason::LocalBye]);
    let byes = pbx.requests_of(Method::Bye).await;
    assert_eq!(byes.len(), 1);
    assert_eq!(byes[0].headers.get("CSeq"), Some("1 BYE"));
}

/// A phone of another test, whose proxy had this port, hangs up.
async fn a_stranger_hangs_up(to: SocketAddr) {
    let stranger = UdpSocket::bind(LOOPBACK).await.unwrap();
    let from = stranger.local_addr().unwrap();
    let bye = format!(
        "BYE sip:1001@{to} SIP/2.0\r\nVia: SIP/2.0/UDP {from};branch=z9hG4bKstranger\r\n\
         Max-Forwards: 70\r\nFrom: <sip:1002@{to}>;tag=stranger\r\nTo: <sip:1001@{to}>;tag=1\r\n\
         Call-ID: stranger\r\nCSeq: 2 BYE\r\nContent-Length: 0\r\n\r\n"
    );
    stranger.send_to(bye.as_bytes(), to).await.unwrap();
    // It has been read by then, as the client's own.
    tokio::time::sleep(Duration::from_millis(50)).await;
}

#[tokio::test]
async fn a_lost_registration_ends_the_call_of_a_scripted_listener_with_a_bye() {
    let pbx = pbx_leasing(Some(2)).await;
    let listener = listen_expecting(&pbx, None, 2).await;
    pbx.mute_register.store(true, Ordering::SeqCst);
    pbx.send(&pbx.request(Method::Invite, "c1", 1, None, OFFER))
        .await;
    let ok = pbx.wait_for("c1", 200).await;
    pbx.send(&pbx.request(Method::Ack, "c1", 1, Some(&to_tag(&ok)), ""))
        .await;
    // The refresh at 1.8 s goes unanswered: the registration is lost.
    let Listener {
        task, mut progress, ..
    } = listener;
    let result = tokio::time::timeout(Duration::from_secs(15), task)
        .await
        .expect("listen returns")
        .unwrap();
    assert!(
        matches!(result, Err(ListenError::RegistrationLost(_))),
        "{result:?}"
    );
    let steps: Vec<ListenProgress> = std::iter::from_fn(|| progress.try_recv().ok()).collect();
    a_stranger_hangs_up(pbx.addr).await;
    let byes = pbx.requests_of(Method::Bye).await;
    assert_eq!(byes.len(), 1, "a BYE for the call that was up: {byes:?}");
    assert_eq!(byes[0].headers.call_id(), Some("c1"));
    assert_eq!(reasons(&steps), [EndReason::LocalBye]);
}

#[tokio::test]
async fn a_bye_that_matches_the_early_dialog_of_a_call_that_rings_ends_it_with_200_and_487() {
    let pbx = pbx().await;
    let listener = listen_ringing(&pbx, Some(1), 300, Duration::from_secs(30)).await;
    pbx.send(&pbx.request(Method::Invite, "c1", 1, None, OFFER))
        .await;
    let tag = to_tag(&pbx.wait_for("c1", 180).await);
    pbx.send(&pbx.request(Method::Bye, "c1", 2, Some(&tag), ""))
        .await;
    // The BYE's 200, and the INVITE's 487 (not a 481 and a call that goes on ringing).
    pbx.wait_for("c1", 487).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let statuses = pbx.statuses("c1").await;
    assert_eq!(statuses, [100, 180, 200, 487], "{statuses:?}");
    let all = pbx.responses.lock().await;
    let of_bye = all
        .iter()
        .find(|(_, r)| r.headers.get("CSeq") == Some("2 BYE"));
    assert_eq!(of_bye.map(|(_, r)| r.status), Some(200));
    drop(all);
    let (result, steps) = finished(listener).await;
    result.expect("listen ends after its one call");
    assert!(
        matches!(
            steps.as_slice(),
            [
                ListenProgress::Incoming { .. },
                ListenProgress::Cancelled { .. }
            ]
        ),
        "{steps:?}"
    );
}

#[tokio::test]
async fn an_idle_listener_answers_a_request_for_a_dialog_it_has_not_with_481() {
    let pbx = pbx().await;
    let _listener = listen(&pbx, None).await;
    // A re-INVITE and a BYE for a call that is over (or never was) here.
    pbx.send(&pbx.request(Method::Invite, "dead", 3, Some("gone"), OFFER))
        .await;
    pbx.send(&pbx.request(Method::Bye, "dead2", 4, Some("gone"), ""))
        .await;
    pbx.wait_for("dead", 481).await;
    pbx.wait_for("dead2", 481).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    // Without an ACK for a final response to the INVITE it is sent again: only its status counts.
    for call in ["dead", "dead2"] {
        let finals: Vec<u16> = pbx
            .statuses(call)
            .await
            .into_iter()
            .filter(|s| *s >= 200)
            .collect();
        assert!(
            !finals.is_empty() && finals.iter().all(|s| *s == 481),
            "{call}: {finals:?}"
        );
    }
}
