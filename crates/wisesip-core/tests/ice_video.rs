//! ICE for the video of a call: a way of its own beside the audio's, with any kind of keys, also
//! when the far end has ICE for one of the two only.

mod scripted;

use scripted::far::{Far, Heard, Shake, hold, ice_of, says_the_pair, says_the_pair_of};
use scripted::*;
use std::time::Duration;
use tokio::{net::UdpSocket, sync::mpsc};
use wisesip_core::{
    CallOptions, CallReport, Client, Ice, IceStream, KeyExchange, ListenProgress, MediaEncryption,
};
use wisesip_ice::Role;
use wisesip_sip::Method;

/// How many datagrams came to an address that answers nothing: ICE's own, and others.
fn at(socket: &UdpSocket) -> (u32, u32) {
    let (mut checks, mut others) = (0, 0);
    let mut buf = [0u8; 2048];
    while let Ok((n, _)) = socket.try_recv_from(&mut buf) {
        *(if buf[..n][0] < 4 {
            &mut checks
        } else {
            &mut others
        }) += 1;
    }
    (checks, others)
}

/// Whether media keeps coming to `socket`. An encoder that has to share the computer may be slow.
async fn goes_on(socket: &UdpSocket) -> bool {
    let mut others = 0;
    let enough = async {
        while others < 6 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            others += at(socket).1;
        }
    };
    within(Duration::from_secs(4), enough).await.is_some()
}

const TALK: Duration = Duration::from_millis(2500);

fn options() -> CallOptions {
    CallOptions {
        duration: Duration::from_millis(3000),
        ..call_options()
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Keys {
    None,
    Sdes,
    Dtls,
}

impl Keys {
    /// The lines of `far`, for the key of this number.
    fn lines(self, far: &Far, n: u8) -> Vec<String> {
        let mut lines = match self {
            Keys::Dtls => far.dtls_lines(far.ufrag),
            _ => far.lines(far.ufrag, true),
        };
        if self == Keys::Sdes {
            lines[0] = lines[0].replace("AVP", "SAVP");
            lines.push(crypto(n));
        }
        lines
    }

    fn of_far(self, n: u8) -> Option<u8> {
        (self == Keys::Sdes).then_some(n)
    }

    async fn client(self, server: &Server) -> Client {
        let client = match self {
            Keys::None => server.client_with(MediaEncryption::Off).await.0,
            Keys::Sdes => server.client_with(MediaEncryption::Required).await.0,
            Keys::Dtls => {
                let required = MediaEncryption::Required;
                server.dtls_client(required, KeyExchange::Dtls).await.0
            }
        };
        client.with_ice(Ice::On)
    }
}

/// The far end's audio and video. With DTLS it is the server of the one handshake and the client of
/// the other.
async fn both_of(keys: Keys, muxed: bool) -> [Far; 2] {
    both_on(Way::Ipv4, keys, muxed).await
}

async fn both_on(way: Way, keys: Keys, muxed: bool) -> [Far; 2] {
    let dtls = |shake| (keys == Keys::Dtls).then_some(shake);
    let audio = Far {
        shake: dtls(Shake::Server),
        ..Far::on(way, muxed).await
    };
    let video = Far {
        shake: dtls(Shake::Client { early: false }),
        ..Far::video_on(way, muxed).await
    };
    [audio, video]
}

fn has_media(heard: &Heard, more_than: u32) {
    assert!(heard.rtp > more_than && heard.rtcp > 0, "{heard:?}");
    assert_eq!(heard.early, 0, "{heard:?}");
}

fn both_received(report: &CallReport) {
    assert!(report.stats.received > 10, "{report:?}");
    let video = report.video.as_ref().expect("no video");
    assert!(video.stats.rtp_received > 10, "{report:?}");
}

async fn our_call(way: Way, keys: Keys, muxed: bool) {
    let [audio, video] = both_on(way, keys, muxed).await;
    let mut lines = keys.lines(&audio, 9);
    lines.extend(keys.lines(&video, 11));
    let server = server_on(way, Some(Box::new(move |_| (200, lines.clone()))), None).await;
    let client = keys.client(&server).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        server.answered_offer("video").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        let (ours, theirs) = (ice_of(&offer, "audio"), ice_of(&offer, "video"));
        assert_ne!(ours.ufrag, theirs.ufrag, "each has its own");
        tokio::join!(
            audio.talk(Role::Controlled, ours, keys.of_far(9), TALK),
            video.talk(Role::Controlled, theirs, keys.of_far(11), TALK),
        )
    };
    let call = client.call_with_video(server.account(), options(), camera(), progress);
    let (report, (heard, seen)) = both(call, script).await;
    let (checks, others) = at(&server.media);
    assert!(checks > 0 && others == 0, "{keys:?} {checks} {others}");
    has_media(&heard, 50);
    has_media(&seen, 10);
    both_received(&report.unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_video_takes_a_pair_of_its_own() {
    our_call(Way::Ipv4, Keys::None, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn its_rtcp_may_have_another_port() {
    our_call(Way::Ipv4, Keys::None, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keys_from_the_description_go_with_it() {
    our_call(Way::Ipv4, Keys::Sdes, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handshake_for_each_goes_with_it() {
    our_call(Way::Ipv4, Keys::Dtls, true).await;
}

/// The one stream looks for its way and the other goes where the description says.
async fn one_sided(kind: &str) {
    let [audio, video] = both_of(Keys::None, true).await;
    let without = |far: &Far| {
        let mut lines = far.lines("other1", false);
        lines.retain(|line| !line.starts_with("a=ice-") && !line.starts_with("a=candidate"));
        lines
    };
    let mut lines = match kind {
        "audio" => audio.lines(audio.ufrag, true),
        _ => without(&audio),
    };
    lines.extend(match kind {
        "video" => video.lines(video.ufrag, true),
        _ => without(&video),
    });
    let server = server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await;
    let client = Keys::None.client(&server).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        server.answered_offer("video").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        let far = if kind == "audio" { &audio } else { &video };
        let ours = ice_of(&offer, kind);
        far.talk(Role::Controlled, ours, None, TALK).await
    };
    let call = client.call_with_video(server.account(), options(), camera(), progress);
    let (report, heard) = both(call, script).await;
    report.unwrap();
    has_media(&heard, 10);
    let mut buf = [0u8; 2048];
    let (mut others, mut wrong) = (0, 0);
    while let Ok((n, _)) = server.media.try_recv_from(&mut buf) {
        let video = buf[..n][1] & 0x7F == 96;
        others += u32::from(buf[..n][0] >= 4 && video == (kind == "audio"));
        wrong += u32::from(buf[..n][0] >= 4 && buf[..n][1] < 192 && video == (kind == "video"));
    }
    assert!(
        others > 10,
        "the {kind} has ICE, and the other gave {others}"
    );
    assert_eq!(wrong, 0, "the {kind} at the address of its description");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_far_end_with_ice_for_the_audio_only_gets_the_video_where_it_says() {
    one_sided("audio").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_far_end_with_ice_for_the_video_only_gets_the_audio_where_it_says() {
    one_sided("video").await;
}

async fn their_call(keys: Keys) {
    let [mut audio, mut video] = both_of(keys, true).await;
    // The other way round than in a call of ours.
    std::mem::swap(&mut audio.shake, &mut video.shake);
    let mut lines = keys.lines(&audio, 9);
    lines.extend(keys.lines(&video, 11));
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let server = server_that(None, Some(&lines)).await;
    let client = keys.client(&server).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        let ok = server.final_response().await;
        let to = ok.headers.get("To").unwrap().to_string();
        let ack = request(server.port, Method::Ack, 1, &to, "");
        server.send.send(ack).unwrap();
        let (ours, theirs) = (ice_of(&ok.body, "audio"), ice_of(&ok.body, "video"));
        tokio::join!(
            audio.talk(Role::Controlling, ours, keys.of_far(9), TALK),
            video.talk(Role::Controlling, theirs, keys.of_far(11), TALK),
        )
    };
    let (heard, seen) = to_its_end(listen_with(&server, client, progress, script)).await;
    assert_eq!(at(&server.media).1, 0, "{keys:?}");
    has_media(&heard, 50);
    has_media(&seen, 10);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_we_answer_has_a_pair_for_each() {
    their_call(Keys::Sdes).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_we_answer_shakes_hands_over_each() {
    their_call(Keys::Dtls).await;
}

/// Somebody who knows the ports of the video, and is there first, does not take the far end's place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stranger_who_is_first_is_not_heard() {
    let [audio, video] = both_of(Keys::None, false).await;
    let video = Far {
        deaf: Duration::ZERO..Duration::from_millis(300),
        ..video
    };
    let mut lines = Keys::None.lines(&audio, 9);
    lines.extend(Keys::None.lines(&video, 11));
    let server = server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await;
    let client = Keys::None.client(&server).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let stranger = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let script = async {
        server.answered_offer("video").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        let (ours, theirs) = (ice_of(&offer, "audio"), ice_of(&offer, "video"));
        // Of its candidates: where its RTP is, and where its RTCP.
        let offer = String::from_utf8(offer.to_vec()).unwrap();
        let of_video = &offer[offer.find("m=video").unwrap()..];
        let ports: Vec<u16> = of_video
            .lines()
            .filter(|line| line.starts_with("a=candidate"))
            .map(|line| line.split(' ').nth(5).unwrap().parse().unwrap())
            .collect();
        assert_eq!(ports.len(), 2, "{offer}");
        for sequence in 0..5 {
            let mut picture = audio_packet(sequence, None);
            picture[1] = 96;
            for (datagram, port) in [picture, report_packet(None)].iter().zip(&ports) {
                let to = ("127.0.0.1", *port);
                stranger.send_to(datagram, to).await.unwrap();
            }
        }
        tokio::join!(
            audio.talk(Role::Controlled, ours, None, TALK),
            video.talk(Role::Controlled, theirs, None, TALK),
        )
    };
    let call = client.call_with_video(server.account(), options(), camera(), progress);
    let (report, (_, seen)) = both(call, script).await;
    has_media(&seen, 10);
    let report = report.unwrap();
    both_received(&report);
    assert_eq!(report.rtp_foreign, 10, "the stranger's: {report:?}");
}

/// Nor does its hello end the call, or begin the handshake in the far end's place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_hello_of_a_stranger_who_is_first_is_not_heard() {
    let late = |far| Far {
        deaf: Duration::ZERO..Duration::from_millis(300),
        ..far
    };
    let [audio, video] = both_of(Keys::Dtls, true).await.map(late);
    let mut lines = Keys::Dtls.lines(&audio, 9);
    lines.extend(Keys::Dtls.lines(&video, 11));
    let server = server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await;
    let client = Keys::Dtls.client(&server).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let stranger = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let script = async {
        server.answered_offer("video").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        let ours = ["audio", "video"].map(|kind| ice_of(&offer, kind));
        // The far end of the audio is the server of its handshake, and that of the video the client.
        for (kind, ice) in b"SC".iter().zip(&ours) {
            let to = ice.candidates[0].address;
            for _ in 0..3 {
                let hello = hello(*kind, 1, [0xC3; 32]);
                stranger.send_to(&hello, to).await.unwrap();
            }
        }
        let [ours, theirs] = ours;
        tokio::join!(
            audio.talk(Role::Controlled, ours, None, TALK),
            video.talk(Role::Controlled, theirs, None, TALK),
        )
    };
    let call = client.call_with_video(server.account(), options(), camera(), progress);
    let (report, (heard, seen)) = both(call, script).await;
    let report = report.unwrap();
    assert_eq!(
        report.reason,
        wisesip_core::EndReason::LocalBye,
        "{report:?}"
    );
    has_media(&heard, 50);
    has_media(&seen, 10);
    both_received(&report);
    assert_eq!(at(&stranger), (0, 0), "it was answered");
}

/// A session refresh or a hold repeats what the far end said of ICE, and the address in its
/// description, which hears nothing, still does not count. When ICE begins again for the video, the
/// audio stays where it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_offer_keeps_the_pair_of_the_video_until_ice_has_another() {
    let [audio, video] = both_of(Keys::None, true).await;
    let mut lines = Keys::None.lines(&audio, 9);
    lines.extend(Keys::None.lines(&video, 11));
    let first: Vec<&str> = lines.iter().map(String::as_str).collect();
    let server = server_that(None, Some(&first)).await;
    let client = Keys::None.client(&server).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        let ok = server.final_response().await;
        let to = ok.headers.get("To").unwrap().to_string();
        let ack = request(server.port, Method::Ack, 1, &to, "");
        server.send.send(ack).unwrap();
        let (ours, theirs) = (ice_of(&ok.body, "audio"), ice_of(&ok.body, "video"));
        // Enough for a busy machine too.
        let time = Duration::from_secs(2);
        let (_, seen) = tokio::join!(
            audio.talk(Role::Controlling, ours.clone(), None, time),
            video.talk(Role::Controlling, theirs.clone(), None, time),
        );
        has_media(&seen, 5);
        let again = offer_again(&server, &ok, 2, &lines).await;
        says_the_pair(again.as_bytes(), "video", &theirs, None);
        at(&video.rtp);
        assert!(goes_on(&video.rtp).await, "it went away from its pair");
        assert_eq!(at(&server.media).1, 0, "to the address described");

        let moved = Far {
            ufrag: "another",
            ..Far::video(true).await
        };
        let mut lines = Keys::None.lines(&audio, 9);
        lines.extend(Keys::None.lines(&moved, 11));
        let answer = offer_again(&server, &ok, 3, &lines).await;
        says_the_pair(answer.as_bytes(), "audio", &ours, None);
        let anew = ice_of(answer.as_bytes(), "video");
        assert!(anew.ufrag != theirs.ufrag && anew.password != theirs.password);
        assert_eq!(anew.candidates, theirs.candidates);
        at(&video.rtp);
        assert!(goes_on(&video.rtp).await, "the old pair is good until then");
        has_media(&moved.talk(Role::Controlling, anew, None, time).await, 5);
        at(&video.rtp);
        at(&audio.rtp);
        assert!(goes_on(&moved.rtp).await, "it is not on its new pair");
        assert_eq!(at(&video.rtp).1, 0, "to the old pair too");
        assert!(goes_on(&audio.rtp).await, "the audio went away");
    };
    to_its_end(listen_with(&server, client, progress, script)).await;
}

/// A far end that takes the video out of the call has no more to do with its pair. When it brings the
/// video back, with the user name it had, ICE begins as for a new stream (RFC 8839 section 4.4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_video_that_was_removed_comes_back_with_a_new_start_of_ice() {
    let [audio, video] = both_of(Keys::None, true).await;
    let sound = Keys::None.lines(&audio, 9);
    let whole = [sound.clone(), Keys::None.lines(&video, 11)].concat();
    let first: Vec<&str> = whole.iter().map(String::as_str).collect();
    let server = server_that(None, Some(&first)).await;
    let client = Keys::None.client(&server).await;
    let (progress, mut steps) = mpsc::unbounded_channel();
    let script = async {
        let ok = server.final_response().await;
        let to = ok.headers.get("To").unwrap().to_string();
        let ack = request(server.port, Method::Ack, 1, &to, "");
        server.send.send(ack).unwrap();
        let (ours, theirs) = (ice_of(&ok.body, "audio"), ice_of(&ok.body, "video"));
        let time = Duration::from_millis(1500);
        let (_, seen) = tokio::join!(
            audio.talk(Role::Controlling, ours, None, time),
            video.talk(Role::Controlling, theirs.clone(), None, time),
        );
        has_media(&seen, 5);

        let without = [sound, vec!["m=video 0 RTP/AVP 96".to_string()]].concat();
        let answer = offer_again(&server, &ok, 2, &without).await;
        assert!(answer.contains("m=video 0 "), "{answer}");
        tokio::time::sleep(Duration::from_millis(100)).await;
        at(&video.rtp);
        // Consent is asked for every 4 to 6 s.
        tokio::time::sleep(Duration::from_millis(6500)).await;
        assert_eq!(at(&video.rtp), (0, 0), "of a stream that is gone");
        assert_eq!(at(&server.media).1, 0, "reports of a stream that is gone");

        let answer = offer_again(&server, &ok, 3, &whole).await;
        assert_eq!(ice_of(answer.as_bytes(), "video"), theirs);
        let seen = video.talk(Role::Controlling, theirs, None, time).await;
        has_media(&seen, 5);
        assert_eq!(at(&server.media).1, 0, "to the address described");
    };
    to_its_end(listen_with(&server, client, progress, script)).await;
    while let Ok(step) = steps.try_recv() {
        let lost = matches!(
            step,
            ListenProgress::IceInterrupted(_) | ListenProgress::IceFailed(_)
        );
        assert!(!lost, "{step:?}");
    }
}

/// The app hears that the video has no way, and nothing better when the far end takes it out of the
/// call for that, until it is back and has one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_video_without_a_way_is_not_restored_by_its_removal() {
    let [audio, video] = both_of(Keys::None, true).await;
    let sound = Keys::None.lines(&audio, 9);
    let whole = [sound.clone(), Keys::None.lines(&video, 11)].concat();
    let first: Vec<&str> = whole.iter().map(String::as_str).collect();
    let server = server_that(None, Some(&first)).await;
    let client = Keys::None.client(&server).await;
    let (progress, mut steps) = mpsc::unbounded_channel();
    // The audio's far end answers no check later, which is told too.
    let mut health = async move || loop {
        match steps.recv().await.expect("the call goes on") {
            ListenProgress::IceFailed(IceStream::Video) => return "failed",
            ListenProgress::IceInterrupted(IceStream::Video) => return "interrupted",
            ListenProgress::IceRestored(IceStream::Video) => return "restored",
            _ => {}
        }
    };
    let script = async {
        let ok = server.final_response().await;
        let to = ok.headers.get("To").unwrap().to_string();
        let ack = request(server.port, Method::Ack, 1, &to, "");
        server.send.send(ack).unwrap();
        let (ours, theirs) = (ice_of(&ok.body, "audio"), ice_of(&ok.body, "video"));
        let second = Duration::from_secs(1);
        audio.talk(Role::Controlling, ours, None, second).await;
        assert_eq!(health().await, "failed");

        let without = [sound, vec!["m=video 0 RTP/AVP 96".to_string()]].concat();
        offer_again(&server, &ok, 2, &without).await;
        let news = tokio::time::timeout(second, health()).await;
        assert!(news.is_err(), "{news:?}");

        offer_again(&server, &ok, 3, &whole).await;
        let seen = video.talk(Role::Controlling, theirs, None, second).await;
        has_media(&seen, 5);
        assert_eq!(health().await, "restored");
    };
    to_its_end(listen_with(&server, client, progress, script)).await;
}

/// We hold a call with video and resume it: each stream keeps its own pair, and its keys.
async fn our_hold(way: Way, keys: Keys) {
    let [audio, video] = both_on(way, keys, true).await;
    let mut lines = keys.lines(&audio, 9);
    lines.extend(keys.lines(&video, 11));
    let answer = move |offer: &str| {
        let mut lines = lines.clone();
        if offer.contains("a=sendonly") {
            hold(&mut lines);
        }
        (200, lines)
    };
    let server = server_on(way, Some(Box::new(answer)), None).await;
    let client = keys.client(&server).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let options = CallOptions {
        duration: Duration::from_secs(7),
        hold_at: Some(Duration::from_secs(3)),
        hold_for: Duration::from_secs(1),
        ..call_options()
    };
    let script = async {
        server.answered_offer("video").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        let kinds = ["audio", "video"];
        let first = kinds.map(|kind| ice_of(&offer, kind));
        let [ours, theirs] = first.clone();
        let long = Duration::from_secs(8);
        let begun = std::time::Instant::now();
        let resumed = async {
            while server.requests(Method::Invite).len() < 3 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            std::time::Instant::now()
        };
        let (heard, seen, resumed) = tokio::join!(
            audio.talk(Role::Controlled, ours, keys.of_far(9), long),
            video.talk(Role::Controlled, theirs, keys.of_far(11), long),
            resumed,
        );
        let held = server.requests(Method::Invite);
        assert_eq!(held.len(), 3, "a hold and a resume");
        for (offer, direction) in held[1..].iter().zip(["a=sendonly", "a=sendrecv"]) {
            let text = String::from_utf8_lossy(&offer.body);
            assert_eq!(text.matches(direction).count(), 2, "{text}");
            for ((kind, first), far) in kinds.iter().zip(&first).zip([&audio, &video]) {
                let port = first.candidates[0].address.port();
                let ours = match way {
                    Way::Ipv6 => first.candidates[1].address,
                    // As the far end sees it.
                    _ => (way.works(), port).into(),
                };
                says_the_pair_of(ours, &offer.body, kind, first, Some(&far.rtp));
            }
        }
        for (heard, far) in [(heard, &audio), (seen, &video)] {
            has_media(&heard, 10);
            assert_eq!(heard.hellos, u32::from(keys == Keys::Dtls), "{heard:?}");
            let last = far.last_media.lock().unwrap().unwrap();
            let after = last.saturating_duration_since(resumed);
            assert!(
                after > Duration::from_secs(1),
                "{keys:?} {} {after:?}",
                far.kind
            );
        }
        assert_eq!(at(&server.media).1, 0, "to the address described");
        resumed - begun
    };
    let call = client.call_with_video(server.account(), options, camera(), progress);
    let (report, resumed) = both(call, script).await;
    let report = report.unwrap();
    assert_eq!(report.holds, 1);
    assert!(report.rtp_received_after_resume > 100, "{report:?}");
    // The far end sends a packet every 10 ms, so that no more than these came before the resume.
    let before = resumed.as_millis() as u64 / 10 + 1;
    let video = report.video.as_ref().expect("no video");
    assert!(video.stats.rtp_received > before + 100, "{report:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_ipv6_too_the_keys_and_the_hold_go_with_each() {
    tokio::join!(
        our_call(Way::Ipv6, Keys::Sdes, false),
        our_hold(Way::Ipv6, Keys::Dtls),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn through_a_nat64_too_the_keys_and_the_hold_go_with_each() {
    tokio::join!(
        our_call(Way::Nat64, Keys::Sdes, false),
        our_hold(Way::Nat64, Keys::Dtls),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn our_hold_keeps_the_pair_of_each() {
    our_hold(Way::Ipv4, Keys::None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn our_hold_keeps_the_pair_of_each_with_keys_from_the_description() {
    our_hold(Way::Ipv4, Keys::Sdes).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn our_hold_keeps_the_pair_and_the_handshake_of_each() {
    our_hold(Way::Ipv4, Keys::Dtls).await;
}

#[tokio::test]
async fn a_hold_before_there_is_a_pair_repeats_everything_of_each() {
    let [audio, video] = both_of(Keys::None, false).await;
    let mut lines = Keys::None.lines(&audio, 9);
    lines.extend(Keys::None.lines(&video, 11));
    let answer = move |offer: &str| {
        let mut lines = lines.clone();
        if offer.contains("a=sendonly") {
            hold(&mut lines);
        }
        (200, lines)
    };
    let server = server_that(Some(Box::new(answer)), None).await;
    let client = Keys::None.client(&server).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let options = CallOptions {
        duration: Duration::from_secs(1),
        hold_at: Some(Duration::from_millis(200)),
        hold_for: Duration::from_millis(300),
        ..call_options()
    };
    let call = client.call_with_video(server.account(), options, camera(), progress);
    assert_eq!(call.await.unwrap().holds, 1);
    let offers = server.requests(Method::Invite);
    assert_eq!(offers.len(), 3, "a hold and a resume");
    let of_ice = |offer: &wisesip_sip::Request| {
        let text = String::from_utf8(offer.body.to_vec()).unwrap();
        assert!(!text.contains("remote-candidates"), "{text}");
        let names = ["m=", "a=ice-ufrag", "a=ice-pwd", "a=candidate"];
        let lines = text
            .lines()
            .filter(|l| names.iter().any(|n| l.starts_with(n)));
        // The formats are fewer once they are agreed.
        let lines = lines.map(|line| line.split(" RTP/AVP").next().unwrap().to_string());
        lines.collect::<Vec<_>>()
    };
    let first = of_ice(&offers[0]);
    assert_eq!(first.len(), 2 * 5, "{first:?}");
    assert_eq!([&offers[1], &offers[2]].map(of_ice), [first.clone(), first]);
}

/// A server changed the addresses in our answer to its own. The caller goes without ICE then, with
/// its pictures too: what it sends and gets goes through that server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_caller_that_got_our_answer_rewritten_and_we_see_each_other() {
    let [audio, video] = both_of(Keys::None, true).await;
    let mut lines = Keys::None.lines(&audio, 9);
    lines.extend(Keys::None.lines(&video, 11));
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let server = server_that(None, Some(&lines)).await;
    let client = Keys::None.client(&server).await;
    let (progress, mut steps) = mpsc::unbounded_channel();
    let script = async {
        let ok = server.final_response().await;
        let to = ok.headers.get("To").unwrap();
        let ack = request(server.port, Method::Ack, 1, to, "");
        server.send.send(ack).unwrap();
        let ports = ["audio", "video"].map(|kind| ice_of(&ok.body, kind).candidates[0].address);
        // When each began to come, by its payload type.
        let (start, mut first) = (std::time::Instant::now(), [None; 2]);
        let mut buf = [0u8; 2048];
        for sequence in 0..200 {
            for (kind, to) in [0, 96].into_iter().zip(ports) {
                let mut packet = audio_packet(sequence, None);
                packet[1] = kind;
                server.media.send_to(&packet, to).await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            while let Ok((_, from)) = server.media.try_recv_from(&mut buf) {
                let of = match buf[1] & 0x7F {
                    _ if buf[0] < 4 => continue,
                    0 => 0,
                    96 => 1,
                    _ => continue,
                };
                assert_eq!(from, ports[of]);
                first[of].get_or_insert_with(|| start.elapsed());
            }
        }
        for at in first {
            assert!(
                at.expect("nothing comes") < Duration::from_secs(2),
                "{first:?}"
            );
        }
        let bye = request(server.port, Method::Bye, 2, to, "");
        server.send.send(bye).unwrap();
        loop {
            match steps.recv().await.unwrap() {
                ListenProgress::Ended(report) => break report,
                ListenProgress::IceFailed(_) => panic!("it is heard"),
                _ => {}
            }
        }
    };
    both_received(&to_its_end(listen_with(&server, client, progress, script)).await);
}
