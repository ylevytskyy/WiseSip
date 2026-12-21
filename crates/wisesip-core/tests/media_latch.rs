//! Each media socket of a call takes datagrams only from the first address it hears from, over
//! real loopback sockets: a real `Client` as caller and as listener against a scripted far end,
//! with strangers that send to our ports from sockets of their own. Every test runs in both
//! roles.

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
    Account, CallError, CallOptions, CallProgress, CallReport, Client, Driver, EndReason,
    ListenError, ListenOptions, ListenProgress, Transport, UdpTransport, VideoOptions, VideoSource,
};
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

/// An RTP socket on an even port and the RTCP socket above it, each read and thrown away so
/// that nothing we send to them is refused.
struct Media {
    rtp: Arc<UdpSocket>,
    rtcp: Arc<UdpSocket>,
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
            for socket in [rtp.clone(), rtcp.clone()] {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 2048];
                    while socket.recv_from(&mut buf).await.is_ok() {}
                });
            }
            return Media { rtp, rtcp };
        }
    }

    fn port(&self) -> u16 {
        self.rtp.local_addr().unwrap().port()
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

/// The report of a finished call.
struct Finished {
    report: CallReport,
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
        self.far.send(&bytes).await;
        let (_, response) = self.far.wait_for_final(cseq).await;
        Answer { cseq, response }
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
        let finished = match self.running {
            Running::Caller { task, progress } => {
                let report = tokio::time::timeout(Duration::from_secs(8), task)
                    .await
                    .expect("the call returns")
                    .unwrap()
                    .expect("the call succeeds");
                drop(progress);
                Finished { report }
            }
            Running::Listener { task, mut progress } => {
                tokio::time::timeout(Duration::from_secs(8), task)
                    .await
                    .expect("listen returns")
                    .unwrap()
                    .expect("listen succeeds");
                let mut report = None;
                while let Ok(step) = progress.try_recv() {
                    if let ListenProgress::Ended(ended) = step {
                        report = Some(ended);
                    }
                }
                Finished {
                    report: report.expect("the call ended"),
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
    response: Response,
}

/// Wait `ms` milliseconds.
async fn wait(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

// ---- datagrams ---------------------------------------------------------------------------

/// A receiver report from SSRC 7 with no blocks: a valid RTCP packet.
const RECEIVER_REPORT: [u8; 8] = [0x80, 0xC9, 0x00, 0x01, 0, 0, 0, 7];

/// A packet of the video stream (payload type 96, SSRC 8) holding one small slice.
fn video_rtp(sequence: u16) -> Vec<u8> {
    let mut packet = vec![0x80, 96];
    packet.extend_from_slice(&sequence.to_be_bytes());
    packet.extend_from_slice(&(u32::from(sequence) * 6000).to_be_bytes());
    packet.extend_from_slice(&8u32.to_be_bytes());
    packet.extend_from_slice(&[0x41, 0x9A, 0x00, 0x00]);
    packet
}

/// A socket of an address nobody agreed to take media from.
async fn stranger() -> UdpSocket {
    UdpSocket::bind(LOOPBACK).await.unwrap()
}

/// Send each of `packets` from `from` to `port` on loopback, a few milliseconds apart.
async fn send(from: &UdpSocket, port: u16, packets: impl IntoIterator<Item = Vec<u8>>) {
    for packet in packets {
        from.send_to(&packet, ("127.0.0.1", port)).await.unwrap();
        wait(4).await;
    }
}

fn audio_rtp(sequences: std::ops::Range<u16>) -> Vec<Vec<u8>> {
    sequences.map(rtp).collect()
}

fn video_rtps(sequences: std::ops::Range<u16>) -> Vec<Vec<u8>> {
    sequences.map(video_rtp).collect()
}

fn reports(count: usize) -> Vec<Vec<u8>> {
    vec![RECEIVER_REPORT.to_vec(); count]
}

impl Options {
    fn with_video() -> Options {
        Options {
            video: true,
            ..Options::audio()
        }
    }
}

/// Let what was sent be read, then end the call from the far end and take its report. The video
/// thread reads its sockets between pictures, and the first picture of a test build takes up to
/// a second and a half to encode, so a call with video needs that long.
async fn report_after_settling(call: Call) -> CallReport {
    wait(2000).await;
    call.hang_up().await.report
}

// ---- tests -------------------------------------------------------------------------------

#[tokio::test]
async fn datagrams_from_a_stranger_to_all_four_ports_are_counted_and_reach_no_stream() {
    for role in ROLES {
        let call = Call::start(role, Options::with_video()).await;
        let (audio, video) = (call.our_audio, call.our_video.expect("a video line"));
        let peer_video = call.video.clone().expect("far video");
        // The far end is heard first on each of the four sockets.
        send(&call.audio.rtp, audio, audio_rtp(0..10)).await;
        send(&call.audio.rtcp, audio + 1, reports(1)).await;
        send(&peer_video.rtp, video, video_rtps(0..10)).await;
        send(&peer_video.rtcp, video + 1, reports(1)).await;
        wait(100).await;

        let stranger = stranger().await;
        send(&stranger, audio, audio_rtp(100..105)).await;
        send(&stranger, audio + 1, reports(2)).await;
        send(&stranger, video, video_rtps(100..104)).await;
        send(&stranger, video + 1, reports(3)).await;

        let report = report_after_settling(call).await;
        let video = report.video.as_deref().expect("video stats");
        assert_eq!(report.rtp_foreign, 14, "{role:?}");
        assert_eq!(report.stats.received, 10, "{role:?}");
        assert_eq!(report.stats.rtcp_received, 1, "{role:?}");
        assert_eq!(report.stats.dropped, 0, "{role:?}");
        assert_eq!(video.stats.rtp_received, 10, "{role:?}");
        assert_eq!(video.stats.rtcp_received, 1, "{role:?}");
        assert_eq!(video.stats.rtp_dropped, 0, "{role:?}");
    }
}

#[tokio::test]
async fn a_peer_whose_packets_come_from_another_address_than_its_sdp_names_is_received() {
    for role in ROLES {
        let call = Call::start(role, Options::with_video()).await;
        let (audio, video) = (call.our_audio, call.our_video.expect("a video line"));
        // Behind address translation: every packet comes from a socket the SDP does not name.
        let (rtp, rtcp) = (stranger().await, stranger().await);
        let (video_rtp_from, video_rtcp_from) = (stranger().await, stranger().await);
        send(&rtp, audio, audio_rtp(0..10)).await;
        send(&rtcp, audio + 1, reports(1)).await;
        send(&video_rtp_from, video, video_rtps(0..10)).await;
        send(&video_rtcp_from, video + 1, reports(1)).await;

        let report = report_after_settling(call).await;
        let video = report.video.as_deref().expect("video stats");
        assert_eq!(report.stats.received, 10, "{role:?}");
        assert_eq!(report.stats.rtcp_received, 1, "{role:?}");
        assert_eq!(video.stats.rtp_received, 10, "{role:?}");
        assert_eq!(video.stats.rtcp_received, 1, "{role:?}");
        assert_eq!(report.rtp_foreign, 0, "{role:?}");
    }
}

#[tokio::test]
async fn a_peer_that_moved_to_a_new_port_in_a_re_invite_is_received_and_the_old_port_is_foreign() {
    for role in ROLES {
        let mut call = Call::start(role, Options::audio()).await;
        let audio = call.our_audio;
        send(&call.audio.rtp, audio, audio_rtp(0..5)).await;
        wait(50).await;

        let moved = Media::bind().await;
        call.resume_at(moved.port()).await;
        wait(100).await;
        // The new address is heard first and takes the lock.
        send(&moved.rtp, audio, audio_rtp(5..10)).await;
        wait(50).await;
        // What the old address sends now is a stranger's.
        send(&call.audio.rtp, audio, audio_rtp(10..14)).await;

        let report = report_after_settling(call).await;
        assert_eq!(report.stats.received, 10, "{role:?}");
        assert_eq!(report.rtp_foreign, 4, "{role:?}");
    }
}

#[tokio::test]
async fn the_lock_is_kept_through_a_hold_and_a_resume_that_move_no_address() {
    for role in ROLES {
        let mut call = Call::start(role, Options::audio()).await;
        let audio = call.our_audio;
        send(&call.audio.rtp, audio, audio_rtp(0..5)).await;
        call.hold().await;
        wait(100).await;
        // The hold moved no address: the lock stays with the far end.
        send(&call.audio.rtp, audio, audio_rtp(5..10)).await;
        let stranger = stranger().await;
        send(&stranger, audio, audio_rtp(100..103)).await;
        wait(50).await;
        call.resume().await;
        wait(100).await;
        send(&call.audio.rtp, audio, audio_rtp(10..15)).await;
        send(&stranger, audio, audio_rtp(103..105)).await;

        let report = report_after_settling(call).await;
        assert_eq!(report.stats.received, 15, "{role:?}");
        assert_eq!(report.rtp_foreign, 5, "{role:?}");
    }
}

#[tokio::test]
async fn the_address_the_sdp_names_takes_the_lock_from_one_heard_before_it() {
    // A PBX behind address translation can send its first packets from a socket of its own,
    // before it has heard us (T40); the lock then moves, once, to the address the SDP names.
    // The known limit of a lock without authentication stays for the rest (SRTP and ICE are later).
    for role in ROLES {
        let call = Call::start(role, Options::audio()).await;
        let audio = call.our_audio;
        let early = stranger().await;
        send(&early, audio, audio_rtp(0..5)).await;
        wait(50).await;
        send(&call.audio.rtp, audio, audio_rtp(5..9)).await;
        wait(50).await;
        // The lock is on the named address now and does not move back.
        send(&early, audio, audio_rtp(100..103)).await;

        let report = report_after_settling(call).await;
        assert_eq!(report.stats.received, 9, "{role:?}");
        assert_eq!(report.rtp_foreign, 3, "{role:?}");
    }
}

#[tokio::test]
async fn garbage_from_the_address_the_sdp_names_does_not_take_the_lock() {
    for role in ROLES {
        let call = Call::start(role, Options::audio()).await;
        let audio = call.our_audio;
        let early = stranger().await;
        send(&early, audio, audio_rtp(0..5)).await;
        wait(50).await;
        send(&call.audio.rtp, audio, vec![vec![0u8; 3]; 2]).await;
        wait(50).await;
        send(&early, audio, audio_rtp(5..8)).await;

        let report = report_after_settling(call).await;
        assert_eq!(report.stats.received, 8, "{role:?}");
        assert_eq!(report.rtp_foreign, 2, "{role:?}");
    }
}

#[tokio::test]
async fn the_address_the_sdp_names_takes_the_lock_on_all_four_sockets() {
    for role in ROLES {
        let call = Call::start(role, Options::with_video()).await;
        let (audio, video) = (call.our_audio, call.our_video.expect("a video line"));
        let peer_video = call.video.clone().expect("far video");
        let (rtp, rtcp) = (stranger().await, stranger().await);
        let (video_rtp_from, video_rtcp_from) = (stranger().await, stranger().await);
        send(&rtp, audio, audio_rtp(0..3)).await;
        send(&rtcp, audio + 1, reports(1)).await;
        send(&video_rtp_from, video, video_rtps(0..3)).await;
        send(&video_rtcp_from, video + 1, reports(1)).await;
        wait(100).await;
        send(&call.audio.rtp, audio, audio_rtp(3..8)).await;
        send(&call.audio.rtcp, audio + 1, reports(2)).await;
        send(&peer_video.rtp, video, video_rtps(3..8)).await;
        send(&peer_video.rtcp, video + 1, reports(2)).await;

        let report = report_after_settling(call).await;
        let video = report.video.as_deref().expect("video stats");
        assert_eq!(report.stats.received, 8, "{role:?}");
        assert_eq!(report.stats.rtcp_received, 3, "{role:?}");
        assert_eq!(video.stats.rtp_received, 8, "{role:?}");
        assert_eq!(video.stats.rtcp_received, 3, "{role:?}");
        assert_eq!(report.rtp_foreign, 0, "{role:?}");
    }
}

#[tokio::test]
async fn a_strangers_packets_do_not_postpone_the_media_timeout() {
    for role in ROLES {
        let call = Call::start(
            role,
            Options {
                limit: Duration::from_secs(1),
                video: false,
            },
        )
        .await;
        let audio = call.our_audio;
        // The far end is heard once and then falls silent; a stranger keeps sending.
        send(&call.audio.rtp, audio, audio_rtp(0..3)).await;
        let silent_since = Instant::now();
        let noise = tokio::spawn(async move {
            let stranger = stranger().await;
            for sequence in 100..130 {
                let _ = stranger.send_to(&rtp(sequence), ("127.0.0.1", audio)).await;
                wait(100).await;
            }
        });

        let (_, finished) = call.finished().await;
        let elapsed = silent_since.elapsed();
        noise.abort();
        assert_eq!(finished.report.reason, EndReason::MediaTimeout, "{role:?}");
        assert!(
            elapsed < Duration::from_millis(2500),
            "{role:?}: ended after {elapsed:?}"
        );
        assert!(finished.report.rtp_foreign >= 1, "{role:?}");
    }
}

/// A datagram that is neither RTP nor RTCP (its version bits are 1).
fn garbage(n: usize) -> Vec<Vec<u8>> {
    vec![b"this is not a media packet".to_vec(); n]
}

#[tokio::test]
async fn a_datagram_that_is_not_media_does_not_lock_any_of_the_four_sockets() {
    for role in ROLES {
        let call = Call::start(role, Options::with_video()).await;
        let (audio, video) = (call.our_audio, call.our_video.expect("a video line"));
        let peer_video = call.video.clone().expect("far video");
        // Noise arrives before the far end is heard on each of the four sockets.
        let stranger = stranger().await;
        send(&stranger, audio, garbage(2)).await;
        send(&stranger, audio + 1, garbage(1)).await;
        send(&stranger, video, garbage(2)).await;
        send(&stranger, video + 1, garbage(3)).await;
        send(&call.audio.rtp, audio, audio_rtp(0..10)).await;
        send(&call.audio.rtcp, audio + 1, reports(1)).await;
        send(&peer_video.rtp, video, video_rtps(0..10)).await;
        send(&peer_video.rtcp, video + 1, reports(1)).await;

        let report = report_after_settling(call).await;
        let video = report.video.as_deref().expect("video stats");
        assert_eq!(report.stats.received, 10, "{role:?}");
        assert_eq!(report.stats.rtcp_received, 1, "{role:?}");
        assert_eq!(video.stats.rtp_received, 10, "{role:?}");
        assert_eq!(video.stats.rtcp_received, 1, "{role:?}");
        assert_eq!(report.rtp_foreign, 8, "{role:?}");
    }
}

#[tokio::test]
async fn a_re_invite_that_changes_no_address_keeps_the_lock() {
    for role in ROLES {
        let mut call = Call::start(role, Options::audio()).await;
        let audio = call.our_audio;
        send(&call.audio.rtp, audio, audio_rtp(0..5)).await;
        // A session refresh: the same ports, the same directions.
        call.resume().await;
        wait(100).await;
        let stranger = stranger().await;
        send(&stranger, audio, audio_rtp(100..104)).await;
        send(&call.audio.rtp, audio, audio_rtp(5..10)).await;

        let report = report_after_settling(call).await;
        assert_eq!(report.stats.received, 10, "{role:?}");
        assert_eq!(report.rtp_foreign, 4, "{role:?}");
    }
}
