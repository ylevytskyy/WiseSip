//! A call that the far end puts on hold and resumes, over real loopback sockets: a real `Client`
//! as caller and as listener against a scripted far end that sends the re-INVITEs and counts
//! what reaches its media sockets. Every test runs in both roles.

use bytes::Bytes;
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU16, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    net::UdpSocket,
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use wisesip_core::{
    Account, CallError, CallOptions, CallProgress, CallReport, Client, Driver, EndReason,
    ListenError, ListenOptions, ListenProgress, Transport, UdpTransport, VideoOptions, VideoSource,
};
use wisesip_sdp::Direction;
use wisesip_sip::{Headers, Method, Request, Response, SipMessage, Uri, parse, timers::Timers};

const LOOPBACK: &str = "127.0.0.1:0";
/// The far end's first `o=` version; each re-offer takes the next one.
const FIRST_VERSION: u64 = 5;

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

const ROLES: [Role; 2] = [Role::Caller, Role::Listener];

/// Which side our client plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Caller,
    Listener,
}

/// What the call tells its user about the hold, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    Hold,
    Resume,
}

// ---- RTP at the far end ------------------------------------------------------------------

/// A PCMU packet of 20 ms from SSRC 7.
fn rtp(sequence: u16) -> Vec<u8> {
    let mut packet = vec![0x80, 0x00];
    packet.extend_from_slice(&sequence.to_be_bytes());
    packet.extend_from_slice(&(u32::from(sequence) * 160).to_be_bytes());
    packet.extend_from_slice(&7u32.to_be_bytes());
    packet.extend_from_slice(&[0xFF; 160]);
    packet
}

/// When a datagram arrived, and what it held.
type Datagram = (Instant, Vec<u8>);

/// An RTP socket on an even port and the RTCP socket above it, each with a log of what arrived.
struct Media {
    rtp: Arc<UdpSocket>,
    rtp_log: Arc<Mutex<Vec<Datagram>>>,
    rtcp_log: Arc<Mutex<Vec<Instant>>>,
    sequence: AtomicU16,
}

impl Media {
    async fn bind() -> Media {
        loop {
            let rtp = UdpSocket::bind(LOOPBACK).await.unwrap();
            let port = rtp.local_addr().unwrap().port();
            if port % 2 != 0 || port == u16::MAX {
                continue;
            }
            let Ok(rtcp) = UdpSocket::bind(("127.0.0.1", port + 1)).await else {
                continue;
            };
            let (rtp, rtcp) = (Arc::new(rtp), Arc::new(rtcp));
            let rtp_log = Arc::new(Mutex::new(Vec::new()));
            let rtcp_log = Arc::new(Mutex::new(Vec::new()));
            let (socket, log) = (rtp.clone(), rtp_log.clone());
            tokio::spawn(async move {
                let mut buf = vec![0u8; 2048];
                while let Ok((n, _)) = socket.recv_from(&mut buf).await {
                    log.lock().await.push((Instant::now(), buf[..n].to_vec()));
                }
            });
            let (socket, log) = (rtcp, rtcp_log.clone());
            tokio::spawn(async move {
                let mut buf = vec![0u8; 2048];
                while socket.recv_from(&mut buf).await.is_ok() {
                    log.lock().await.push(Instant::now());
                }
            });
            return Media {
                rtp,
                rtp_log,
                rtcp_log,
                sequence: AtomicU16::new(0),
            };
        }
    }

    fn port(&self) -> u16 {
        self.rtp.local_addr().unwrap().port()
    }

    /// `count` packets to our port, 20 ms apart.
    async fn send_rtp(&self, to_port: u16, count: u16) {
        for _ in 0..count {
            let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
            self.rtp
                .send_to(&rtp(sequence), ("127.0.0.1", to_port))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The RTP datagrams that arrived in `[from, to)`, in order.
    async fn rtp_between(&self, from: Instant, to: Instant) -> Vec<Vec<u8>> {
        self.rtp_log
            .lock()
            .await
            .iter()
            .filter(|(at, _)| *at >= from && *at < to)
            .map(|(_, packet)| packet.clone())
            .collect()
    }

    async fn rtcp_between(&self, from: Instant, to: Instant) -> usize {
        self.rtcp_log
            .lock()
            .await
            .iter()
            .filter(|at| **at >= from && **at < to)
            .count()
    }
}

// ---- SDP and SIP at the far end ----------------------------------------------------------

/// The far end's session description: audio, and video when `video` has a port.
fn sdp(version: u64, audio: u16, video: Option<u16>, direction: &str) -> String {
    let mut sdp = format!(
        "v=0\r\no=- 5 {version} IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
         m=audio {audio} RTP/AVP 0\r\na={direction}\r\n"
    );
    if let Some(port) = video {
        sdp.push_str(&format!(
            "m=video {port} RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\n\
             a=fmtp:96 profile-level-id=42C01E;packetization-mode=1\r\na={direction}\r\n"
        ));
    }
    sdp
}

/// The far end: registrar and, for a caller test, callee, in one socket.
struct Far {
    sock: Arc<UdpSocket>,
    addr: SocketAddr,
    /// Where the client registered from.
    client: Arc<Mutex<Option<SocketAddr>>>,
    requests: Arc<Mutex<Vec<(Instant, Request)>>>,
    responses: Arc<Mutex<Vec<(Instant, Response)>>>,
    /// The 200 the scripted callee sent to the client's INVITE.
    invite_ok: Arc<Mutex<Option<Response>>>,
}

/// With `callee` (the audio and video ports of its first answer) the far end answers an INVITE.
async fn far(callee: Option<(u16, Option<u16>)>) -> Far {
    let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
    let addr = sock.local_addr().unwrap();
    let client = Arc::new(Mutex::new(None));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let responses = Arc::new(Mutex::new(Vec::new()));
    let invite_ok = Arc::new(Mutex::new(None));
    let (s, c, rq, rs, ok_log) = (
        sock.clone(),
        client.clone(),
        requests.clone(),
        responses.clone(),
        invite_ok.clone(),
    );
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = s.recv_from(&mut buf).await.unwrap();
            match parse(&buf[..n]) {
                Ok(SipMessage::Request(req)) => {
                    rq.lock().await.push((Instant::now(), req.clone()));
                    let reply = match req.method {
                        Method::Register => {
                            *c.lock().await = Some(from);
                            let mut ok = Response::for_request(&req, 200, "OK");
                            ok.headers.push("Expires", "300");
                            Some(ok)
                        }
                        Method::Bye => Some(Response::for_request(&req, 200, "OK")),
                        Method::Invite if callee.is_some() => {
                            let (audio, video) = callee.unwrap();
                            let mut ok = Response::for_request(&req, 200, "OK");
                            ok.headers.push("Contact", format!("<sip:1003@{addr}>"));
                            ok.headers.push("Content-Type", "application/sdp");
                            ok.body = Bytes::from(sdp(FIRST_VERSION, audio, video, "sendrecv"));
                            Some(ok)
                        }
                        _ => None,
                    };
                    if let Some(mut reply) = reply {
                        let mut headers = Headers::new();
                        for (name, value) in reply.headers.iter() {
                            if !name.eq_ignore_ascii_case("Content-Length") {
                                headers.push(name, value);
                            }
                        }
                        headers.push("Content-Length", reply.body.len().to_string());
                        reply.headers = headers;
                        if req.method == Method::Invite {
                            *ok_log.lock().await = Some(reply.clone());
                        }
                        s.send_to(&SipMessage::Response(reply).to_bytes(), from)
                            .await
                            .unwrap();
                    }
                }
                Ok(SipMessage::Response(r)) => rs.lock().await.push((Instant::now(), r)),
                Err(_) => {}
            }
        }
    });
    Far {
        sock,
        addr,
        client,
        requests,
        responses,
        invite_ok,
    }
}

impl Far {
    async fn send(&self, bytes: &[u8]) {
        let to = self.client.lock().await.expect("the client registered");
        self.sock.send_to(bytes, to).await.unwrap();
    }

    async fn requests_of(&self, method: Method) -> Vec<(Instant, Request)> {
        let all = self.requests.lock().await;
        all.iter()
            .filter(|(_, r)| r.method == method)
            .cloned()
            .collect()
    }

    /// The first request of `method`, waited for.
    async fn wait_for(&self, method: Method) -> Request {
        for _ in 0..1000 {
            if let Some((_, found)) = self.requests_of(method.clone()).await.into_iter().next() {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no {method} within 5 s");
    }

    /// Every 200 to the INVITE with CSeq `cseq` that has arrived, with its arrival time.
    async fn oks_to(&self, cseq: u32) -> Vec<(Instant, Response)> {
        let want = format!("{cseq} INVITE");
        let all = self.responses.lock().await;
        all.iter()
            .filter(|(_, r)| r.status == 200 && r.headers.get("CSeq") == Some(want.as_str()))
            .cloned()
            .collect()
    }

    /// The first final response to the INVITE with CSeq `cseq`, waited for.
    async fn wait_for_final(&self, cseq: u32) -> (Instant, Response) {
        let want = format!("{cseq} INVITE");
        for _ in 0..1000 {
            let found = self
                .responses
                .lock()
                .await
                .iter()
                .find(|(_, r)| r.status >= 200 && r.headers.get("CSeq") == Some(want.as_str()))
                .cloned();
            if let Some(found) = found {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no final response to INVITE {cseq} within 5 s");
    }
}

/// The far end's side of the dialog: builds its requests.
struct Dialog {
    far: SocketAddr,
    call_id: String,
    from: String,
    to: String,
    uri: Uri,
    next_cseq: u32,
}

impl Dialog {
    /// A request, with the next CSeq unless `cseq` says which (an ACK repeats its INVITE's).
    fn request(&mut self, method: Method, cseq: Option<u32>, body: &str) -> (u32, Vec<u8>) {
        let cseq = cseq.unwrap_or_else(|| {
            self.next_cseq += 1;
            self.next_cseq - 1
        });
        let mut h = Headers::new();
        h.push(
            "Via",
            format!(
                "SIP/2.0/UDP {};branch=z9hG4bK{}{method}{cseq}",
                self.far, self.call_id
            ),
        );
        h.push("Max-Forwards", "70");
        h.push("From", &self.from);
        h.push("To", &self.to);
        h.push("Call-ID", &self.call_id);
        h.push("CSeq", format!("{cseq} {method}"));
        h.push("Contact", format!("<sip:far@{}>", self.far));
        if !body.is_empty() {
            h.push("Content-Type", "application/sdp");
        }
        h.push("Content-Length", body.len().to_string());
        let bytes = SipMessage::Request(Request {
            method,
            uri: self.uri.clone(),
            headers: h,
            body: Bytes::copy_from_slice(body.as_bytes()),
        })
        .to_bytes();
        (cseq, bytes)
    }
}

// ---- the call under test -----------------------------------------------------------------

/// How a test wants its call.
#[derive(Clone, Copy)]
struct Options {
    /// The media timeout of our client.
    limit: Duration,
    /// Video on both sides.
    video: bool,
}

impl Options {
    fn audio() -> Options {
        Options {
            limit: Duration::from_secs(30),
            video: false,
        }
    }
}

enum Running {
    Caller {
        task: JoinHandle<Result<CallReport, CallError>>,
        progress: mpsc::UnboundedReceiver<CallProgress>,
    },
    Listener {
        task: JoinHandle<Result<(), ListenError>>,
        progress: mpsc::UnboundedReceiver<ListenProgress>,
    },
}

/// The report of a finished call and what it told its user about the hold.
struct Finished {
    report: CallReport,
    events: Vec<Event>,
}

/// An answered and acknowledged call whose far end is scripted.
struct Call {
    far: Far,
    dialog: Dialog,
    /// The far end's audio and, with video, video sockets.
    audio: Media,
    video: Option<Arc<Media>>,
    /// The ports our client receives on.
    our_audio: u16,
    our_video: Option<u16>,
    /// The `o=` version of the far end's latest description.
    version: u64,
    /// The `o=` version of the first description our client sent.
    first_version: u64,
    running: Running,
}

fn video_options(enabled: bool) -> VideoOptions {
    VideoOptions {
        source: if enabled {
            VideoSource::Camera
        } else {
            VideoSource::None
        },
        // No keyframe by the interval inside a test: a keyframe is a resume's doing.
        keyframe_interval: 100_000,
        ..VideoOptions::default()
    }
}

async fn client() -> Client {
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    Client::new(Driver::start_with_timers(t, fast_timers()))
}

fn account(user: &str, far: &Far) -> Account {
    Account {
        outbound_proxy: None,
        user: user.into(),
        password: "secret".into(),
        domain: "127.0.0.1".into(),
        port: far.addr.port(),
        transport: Transport::Udp,
    }
}

impl Call {
    async fn start(role: Role, options: Options) -> Call {
        let audio = Media::bind().await;
        let video = if options.video {
            Some(Arc::new(Media::bind().await))
        } else {
            None
        };
        let video_port = video.as_ref().map(|m| m.port());
        match role {
            Role::Caller => {
                let far = far(Some((audio.port(), video_port))).await;
                let client = client().await;
                let account = account("1001", &far);
                let call_options = CallOptions {
                    target: "1003".into(),
                    duration: Duration::from_secs(60),
                    audio_source: wisesip_core::AudioSourceSpec::Tone(440),
                    audio_sink: wisesip_core::AudioSinkSpec::Null,
                    media_timeout: options.limit,
                    dtmf: String::new(),
                    dtmf_at: Duration::ZERO,
                    hold_at: None,
                    hold_for: Duration::from_secs(3),
                    session_expires: None,
                    cancel_after: None,
                    answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
                };
                let (tx, progress) = mpsc::unbounded_channel();
                let video_opts = video_options(options.video);
                let task = tokio::spawn(async move {
                    client
                        .call_with_video(account, call_options, video_opts, tx)
                        .await
                });
                let invite = far.wait_for(Method::Invite).await;
                // The client has answered our 200 with its ACK once the call is up.
                far.wait_for(Method::Ack).await;
                let offer = wisesip_sdp::parse(&invite.body).expect("an offer");
                let ok = far.invite_ok.lock().await.clone().expect("we answered");
                let dialog = Dialog {
                    far: far.addr,
                    call_id: invite.headers.call_id().unwrap().to_string(),
                    from: ok.headers.get("To").unwrap().to_string(),
                    to: invite.headers.get("From").unwrap().to_string(),
                    uri: invite.headers.contact().unwrap().remove(0).uri,
                    next_cseq: 1,
                };
                Call {
                    far,
                    dialog,
                    audio,
                    video,
                    our_audio: offer.media[0].port,
                    our_video: offer.media.get(1).map(|m| m.port),
                    version: FIRST_VERSION,
                    first_version: offer.origin.session_version,
                    running: Running::Caller { task, progress },
                }
            }
            Role::Listener => {
                let far = far(None).await;
                let client = client().await;
                let account = account("1003", &far);
                let listen_options = ListenOptions {
                    auto_answer: true,
                    answer_after: Duration::ZERO,
                    reject: None,
                    reject_after: Duration::ZERO,
                    max_calls: Some(1),
                    audio_source: wisesip_core::AudioSourceSpec::Tone(440),
                    audio_sink: wisesip_core::AudioSinkSpec::Null,
                    media_timeout: options.limit,
                    dtmf: String::new(),
                    dtmf_at: Duration::ZERO,
                    hold_at: None,
                    hold_for: Duration::from_secs(3),
                    session_expires: None,
                };
                let (tx, mut progress) = mpsc::unbounded_channel();
                let video_opts = video_options(options.video);
                let task = tokio::spawn(async move {
                    client
                        .listen_with_video(
                            account,
                            listen_options,
                            video_opts,
                            std::future::pending(),
                            tx,
                        )
                        .await
                });
                assert!(matches!(
                    progress.recv().await,
                    Some(ListenProgress::Registered { .. })
                ));
                assert_eq!(progress.recv().await, Some(ListenProgress::Listening));
                let mut dialog = Dialog {
                    far: far.addr,
                    call_id: "c1".into(),
                    from: "<sip:1001@127.0.0.1>;tag=caller1".into(),
                    to: "<sip:1003@127.0.0.1>".into(),
                    uri: Uri::new("sip:1003@127.0.0.1"),
                    next_cseq: 1,
                };
                let offer = sdp(FIRST_VERSION, audio.port(), video_port, "sendrecv");
                far.send(&dialog.request(Method::Invite, None, &offer).1)
                    .await;
                let (_, ok) = far.wait_for_final(1).await;
                assert_eq!(ok.status, 200);
                dialog.to = ok.headers.get("To").unwrap().to_string();
                dialog.uri = ok.headers.contact().unwrap().remove(0).uri;
                far.send(&dialog.request(Method::Ack, Some(1), "").1).await;
                let answer = wisesip_sdp::parse(&ok.body).expect("an answer");
                Call {
                    far,
                    dialog,
                    audio,
                    video,
                    our_audio: answer.media[0].port,
                    our_video: answer.media.get(1).map(|m| m.port).filter(|p| *p != 0),
                    version: FIRST_VERSION,
                    first_version: answer.origin.session_version,
                    running: Running::Listener { task, progress },
                }
            }
        }
    }

    /// Send a re-INVITE offering `direction` on every line, with our media at `audio_port` and
    /// the far end's video where it was, and wait for the client's final response.
    async fn reinvite(&mut self, direction: &str, audio_port: u16) -> Answer {
        self.version += 1;
        let video_port = self.video.as_ref().map(|m| m.port());
        let offer = sdp(self.version, audio_port, video_port, direction);
        self.reinvite_with(&offer).await
    }

    async fn reinvite_with(&mut self, offer: &str) -> Answer {
        let (cseq, bytes) = self.dialog.request(Method::Invite, None, offer);
        let sent_at = Instant::now();
        self.far.send(&bytes).await;
        let (at, response) = self.far.wait_for_final(cseq).await;
        Answer {
            cseq,
            sent_at,
            at,
            response,
        }
    }

    async fn ack(&mut self, answer: &Answer) {
        let (_, bytes) = self.dialog.request(Method::Ack, Some(answer.cseq), "");
        self.far.send(&bytes).await;
    }

    /// The far end holds: `sendonly` on every line. Acknowledged.
    async fn hold(&mut self) -> Answer {
        let port = self.audio.port();
        let answer = self.reinvite("sendonly", port).await;
        assert_eq!(answer.response.status, 200, "{:?}", answer.response);
        self.ack(&answer).await;
        answer
    }

    /// The far end resumes: `sendrecv` on every line, its audio at `audio_port`. Acknowledged.
    async fn resume_at(&mut self, audio_port: u16) -> Answer {
        let answer = self.reinvite("sendrecv", audio_port).await;
        assert_eq!(answer.response.status, 200, "{:?}", answer.response);
        self.ack(&answer).await;
        answer
    }

    async fn resume(&mut self) -> Answer {
        let port = self.audio.port();
        self.resume_at(port).await
    }

    /// The far end hangs up.
    async fn bye(&mut self) {
        let (_, bytes) = self.dialog.request(Method::Bye, None, "");
        self.far.send(&bytes).await;
    }

    /// Wait for the call to end and read its report.
    async fn finished(self) -> (Far, Finished) {
        let far = self.far;
        let events = |steps: Vec<Option<Event>>| steps.into_iter().flatten().collect::<Vec<_>>();
        let finished = match self.running {
            Running::Caller { task, mut progress } => {
                let report = tokio::time::timeout(Duration::from_secs(8), task)
                    .await
                    .expect("the call returns")
                    .unwrap()
                    .expect("the call succeeds");
                let mut steps = Vec::new();
                while let Ok(step) = progress.try_recv() {
                    steps.push(match step {
                        CallProgress::RemoteHold => Some(Event::Hold),
                        CallProgress::RemoteResume => Some(Event::Resume),
                        _ => None,
                    });
                }
                Finished {
                    report,
                    events: events(steps),
                }
            }
            Running::Listener { task, mut progress } => {
                tokio::time::timeout(Duration::from_secs(8), task)
                    .await
                    .expect("listen returns")
                    .unwrap()
                    .expect("listen succeeds");
                let mut report = None;
                let mut steps = Vec::new();
                while let Ok(step) = progress.try_recv() {
                    steps.push(match step {
                        ListenProgress::RemoteHold => Some(Event::Hold),
                        ListenProgress::RemoteResume => Some(Event::Resume),
                        ListenProgress::Ended(ended) => {
                            report = Some(ended);
                            None
                        }
                        _ => None,
                    });
                }
                Finished {
                    report: report.expect("the call ended"),
                    events: events(steps),
                }
            }
        };
        (far, finished)
    }

    /// The far end hangs up and the call ends.
    async fn hang_up(mut self) -> Finished {
        self.bye().await;
        self.finished().await.1
    }
}

/// A final response to a re-INVITE.
struct Answer {
    cseq: u32,
    /// When the far end sent the re-INVITE.
    sent_at: Instant,
    /// When its final response arrived.
    at: Instant,
    response: Response,
}

impl Answer {
    fn description(&self) -> wisesip_sdp::SessionDescription {
        wisesip_sdp::parse(&self.response.body).expect("an SDP answer")
    }

    fn audio_direction(&self) -> Direction {
        let answer = self.description();
        answer.direction(&answer.media[0])
    }
}

/// Wait `ms` milliseconds.
async fn wait(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// The first 200 repeats and the resume's packets are told apart from the hold's by time: a
/// packet that left us before our 200 may still be read after it, so a window starts a little
/// after the 200.
const SKEW: Duration = Duration::from_millis(30);

// ---- tests -------------------------------------------------------------------------------

#[tokio::test]
async fn a_held_call_sends_no_rtp_but_goes_on_with_rtcp_and_answers_recvonly() {
    for role in ROLES {
        let mut call = Call::start(role, Options::audio()).await;
        call.audio.send_rtp(call.our_audio, 5).await;
        wait(800).await;
        let before = Instant::now();
        assert!(
            !call
                .audio
                .rtp_between(before - Duration::from_millis(600), before)
                .await
                .is_empty(),
            "{role:?}: our audio flows before the hold"
        );

        let hold = call.hold().await;
        // RFC 3264 section 6.1: the counterpart of `sendonly`; a changed description has the
        // next version (section 8).
        assert_eq!(hold.audio_direction(), Direction::RecvOnly, "{role:?}");
        assert_eq!(
            hold.description().origin.session_version,
            call.first_version + 1,
            "{role:?}"
        );

        wait(3000).await;
        let until = Instant::now();
        let leaked = call.audio.rtp_between(hold.at + SKEW, until).await;
        assert_eq!(leaked.len(), 0, "{role:?}: RTP sent while held");
        assert!(
            call.audio.rtcp_between(hold.at + SKEW, until).await >= 1,
            "{role:?}: RTCP goes on while held"
        );

        // A BYE during the hold ends the call as usual.
        let finished = call.hang_up().await;
        let report = finished.report;
        assert_eq!(report.reason, EndReason::RemoteBye, "{role:?}");
        assert_eq!(finished.events, [Event::Hold], "{role:?}");
        assert_eq!(report.remote_holds, 1, "{role:?}");
        assert_eq!(report.remote_hold_rtp_sent, 0, "{role:?}");
        assert_eq!(
            (report.holds, report.hold_ms, report.hold_rtp_sent),
            (0, 0, 0)
        );
        assert_eq!(report.rtp_received_after_resume, 0, "{role:?}: no resume");
    }
}

/// The marker bit, the sequence number and the timestamp of an RTP packet.
fn header(packet: &[u8]) -> (bool, u16, u32) {
    (
        packet[1] & 0x80 != 0,
        u16::from_be_bytes([packet[2], packet[3]]),
        u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]),
    )
}

#[tokio::test]
async fn audio_resumes_after_the_far_end_resumes_with_the_marker_bit_on_the_first_packet() {
    for role in ROLES {
        let started = Instant::now();
        let mut call = Call::start(role, Options::audio()).await;
        wait(300).await;
        let hold = call.hold().await;
        wait(400).await;
        let resume = call.resume().await;
        assert_eq!(resume.audio_direction(), Direction::SendRecv, "{role:?}");
        wait(600).await;

        let before = call.audio.rtp_between(started, hold.at + SKEW).await;
        let last_before = header(before.last().expect("audio before the hold"));
        let after = call.audio.rtp_between(resume.sent_at, Instant::now()).await;
        assert!(
            after.len() >= 15,
            "{role:?}: {} packets after the resume",
            after.len()
        );
        let first = header(&after[0]);
        assert!(
            first.0,
            "{role:?}: the first packet after the resume has the marker bit"
        );
        assert!(
            after[1..].iter().all(|p| !header(p).0),
            "{role:?}: only the first has it"
        );
        // The sequence goes on, and the timestamp has moved on by the 400 ms (3200 samples at
        // 8 kHz) the hold lasted, besides the frame.
        assert_eq!(first.1, last_before.1.wrapping_add(1), "{role:?}");
        assert!(
            first.2.wrapping_sub(last_before.2) >= 3200 + 160,
            "{role:?}: timestamp moved {}",
            first.2.wrapping_sub(last_before.2)
        );

        let finished = call.hang_up().await;
        assert_eq!(finished.events, [Event::Hold, Event::Resume], "{role:?}");
        assert_eq!(finished.report.remote_holds, 1, "{role:?}");
        assert_eq!(finished.report.remote_hold_rtp_sent, 0, "{role:?}");
    }
}

#[tokio::test]
async fn an_audio_only_call_counts_the_packets_received_after_the_resume_and_no_pictures() {
    for role in ROLES {
        let mut call = Call::start(role, Options::audio()).await;
        call.audio.send_rtp(call.our_audio, 5).await;
        call.hold().await;
        wait(200).await;
        call.resume().await;
        call.audio.send_rtp(call.our_audio, 10).await;
        wait(100).await;

        let report = call.hang_up().await.report;
        assert_eq!(report.stats.received, 15, "{role:?}");
        assert_eq!(report.rtp_received_after_resume, 10, "{role:?}");
        assert!(report.video.is_none(), "{role:?}");
        assert_eq!(report.video_decoded_after_resume, 0, "{role:?}");
    }
}

#[tokio::test]
async fn a_resume_offer_that_names_a_new_rtp_port_gets_our_media_there() {
    for role in ROLES {
        let moved = Media::bind().await;
        let mut call = Call::start(role, Options::audio()).await;
        wait(300).await;
        call.hold().await;
        wait(200).await;
        let resume = call.resume_at(moved.port()).await;
        wait(500).await;

        let now = Instant::now();
        let there = moved.rtp_between(resume.sent_at, now).await;
        assert!(
            there.len() >= 10,
            "{role:?}: {} packets on the new port",
            there.len()
        );
        assert!(
            header(&there[0]).0,
            "{role:?}: it starts with the marker bit"
        );
        let old = call.audio.rtp_between(resume.sent_at, now).await;
        assert_eq!(old.len(), 0, "{role:?}: nothing goes to the old port");
        call.hang_up().await;
    }
}

#[tokio::test]
async fn a_one_second_media_limit_does_not_end_a_three_second_hold_and_applies_again_after_it() {
    for role in ROLES {
        let mut call = Call::start(
            role,
            Options {
                limit: Duration::from_secs(1),
                video: false,
            },
        )
        .await;
        wait(300).await;
        call.hold().await;
        // The far end sends nothing at all, for three times the limit.
        wait(3000).await;
        assert!(
            call.far.requests_of(Method::Bye).await.is_empty(),
            "{role:?}: the call was ended while held"
        );

        // Resumed and silent: the limit counts from the resume, not from before the hold.
        let resume = call.resume().await;
        let (far, finished) = call.finished().await;
        assert_eq!(finished.report.reason, EndReason::MediaTimeout, "{role:?}");
        let byes = far.requests_of(Method::Bye).await;
        assert_eq!(byes.len(), 1, "{role:?}: one BYE");
        let silent = byes[0].0.duration_since(resume.at);
        assert!(
            silent >= Duration::from_millis(900),
            "{role:?}: the BYE came {silent:?} after the resume"
        );
    }
}

#[tokio::test]
async fn the_200_to_a_re_invite_is_repeated_until_the_ack_comes_and_then_no_more() {
    for role in ROLES {
        let mut call = Call::start(role, Options::audio()).await;
        wait(200).await;
        let port = call.audio.port();
        let hold = call.reinvite("sendonly", port).await;
        assert_eq!(hold.response.status, 200, "{role:?}");
        // No ACK yet: the timers of the test (T1 = 20 ms) repeat it.
        wait(400).await;
        let repeated = call.far.oks_to(hold.cseq).await.len();
        assert!(repeated >= 3, "{role:?}: the 200 came {repeated} times");

        call.ack(&hold).await;
        wait(200).await;
        let at_ack = call.far.oks_to(hold.cseq).await.len();
        wait(400).await;
        assert_eq!(
            call.far.oks_to(hold.cseq).await.len(),
            at_ack,
            "{role:?}: repeats after the ACK"
        );
        assert!(
            call.far.requests_of(Method::Bye).await.is_empty(),
            "{role:?}"
        );

        let finished = call.hang_up().await;
        assert_eq!(finished.report.reason, EndReason::RemoteBye, "{role:?}");
        assert_eq!(finished.events, [Event::Hold], "{role:?}");
    }
}

#[tokio::test]
async fn a_200_to_a_re_invite_that_is_never_acknowledged_ends_the_call_with_a_bye() {
    for role in ROLES {
        let mut call = Call::start(role, Options::audio()).await;
        wait(200).await;
        let port = call.audio.port();
        let hold = call.reinvite("sendonly", port).await;
        assert_eq!(hold.response.status, 200, "{role:?}");

        // 64 * T1 = 1.3 s later: the BYE.
        let (far, finished) = call.finished().await;
        assert_eq!(finished.report.reason, EndReason::NoAck, "{role:?}");
        let byes = far.requests_of(Method::Bye).await;
        assert_eq!(byes.len(), 1, "{role:?}: one BYE");
        assert!(far.oks_to(hold.cseq).await.len() >= 5, "{role:?}");
    }
}

#[tokio::test]
async fn an_offer_we_cannot_take_is_refused_with_488_and_the_media_goes_on() {
    for role in ROLES {
        let mut call = Call::start(role, Options::audio()).await;
        wait(300).await;
        // Opus only: no format of ours.
        let offer = format!(
            "v=0\r\no=- 5 6 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
             m=audio {} RTP/AVP 107\r\na=rtpmap:107 opus/48000/2\r\na=sendonly\r\n",
            call.audio.port()
        );
        let refused = call.reinvite_with(&offer).await;
        assert_eq!(refused.response.status, 488, "{role:?}");
        wait(400).await;
        let flowing = call.audio.rtp_between(refused.at, Instant::now()).await;
        assert!(flowing.len() >= 10, "{role:?}: {} packets", flowing.len());

        let finished = call.hang_up().await;
        assert_eq!(finished.report.reason, EndReason::RemoteBye, "{role:?}");
        assert_eq!(finished.events, [], "{role:?}");
        assert_eq!(finished.report.remote_holds, 0, "{role:?}");
    }
}

#[tokio::test]
async fn a_held_call_with_video_sends_no_video_rtp_and_restarts_it_with_a_keyframe() {
    for role in ROLES {
        let started = Instant::now();
        let mut call = Call::start(
            role,
            Options {
                limit: Duration::from_secs(30),
                video: true,
            },
        )
        .await;
        let video = call.video.clone().expect("a video call");
        assert!(call.our_video.is_some(), "{role:?}: the video was accepted");
        wait(800).await;
        assert!(
            !video.rtp_between(started, Instant::now()).await.is_empty(),
            "{role:?}: video flows before the hold"
        );

        let hold = call.hold().await;
        let answer = hold.description();
        assert_eq!(
            answer.direction(&answer.media[1]),
            Direction::RecvOnly,
            "{role:?}: the video line is held too"
        );
        wait(600).await;
        let until = Instant::now();
        assert_eq!(
            video.rtp_between(hold.at + SKEW, until).await.len(),
            0,
            "{role:?}: video RTP while held"
        );
        assert_eq!(
            call.audio.rtp_between(hold.at + SKEW, until).await.len(),
            0,
            "{role:?}: audio RTP while held"
        );

        let resume = call.resume().await;
        wait(800).await;
        let now = Instant::now();
        assert!(
            video.rtp_between(resume.sent_at, now).await.len() >= 5,
            "{role:?}: video flows again"
        );
        assert!(
            call.audio.rtp_between(resume.sent_at, now).await.len() >= 10,
            "{role:?}: audio flows again"
        );

        let report = call.hang_up().await.report;
        assert_eq!(report.remote_holds, 1, "{role:?}");
        assert_eq!(report.remote_hold_rtp_sent, 0, "{role:?}");
        // The first picture of the call, and the first after the resume; the interval is far.
        assert_eq!(
            report.video.expect("video stats").stats.keyframes_sent,
            2,
            "{role:?}"
        );
    }
}

/// How soon after the far end's resume is answered our RTCP report must be on its way.
const REPORT_WITHIN: Duration = Duration::from_millis(200);

#[tokio::test]
async fn an_rtcp_report_reaches_the_far_end_within_200_ms_of_its_resume_being_answered() {
    for role in ROLES {
        let mut call = Call::start(role, Options::audio()).await;
        wait(300).await;
        call.hold().await;
        wait(200).await;
        // The regular first report is not due for seconds yet.
        let resume = call.resume().await;
        let until = resume.at + Duration::from_millis(600);
        tokio::time::sleep_until(until.into()).await;
        wait(50).await;

        assert!(
            call.audio
                .rtcp_between(resume.sent_at, resume.at + REPORT_WITHIN)
                .await
                >= 1,
            "{role:?}: no RTCP report within 200 ms of the resume"
        );
        // The report at +250 ms follows, in case the far end learned our address late.
        assert!(
            call.audio.rtcp_between(resume.sent_at, until).await >= 2,
            "{role:?}: fewer than two RTCP reports within 600 ms of the resume"
        );
        call.hang_up().await;
    }
}

#[tokio::test]
async fn a_resume_offer_that_names_a_new_port_gets_the_rtcp_report_on_the_port_above_it() {
    for role in ROLES {
        let moved = Media::bind().await;
        let mut call = Call::start(role, Options::audio()).await;
        wait(300).await;
        call.hold().await;
        wait(200).await;
        let resume = call.resume_at(moved.port()).await;
        let until = resume.at + REPORT_WITHIN;
        tokio::time::sleep_until(until.into()).await;
        wait(50).await;

        assert!(
            moved.rtcp_between(resume.sent_at, until).await >= 1,
            "{role:?}: no RTCP report on the new port"
        );
        assert_eq!(
            call.audio
                .rtcp_between(resume.sent_at, Instant::now())
                .await,
            0,
            "{role:?}: no report to the old port"
        );
        call.hang_up().await;
    }
}
