//! CANCEL over loopback, over UDP and over TCP: a caller that cancels, and a listener that is
//! cancelled, each against a scripted far end on real sockets.
//!
//! The waits (`cancel_after`, the answer limit, the ringing period) are injected short
//! durations, and no test asserts an upper bound on time except to fail a hang.

use bytes::Bytes;
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UdpSocket, tcp::OwnedWriteHalf},
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use wisesip_core::{
    Account, CallError, CallOptions, CallProgress, Client, Driver, ListenError, ListenOptions,
    ListenProgress, TcpTransport, Transport, UdpTransport,
};
use wisesip_sip::{
    Headers, Method, Request, Response, SipMessage, Uri, framing::StreamFramer, parse,
    timers::Timers,
};

const LOOPBACK: &str = "127.0.0.1:0";
const ANSWER: &str = "v=0\r\no=- 9 9 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 30000 RTP/AVP 0\r\n";

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Wire {
    Udp,
    Tcp,
}

/// What the scripted far end does with an INVITE.
#[derive(Clone, Copy, PartialEq)]
enum Script {
    /// 100 and 180, then nothing. A CANCEL gets 200, and the INVITE 487.
    RingUntilCancelled,
    /// 100 and 180, then nothing. A CANCEL gets 200, and right after it the INVITE gets a 200
    /// (the answer crossed the CANCEL).
    AnswerWhenCancelled,
    /// As `AnswerWhenCancelled`, and the 200 comes again after the BYE (our ACK was lost).
    AnswerWhenCancelledTwice,
    /// No response to the INVITE until the test calls `Far::ring`. A CANCEL gets 200 and the
    /// INVITE 487.
    Told,
    /// 401 to the first INVITE, then as `RingUntilCancelled`.
    ChallengeThenRing,
    /// As `ChallengeThenRing`, but the 401 is late: it comes only when the INVITE is sent again.
    ChallengeLate,
    /// Nothing at all: the test sends what it wants.
    Silent,
}

/// What the far end saw and said, in order.
#[derive(Clone, Debug)]
enum Event {
    In(SipMessage),
    Out(Response),
}

/// Where the far end writes.
#[derive(Clone)]
enum Sink {
    Udp(Arc<UdpSocket>, Arc<Mutex<Option<SocketAddr>>>),
    Tcp(Arc<Mutex<Option<OwnedWriteHalf>>>),
}

impl Sink {
    async fn send(&self, bytes: &[u8]) {
        match self {
            Sink::Udp(sock, party) => {
                let to = party.lock().await.expect("somebody registered");
                sock.send_to(bytes, to).await.unwrap();
            }
            Sink::Tcp(write) => {
                let mut write = write.lock().await;
                write
                    .as_mut()
                    .expect("somebody connected")
                    .write_all(bytes)
                    .await
                    .unwrap();
            }
        }
    }
}

/// The far end: registrar, proxy and callee (or caller) in one.
struct Far {
    addr: SocketAddr,
    events: Arc<Mutex<Vec<Event>>>,
    sink: Sink,
    invite: Arc<Mutex<Option<Request>>>,
}

/// What the far end does with one message; it keeps the last INVITE for the script's sake.
struct Handler {
    script: Script,
    events: Arc<Mutex<Vec<Event>>>,
    sink: Sink,
    invite: Arc<Mutex<Option<Request>>>,
    /// The branch of the first INVITE.
    first: Option<String>,
    /// The method and the branch of every request so far. Over UDP one more with both is a repeat,
    /// because an answer was late, and gets the same answer.
    seen: Vec<(Method, String)>,
    answered: Option<Response>,
    contact: String,
}

impl Handler {
    async fn say(&self, response: Response) {
        self.events.lock().await.push(Event::Out(response.clone()));
        self.sink
            .send(&SipMessage::Response(response).to_bytes())
            .await;
    }

    fn answer(&self, request: &Request) -> Response {
        let mut ok = Response::for_request(request, 200, "OK");
        let mut headers = Headers::new();
        for (name, value) in ok.headers.iter() {
            if !name.eq_ignore_ascii_case("Content-Length") {
                headers.push(name, value);
            }
        }
        headers.push("Contact", self.contact.clone());
        headers.push("Content-Type", "application/sdp");
        headers.push("Content-Length", ANSWER.len().to_string());
        ok.headers = headers;
        ok.body = Bytes::from_static(ANSWER.as_bytes());
        ok
    }

    async fn on_message(&mut self, message: SipMessage) {
        self.events.lock().await.push(Event::In(message.clone()));
        let SipMessage::Request(req) = message else {
            return;
        };
        let id = (req.method.clone(), branch(&req));
        let is_repeat = self.seen.contains(&id);
        self.seen.push(id);
        match req.method {
            Method::Register => {
                let mut ok = Response::for_request(&req, 200, "OK");
                let asked = req.headers.get("Expires").unwrap_or("300");
                ok.headers.push("Expires", asked.min("300"));
                self.say(ok).await;
            }
            Method::Invite if self.script != Script::Silent => {
                *self.invite.lock().await = Some(req.clone());
                let is_first = *self.first.get_or_insert_with(|| branch(&req)) == branch(&req);
                match self.script {
                    Script::Told => {}
                    Script::ChallengeLate if is_first && !is_repeat => {}
                    Script::ChallengeThenRing | Script::ChallengeLate if is_first => {
                        let mut r = Response::for_request(&req, 401, "Unauthorized");
                        r.headers.push(
                            "WWW-Authenticate",
                            r#"Digest realm="test", nonce="abc", algorithm=MD5, qop="auth""#,
                        );
                        self.say(r).await;
                    }
                    _ => {
                        for (status, reason) in [(100, "Trying"), (180, "Ringing")] {
                            self.say(Response::for_request(&req, status, reason)).await;
                        }
                    }
                }
            }
            Method::Cancel if self.script != Script::Silent => {
                self.say(Response::for_request(&req, 200, "OK")).await;
                if is_repeat {
                    return;
                }
                let invite = self
                    .invite
                    .lock()
                    .await
                    .clone()
                    .expect("an INVITE before its CANCEL");
                match self.script {
                    Script::AnswerWhenCancelled | Script::AnswerWhenCancelledTwice => {
                        let ok = self.answer(&invite);
                        self.answered = Some(ok.clone());
                        self.say(ok).await;
                    }
                    _ => {
                        self.say(Response::for_request(&invite, 487, "Request Terminated"))
                            .await;
                    }
                }
            }
            Method::Bye => {
                self.say(Response::for_request(&req, 200, "OK")).await;
                if self.script == Script::AnswerWhenCancelledTwice
                    && !is_repeat
                    && let Some(ok) = self.answered.clone()
                {
                    self.say(ok).await;
                }
            }
            _ => {}
        }
    }
}

async fn far(wire: Wire, script: Script) -> Far {
    let events = Arc::new(Mutex::new(Vec::new()));
    let invite = Arc::new(Mutex::new(None));
    match wire {
        Wire::Udp => {
            let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
            let addr = sock.local_addr().unwrap();
            let party = Arc::new(Mutex::new(None));
            let sink = Sink::Udp(sock.clone(), party.clone());
            let mut handler = Handler {
                script,
                events: events.clone(),
                sink: sink.clone(),
                invite: invite.clone(),
                first: None,
                seen: Vec::new(),
                answered: None,
                contact: format!("<sip:peer@{addr}>"),
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65535];
                loop {
                    let (n, from) = sock.recv_from(&mut buf).await.unwrap();
                    let Ok(message) = parse(&buf[..n]) else {
                        continue;
                    };
                    if matches!(&message, SipMessage::Request(r) if r.method == Method::Register) {
                        *party.lock().await = Some(from);
                    }
                    handler.on_message(message).await;
                }
            });
            Far {
                addr,
                events,
                sink,
                invite,
            }
        }
        Wire::Tcp => {
            let listener = TcpListener::bind(LOOPBACK).await.unwrap();
            let addr = listener.local_addr().unwrap();
            let write = Arc::new(Mutex::new(None));
            let sink = Sink::Tcp(write.clone());
            let mut handler = Handler {
                script,
                events: events.clone(),
                sink: sink.clone(),
                invite: invite.clone(),
                first: None,
                seen: Vec::new(),
                answered: None,
                contact: format!("<sip:peer@{addr};transport=tcp>"),
            };
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let (mut read, w) = stream.into_split();
                *write.lock().await = Some(w);
                let mut framer = StreamFramer::new(1 << 20);
                let mut buf = [0u8; 4096];
                loop {
                    while let Some(message) = framer.next_message() {
                        if let Ok(message) = message
                            .map_err(|_| ())
                            .and_then(|m| parse(&m).map_err(|_| ()))
                        {
                            handler.on_message(message).await;
                        }
                    }
                    let n = read.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    framer.push(&buf[..n]);
                }
            });
            Far {
                addr,
                events,
                sink,
                invite,
            }
        }
    }
}

impl Far {
    async fn send(&self, bytes: &[u8]) {
        self.sink.send(bytes).await;
    }

    /// Send 100 and 180 for the INVITE received last.
    async fn ring(&self) {
        let invite = self.invite.lock().await.clone().expect("an INVITE");
        for (status, reason) in [(100, "Trying"), (180, "Ringing")] {
            let r = Response::for_request(&invite, status, reason);
            self.events.lock().await.push(Event::Out(r.clone()));
            self.sink.send(&SipMessage::Response(r).to_bytes()).await;
        }
    }

    /// The requests of `method` received so far, in order.
    async fn requests(&self, method: Method) -> Vec<Request> {
        self.events
            .lock()
            .await
            .iter()
            .filter_map(|e| match e {
                Event::In(SipMessage::Request(r)) if r.method == method => Some(r.clone()),
                _ => None,
            })
            .collect()
    }

    /// Wait (up to 5 s) until `method` has been received `count` times; returns them.
    async fn wait_for(&self, method: Method, count: usize) -> Vec<Request> {
        for _ in 0..1000 {
            let got = self.requests(method.clone()).await;
            if got.len() >= count {
                return got;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("fewer than {count} {method} within 5 s");
    }

    /// What was received and sent, as short labels, in order: `INVITE`, `180`, `ACK`...
    async fn trace(&self) -> Vec<String> {
        self.events
            .lock()
            .await
            .iter()
            .map(|e| match e {
                Event::In(SipMessage::Request(r)) => r.method.to_string(),
                Event::In(SipMessage::Response(r)) => format!("<{}", r.status),
                Event::Out(r) => format!("{} {}", r.status, r.headers.cseq().unwrap().method),
            })
            .collect()
    }
}

async fn client(wire: Wire, far: &Far) -> Client {
    match wire {
        Wire::Udp => {
            let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
            Client::new(Driver::start_with_timers(t, fast_timers()))
        }
        Wire::Tcp => {
            let t = TcpTransport::connect(far.addr).await.unwrap();
            Client::new(Driver::start_tcp_with_timers(t, fast_timers()))
        }
    }
}

fn account(wire: Wire, far: &Far) -> Account {
    Account {
        outbound_proxy: None,
        user: "1001".into(),
        password: "secret".into(),
        domain: "127.0.0.1".into(),
        port: far.addr.port(),
        transport: match wire {
            Wire::Udp => Transport::Udp,
            Wire::Tcp => Transport::Tcp,
        },
    }
}

fn options(cancel_after: Option<Duration>, answer_timeout: Duration) -> CallOptions {
    CallOptions {
        target: "1003".into(),
        duration: Duration::from_secs(30),
        audio_source: wisesip_core::AudioSourceSpec::Null,
        audio_sink: wisesip_core::AudioSinkSpec::Null,
        media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: None,
        hold_for: Duration::from_secs(3),
        session_expires: None,
        cancel_after,
        answer_timeout,
    }
}

fn branch(r: &Request) -> String {
    r.headers.via().unwrap()[0].branch().unwrap().to_string()
}

/// Over UDP a request is sent again, on its own branch, until an answer is there. Over TCP never.
fn without_repeats(wire: Wire, mut requests: Vec<Request>) -> Vec<Request> {
    if wire == Wire::Udp {
        requests.dedup_by_key(|request| branch(request));
    }
    requests
}

/// Run a call against `far` until it returns (5 s at most), with its progress.
async fn call(
    wire: Wire,
    far: &Far,
    options: CallOptions,
) -> (Result<(), CallError>, Vec<CallProgress>) {
    let client = client(wire, far).await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        client.call(account(wire, far), options, tx),
    )
    .await
    .expect("the call returns");
    let steps = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    (result.map(|_| ()), steps)
}

async fn a_caller_that_cancels_after_the_180_sends_its_cancel_on_the_invites_branch(wire: Wire) {
    let far = far(wire, Script::RingUntilCancelled).await;
    let started = Instant::now();
    let (result, steps) = call(
        wire,
        &far,
        options(Some(Duration::from_millis(100)), Duration::from_secs(60)),
    )
    .await;
    assert!(matches!(result, Err(CallError::Cancelled)), "{result:?}");
    assert!(steps.contains(&CallProgress::Ringing), "{steps:?}");

    let invite = far.wait_for(Method::Invite, 1).await.remove(0);
    let cancels = without_repeats(wire, far.wait_for(Method::Cancel, 1).await);
    assert_eq!(cancels.len(), 1);
    let cancel = &cancels[0];
    assert_eq!(branch(cancel), branch(&invite));
    assert_eq!(cancel.headers.get("CSeq"), Some("1 CANCEL"));
    assert_eq!(cancel.uri, invite.uri);
    assert_eq!(cancel.headers.call_id(), invite.headers.call_id());

    // After the 180, and after the wait; and the 487 is acknowledged on the INVITE's branch.
    let acks = far.wait_for(Method::Ack, 1).await;
    assert_eq!(branch(&acks[0]), branch(&invite));
    assert_eq!(acks[0].headers.get("CSeq"), Some("1 ACK"));
    let trace = far.trace().await;
    let position = |label: &str| trace.iter().position(|l| l == label).unwrap();
    assert!(position("180 INVITE") < position("CANCEL"), "{trace:?}");
    assert!(position("487 INVITE") < position("ACK"), "{trace:?}");
    assert!(started.elapsed() >= Duration::from_millis(100));
    // Nobody hangs up a call that never existed.
    assert!(far.requests(Method::Bye).await.is_empty());
}

#[tokio::test]
async fn a_caller_that_cancels_after_the_180_sends_its_cancel_on_the_invites_branch_over_udp() {
    a_caller_that_cancels_after_the_180_sends_its_cancel_on_the_invites_branch(Wire::Udp).await;
}

#[tokio::test]
async fn a_caller_that_cancels_after_the_180_sends_its_cancel_on_the_invites_branch_over_tcp() {
    a_caller_that_cancels_after_the_180_sends_its_cancel_on_the_invites_branch(Wire::Tcp).await;
}

/// A call that the far end answers just as our CANCEL crosses it.
async fn a_200_that_crosses_the_cancel_is_acknowledged_and_hung_up(wire: Wire) {
    let far = far(wire, Script::AnswerWhenCancelled).await;
    let (result, _) = call(
        wire,
        &far,
        options(Some(Duration::from_millis(50)), Duration::from_secs(60)),
    )
    .await;
    // To the user the call was cancelled, though the far end had answered it.
    assert!(matches!(result, Err(CallError::Cancelled)), "{result:?}");

    let invite = far.wait_for(Method::Invite, 1).await.remove(0);
    let acks = far.wait_for(Method::Ack, 1).await;
    // The ACK of a 2xx is its own request, not part of the INVITE transaction.
    assert_ne!(branch(&acks[0]), branch(&invite));
    assert_eq!(acks[0].headers.get("CSeq"), Some("1 ACK"));
    assert!(acks[0].headers.to().unwrap().tag().is_some());
    let byes = far.wait_for(Method::Bye, 1).await;
    assert_eq!(byes[0].headers.get("CSeq"), Some("2 BYE"));
    let trace = far.trace().await;
    let position = |label: &str| trace.iter().position(|l| l == label).unwrap();
    assert!(position("200 INVITE") < position("ACK"), "{trace:?}");
    assert!(position("ACK") < position("BYE"), "{trace:?}");
}

#[tokio::test]
async fn a_200_that_crosses_the_cancel_is_acknowledged_and_hung_up_over_udp() {
    a_200_that_crosses_the_cancel_is_acknowledged_and_hung_up(Wire::Udp).await;
}

#[tokio::test]
async fn a_200_that_crosses_the_cancel_is_acknowledged_and_hung_up_over_tcp() {
    a_200_that_crosses_the_cancel_is_acknowledged_and_hung_up(Wire::Tcp).await;
}

#[tokio::test]
async fn a_200_repeated_after_the_hang_up_gets_the_ack_again() {
    let far = far(Wire::Udp, Script::AnswerWhenCancelledTwice).await;
    let (result, _) = call(
        Wire::Udp,
        &far,
        options(Some(Duration::from_millis(50)), Duration::from_secs(60)),
    )
    .await;
    assert!(matches!(result, Err(CallError::Cancelled)), "{result:?}");
    // The call has returned, yet the repeat after the BYE is still acknowledged.
    let acks = far.wait_for(Method::Ack, 2).await;
    assert_eq!(acks.len(), 2);
    assert_eq!(acks[1].headers.get("CSeq"), Some("1 ACK"));
}

async fn a_caller_whose_answer_limit_runs_out_sends_a_cancel_and_reports_a_timeout(wire: Wire) {
    let far = far(wire, Script::RingUntilCancelled).await;
    let (result, _) = call(wire, &far, options(None, Duration::from_millis(300))).await;
    // Nobody asked for this cancel: it is a timeout, not a cancelled call.
    assert!(matches!(result, Err(CallError::Timeout)), "{result:?}");
    let invite = far.wait_for(Method::Invite, 1).await.remove(0);
    let cancels = far.wait_for(Method::Cancel, 1).await;
    assert_eq!(branch(&cancels[0]), branch(&invite));
    // The call returned only when the far end had ended the INVITE.
    let trace = far.trace().await;
    assert!(trace.contains(&"487 INVITE".to_string()), "{trace:?}");
}

#[tokio::test]
async fn a_caller_whose_answer_limit_runs_out_sends_a_cancel_and_reports_a_timeout_over_udp() {
    a_caller_whose_answer_limit_runs_out_sends_a_cancel_and_reports_a_timeout(Wire::Udp).await;
}

#[tokio::test]
async fn a_caller_whose_answer_limit_runs_out_sends_a_cancel_and_reports_a_timeout_over_tcp() {
    a_caller_whose_answer_limit_runs_out_sends_a_cancel_and_reports_a_timeout(Wire::Tcp).await;
}

#[tokio::test]
async fn a_cancel_waits_for_a_provisional_response_and_counts_cancel_after_from_it() {
    let far = far(Wire::Udp, Script::Told).await;
    let client = client(Wire::Udp, &far).await;
    let account = account(Wire::Udp, &far);
    let (tx, _rx) = mpsc::unbounded_channel();
    let call = tokio::spawn(async move {
        client
            .call(
                account,
                options(Some(Duration::from_millis(50)), Duration::from_secs(60)),
                tx,
            )
            .await
            .map(|_| ())
    });
    far.wait_for(Method::Invite, 1).await;
    // Far longer than cancel_after, and no CANCEL: no response has come.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(far.requests(Method::Cancel).await.is_empty());
    assert!(!call.is_finished());

    far.ring().await;
    let result = tokio::time::timeout(Duration::from_secs(5), call)
        .await
        .expect("the call returns")
        .unwrap();
    assert!(matches!(result, Err(CallError::Cancelled)), "{result:?}");
    let trace = far.trace().await;
    let position = |label: &str| trace.iter().position(|l| l == label).unwrap();
    assert!(position("180 INVITE") < position("CANCEL"), "{trace:?}");
}

#[tokio::test]
async fn an_invite_sent_again_with_credentials_is_cancelled_by_its_second_branch() {
    for script in [Script::ChallengeThenRing, Script::ChallengeLate] {
        let far = far(Wire::Udp, script).await;
        let (result, _) = call(
            Wire::Udp,
            &far,
            options(Some(Duration::from_millis(50)), Duration::from_secs(60)),
        )
        .await;
        assert!(matches!(result, Err(CallError::Cancelled)), "{result:?}");
        let invites = without_repeats(Wire::Udp, far.wait_for(Method::Invite, 2).await);
        let cancels = far.wait_for(Method::Cancel, 1).await;
        let [without, with] = &invites[..] else {
            panic!("{:?}", far.trace().await);
        };
        assert!(without.headers.get("Authorization").is_none());
        assert!(with.headers.get("Authorization").is_some());
        assert_eq!(branch(&cancels[0]), branch(with));
        assert_eq!(cancels[0].headers.get("CSeq"), Some("2 CANCEL"));
    }
}

#[tokio::test]
async fn an_answer_limit_that_runs_out_before_any_response_holds_the_cancel_for_the_first_one() {
    let far = far(Wire::Udp, Script::Told).await;
    let client = client(Wire::Udp, &far).await;
    let account = account(Wire::Udp, &far);
    let (tx, _rx) = mpsc::unbounded_channel();
    let call = tokio::spawn(async move {
        client
            .call(account, options(None, Duration::from_millis(100)), tx)
            .await
            .map(|_| ())
    });
    far.wait_for(Method::Invite, 1).await;
    // Well past the limit, and still no CANCEL: nothing has been heard from the far end.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(far.requests(Method::Cancel).await.is_empty());
    assert!(!call.is_finished());

    far.ring().await;
    let result = tokio::time::timeout(Duration::from_secs(5), call)
        .await
        .expect("the call returns")
        .unwrap();
    assert!(matches!(result, Err(CallError::Timeout)), "{result:?}");
    let trace = far.trace().await;
    let position = |label: &str| trace.iter().position(|l| l == label).unwrap();
    assert!(position("180 INVITE") < position("CANCEL"), "{trace:?}");
}

// ---- the listener ---------------------------------------------------------------------------

const OFFER: &str = "v=0\r\no=- 5 5 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 30000 RTP/AVP 0 8\r\n";
/// The ringing period of a listener that is meant to be cancelled before it ends.
const RING: Duration = Duration::from_millis(600);

impl Far {
    /// A request of the far end acting as a caller: `method` of `call`, on the Via branch
    /// `branch` (a CANCEL names its INVITE's), numbered `cseq`.
    fn request(
        &self,
        wire: Wire,
        method: Method,
        call: &str,
        branch: &str,
        cseq: u32,
        to_tag: Option<&str>,
    ) -> Vec<u8> {
        let mut h = Headers::new();
        let proto = if wire == Wire::Tcp { "TCP" } else { "UDP" };
        h.push(
            "Via",
            format!("SIP/2.0/{proto} {};branch=z9hG4bK{branch}", self.addr),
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

    /// Wait (up to 5 s) for the response with `status` to the `method` of `call`.
    async fn response(&self, call: &str, status: u16, method: Method) -> Response {
        for _ in 0..1000 {
            let found = self.events.lock().await.iter().find_map(|e| match e {
                Event::In(SipMessage::Response(r))
                    if r.status == status
                        && r.headers.call_id() == Some(call)
                        && r.headers.cseq().is_ok_and(|c| c.method == method) =>
                {
                    Some(r.clone())
                }
                _ => None,
            });
            if let Some(found) = found {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no {status} to the {method} of {call} within 5 s");
    }

    /// The statuses the far end has received for the `method` of `call`, in order. Over UDP a final
    /// one is sent again until the ACK is there; that counts once.
    async fn statuses(&self, wire: Wire, call: &str, method: Method) -> Vec<u16> {
        let mut statuses: Vec<u16> = self
            .events
            .lock()
            .await
            .iter()
            .filter_map(|e| match e {
                Event::In(SipMessage::Response(r))
                    if r.headers.call_id() == Some(call)
                        && r.headers.cseq().is_ok_and(|c| c.method == method) =>
                {
                    Some(r.status)
                }
                _ => None,
            })
            .collect();
        statuses.dedup_by(|a, b| wire == Wire::Udp && *a >= 200 && a == b);
        statuses
    }
}

struct Listener {
    task: JoinHandle<Result<(), ListenError>>,
    progress: mpsc::UnboundedReceiver<ListenProgress>,
}

fn answering(answer_after: Duration, max_calls: u32) -> ListenOptions {
    ListenOptions {
        auto_answer: true,
        answer_after,
        reject: None,
        reject_after: Duration::ZERO,
        max_calls: Some(max_calls),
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

/// Start `Client::listen` as 1003 and wait until it reports `Listening`.
async fn listen(wire: Wire, far: &Far, options: ListenOptions) -> Listener {
    let client = client(wire, far).await;
    let account = Account {
        outbound_proxy: None,
        user: "1003".into(),
        ..account(wire, far)
    };
    let (tx, mut progress) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        client
            .listen(account, options, std::future::pending(), tx)
            .await
    });
    assert_eq!(
        progress.recv().await,
        Some(ListenProgress::Registered { expires: 300 })
    );
    assert_eq!(progress.recv().await, Some(ListenProgress::Listening));
    Listener { task, progress }
}

/// Wait for `listen` to return (5 s at most) and collect what it reported.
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

fn tag_of(r: &Response) -> Option<String> {
    r.headers.to().unwrap().tag().map(str::to_string)
}

async fn a_listener_cancelled_while_it_rings_ends_the_call_and_takes_the_next_one(wire: Wire) {
    let far = far(wire, Script::Silent).await;
    let listener = listen(wire, &far, answering(RING, 2)).await;

    far.send(&far.request(wire, Method::Invite, "c1", "inv1", 1, None))
        .await;
    let ringing = far.response("c1", 180, Method::Invite).await;
    far.send(&far.request(wire, Method::Cancel, "c1", "inv1", 1, None))
        .await;
    let ok = far.response("c1", 200, Method::Cancel).await;
    let terminated = far.response("c1", 487, Method::Invite).await;
    // The 487 closes the INVITE with the tag its 180 had; the CANCEL's 200 is its own.
    assert_eq!(tag_of(&terminated), tag_of(&ringing));
    assert!(tag_of(&terminated).is_some());
    assert_eq!(ok.headers.get("CSeq"), Some("1 CANCEL"));
    far.send(&far.request(
        wire,
        Method::Ack,
        "c1",
        "inv1",
        1,
        tag_of(&terminated).as_deref(),
    ))
    .await;

    // Well past the ringing period: the cancelled INVITE is not answered after all.
    tokio::time::sleep(RING + Duration::from_millis(300)).await;
    assert_eq!(
        far.statuses(wire, "c1", Method::Invite).await,
        [100, 180, 487]
    );

    // The listener goes on: the next call rings, is answered, and ends with the caller's BYE.
    far.send(&far.request(wire, Method::Invite, "c2", "inv2", 1, None))
        .await;
    let answered = far.response("c2", 200, Method::Invite).await;
    let tag = tag_of(&answered).expect("a To tag on the 200");
    far.send(&far.request(wire, Method::Ack, "c2", "ack2", 1, Some(&tag)))
        .await;
    far.send(&far.request(wire, Method::Bye, "c2", "bye2", 2, Some(&tag)))
        .await;
    let (result, steps) = finished(listener).await;
    result.expect("listen ends after its two calls");
    assert!(
        matches!(
            steps.as_slice(),
            [
                ListenProgress::Incoming { .. },
                ListenProgress::Cancelled { from },
                ListenProgress::Incoming { .. },
                ListenProgress::Answered { .. },
                ListenProgress::Ended(_)
            ] if from == "sip:1001@127.0.0.1"
        ),
        "{steps:?}"
    );
}

#[tokio::test]
async fn a_listener_cancelled_while_it_rings_ends_the_call_and_takes_the_next_one_over_udp() {
    a_listener_cancelled_while_it_rings_ends_the_call_and_takes_the_next_one(Wire::Udp).await;
}

#[tokio::test]
async fn a_listener_cancelled_while_it_rings_ends_the_call_and_takes_the_next_one_over_tcp() {
    a_listener_cancelled_while_it_rings_ends_the_call_and_takes_the_next_one(Wire::Tcp).await;
}

async fn a_cancel_for_an_invite_that_was_answered_gets_200_and_the_call_goes_on(wire: Wire) {
    let far = far(wire, Script::Silent).await;
    let listener = listen(wire, &far, answering(Duration::ZERO, 1)).await;

    far.send(&far.request(wire, Method::Invite, "c1", "inv1", 1, None))
        .await;
    let answered = far.response("c1", 200, Method::Invite).await;
    let tag = tag_of(&answered).expect("a To tag on the 200");
    far.send(&far.request(wire, Method::Ack, "c1", "ack1", 1, Some(&tag)))
        .await;

    // Too late: the CANCEL gets its 200 and nothing else happens.
    far.send(&far.request(wire, Method::Cancel, "c1", "inv1", 1, None))
        .await;
    far.response("c1", 200, Method::Cancel).await;
    // One that names no INVITE of this call is refused as before.
    far.send(&far.request(wire, Method::Cancel, "c1", "other", 1, None))
        .await;
    far.response("c1", 481, Method::Cancel).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        far.statuses(wire, "c1", Method::Invite).await,
        [100, 180, 200]
    );
    assert!(!listener.task.is_finished());

    far.send(&far.request(wire, Method::Bye, "c1", "bye1", 2, Some(&tag)))
        .await;
    let (result, steps) = finished(listener).await;
    result.expect("listen ends after its one call");
    assert!(
        matches!(
            steps.as_slice(),
            [
                ListenProgress::Incoming { .. },
                ListenProgress::Answered { .. },
                ListenProgress::Ended(report)
            ] if report.reason == wisesip_core::EndReason::RemoteBye
        ),
        "{steps:?}"
    );
}

#[tokio::test]
async fn a_cancel_for_an_invite_that_was_answered_gets_200_and_the_call_goes_on_over_udp() {
    a_cancel_for_an_invite_that_was_answered_gets_200_and_the_call_goes_on(Wire::Udp).await;
}

#[tokio::test]
async fn a_cancel_for_an_invite_that_was_answered_gets_200_and_the_call_goes_on_over_tcp() {
    a_cancel_for_an_invite_that_was_answered_gets_200_and_the_call_goes_on(Wire::Tcp).await;
}

#[tokio::test]
async fn a_cancel_that_matches_no_ringing_invite_gets_481_and_the_ringing_goes_on() {
    let far = far(Wire::Udp, Script::Silent).await;
    let listener = listen(Wire::Udp, &far, answering(Duration::from_millis(300), 1)).await;

    // No call at all.
    far.send(&far.request(Wire::Udp, Method::Cancel, "nobody", "inv0", 1, None))
        .await;
    far.response("nobody", 481, Method::Cancel).await;

    far.send(&far.request(Wire::Udp, Method::Invite, "c1", "inv1", 1, None))
        .await;
    far.response("c1", 180, Method::Invite).await;
    // Another branch, then another Call-ID: neither is for this INVITE.
    far.send(&far.request(Wire::Udp, Method::Cancel, "c1", "other", 1, None))
        .await;
    far.response("c1", 481, Method::Cancel).await;
    far.send(&far.request(Wire::Udp, Method::Cancel, "c2", "inv1", 1, None))
        .await;
    far.response("c2", 481, Method::Cancel).await;

    // The INVITE was not cancelled: it is answered when the ringing period ends.
    let answered = far.response("c1", 200, Method::Invite).await;
    let tag = tag_of(&answered).expect("a To tag on the 200");
    far.send(&far.request(Wire::Udp, Method::Ack, "c1", "ack1", 1, Some(&tag)))
        .await;
    far.send(&far.request(Wire::Udp, Method::Bye, "c1", "bye1", 2, Some(&tag)))
        .await;
    let (result, steps) = finished(listener).await;
    result.expect("listen ends after its one call");
    assert!(
        !steps
            .iter()
            .any(|s| matches!(s, ListenProgress::Cancelled { .. })),
        "{steps:?}"
    );
}
