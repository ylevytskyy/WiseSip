//! ICE for the video of a call: a way of its own beside the audio's, with any kind of keys, also
//! when the far end has ICE for one of the two only.

mod scripted;

use scripted::far::{Far, Heard, Shake, ice_of};
use scripted::*;
use std::time::Duration;
use tokio::{net::UdpSocket, sync::mpsc};
use wisesip_core::{CallOptions, CallReport, Client, Ice, KeyExchange, MediaEncryption};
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
            Keys::Dtls => far.dtls_lines(far.ufrag()),
            _ => far.lines(far.ufrag(), true),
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
    let dtls = |shake| (keys == Keys::Dtls).then_some(shake);
    let audio = Far {
        shake: dtls(Shake::Server),
        ..Far::new(muxed).await
    };
    let video = Far {
        shake: dtls(Shake::Client { early: false }),
        ..Far::video(muxed).await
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

async fn our_call(keys: Keys, muxed: bool) {
    let [audio, video] = both_of(keys, muxed).await;
    let mut lines = keys.lines(&audio, 9);
    lines.extend(keys.lines(&video, 11));
    let server = server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await;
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
    our_call(Keys::None, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn its_rtcp_may_have_another_port() {
    our_call(Keys::None, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keys_from_the_description_go_with_it() {
    our_call(Keys::Sdes, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handshake_for_each_goes_with_it() {
    our_call(Keys::Dtls, true).await;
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
        "audio" => audio.lines(audio.ufrag(), true),
        _ => without(&audio),
    };
    lines.extend(match kind {
        "video" => video.lines(video.ufrag(), true),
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
        deaf: Duration::from_millis(300),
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
        deaf: Duration::from_millis(300),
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
/// description, which hears nothing, still does not count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_offer_keeps_the_pair_of_the_video() {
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
        let second = Duration::from_secs(1);
        let (_, seen) = tokio::join!(
            audio.talk(Role::Controlling, ours, None, second),
            video.talk(Role::Controlling, theirs.clone(), None, second),
        );
        has_media(&seen, 5);
        let again = offer_again(&server, &ok, 2, &lines).await;
        assert_eq!(ice_of(again.as_bytes(), "video"), theirs);
        at(&video.rtp);
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert!(at(&video.rtp).1 > 5, "the video went away from its pair");
        assert_eq!(at(&server.media).1, 0, "to the address described");
    };
    to_its_end(listen_with(&server, client, progress, script)).await;
}
