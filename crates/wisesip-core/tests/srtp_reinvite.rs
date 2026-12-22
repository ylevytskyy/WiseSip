//! The keys of a call that is under way: kept by a re-INVITE that keeps them, and followed when
//! the far end changes its own.

mod scripted;

use scripted::*;
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{net::UdpSocket, sync::mpsc};
use wisesip_core::{CallOptions, CallReport, ListenProgress, MediaEncryption};
use wisesip_sip::{Method, session_timer::SessionTimerConfig};
use wisesip_video::{Camera, VideoStream, VideoStreamConfig};

const SAVP: &str = "RTP/SAVP";
const AVP: &str = "RTP/AVP";

/// Audio at the server's own port and video at `video`, each with its key.
fn lines(profile: &str, keys: (u8, u8), video: u16) -> Vec<String> {
    vec![
        format!("m=audio PORT {profile} 0"),
        crypto(keys.0),
        format!("m=video {video} {profile} 96"),
        H264[0].into(),
        H264[1].into(),
        crypto(keys.1),
    ]
}

fn text(port: u16, lines: &[String]) -> String {
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    description(port, &lines)
}

/// The far end's camera: pictures as RTP packets, each under the key it is given.
struct Pictures(VideoStream, u32);
impl Pictures {
    fn new() -> Pictures {
        let config = VideoStreamConfig::new(96, 9, "far@test");
        Pictures(VideoStream::new(config, Instant::now()).unwrap(), 0)
    }
    async fn send(&mut self, count: u32, key: u8, socket: &UdpSocket, to: SocketAddr) {
        self.send_with(count, &[key; TAG], socket, to).await;
    }
    async fn send_plain(&mut self, count: u32, socket: &UdpSocket, to: SocketAddr) {
        self.send_with(count, &[], socket, to).await;
    }
    async fn send_with(&mut self, count: u32, tag: &[u8], socket: &UdpSocket, to: SocketAddr) {
        for _ in 0..count {
            let packets = self.0.send_frame(&Camera::frame(self.1)).unwrap();
            self.1 += 1;
            for mut packet in packets {
                packet.extend(tag);
                socket.send_to(&packet, to).await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

async fn send_audio(socket: &UdpSocket, to: SocketAddr, seqs: std::ops::Range<u16>, key: u8) {
    for seq in seqs {
        let packet = audio_packet(seq, Some(key));
        socket.send_to(&packet, to).await.unwrap();
    }
}

/// The packets that come in on `socket` in `time`: the first byte of the tag of each, without
/// repeats, in order. A packet whose end is no tag is 0.
async fn tags_heard(socket: &UdpSocket, time: Duration) -> Vec<u8> {
    let mut buf = [0u8; 2048];
    let mut tags = Vec::new();
    let until = tokio::time::Instant::now() + time;
    while let Ok(Ok((n, _))) = tokio::time::timeout_at(until, socket.recv_from(&mut buf)).await {
        let tag = &buf[n - TAG..n];
        // The body of our own G.711 packets is no ten equal small bytes; the tag is.
        let first = tag[0];
        let known = first < 100 && tag.iter().all(|b| *b == first);
        tags.push(if known { first } else { 0 });
        tags.dedup();
    }
    tags
}

/// An incoming call that has been answered, and what a test does to it.
struct Answered<'a> {
    server: &'a Server,
    to: String,
    /// Where the client receives audio and video.
    audio: SocketAddr,
    video: SocketAddr,
    pause: Duration,
}

impl<'a> Answered<'a> {
    async fn new(server: &'a Server) -> Answered<'a> {
        let answered = server.final_response().await;
        assert_eq!(answered.status, 200);
        let answer = String::from_utf8(answered.body.to_vec()).unwrap();
        let at = |kind| SocketAddr::from(([127, 0, 0, 1], port_of(&answer, kind)));
        let call = Answered {
            server,
            to: answered.headers.get("To").unwrap().to_string(),
            audio: at("audio"),
            video: at("video"),
            // For what was sent before to be read; a debug build decodes slowly.
            pause: Duration::from_millis(500),
        };
        call.send(Method::Ack, 1, "");
        call
    }

    fn send(&self, method: Method, cseq: u32, body: &str) {
        let bytes = request(self.server.port, method, cseq, &self.to, body);
        self.server.send.send(bytes).unwrap();
    }

    /// The status and the description of the client's answer to a re-INVITE.
    async fn reinvite(&self, cseq: u32, port: u16, lines: &[String]) -> (u16, String) {
        tokio::time::sleep(self.pause).await;
        self.send(Method::Invite, cseq, &text(port, lines));
        let response = self.server.final_response_to(cseq).await;
        self.send(Method::Ack, cseq, "");
        let body = String::from_utf8(response.body.to_vec()).unwrap();
        (response.status, body)
    }

    async fn hang_up(&self) {
        tokio::time::sleep(self.pause).await;
        self.send(Method::Bye, 90, "");
    }
}

async fn report_of(mut events: mpsc::UnboundedReceiver<ListenProgress>) -> CallReport {
    loop {
        if let ListenProgress::Ended(report) = events.recv().await.expect("the call's report") {
            return report;
        }
    }
}

fn sessions(srtp: &FakeSrtp) -> Vec<u8> {
    let mut made = srtp.sessions.lock().unwrap().clone();
    made.sort_unstable();
    made
}

/// Each session that goes on from another's counters, as `old>new`.
fn followers(srtp: &FakeSrtp) -> Vec<String> {
    let mut steps = srtp.rekeyed.lock().unwrap().clone();
    steps.sort_unstable();
    steps
}

async fn incoming(keys: (u8, u8), video: &UdpSocket) -> Server {
    let offer = lines(SAVP, keys, video.local_addr().unwrap().port());
    let offer: Vec<&str> = offer.iter().map(String::as_str).collect();
    server(None, Some(&offer)).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn srtp_reinvite_with_new_keys_is_heard_and_seen_after_it() {
    let video = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let server = incoming((21, 22), &video).await;
    let (port, video_port) = (
        server.media.local_addr().unwrap().port(),
        video.local_addr().unwrap().port(),
    );
    let (client, srtp) = server.client_with(MediaEncryption::Required).await;
    let (progress, events) = mpsc::unbounded_channel();
    let script = async {
        let call = Answered::new(&server).await;
        let mut pictures = Pictures::new();
        send_audio(&server.media, call.audio, 0..5, 21).await;
        pictures.send(3, 22, &video, call.video).await;

        let new = lines(SAVP, (31, 32), video_port);
        let (status, answer) = call.reinvite(2, port, &new).await;
        assert_eq!(status, 200);
        // A fresh key of ours for each stream.
        let (audio_line, video_line) = answer.split_once("m=video").unwrap();
        assert!(audio_line.contains(&our_key(3)), "{answer}");
        assert!(video_line.contains(&our_key(4)), "{answer}");

        // The old key is good until the first packet under the new one, and not after it.
        send_audio(&server.media, call.audio, 5..10, 21).await;
        send_audio(&server.media, call.audio, 10..30, 31).await;
        send_audio(&server.media, call.audio, 30..35, 21).await;
        pictures.send(2, 22, &video, call.video).await;
        pictures.send(5, 32, &video, call.video).await;

        // And once more.
        let newer = lines(SAVP, (41, 42), video_port);
        assert_eq!(call.reinvite(3, port, &newer).await.0, 200);
        let (_, answer) = call.reinvite(4, port, &newer).await;
        assert!(answer.contains(&our_key(5)) && answer.contains(&our_key(6)));
        send_audio(&server.media, call.audio, 35..40, 41).await;
        pictures.send(2, 42, &video, call.video).await;

        // What was sent before the change is still in our sockets.
        let audio = tags_heard(&server.media, Duration::from_millis(300)).await;
        assert_eq!(audio, [1, 3, 5]);
        let seen = tags_heard(&video, Duration::from_millis(1000)).await;
        assert_eq!(seen, [2, 4, 6]);
        call.hang_up().await;
        report_of(events).await
    };
    let report = listen_with(&server, client, progress, script).await;
    assert_eq!(report.stats.received, 35);
    assert_eq!(report.video.unwrap().stats.frames_decoded, 12);
    assert_eq!(sessions(&srtp), [1, 2, 21, 22]);
    assert_eq!(
        followers(&srtp),
        [
            "1>3", "21>31", "22>32", "2>4", "31>41", "32>42", "3>5", "4>6"
        ]
    );
}

/// The far end moves with its new key: what the old party still sends, which it can still
/// authenticate, is not taken, and does not keep the new party out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn srtp_reinvite_from_another_address_ends_the_old_key_at_once() {
    let video = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let server = incoming((21, 22), &video).await;
    let (client, srtp) = server.client_with(MediaEncryption::Required).await;
    let (progress, events) = mpsc::unbounded_channel();
    let script = async {
        let call = Answered::new(&server).await;
        let mut pictures = Pictures::new();
        send_audio(&server.media, call.audio, 0..5, 21).await;
        pictures.send(2, 22, &video, call.video).await;
        let elsewhere = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let camera = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let new = lines(SAVP, (31, 32), camera.local_addr().unwrap().port());
        let port = elsewhere.local_addr().unwrap().port();
        assert_eq!(call.reinvite(2, port, &new).await.0, 200);
        send_audio(&server.media, call.audio, 5..10, 21).await;
        send_audio(&elsewhere, call.audio, 10..30, 31).await;
        Pictures::new().send(3, 22, &video, call.video).await;
        pictures.send(4, 32, &camera, call.video).await;
        assert_eq!(
            tags_heard(&elsewhere, Duration::from_millis(300)).await,
            [3]
        );
        call.hang_up().await;
        report_of(events).await
    };
    let report = listen_with(&server, client, progress, script).await;
    assert_eq!((report.stats.received, report.rtp_foreign), (25, 0));
    assert_eq!(report.video.unwrap().stats.frames_decoded, 6);
    // Nobody at the new address need know the old counters.
    assert_eq!(sessions(&srtp), [1, 2, 3, 4, 21, 22, 31, 32]);
    assert!(followers(&srtp).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn srtp_reinvite_with_the_same_keys_keeps_every_session() {
    let video = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let server = incoming((21, 22), &video).await;
    let port = server.media.local_addr().unwrap().port();
    let (client, srtp) = server.client_with(MediaEncryption::Required).await;
    let (progress, events) = mpsc::unbounded_channel();
    let script = async {
        let call = Answered::new(&server).await;
        let same = lines(SAVP, (21, 22), video.local_addr().unwrap().port());
        let hold: Vec<String> = [&same[..], &["a=sendonly".into()]].concat();
        for (cseq, offer) in [(2, &hold), (3, &same), (4, &same)] {
            let (status, answer) = call.reinvite(cseq, port, offer).await;
            assert_eq!(status, 200);
            assert!(answer.contains(&our_key(1)) && answer.contains(&our_key(2)));
        }
        send_audio(&server.media, call.audio, 0..5, 21).await;
        call.hang_up().await;
        report_of(events).await
    };
    let report = listen_with(&server, client, progress, script).await;
    assert_eq!(report.stats.received, 5);
    assert_eq!(sessions(&srtp), [1, 2, 21, 22]);
    assert!(followers(&srtp).is_empty());
}

/// The far end answers our hold with other keys, and keeps them for the resume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn srtp_reinvite_of_ours_answered_with_new_keys_is_heard_and_seen_after_it() {
    let video = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let video_port = video.local_addr().unwrap().port();
    let changed = Arc::new(AtomicU8::new(0));
    let answers = changed.clone();
    let answer = Box::new(move |offer: &str| {
        // The offer has our own keys, whatever theirs are.
        assert!(offer.contains(&our_key(1)) && offer.contains(&our_key(2)));
        if offer.contains("a=sendonly") {
            answers.store(10, Ordering::SeqCst);
        }
        let more = answers.load(Ordering::SeqCst);
        (200, lines(SAVP, (21 + more, 22 + more), video_port))
    });
    let server = server_that(Some(answer), None).await;
    let (client, srtp) = server.client_with(MediaEncryption::Required).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let options = CallOptions {
        duration: Duration::from_millis(3500),
        hold_at: Some(Duration::from_millis(800)),
        hold_for: Duration::from_millis(500),
        ..call_options()
    };
    let call = client.call_with_video(server.account(), options, camera(), progress);
    let far = async {
        let mut buf = [0u8; 2048];
        let (_, audio) = server.media.recv_from(&mut buf).await.unwrap();
        let (_, pictures_to) = video.recv_from(&mut buf).await.unwrap();
        let mut pictures = Pictures::new();
        let mut seq = 0;
        loop {
            let more = changed.load(Ordering::SeqCst);
            send_audio(&server.media, audio, seq..seq + 5, 21 + more).await;
            seq += 5;
            pictures.send(1, 22 + more, &video, pictures_to).await;
            tokio::time::sleep(Duration::from_millis(95)).await;
        }
    };
    let report = tokio::select! {
        report = call => report.unwrap(),
        () = far => unreachable!(),
    };
    assert_eq!(report.holds, 1);
    assert!(report.rtp_received_after_resume >= 30, "{report:?}");
    assert!(report.video_decoded_after_resume >= 3, "{report:?}");
    // Ours were made once: their counters go on.
    assert_eq!(sessions(&srtp), [1, 2, 21, 22]);
    assert_eq!(followers(&srtp), ["21>31", "22>32"]);
    let sent = tags_heard(&server.media, Duration::from_millis(100)).await;
    assert_eq!(sent, [1]);
}

/// The far end answers a session refresh of ours with another key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn srtp_reinvite_that_refreshes_the_session_and_brings_a_new_key_is_followed() {
    let current = Arc::new(AtomicU8::new(20));
    let answers = current.clone();
    let answer = Box::new(move |_: &str| {
        // 21 for the call, 22 for the first refresh, and so on.
        let key = answers.fetch_add(1, Ordering::SeqCst) + 1;
        (200, vec![format!("m=audio PORT {SAVP} 0"), crypto(key)])
    });
    let server = server_that(Some(answer), None).await;
    let (client, srtp) = server.client_with(MediaEncryption::Required).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let options = CallOptions {
        duration: Duration::from_millis(1300),
        // Refreshed after half of it.
        session_expires: Some(SessionTimerConfig {
            interval: 1,
            min_se: 1,
        }),
        ..call_options()
    };
    let call = client.call(server.account(), options, progress);
    let mut seq = 0;
    let far = async {
        let mut buf = [0u8; 2048];
        let (_, to) = server.media.recv_from(&mut buf).await.unwrap();
        loop {
            let key = current.load(Ordering::SeqCst);
            send_audio(&server.media, to, seq..seq + 1, key).await;
            seq += 1;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let report = tokio::select! {
        report = call => report.unwrap(),
        () = far => unreachable!(),
    };
    let refreshes = u8::try_from(report.session_refreshes_sent).unwrap();
    assert!(refreshes >= 1);
    // At each change a packet or two may come before the 200 has been read.
    let missed = u64::from(seq) - report.stats.received;
    assert!(
        missed <= 3 * u64::from(refreshes) + 1,
        "{missed} of {seq} missed"
    );
    assert_eq!(sessions(&srtp), [1, 21]);
    let expected: Vec<String> = (21..21 + refreshes)
        .map(|n| format!("{n}>{}", n + 1))
        .collect();
    assert_eq!(followers(&srtp), expected);
}

/// An Optional call that is encrypted stays so: neither a plain re-INVITE nor a plain answer to
/// our own makes it plain.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn srtp_reinvite_never_makes_an_encrypted_optional_call_plain() {
    // Theirs.
    let video = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let video_port = video.local_addr().unwrap().port();
    let offer = lines(AVP, (21, 22), video_port);
    let first: Vec<&str> = offer.iter().map(String::as_str).collect();
    let server = server(None, Some(&first)).await;
    let port = server.media.local_addr().unwrap().port();
    let (client, _) = server.client_with(MediaEncryption::Optional).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let script = async {
        let call = Answered::new(&server).await;
        let plain: Vec<String> = offer
            .iter()
            .filter(|l| !l.contains("crypto"))
            .cloned()
            .collect();
        assert_eq!(call.reinvite(2, port, &plain).await.0, 488);
        let unusable: Vec<String> = offer
            .iter()
            .map(|l| l.replace("AES_CM_128", "F8_128"))
            .collect();
        assert_eq!(call.reinvite(3, port, &unusable).await.0, 488);
        // Only the audio has keys: there is no video, rather than plain video.
        let (status, answer) = call.reinvite(4, port, &offer[..5]).await;
        assert_eq!((status, port_of(&answer, "video")), (200, 0));
        assert_eq!(call.reinvite(5, port, &offer).await.0, 200);
        let audio = tags_heard(&server.media, Duration::from_millis(200)).await;
        let seen = tags_heard(&video, Duration::from_millis(500)).await;
        assert_eq!((audio, seen), (vec![1], vec![2]));
    };
    listen_with(&server, client, progress, script).await;

    // Ours.
    let mut invites = 0;
    let answer = Box::new(move |_: &str| {
        invites += 1;
        // The plain answers name another port, which is not to be believed either.
        let lines = match invites {
            1 => vec![format!("m=audio PORT {AVP} 0"), crypto(21)],
            _ => vec![format!("m=audio 9 {AVP} 0")],
        };
        (200, lines)
    });
    let server = server_that(Some(answer), None).await;
    let (client, _) = server.client_with(MediaEncryption::Optional).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let options = CallOptions {
        duration: Duration::from_millis(900),
        hold_at: Some(Duration::from_millis(200)),
        hold_for: Duration::from_millis(200),
        ..call_options()
    };
    let call = client.call(server.account(), options, progress);
    let heard = async {
        let first = tags_heard(&server.media, Duration::from_millis(600)).await;
        // After the resume.
        let last = tags_heard(&server.media, Duration::from_millis(500)).await;
        (first, last)
    };
    let (report, sent) = tokio::join!(call, heard);
    assert_eq!(server.requests(Method::Invite).len(), 3);
    assert_eq!(report.unwrap().holds, 1);
    assert_eq!(sent, (vec![1], vec![1]));
}

/// An Optional call that is plain offers no key again, and is encrypted once the far end offers
/// one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn srtp_reinvite_in_a_plain_optional_call() {
    let plain = [format!("m=audio PORT {AVP} 0")];
    let answer = plain.to_vec();
    let far = server_that(Some(Box::new(move |_: &str| (200, answer.clone()))), None).await;
    let (client, _) = far.client_with(MediaEncryption::Optional).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let options = CallOptions {
        duration: Duration::from_millis(700),
        hold_at: Some(Duration::from_millis(100)),
        hold_for: Duration::from_millis(100),
        ..call_options()
    };
    client.call(far.account(), options, progress).await.unwrap();
    let offers = far.requests(Method::Invite);
    let keys: Vec<bool> = offers
        .iter()
        .map(|i| String::from_utf8_lossy(&i.body).contains("a=crypto"))
        .collect();
    assert_eq!(keys, [true, false, false]);

    let server = server(None, Some(&[plain[0].as_str(), "m=video 0 RTP/AVP 96"])).await;
    let port = server.media.local_addr().unwrap().port();
    let (client, _) = server.client_with(MediaEncryption::Optional).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let script = async {
        let call = Answered::new(&server).await;
        let keyed = [plain[0].clone(), crypto(21)];
        let (status, answer) = call.reinvite(2, port, &keyed).await;
        assert_eq!(status, 200);
        assert!(answer.contains(&our_key(1)), "{answer}");
        let heard = tags_heard(&server.media, Duration::from_millis(300)).await;
        assert_eq!(heard, [0, 1]);
        // It is encrypted from now on.
        assert_eq!(call.reinvite(3, port, &plain).await.0, 488);
    };
    listen_with(&server, client, progress, script).await;
}

/// A plain call with video is encrypted by an offer that has keys for the audio alone. There is
/// no video then, and none is taken from who sends it in the clear all the same. It may come back
/// with keys.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn srtp_reinvite_that_encrypts_the_audio_alone_ends_plain_video() {
    let video = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let keyed = lines(AVP, (21, 22), video.local_addr().unwrap().port());
    let plain: Vec<&str> = keyed.iter().map(String::as_str).collect();
    let plain: Vec<&str> = plain
        .into_iter()
        .filter(|l| !l.contains("crypto"))
        .collect();
    let server = server(None, Some(&plain)).await;
    let port = server.media.local_addr().unwrap().port();
    let (client, _) = server.client_with(MediaEncryption::Optional).await;
    let (progress, events) = mpsc::unbounded_channel();
    let script = async {
        let call = Answered::new(&server).await;
        let mut pictures = Pictures::new();
        pictures.send_plain(2, &video, call.video).await;
        let (status, answer) = call.reinvite(2, port, &keyed[..5]).await;
        assert_eq!((status, port_of(&answer, "video")), (200, 0));
        pictures.send_plain(5, &video, call.video).await;
        let (status, answer) = call.reinvite(3, port, &keyed).await;
        assert_eq!(status, 200);
        assert_ne!(port_of(&answer, "video"), 0);
        assert!(answer.contains("m=video") && answer.matches("a=crypto").count() == 2);
        call.hang_up().await;
        report_of(events).await
    };
    let report = listen_with(&server, client, progress, script).await;
    assert_eq!(report.video.unwrap().stats.frames_decoded, 2);
}

/// A far end that moves with the keys it had goes on where it was, and so do we: a new session
/// under an old key would use its keystream again. What was left of an older key ends there too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn srtp_reinvite_from_another_address_with_the_same_keys_keeps_every_session() {
    let video = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let video_port = video.local_addr().unwrap().port();
    let server = incoming((21, 22), &video).await;
    let (client, srtp) = server.client_with(MediaEncryption::Required).await;
    let (progress, events) = mpsc::unbounded_channel();
    let script = async {
        let call = Answered::new(&server).await;
        send_audio(&server.media, call.audio, 0..5, 21).await;
        let second = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = second.local_addr().unwrap().port();
        let same = lines(SAVP, (21, 22), video_port);
        assert_eq!(call.reinvite(2, port, &same).await.0, 200);
        send_audio(&second, call.audio, 5..10, 21).await;
        tokio::time::sleep(call.pause).await;
        assert_eq!(sessions(&srtp), [1, 2, 21, 22]);
        assert!(followers(&srtp).is_empty());

        // A new key, under which nothing comes before the far end moves again.
        let new = lines(SAVP, (31, 22), video_port);
        assert_eq!(call.reinvite(3, port, &new).await.0, 200);
        let third = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = third.local_addr().unwrap().port();
        assert_eq!(call.reinvite(4, port, &new).await.0, 200);
        send_audio(&second, call.audio, 10..15, 21).await;
        send_audio(&third, call.audio, 15..25, 31).await;
        call.hang_up().await;
        report_of(events).await
    };
    let report = listen_with(&server, client, progress, script).await;
    assert_eq!((report.stats.received, report.rtp_foreign), (20, 0));
    assert_eq!(sessions(&srtp), [1, 2, 21, 22]);
    assert_eq!(followers(&srtp), ["1>3", "21>31"]);
}

/// Video that was declined for a while comes back with another key: its old one is not forgotten.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn srtp_reinvite_brings_declined_video_back_with_a_new_key() {
    let video = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let server = incoming((21, 22), &video).await;
    let port = server.media.local_addr().unwrap().port();
    let (client, srtp) = server.client_with(MediaEncryption::Required).await;
    let (progress, events) = mpsc::unbounded_channel();
    let script = async {
        let call = Answered::new(&server).await;
        let mut pictures = Pictures::new();
        pictures.send(2, 22, &video, call.video).await;
        let without = lines(SAVP, (21, 22), 0);
        assert_eq!(call.reinvite(2, port, &without).await.0, 200);
        let back = lines(SAVP, (21, 32), video.local_addr().unwrap().port());
        let (status, answer) = call.reinvite(3, port, &back).await;
        assert_eq!(status, 200);
        // A fresh key for the video alone.
        assert!(answer.contains(&our_key(1)) && answer.contains(&our_key(3)));
        pictures.send(3, 32, &video, call.video).await;
        call.hang_up().await;
        report_of(events).await
    };
    let report = listen_with(&server, client, progress, script).await;
    assert_eq!(report.video.unwrap().stats.frames_decoded, 5);
    assert_eq!(followers(&srtp), ["22>32", "2>3"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn srtp_reinvite_with_a_new_key_is_heard_after_it_in_a_call_we_placed() {
    let offer = |key| [format!("m=audio PORT {SAVP} 0"), crypto(key)];
    let answer = Box::new(move |_: &str| (200, offer(21).to_vec()));
    let server = server_that(Some(answer), None).await;
    let port = server.media.local_addr().unwrap().port();
    let (client, srtp) = server.client_with(MediaEncryption::Required).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let options = CallOptions {
        duration: Duration::from_millis(1500),
        ..call_options()
    };
    let call = client.call(server.account(), options, progress);
    let far = async {
        let mut buf = [0u8; 2048];
        let (_, to) = server.media.recv_from(&mut buf).await.unwrap();
        send_audio(&server.media, to, 0..5, 21).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        // Our ACK has both ends of the call, as the far end has them the other way round.
        let ack = server.requests(Method::Ack).remove(0);
        let of = |name| ack.headers.get(name).unwrap().to_string();
        let send = |method, body: &str| {
            let bytes = request(server.port, method, 7, &of("From"), body);
            let bytes = String::from_utf8(bytes)
                .unwrap()
                .replace("<sip:1003@example.com>;tag=abc", &of("To"))
                .replace("invite-1@test", &of("Call-ID"));
            server.send.send(bytes.into_bytes()).unwrap();
        };
        send(Method::Invite, &text(port, &offer(31)));
        let response = server.final_response_to(7).await;
        assert_eq!(response.status, 200);
        let body = String::from_utf8(response.body.to_vec()).unwrap();
        assert!(body.contains(&our_key(2)), "{body}");
        send(Method::Ack, "");
        send_audio(&server.media, to, 5..15, 31).await;
        tags_heard(&server.media, Duration::from_millis(400)).await
    };
    let (report, heard) = tokio::join!(call, far);
    assert_eq!(report.unwrap().stats.received, 15);
    assert_eq!(heard, [1, 2]);
    assert_eq!(followers(&srtp), ["1>2", "21>31"]);
}
