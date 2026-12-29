//! Video in calls: a real caller and a real listener, each a `Client` on its own loopback UDP
//! socket, with a minimal proxy between them, so that the SIP and the RTP are the real ones.

use bytes::Bytes;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    net::UdpSocket,
    sync::{Mutex, Notify, mpsc},
};
use wisesip_core::{
    Account, AudioSinkSpec, AudioSourceSpec, CallOptions, CallReport, Client, Driver, EndReason,
    ListenOptions, ListenProgress, Transport, UdpTransport, VideoOptions, VideoReport,
    VideoSession, VideoSource, VideoStats,
};
use wisesip_rtp::{RtcpPacket, RtpHeader, parse_rtcp, write_rtcp, write_rtp};
use wisesip_sdp::{Direction, VideoNegotiated};
use wisesip_sip::{Method, Response, SipMessage, parse, timers::Timers};

const LOOPBACK: &str = "127.0.0.1:0";
const CALL_SECONDS: u64 = 3;

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

/// What the proxy saw of the call's session descriptions.
#[derive(Default)]
struct Bodies {
    offer: Option<String>,
    answer: Option<String>,
}

/// A registrar that is also a proxy for two parties: it answers REGISTER itself and hands every
/// other message to the registered party that did not send it.
struct Proxy {
    addr: SocketAddr,
    bodies: Arc<Mutex<Bodies>>,
}

async fn proxy() -> Proxy {
    let sock = UdpSocket::bind(LOOPBACK).await.unwrap();
    let addr = sock.local_addr().unwrap();
    let bodies = Arc::new(Mutex::new(Bodies::default()));
    let seen = bodies.clone();
    tokio::spawn(async move {
        let mut parties: Vec<SocketAddr> = Vec::new();
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.unwrap();
            let Ok(message) = parse(&buf[..n]) else {
                continue;
            };
            let body_of = |body: &Bytes, offer: bool| {
                let text = String::from_utf8_lossy(body).into_owned();
                let mut seen = seen.try_lock().unwrap();
                if !text.is_empty() && offer && seen.offer.is_none() {
                    seen.offer = Some(text);
                } else if !text.is_empty() && !offer && seen.answer.is_none() {
                    seen.answer = Some(text);
                }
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
                other => {
                    match &other {
                        SipMessage::Request(req) if req.method == Method::Invite => {
                            body_of(&req.body, true)
                        }
                        SipMessage::Response(r) if r.status == 200 => body_of(&r.body, false),
                        _ => {}
                    }
                    if let Some(to) = parties.iter().find(|p| **p != from) {
                        sock.send_to(&buf[..n], to).await.unwrap();
                    }
                }
            }
        }
    });
    Proxy { addr, bodies }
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

fn camera() -> VideoOptions {
    VideoOptions {
        source: VideoSource::Camera,
        ..VideoOptions::default()
    }
}

/// What a finished call left: both reports, and what the proxy saw.
struct Finished {
    caller: CallReport,
    listener: CallReport,
    offer: String,
    answer: String,
}

/// One call of `CALL_SECONDS` from 1001 to 1003 through a proxy, with `caller` and `listener`
/// video settings.
async fn call_between(caller: VideoOptions, listener: VideoOptions) -> Finished {
    let proxy = proxy().await;
    let (progress, mut steps) = mpsc::unbounded_channel();
    let listening = client().await;
    let stop = Arc::new(Notify::new());
    let stopped = stop.clone();
    let listener_account = account("1003", &proxy);
    let listen_task = tokio::spawn(async move {
        listening
            .listen_with_video(
                listener_account,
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
                    session_expires: None,
                },
                listener,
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
    let caller_report = client()
        .await
        .call_with_video(
            account("1001", &proxy),
            CallOptions {
                target: "1003".into(),
                duration: Duration::from_secs(CALL_SECONDS),
                audio_source: AudioSourceSpec::Tone(440),
                audio_sink: AudioSinkSpec::Null,
                media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
                dtmf: String::new(),
                dtmf_at: Duration::ZERO,
                hold_at: None,
                hold_for: Duration::from_secs(3),
                session_expires: None,
                cancel_after: None,
                answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
            },
            caller,
            call_progress,
        )
        .await
        .expect("the call succeeds");
    tokio::time::timeout(Duration::from_secs(10), listen_task)
        .await
        .expect("listen returns after its one call")
        .unwrap()
        .expect("listen ends cleanly");
    let mut listener_report = None;
    while let Ok(step) = steps.try_recv() {
        if let ListenProgress::Ended(report) = step {
            listener_report = Some(report);
        }
    }
    let bodies = proxy.bodies.lock().await;
    Finished {
        caller: caller_report,
        listener: listener_report.expect("the listener's call ended"),
        offer: bodies.offer.clone().expect("an offer"),
        answer: bodies.answer.clone().expect("an answer"),
    }
}

#[tokio::test]
async fn a_call_with_video_on_both_sides_decodes_frames_on_each() {
    let done = call_between(camera(), camera()).await;
    assert_eq!(done.caller.reason, EndReason::LocalBye);
    for report in [&done.caller, &done.listener] {
        let video = report.video.as_ref().expect("video ran");
        assert!(video.stats.frames_decoded >= 1, "{:?}", video.stats);
    }
}

/// The `m=` line of `kind` in a session description: its port.
fn port_of(sdp: &str, kind: &str) -> u16 {
    sdp.lines()
        .find_map(|line| line.strip_prefix(&format!("m={kind} ")))
        .and_then(|rest| rest.split(' ').next())
        .and_then(|port| port.parse().ok())
        .unwrap_or_else(|| panic!("no m={kind} line in {sdp:?}"))
}

#[tokio::test]
async fn both_sides_read_consecutive_counters_and_the_audio_is_as_without_video() {
    let done = call_between(camera(), camera()).await;
    for report in [&done.caller, &done.listener] {
        let video = report.video.as_ref().expect("video ran");
        let stats = video.stats;
        assert!(stats.frames_decoded >= 3, "{stats:?}");
        assert_eq!(stats.counter_missing, 0, "{stats:?}");
        assert_eq!(stats.counter_first, Some(0), "{stats:?}");
        assert!(stats.counter_last.unwrap() >= 2, "{stats:?}");
        assert_eq!(stats.rtp_dropped, 0, "{stats:?}");
        // Audio as in M2: a packet every 20 ms each way, none lost, none foreign.
        let audio = report.stats;
        assert!(audio.sent > 100 && audio.received > 100, "{audio:?}");
        assert_eq!(audio.lost, 0, "{audio:?}");
        assert_eq!(audio.dropped, 0, "{audio:?}");
    }
}

#[tokio::test]
async fn video_has_sockets_of_its_own_beside_the_audio_ones() {
    let done = call_between(camera(), camera()).await;
    for sdp in [&done.offer, &done.answer] {
        let (audio, video) = (port_of(sdp, "audio"), port_of(sdp, "video"));
        assert_ne!(video, 0, "{sdp}");
        // Neither the audio RTP port nor its RTCP port (the one above).
        assert!(
            video != audio && video != audio + 1 && video + 1 != audio,
            "audio {audio}, video {video}"
        );
    }
}

#[tokio::test]
async fn a_caller_with_video_against_a_listener_without_makes_an_audio_only_call() {
    let done = call_between(camera(), VideoOptions::default()).await;
    assert_eq!(done.caller.reason, EndReason::LocalBye);
    assert_eq!(done.listener.reason, EndReason::RemoteBye);
    assert_ne!(port_of(&done.offer, "video"), 0);
    assert_eq!(port_of(&done.answer, "video"), 0, "{}", done.answer);
    for report in [&done.caller, &done.listener] {
        assert!(report.video.is_none());
        assert!(report.stats.received > 100, "{:?}", report.stats);
        assert_eq!(report.stats.dropped, 0, "{:?}", report.stats);
    }
}

#[tokio::test]
async fn a_caller_without_video_against_a_listener_with_makes_an_audio_only_call() {
    let done = call_between(VideoOptions::default(), camera()).await;
    assert_eq!(done.caller.reason, EndReason::LocalBye);
    assert!(!done.offer.contains("m=video"), "{}", done.offer);
    assert!(!done.answer.contains("m=video"), "{}", done.answer);
    for report in [&done.caller, &done.listener] {
        assert!(report.video.is_none());
        assert!(report.stats.received > 100, "{:?}", report.stats);
    }
}

/// Settings that differ from the call settings in every field the command line can set.
fn changed() -> VideoOptions {
    VideoOptions {
        source: VideoSource::Camera,
        keyframe_interval: 7,
        loss_percent: 5.0,
        loss_seed: 42,
        loss_from_secs: 1.5,
        loss_until_secs: 2.5,
    }
}

#[test]
fn every_video_option_sets_the_stream_config_value_it_names() {
    let cfg = changed().stream_config(96, 0x1234, "1001@host");
    assert_eq!(cfg.keyframe_interval, 7);
    assert_eq!(cfg.loss_percent, 5.0);
    assert_eq!(cfg.loss_seed, 42);
    assert_eq!(cfg.loss_from_secs, 1.5);
    assert_eq!(cfg.loss_until_secs, 2.5);
    assert_eq!(
        (cfg.payload_type, cfg.ssrc, cfg.cname.as_str()),
        (96, 0x1234, "1001@host")
    );
    // What the options do not name stays at the call settings: 15 fps, 900 kbit/s, 24,000-byte
    // keyframes, 1,200-byte payloads.
    assert_eq!(
        (
            cfg.fps,
            cfg.bitrate_bps,
            cfg.max_keyframe_bytes,
            cfg.max_payload
        ),
        (15, 900_000, 24_000, 1_200)
    );
    // The defaults are the plan's: keyframe every 150 pictures, no loss, no video.
    let defaults = VideoOptions::default();
    assert_eq!(defaults.source, VideoSource::None);
    assert_eq!(defaults.keyframe_interval, 150);
    assert_eq!(defaults.loss_percent, 0.0);
}

#[tokio::test]
async fn a_running_stream_has_the_config_its_options_name() {
    // No loss is asked for here: what loss does is another slice's to show.
    let options = VideoOptions {
        loss_percent: 0.0,
        ..changed()
    };
    let done = call_between(options, options).await;
    for report in [&done.caller, &done.listener] {
        let config = &report.video.as_ref().expect("video ran").config;
        assert_eq!(config.keyframe_interval, 7);
        assert_eq!(config.loss_seed, 42);
        assert_eq!(config.loss_from_secs, 1.5);
        assert_eq!(config.loss_until_secs, 2.5);
        assert_eq!(config.payload_type, 96);
        assert_eq!(config.fps, 15);
    }
}

#[test]
fn the_ended_line_names_every_video_counter_in_the_plans_order() {
    let stats = VideoStats {
        rtp_sent: 10,
        rtp_received: 9,
        bytes_sent: 1234,
        frames_encoded: 5,
        keyframes_sent: 1,
        frames_decoded: 4,
        counter_first: Some(0),
        counter_last: Some(3),
        counter_missing: 2,
        counter_missing_settled: 1,
        pli_sent: 2,
        pli_after_drop: 1,
        pli_received: 3,
        fir_received: 4,
        loss_dropped: 6,
        loss_window: 7,
        recovery_ms: Some(1500),
        ..VideoStats::default()
    };
    let report = VideoReport {
        stats,
        config: changed().stream_config(96, 1, "c"),
        foreign: 0,
    };
    assert_eq!(
        report.fields(),
        "video_rtp_sent=10 video_rtp_received=9 video_bytes_sent=1234 \
         video_frames_encoded=5 video_keyframes_sent=1 video_frames_decoded=4 \
         video_counter_first=0 video_counter_last=3 video_counter_missing=2 \
         video_counter_missing_settled=1 video_pli_sent=2 video_pli_after_drop=1 video_pli_received=3 video_fir_received=4 \
         video_loss_dropped=6 video_loss_window=7 video_recovery_ms=1500"
    );
}

#[test]
fn statistics_that_are_absent_print_none() {
    let report = VideoReport {
        stats: VideoStats::default(),
        config: changed().stream_config(96, 1, "c"),
        foreign: 0,
    };
    let fields = report.fields();
    for name in [
        "video_counter_first",
        "video_counter_last",
        "video_recovery_ms",
    ] {
        assert!(
            fields.contains(&format!("{name}=none ")) || fields.ends_with(&format!("{name}=none")),
            "{fields}"
        );
    }
    assert!(fields.contains("video_rtp_sent=0 "), "{fields}");
}

/// A fake peer's RTP socket and the RTCP socket one port above it.
async fn peer_pair() -> (UdpSocket, UdpSocket) {
    for _ in 0..64 {
        let rtp = UdpSocket::bind(LOOPBACK).await.unwrap();
        let port = rtp.local_addr().unwrap().port();
        if let Some(next) = port.checked_add(1)
            && let Ok(rtcp) = UdpSocket::bind(("127.0.0.1", next)).await
        {
            return (rtp, rtcp);
        }
    }
    panic!("no free port pair");
}

#[tokio::test]
async fn video_rtp_and_rtcp_reach_the_stream_and_its_reports_leave_on_the_rtcp_port() {
    let (peer_rtp, peer_rtcp) = peer_pair().await;
    let loopback = std::net::Ipv4Addr::LOCALHOST.into();
    let session = VideoSession::bind(loopback).await.unwrap();
    let (rtp_port, rtcp_port) = (session.local_port(), session.local_port() + 1);
    let agreed = VideoNegotiated {
        payload_type: 96,
        remote: peer_rtp.local_addr().unwrap(),
        direction: Direction::SendRecv,
        packetization_mode: 1,
        crypto: None,
        rtcp_mux: false,
        ice: None,
    };
    let handle = session
        .start(
            &agreed,
            VideoSource::None,
            &VideoOptions::default(),
            "x@y".into(),
        )
        .unwrap();

    // Whatever arrives on the video sockets goes to the stream.
    let header = RtpHeader {
        marker: true,
        payload_type: 96,
        sequence: 1,
        timestamp: 90_000,
        ssrc: 77,
    };
    peer_rtp
        .send_to(&write_rtp(&header, &[0x65, 0x88]), ("127.0.0.1", rtp_port))
        .await
        .unwrap();
    let report = write_rtcp(&[RtcpPacket::SenderReport {
        ssrc: 77,
        ntp: 0x1_0000_0000,
        rtp_timestamp: 90_000,
        packets: 1,
        octets: 2,
        reports: vec![],
    }]);
    peer_rtcp
        .send_to(&report, ("127.0.0.1", rtcp_port))
        .await
        .unwrap();

    // The stream's own reports leave for the port above the peer's RTP port. The first may be gone
    // before the peer's is read; the one that names it comes within the stream's schedule (the
    // timeout only makes a broken run fail).
    let (mut buf, mut reports) = ([0u8; 2048], 0);
    let names_ours = async {
        loop {
            let (n, _) = peer_rtcp.recv_from(&mut buf).await.unwrap();
            let packets = parse_rtcp(&buf[..n]).unwrap();
            let RtcpPacket::ReceiverReport {
                reports: blocks, ..
            } = &packets[0]
            else {
                panic!("{packets:?}");
            };
            reports += 1;
            if blocks.iter().any(|block| block.last_sr != 0) {
                break;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(20), names_ours)
        .await
        .expect("a report arrives on the RTCP port");

    let stats = handle.stop().await.expect("the video thread ended").stats;
    assert_eq!(stats.rtp_received, 1, "{stats:?}");
    assert_eq!(stats.rtcp_received, 1, "{stats:?}");
    assert!(stats.rtcp_sent >= reports, "{stats:?}");
}

/// Keyframe pictures from a stream of its own, as RTP datagrams: what a peer that only sends
/// keyframes puts on the wire, each one a full decode at the receiver.
fn keyframe_datagrams(pictures: u32) -> Vec<Vec<u8>> {
    let mut config = wisesip_video::VideoStreamConfig::new(96, 0x5eed, "flood@test");
    config.keyframe_interval = 1;
    let mut sender = wisesip_video::VideoStream::new(config, std::time::Instant::now()).unwrap();
    (0..pictures)
        .flat_map(|n| sender.send_frame(&wisesip_video::Camera::frame(n)).unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_returns_within_a_second_while_another_socket_floods_the_rtp_port() {
    let (peer_rtp, _peer_rtcp) = peer_pair().await;
    let loopback = std::net::Ipv4Addr::LOCALHOST.into();
    let session = VideoSession::bind(loopback).await.unwrap();
    let port = session.local_port();
    let agreed = VideoNegotiated {
        payload_type: 96,
        remote: peer_rtp.local_addr().unwrap(),
        direction: Direction::SendRecv,
        packetization_mode: 1,
        crypto: None,
        rtcp_mux: false,
        ice: None,
    };
    let options = VideoOptions {
        source: VideoSource::Camera,
        ..VideoOptions::default()
    };
    let handle = session
        .start(&agreed, VideoSource::Camera, &options, "x@y".into())
        .unwrap();
    let datagrams = keyframe_datagrams(8);
    let flooding = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let flag = flooding.clone();
    let flooder = std::thread::spawn(move || {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let (mut sequence, mut timestamp) = (0u16, 0u32);
        while flag.load(std::sync::atomic::Ordering::Relaxed) {
            for datagram in &datagrams {
                let mut datagram = datagram.clone();
                datagram[2..4].copy_from_slice(&sequence.to_be_bytes());
                datagram[4..8].copy_from_slice(&timestamp.to_be_bytes());
                let _ = socket.send_to(&datagram, ("127.0.0.1", port));
                sequence = sequence.wrapping_add(1);
                if datagram[1] & 0x80 != 0 {
                    timestamp = timestamp.wrapping_add(6_000);
                }
            }
        }
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    let asked = std::time::Instant::now();
    let report = tokio::time::timeout(Duration::from_secs(5), handle.stop()).await;
    let took = asked.elapsed();
    flooding.store(false, std::sync::atomic::Ordering::Relaxed);
    flooder.join().unwrap();
    assert!(took < Duration::from_secs(1), "stop took {took:?}");
    let report = report.unwrap().expect("the thread ended");
    // The pictures went out meanwhile: the flood did not starve the sending side.
    assert!(report.stats.frames_encoded >= 3, "{:?}", report.stats);
}
