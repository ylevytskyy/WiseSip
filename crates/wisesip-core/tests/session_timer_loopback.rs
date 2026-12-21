//! Session timers (RFC 4028) in calls, over real loopback sockets: two real clients through a
//! small proxy, and scripted far ends that refresh, go silent or refuse a refresh. The interval
//! is a couple of seconds, set through the library; the CLI's floor of 90 does not apply here.

use bytes::Bytes;
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    net::UdpSocket,
    sync::{Mutex, Notify, mpsc},
    task::JoinHandle,
};
use wisesip_core::{
    Account, AudioSinkSpec, AudioSourceSpec, CallError, CallOptions, CallProgress, CallReport,
    Client, Driver, EndReason, ListenOptions, ListenProgress, RefreshBy, SessionTimerConfig,
    Transport, UdpTransport,
};
use wisesip_sip::{Headers, Method, Request, Response, SipMessage, Uri, parse, timers::Timers};

const LOOPBACK: &str = "127.0.0.1:0";

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

/// A session timer of `seconds`, with the smallest `Min-SE` a test can name.
fn timer(seconds: u32) -> Option<SessionTimerConfig> {
    Some(SessionTimerConfig {
        interval: seconds,
        min_se: 1,
    })
}

/// A registrar that is also a proxy for two parties: it answers REGISTER itself and hands every
/// other message to the registered party that did not send it.
struct Proxy {
    addr: SocketAddr,
}

async fn proxy() -> Proxy {
    let sock = UdpSocket::bind(LOOPBACK).await.unwrap();
    let addr = sock.local_addr().unwrap();
    tokio::spawn(async move {
        let mut parties: Vec<SocketAddr> = Vec::new();
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.unwrap();
            let Ok(message) = parse(&buf[..n]) else {
                continue;
            };
            match message {
                SipMessage::Request(req) if req.method == Method::Register => {
                    if !parties.contains(&from) {
                        parties.push(from);
                    }
                    let mut ok = Response::for_request(&req, 200, "OK");
                    let asked = req.headers.get("Expires").unwrap_or("300");
                    ok.headers.push("Expires", asked.min("300"));
                    sock.send_to(&SipMessage::Response(ok).to_bytes(), from)
                        .await
                        .unwrap();
                }
                _ => {
                    if let Some(to) = parties.iter().find(|p| **p != from) {
                        sock.send_to(&buf[..n], to).await.unwrap();
                    }
                }
            }
        }
    });
    Proxy { addr }
}

fn account(user: &str, proxy: &Proxy) -> Account {
    Account {
        outbound_proxy: None,
        user: user.into(),
        password: "secret".into(),
        domain: "127.0.0.1".into(),
        port: proxy.addr.port(),
        transport: Transport::Udp,
    }
}

async fn client() -> Client {
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    Client::new(Driver::start_with_timers(t, fast_timers()))
}

fn call_options(lasts: Duration, session_expires: Option<SessionTimerConfig>) -> CallOptions {
    CallOptions {
        target: "1003".into(),
        duration: lasts,
        audio_source: AudioSourceSpec::Tone(440),
        audio_sink: AudioSinkSpec::Null,
        media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: None,
        hold_for: Duration::from_secs(3),
        cancel_after: None,
        answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
        session_expires,
    }
}

fn listen_options(session_expires: Option<SessionTimerConfig>) -> ListenOptions {
    ListenOptions {
        auto_answer: true,
        answer_after: Duration::ZERO,
        reject: None,
        reject_after: Duration::ZERO,
        max_calls: Some(1),
        audio_source: AudioSourceSpec::Tone(880),
        audio_sink: AudioSinkSpec::Null,
        media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: None,
        hold_for: Duration::from_secs(3),
        session_expires,
    }
}

/// Both reports of one call from 1001 to 1003 through a proxy.
struct Finished {
    caller: CallReport,
    listener: CallReport,
}

async fn call_between(
    lasts: Duration,
    caller_timer: Option<SessionTimerConfig>,
    listener_timer: Option<SessionTimerConfig>,
) -> Finished {
    let proxy = proxy().await;
    let (progress, mut steps) = mpsc::unbounded_channel();
    let listening = client().await;
    let stop = Arc::new(Notify::new());
    let stopped = stop.clone();
    let listener_account = account("1003", &proxy);
    let listen_task = tokio::spawn(async move {
        listening
            .listen(
                listener_account,
                listen_options(listener_timer),
                async move { stopped.notified().await },
                progress,
            )
            .await
    });
    assert!(matches!(
        steps.recv().await,
        Some(ListenProgress::Registered { .. })
    ));
    assert_eq!(steps.recv().await, Some(ListenProgress::Listening));
    let (call_progress, _ignored) = mpsc::unbounded_channel();
    let caller = client()
        .await
        .call(
            account("1001", &proxy),
            call_options(lasts, caller_timer),
            call_progress,
        )
        .await
        .expect("the call succeeds");
    tokio::time::timeout(Duration::from_secs(10), listen_task)
        .await
        .expect("listen returns after its one call")
        .unwrap()
        .expect("listen ends cleanly");
    let mut listener = None;
    while let Ok(step) = steps.try_recv() {
        if let ListenProgress::Ended(report) = step {
            listener = Some(report);
        }
    }
    Finished {
        caller,
        listener: listener.expect("the listener's call ended"),
    }
}

#[tokio::test]
async fn two_clients_with_a_2_second_interval_stay_in_a_5_second_call_the_caller_refreshing() {
    let done = call_between(Duration::from_secs(5), timer(2), timer(2)).await;
    assert_eq!(done.caller.reason, wisesip_core::EndReason::LocalBye);
    assert_eq!(done.listener.reason, wisesip_core::EndReason::RemoteBye);
    assert_eq!(done.caller.session_expires, 2);
    assert_eq!(done.caller.session_refresher, RefreshBy::Local);
    assert_eq!(done.listener.session_expires, 2);
    assert_eq!(done.listener.session_refresher, RefreshBy::Remote);
    assert!(
        done.caller.session_refreshes_sent >= 2,
        "{} refreshes sent",
        done.caller.session_refreshes_sent
    );
    assert!(
        done.listener.session_refreshes_received >= done.caller.session_refreshes_sent,
        "{} received for {} sent",
        done.listener.session_refreshes_received,
        done.caller.session_refreshes_sent
    );
    // The refreshes changed no media: both streams ran for the whole call.
    assert!(done.caller.stats.received > 150, "{:?}", done.caller.stats);
    assert!(
        done.listener.stats.received > 150,
        "{:?}",
        done.listener.stats
    );
}

// ---- a scripted far end ------------------------------------------------------------------

/// What the scripted far end does.
#[derive(Clone, Copy)]
struct Script {
    /// The `Session-Expires` of its 2xx to the INVITE and to every re-INVITE; `None` sends none.
    answer_timer: Option<&'static str>,
    /// The final response to every re-INVITE of the client (a refresh or a hold).
    reinvite_status: u16,
    /// How many times it answers the INVITE with a 422 first (`Min-SE: 1`).
    refuse_first: u32,
}

impl Script {
    /// The far end is the refresher of a 2-second session.
    fn refresher() -> Script {
        Script {
            answer_timer: Some("2;refresher=uas"),
            reinvite_status: 200,
            refuse_first: 0,
        }
    }
}

/// The dialog of the call, as the far end needs it to send requests of its own.
struct DialogState {
    call_id: String,
    /// The far end's identity in the dialog: the To of its 200.
    from: String,
    /// The client's: the From of the INVITE.
    to: String,
    contact: Uri,
    client: SocketAddr,
    /// The port the client receives audio on.
    client_rtp: u16,
}

/// A far end that registers the client, answers its INVITE as `script` says, answers its
/// re-INVITEs, and sends RTP to the client for as long as `rtp` is true.
struct Peer {
    sip: SocketAddr,
    socket: Arc<UdpSocket>,
    rtp_port: u16,
    requests: Arc<Mutex<Vec<(Instant, Request)>>>,
    responses: Arc<Mutex<Vec<Response>>>,
    /// Where the client registered from.
    registered: Arc<Mutex<Option<SocketAddr>>>,
    dialog: Arc<Mutex<Option<DialogState>>>,
    rtp: Arc<AtomicBool>,
    next_cseq: AtomicU32,
}

fn peer_sdp(port: u16, direction: &str) -> String {
    format!(
        "v=0\r\no=- 9 9 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
         m=audio {port} RTP/AVP 0\r\na=rtpmap:0 PCMU/8000\r\na={direction}\r\n"
    )
}

fn pcmu(sequence: u16) -> Vec<u8> {
    let mut packet = vec![0x80, 0x00];
    packet.extend_from_slice(&sequence.to_be_bytes());
    packet.extend_from_slice(&(u32::from(sequence) * 160).to_be_bytes());
    packet.extend_from_slice(&7u32.to_be_bytes());
    packet.extend_from_slice(&[0xFF; 160]);
    packet
}

/// `reply` with a `Content-Length` that fits its body.
fn sized(mut reply: Response) -> Response {
    let mut headers = Headers::new();
    for (name, value) in reply.headers.iter() {
        if !name.eq_ignore_ascii_case("Content-Length") {
            headers.push(name, value);
        }
    }
    headers.push("Content-Length", reply.body.len().to_string());
    reply.headers = headers;
    reply
}

/// `response` with a tag on its To.
fn tagged(response: &mut Response, tag: &str) {
    let mut headers = Headers::new();
    for (name, value) in response.headers.iter() {
        if name.eq_ignore_ascii_case("To") && !value.contains("tag=") {
            headers.push("To", format!("{value};tag={tag}"));
        } else {
            headers.push(name, value);
        }
    }
    response.headers = headers;
}

/// A far end that takes PCMA only and declines video (port 0).
fn pcma_without_video(port: u16, direction: &str) -> String {
    format!(
        "v=0\r\no=- 9 9 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
         m=audio {port} RTP/AVP 8\r\na=rtpmap:8 PCMA/8000\r\na={direction}\r\n\
         m=video 0 RTP/AVP 96\r\n"
    )
}

async fn peer(script: Script) -> Peer {
    peer_describing(script, peer_sdp).await
}

/// [`peer`], whose session descriptions are `describe(audio port, direction)`.
async fn peer_describing(script: Script, describe: fn(u16, &str) -> String) -> Peer {
    let socket = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
    let sip = socket.local_addr().unwrap();
    let rtp_socket = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
    let rtp_port = rtp_socket.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let responses = Arc::new(Mutex::new(Vec::new()));
    let registered = Arc::new(Mutex::new(None));
    let dialog = Arc::new(Mutex::new(None));
    let rtp = Arc::new(AtomicBool::new(true));
    let (sock, log, answers, seen_at, state, flowing) = (
        socket.clone(),
        requests.clone(),
        responses.clone(),
        registered.clone(),
        dialog.clone(),
        rtp.clone(),
    );
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        let mut media_in = vec![0u8; 2048];
        let mut refused = 0;
        let mut sequence = 0u16;
        let mut tick = tokio::time::interval(Duration::from_millis(20));
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    let port = state.lock().await.as_ref().map(|d: &DialogState| d.client_rtp);
                    if let Some(port) = port && flowing.load(Ordering::Relaxed) {
                        let _ = rtp_socket.send_to(&pcmu(sequence), ("127.0.0.1", port)).await;
                        sequence = sequence.wrapping_add(1);
                    }
                }
                // What the client sends to our media port is of no interest.
                _ = rtp_socket.recv_from(&mut media_in) => {}
                received = sock.recv_from(&mut buf) => {
                    let (n, from) = received.unwrap();
                    let req = match parse(&buf[..n]) {
                        Ok(SipMessage::Request(req)) => req,
                        Ok(SipMessage::Response(response)) => {
                            answers.lock().await.push(response);
                            continue;
                        }
                        Err(_) => continue,
                    };
                    log.lock().await.push((Instant::now(), req.clone()));
                    let reply = match req.method {
                        Method::Register => {
                            *seen_at.lock().await = Some(from);
                            let mut ok = Response::for_request(&req, 200, "OK");
                            ok.headers.push("Expires", "300");
                            Some(ok)
                        }
                        Method::Bye => Some(Response::for_request(&req, 200, "OK")),
                        Method::Invite if req.headers.to().is_ok_and(|to| to.tag().is_none()) => {
                            if refused < script.refuse_first {
                                refused += 1;
                                let mut no = Response::for_request(
                                    &req, 422, "Session Interval Too Small");
                                no.headers.push("Min-SE", "1");
                                Some(no)
                            } else {
                                let offer = wisesip_sdp::parse(&req.body).expect("an offer");
                                let mut ok = Response::for_request(&req, 200, "OK");
                                tagged(&mut ok, "peer1");
                                ok.headers.push("Contact", format!("<sip:peer@{sip}>"));
                                if let Some(timer) = script.answer_timer {
                                    ok.headers.push("Require", "timer");
                                    ok.headers.push("Session-Expires", timer);
                                }
                                ok.headers.push("Content-Type", "application/sdp");
                                ok.body = Bytes::from(describe(rtp_port, "sendrecv"));
                                *state.lock().await = Some(DialogState {
                                    call_id: req.headers.call_id().unwrap().to_string(),
                                    from: ok.headers.get("To").unwrap().to_string(),
                                    to: req.headers.get("From").unwrap().to_string(),
                                    contact: req.headers.contact().unwrap().remove(0).uri,
                                    client: from,
                                    client_rtp: offer.media[0].port,
                                });
                                Some(ok)
                            }
                        }
                        // A re-INVITE of the client's: a refresh or a hold.
                        Method::Invite => Some(if script.reinvite_status == 200 {
                            let mut ok = Response::for_request(&req, 200, "OK");
                            ok.headers.push("Contact", format!("<sip:peer@{sip}>"));
                            if let Some(timer) = script.answer_timer {
                                ok.headers.push("Require", "timer");
                                ok.headers.push("Session-Expires", timer);
                            }
                            ok.headers.push("Content-Type", "application/sdp");
                            let offered = wisesip_sdp::parse(&req.body).expect("an offer");
                            let direction = offered.direction(&offered.media[0]).reversed();
                            ok.body = Bytes::from(describe(rtp_port, direction.as_str()));
                            ok
                        } else {
                            Response::for_request(&req, script.reinvite_status, "Refused")
                        }),
                        _ => None,
                    };
                    if let Some(reply) = reply {
                        sock.send_to(&SipMessage::Response(sized(reply)).to_bytes(), from)
                            .await
                            .unwrap();
                    }
                }
            }
        }
    });
    Peer {
        sip,
        socket,
        rtp_port,
        requests,
        responses,
        registered,
        dialog,
        rtp,
        next_cseq: AtomicU32::new(100),
    }
}

impl Peer {
    fn account(&self) -> Account {
        Account {
            outbound_proxy: None,
            user: "1001".into(),
            password: "secret".into(),
            domain: "127.0.0.1".into(),
            port: self.sip.port(),
            transport: Transport::Udp,
        }
    }

    /// The requests of `method` that have arrived, with their arrival times.
    async fn requests_of(&self, method: Method) -> Vec<(Instant, Request)> {
        self.requests
            .lock()
            .await
            .iter()
            .filter(|(_, r)| r.method == method)
            .cloned()
            .collect()
    }

    /// A request in the dialog from the far end to the client, with the CSeq `cseq`.
    async fn request(&self, method: Method, cseq: u32, body: &str, timer: bool) {
        let dialog = self.dialog.lock().await;
        let d = dialog.as_ref().expect("the call was answered");
        let mut h = Headers::new();
        h.push(
            "Via",
            format!(
                "SIP/2.0/UDP {};branch=z9hG4bK{}{method}{cseq}",
                self.sip, d.call_id
            ),
        );
        h.push("Max-Forwards", "70");
        h.push("From", &d.from);
        h.push("To", &d.to);
        h.push("Call-ID", &d.call_id);
        h.push("CSeq", format!("{cseq} {method}"));
        h.push("Contact", format!("<sip:peer@{}>", self.sip));
        if timer {
            h.push("Supported", "timer");
            h.push("Session-Expires", "2;refresher=uac");
            h.push("Min-SE", "1");
        }
        if !body.is_empty() {
            h.push("Content-Type", "application/sdp");
        }
        h.push("Content-Length", body.len().to_string());
        let bytes = SipMessage::Request(Request {
            method,
            uri: d.contact.clone(),
            headers: h,
            body: Bytes::copy_from_slice(body.as_bytes()),
        })
        .to_bytes();
        self.socket.send_to(&bytes, d.client).await.unwrap();
    }

    /// The far end puts the call on hold (a re-INVITE with `sendonly`, naming itself as the
    /// refresher of a 2-second session) and acknowledges the client's 200. Returns its CSeq.
    async fn hold(&self) -> u32 {
        let cseq = self.next_cseq.fetch_add(1, Ordering::Relaxed);
        self.request(
            Method::Invite,
            cseq,
            &peer_sdp(self.rtp_port, "sendonly"),
            true,
        )
        .await;
        let want = format!("{cseq} INVITE");
        for _ in 0..1000 {
            let found = self
                .responses
                .lock()
                .await
                .iter()
                .any(|r| r.status == 200 && r.headers.get("CSeq") == Some(want.as_str()));
            if found {
                self.request(Method::Ack, cseq, "", false).await;
                return cseq;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no 200 to the hold within 10 s");
    }

    /// Wait until a request of `method` has arrived.
    async fn wait_for(&self, method: Method) -> Request {
        for _ in 0..1000 {
            if let Some((_, found)) = self.requests_of(method.clone()).await.into_iter().next() {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no {method} within 10 s");
    }
}

/// A call to the scripted far end by a real client, started in the background; the far end has
/// seen the ACK when this returns.
async fn call_peer(
    peer: &Peer,
    options: CallOptions,
) -> (
    JoinHandle<Result<CallReport, CallError>>,
    mpsc::UnboundedReceiver<CallProgress>,
) {
    let account = peer.account();
    let (progress, steps) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move { client().await.call(account, options, progress).await });
    peer.wait_for(Method::Ack).await;
    (task, steps)
}

/// The origin version of an SDP body.
fn version_of(body: &[u8]) -> u64 {
    wisesip_sdp::parse(body).unwrap().origin.session_version
}

#[tokio::test]
async fn a_refresh_after_an_answer_that_declined_video_and_took_pcma_has_the_version_above_the_invite_and_then_repeats()
 {
    let far = peer_describing(
        Script {
            answer_timer: Some("2;refresher=uac"),
            reinvite_status: 200,
            refuse_first: 0,
        },
        pcma_without_video,
    )
    .await;
    let mut options = call_options(Duration::from_secs(5), timer(2));
    options.hold_at = Some(Duration::from_millis(2500));
    options.hold_for = Duration::from_secs(1);
    let account = far.account();
    let (progress, _steps) = mpsc::unbounded_channel();
    let video = wisesip_core::VideoOptions {
        source: wisesip_core::VideoSource::Camera,
        ..wisesip_core::VideoOptions::default()
    };
    let task = tokio::spawn(async move {
        client()
            .await
            .call_with_video(account, options, video, progress)
            .await
    });
    far.wait_for(Method::Ack).await;
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .expect("the call ends")
        .unwrap()
        .expect("the call was answered");

    let invites = far.requests_of(Method::Invite).await;
    let first = &invites[0].1;
    assert!(String::from_utf8_lossy(&first.body).contains("m=video "));
    let later: Vec<&Request> = invites[1..].iter().map(|(_, r)| r).collect();
    let is_hold = |r: &&Request| String::from_utf8_lossy(&r.body).contains("a=sendonly");
    let hold = later.iter().position(is_hold).expect("a hold went out");
    assert!(hold >= 2, "two refreshes before the hold, got {hold}");
    let (refreshes, rest) = later.split_at(hold);
    // The first refresh: the session as agreed, one version above the INVITE's.
    let body = String::from_utf8_lossy(&refreshes[0].body).to_string();
    assert!(body.contains("m=video 0 "), "{body}");
    assert!(body.contains("RTP/AVP 8\r\n"), "{body}");
    assert!(!body.contains("PCMU") && !body.contains("H264"), "{body}");
    assert_eq!(
        version_of(&refreshes[0].body),
        version_of(&first.body) + 1,
        "{body}"
    );
    // Every later refresh repeats it byte for byte, with the same version.
    for refresh in &refreshes[1..] {
        assert_eq!(refresh.body, refreshes[0].body);
    }
    // The hold goes one version above the last description on the wire.
    assert_eq!(
        version_of(&rest[0].body),
        version_of(&refreshes[0].body) + 1
    );
}

#[tokio::test]
async fn a_far_end_that_should_refresh_and_goes_silent_gets_a_bye_and_the_call_ends_session_expired()
 {
    let far = peer(Script::refresher()).await;
    let started = Instant::now();
    let (task, _steps) = call_peer(&far, call_options(Duration::from_secs(20), timer(2))).await;
    let report = tokio::time::timeout(Duration::from_secs(8), task)
        .await
        .expect("the call ends by itself")
        .unwrap()
        .expect("the call was answered");
    assert_eq!(report.reason, EndReason::SessionExpired);
    assert_eq!(report.session_expires, 2);
    assert_eq!(report.session_refresher, RefreshBy::Remote);
    assert_eq!(report.session_refreshes_received, 0);
    // RTP kept flowing all along: only the timer ended the call, after 2 s less a third.
    assert!(report.stats.received > 40, "{:?}", report.stats);
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(1200), "ended after {took:?}");
    assert!(took < Duration::from_secs(4), "ended after {took:?}");
    let byes = far.requests_of(Method::Bye).await;
    assert_eq!(byes.len(), 1, "one BYE reached the far end");
}

#[tokio::test]
async fn a_refresher_that_holds_the_call_and_goes_silent_ends_it_session_expired_with_the_media_limit_on()
 {
    let far = peer(Script::refresher()).await;
    // The media limit is shorter than the session interval: held, it must not end the call.
    let mut options = call_options(Duration::from_secs(20), timer(2));
    options.media_timeout = Duration::from_secs(1);
    let (task, _steps) = call_peer(&far, options).await;
    far.hold().await;
    let held_at = Instant::now();
    far.rtp.store(false, Ordering::Relaxed);
    let report = tokio::time::timeout(Duration::from_secs(8), task)
        .await
        .expect("the call ends by itself")
        .unwrap()
        .expect("the call was answered");
    assert_eq!(report.reason, EndReason::SessionExpired);
    assert_eq!(report.remote_holds, 1);
    // The hold restarted the interval: the expiry came 2 s less a third after it.
    let took = held_at.elapsed();
    assert!(took >= Duration::from_millis(1200), "ended after {took:?}");
    assert!(took < Duration::from_secs(4), "ended after {took:?}");
    assert_eq!(far.requests_of(Method::Bye).await.len(), 1);
}

#[tokio::test]
async fn a_refresher_that_goes_silent_while_we_hold_ends_the_call_session_expired_with_the_media_limit_on()
 {
    let far = peer(Script::refresher()).await;
    let mut options = call_options(Duration::from_secs(20), timer(2));
    options.media_timeout = Duration::from_secs(1);
    options.hold_at = Some(Duration::from_millis(300));
    options.hold_for = Duration::from_secs(60);
    let (task, _steps) = call_peer(&far, options).await;
    let report = tokio::time::timeout(Duration::from_secs(8), task)
        .await
        .expect("the call ends by itself")
        .unwrap()
        .expect("the call was answered");
    assert_eq!(report.reason, EndReason::SessionExpired);
    assert_eq!(report.holds, 1);
    assert_eq!(report.session_refresher, RefreshBy::Remote);
    assert_eq!(far.requests_of(Method::Bye).await.len(), 1);
}

#[tokio::test]
async fn a_refresh_that_the_far_end_answers_with_481_ends_the_call_with_a_bye() {
    let far = peer(Script {
        // We are the caller and so the uac: we refresh.
        answer_timer: Some("2;refresher=uac"),
        reinvite_status: 481,
        refuse_first: 0,
    })
    .await;
    let (task, mut steps) = call_peer(&far, call_options(Duration::from_secs(20), timer(2))).await;
    let report = tokio::time::timeout(Duration::from_secs(8), task)
        .await
        .expect("the call ends by itself")
        .unwrap()
        .expect("the call was answered");
    // What the user sees: the failure of the refresh, not of a hold or resume, then the end.
    assert_eq!(report.reason, EndReason::LocalBye);
    assert_eq!(report.session_refresher, RefreshBy::Local);
    assert_eq!(report.session_refreshes_sent, 0);
    let mut seen = Vec::new();
    while let Ok(step) = steps.try_recv() {
        seen.push(step);
    }
    assert!(
        seen.contains(&CallProgress::RefreshFailed { status: 481 }),
        "{seen:?}"
    );
    assert!(
        !seen
            .iter()
            .any(|step| matches!(step, CallProgress::HoldFailed { .. })),
        "{seen:?}"
    );
    let invites = far.requests_of(Method::Invite).await;
    assert_eq!(invites.len(), 2, "the INVITE and one refresh");
    // The refresh carries the session as agreed (the far end took PCMU only), which is not
    // what the INVITE said: one `o=` version above it.
    let first = wisesip_sdp::parse(&invites[0].1.body).unwrap();
    let refresh = wisesip_sdp::parse(&invites[1].1.body).unwrap();
    assert_eq!(
        first.origin.session_version + 1,
        refresh.origin.session_version
    );
    assert_eq!(far.requests_of(Method::Bye).await.len(), 1);
}

#[tokio::test]
async fn a_refresh_waiting_out_a_491_does_not_delay_the_repeats_of_a_2xx_or_the_ack_timeout() {
    let far = peer(Script {
        answer_timer: Some("2;refresher=uac"),
        reinvite_status: 491,
        refuse_first: 0,
    })
    .await;
    let (task, _steps) = call_peer(&far, call_options(Duration::from_secs(20), timer(2))).await;
    // Our refresh goes out at about 1 s and is refused: the next one waits 2.1 to 4 s.
    for _ in 0..1000 {
        if far.requests_of(Method::Invite).await.len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    // Meanwhile the far end re-offers the same session and never acknowledges our 200: the
    // call repeats the 200 and gives up on the ACK after 64 * T1 = 1.28 s, whatever the refresh
    // is waiting for.
    let cseq = 200;
    let sent_at = Instant::now();
    far.request(
        Method::Invite,
        cseq,
        &peer_sdp(far.rtp_port, "sendrecv"),
        false,
    )
    .await;
    let report = tokio::time::timeout(Duration::from_secs(8), task)
        .await
        .expect("the call ends by itself")
        .unwrap()
        .expect("the call was answered");
    let took = sent_at.elapsed();
    assert_eq!(report.reason, EndReason::NoAck, "{report:?}");
    assert!(took < Duration::from_millis(1800), "ended after {took:?}");
    let want = format!("{cseq} INVITE");
    let sent = far
        .responses
        .lock()
        .await
        .iter()
        .filter(|r| r.status == 200 && r.headers.get("CSeq") == Some(want.as_str()))
        .count();
    assert!(sent >= 5, "the 200 went out {sent} times");
}

#[tokio::test]
async fn a_2xx_without_session_expires_runs_no_timer_though_we_asked_for_one() {
    let far = peer(Script {
        answer_timer: None,
        reinvite_status: 200,
        refuse_first: 0,
    })
    .await;
    let (task, _steps) = call_peer(&far, call_options(Duration::from_secs(4), timer(2))).await;
    let report = tokio::time::timeout(Duration::from_secs(8), task)
        .await
        .expect("the call ends at its time")
        .unwrap()
        .expect("the call was answered");
    assert_eq!(report.reason, EndReason::LocalBye);
    assert_eq!(report.session_expires, 0);
    assert_eq!(report.session_refresher, RefreshBy::None);
    assert_eq!(report.session_refreshes_sent, 0);
    assert_eq!(report.session_refreshes_received, 0);
    // Twice the interval has gone by and no refresh went out.
    assert_eq!(far.requests_of(Method::Invite).await.len(), 1);
    // We did ask: the INVITE carried the timer headers.
    let invite = &far.requests_of(Method::Invite).await[0].1;
    assert_eq!(invite.headers.get("Session-Expires"), Some("2"));
    assert_eq!(invite.headers.get("Min-SE"), Some("1"));
}

#[tokio::test]
async fn a_422_from_the_far_end_is_retried_once_and_the_call_then_runs_its_timer() {
    let far = peer(Script {
        answer_timer: Some("2;refresher=uac"),
        reinvite_status: 200,
        refuse_first: 1,
    })
    .await;
    let (task, _steps) = call_peer(&far, call_options(Duration::from_secs(3), timer(2))).await;
    let report = tokio::time::timeout(Duration::from_secs(8), task)
        .await
        .expect("the call ends at its time")
        .unwrap()
        .expect("the call was answered after the retry");
    assert_eq!(report.reason, EndReason::LocalBye);
    assert_eq!(report.session_expires, 2);
    assert_eq!(report.session_refresher, RefreshBy::Local);
    let invites = far.requests_of(Method::Invite).await;
    // The INVITE, the same again after the 422, and one refresh in the 3 s.
    assert!(invites.len() >= 3, "{} INVITEs", invites.len());
    let cseq = |request: &Request| request.headers.cseq().unwrap().seq;
    assert!(cseq(&invites[1].1) > cseq(&invites[0].1));
    assert_eq!(
        invites[1].1.headers.get("Session-Expires"),
        Some("1"),
        "the retry asks for the Min-SE of the 422 (RFC 4028 section 7.4)"
    );
    assert!(report.session_refreshes_sent >= 1);
}

// ---- a scripted caller, for the listener --------------------------------------------------

/// A running listener that takes one call, and what it reported.
struct Listening {
    task: JoinHandle<Result<(), wisesip_core::ListenError>>,
    steps: mpsc::UnboundedReceiver<ListenProgress>,
    stop: Arc<Notify>,
}

async fn listening(far: &Peer, timer: Option<SessionTimerConfig>) -> Listening {
    let mut account = far.account();
    account.user = "1003".into();
    let (progress, mut steps) = mpsc::unbounded_channel();
    let stop = Arc::new(Notify::new());
    let stopped = stop.clone();
    let mut options = listen_options(timer);
    options.audio_source = AudioSourceSpec::Tone(880);
    let task = tokio::spawn(async move {
        client()
            .await
            .listen(
                account,
                options,
                async move { stopped.notified().await },
                progress,
            )
            .await
    });
    assert!(matches!(
        steps.recv().await,
        Some(ListenProgress::Registered { .. })
    ));
    assert_eq!(steps.recv().await, Some(ListenProgress::Listening));
    Listening { task, steps, stop }
}

impl Listening {
    /// The report of the call that ended, once the listener has returned.
    async fn ended(mut self) -> CallReport {
        tokio::time::timeout(Duration::from_secs(10), self.task)
            .await
            .expect("listen returns after its one call")
            .unwrap()
            .expect("listen ends cleanly");
        let mut report = None;
        while let Ok(step) = self.steps.try_recv() {
            if let ListenProgress::Ended(ended) = step {
                report = Some(ended);
            }
        }
        report.expect("the call ended")
    }
}

impl Peer {
    /// The far end calls the registered client with `Session-Expires: timer`, and acknowledges
    /// a 200. Returns the final response.
    async fn invite(&self, timer: &str) -> Response {
        let client = loop {
            if let Some(addr) = *self.registered.lock().await {
                break addr;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let from = "<sip:1001@127.0.0.1>;tag=caller1";
        let to = "<sip:1003@127.0.0.1>";
        let body = peer_sdp(self.rtp_port, "sendrecv");
        let mut h = Headers::new();
        h.push(
            "Via",
            format!("SIP/2.0/UDP {};branch=z9hG4bKcaller1", self.sip),
        );
        h.push("Max-Forwards", "70");
        h.push("From", from);
        h.push("To", to);
        h.push("Call-ID", "caller-1");
        h.push("CSeq", "1 INVITE");
        h.push("Contact", format!("<sip:peer@{}>", self.sip));
        h.push("Supported", "timer");
        h.push("Session-Expires", timer);
        h.push("Min-SE", "1");
        h.push("Content-Type", "application/sdp");
        h.push("Content-Length", body.len().to_string());
        let bytes = SipMessage::Request(Request {
            method: Method::Invite,
            uri: Uri::new("sip:1003@127.0.0.1"),
            headers: h,
            body: Bytes::from(body),
        })
        .to_bytes();
        self.socket.send_to(&bytes, client).await.unwrap();
        let response = loop {
            let found = self
                .responses
                .lock()
                .await
                .iter()
                .find(|r| r.status >= 200 && r.headers.get("CSeq") == Some("1 INVITE"))
                .cloned();
            if let Some(found) = found {
                break found;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        if response.status == 200 {
            let answer = wisesip_sdp::parse(&response.body).expect("an answer");
            *self.dialog.lock().await = Some(DialogState {
                call_id: "caller-1".into(),
                from: from.into(),
                to: response.headers.get("To").unwrap().to_string(),
                contact: response.headers.contact().unwrap().remove(0).uri,
                client,
                client_rtp: answer.media[0].port,
            });
            self.request(Method::Ack, 1, "", false).await;
        }
        response
    }
}

#[tokio::test]
async fn a_request_for_an_interval_under_our_min_se_gets_422_with_the_min_se_and_no_call() {
    let far = peer(Script::refresher()).await;
    let listener = listening(&far, Some(SessionTimerConfig::new(1800))).await;
    let response = far.invite("30").await;
    assert_eq!(response.status, 422);
    assert_eq!(response.headers.get("Min-SE"), Some("90"));
    listener.stop.notify_one();
    tokio::time::timeout(Duration::from_secs(5), listener.task)
        .await
        .expect("listen stops")
        .unwrap()
        .expect("listen ends cleanly");
}

#[tokio::test]
async fn a_caller_that_should_refresh_and_goes_silent_ends_the_listeners_call_session_expired() {
    let far = peer(Script::refresher()).await;
    let listener = listening(&far, timer(2)).await;
    let response = far.invite("2;refresher=uac").await;
    assert_eq!(response.status, 200);
    assert!(
        response
            .headers
            .get("Session-Expires")
            .is_some_and(|v| v.starts_with('2') && v.contains("refresher=uac")),
        "{:?}",
        response.headers.get("Session-Expires")
    );
    let report = listener.ended().await;
    assert_eq!(report.reason, EndReason::SessionExpired);
    assert_eq!(report.session_expires, 2);
    assert_eq!(report.session_refresher, RefreshBy::Remote);
    assert!(report.stats.received > 40, "RTP flowed: {:?}", report.stats);
    assert_eq!(far.requests_of(Method::Bye).await.len(), 1);
}

#[tokio::test]
async fn a_listener_the_caller_names_as_refresher_sends_refreshes_and_counts_them() {
    let far = peer(Script {
        answer_timer: Some("2;refresher=uac"),
        reinvite_status: 200,
        refuse_first: 0,
    })
    .await;
    let listener = listening(&far, timer(2)).await;
    let response = far.invite("2;refresher=uas").await;
    assert_eq!(response.status, 200);
    tokio::time::sleep(Duration::from_millis(3500)).await;
    let cseq = far.next_cseq.fetch_add(1, Ordering::Relaxed);
    far.request(Method::Bye, cseq, "", false).await;
    let report = listener.ended().await;
    assert_eq!(report.reason, EndReason::RemoteBye);
    assert_eq!(report.session_refresher, RefreshBy::Local);
    assert!(
        report.session_refreshes_sent >= 2,
        "{} refreshes",
        report.session_refreshes_sent
    );
    let refreshes = far.requests_of(Method::Invite).await;
    assert!(refreshes.len() >= 2, "{} re-INVITEs", refreshes.len());
}

#[tokio::test]
async fn a_refresh_that_fails_with_500_leaves_the_call_up_and_is_tried_again() {
    let far = peer(Script {
        answer_timer: Some("2;refresher=uac"),
        reinvite_status: 500,
        refuse_first: 0,
    })
    .await;
    let (task, mut steps) = call_peer(&far, call_options(Duration::from_secs(4), timer(2))).await;
    let report = tokio::time::timeout(Duration::from_secs(8), task)
        .await
        .expect("the call ends at its time")
        .unwrap()
        .expect("the call was answered");
    // Nothing ended it but our own hang-up, and the user is told of nothing.
    assert_eq!(report.reason, EndReason::LocalBye);
    assert_eq!(report.session_refreshes_sent, 0);
    while let Ok(step) = steps.try_recv() {
        assert!(!matches!(step, CallProgress::HoldFailed { .. }), "{step:?}");
    }
    let refreshes = far.requests_of(Method::Invite).await.len() - 1;
    assert!(refreshes >= 2, "{refreshes} refreshes tried in 4 s");
    assert_eq!(far.requests_of(Method::Bye).await.len(), 1);
}

#[tokio::test]
async fn with_no_session_timer_the_invite_has_no_timer_headers_and_a_timer_in_the_2xx_is_not_taken_up()
 {
    let far = peer(Script::refresher()).await;
    let (task, _steps) = call_peer(&far, call_options(Duration::from_secs(3), None)).await;
    let report = tokio::time::timeout(Duration::from_secs(8), task)
        .await
        .expect("the call ends at its time")
        .unwrap()
        .expect("the call was answered");
    assert_eq!(report.reason, EndReason::LocalBye);
    assert_eq!(report.session_expires, 0);
    assert_eq!(report.session_refresher, RefreshBy::None);
    let invites = far.requests_of(Method::Invite).await;
    let invite = &invites[0].1;
    assert_eq!(invite.headers.get("Session-Expires"), None);
    assert_eq!(invite.headers.get("Min-SE"), None);
    assert!(
        !invite
            .headers
            .get_all("Supported")
            .any(|v| v.to_ascii_lowercase().contains("timer")),
        "no `Supported: timer`"
    );
    // Nothing expired and nothing was refreshed, although the far end named a timer.
    assert_eq!(invites.len(), 1);
}

#[tokio::test]
async fn a_listener_with_no_session_timer_does_not_answer_the_timer_a_request_names() {
    let far = peer(Script::refresher()).await;
    let listener = listening(&far, None).await;
    let response = far.invite("2;refresher=uac").await;
    assert_eq!(response.status, 200);
    assert_eq!(response.headers.get("Session-Expires"), None);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let cseq = far.next_cseq.fetch_add(1, Ordering::Relaxed);
    far.request(Method::Bye, cseq, "", false).await;
    let report = listener.ended().await;
    assert_eq!(report.reason, EndReason::RemoteBye);
    assert_eq!(report.session_expires, 0);
    assert_eq!(report.session_refresher, RefreshBy::None);
}
