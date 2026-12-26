//! Video and DTLS through a TURN relay: one for each stream of the call.

mod scripted;

use scripted::far::{Far, Shake, ice_of};
use scripted::log::Log;
use scripted::relay::{PASSWORD, Relay};
use scripted::*;
use std::{
    net::SocketAddr,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::sync::mpsc;
use wisesip_core::{
    AudioFeed, CallError, CallOptions, Client, Ice, KeyExchange, ListenProgress, MediaEncryption,
    Phone, PhoneConfig, PhoneEvent, PhoneMedia, TlsProvider, TlsStream, Transport, VideoFeed,
};
use wisesip_ice::{Role, turn::method::*};
use wisesip_sip::Method;

/// TLS that encrypts nothing.
struct NoTls;

impl TlsProvider for NoTls {
    fn connect(&self, _: &str, tcp: tokio::net::TcpStream) -> wisesip_core::tls::TlsConnecting {
        Box::pin(async move { Ok(Box::new(tcp) as Box<dyn TlsStream>) })
    }
}

fn text(body: &[u8]) -> String {
    String::from_utf8(body.to_vec()).unwrap()
}

/// The part of `description` for `kind`.
fn part<'a>(description: &'a str, kind: &str) -> &'a str {
    let video = description.find("m=video").expect("no video");
    match kind {
        "video" => &description[video..],
        _ => &description[..video],
    }
}

/// The relay's addresses for one stream, RTP first.
fn relayed(part: &str) -> Vec<SocketAddr> {
    let lines = part.lines().filter(|l| l.contains("typ relay"));
    lines
        .map(|l| {
            let fields: Vec<&str> = l.split(' ').collect();
            format!("{}:{}", fields[4], fields[5]).parse().unwrap()
        })
        .collect()
}

/// Everything in the description that is an address is the relay's.
fn names_only_the_relay(description: &[u8], components: usize) {
    let description = text(description);
    for kind in ["audio", "video"] {
        let part = part(&description, kind);
        let relayed = relayed(part);
        assert_eq!(relayed.len(), components, "{part}");
        assert_eq!(part.matches("a=candidate").count(), components);
        assert_eq!(port_of(&description, kind), relayed[0].port());
        for line in part.lines().filter(|l| l.contains(" typ ")) {
            assert!(line.ends_with("typ relay raddr 0.0.0.0 rport 9"), "{line}");
        }
    }
}

async fn client(server: &Server, relay: &Relay, ice: Ice, dtls: bool) -> Client {
    let client = match dtls {
        true => {
            let (required, dtls) = (MediaEncryption::Required, KeyExchange::Dtls);
            server.dtls_client(required, dtls).await.0
        }
        false => server.client_with(MediaEncryption::Off).await.0,
    };
    client
        .with_ice(ice)
        .with_turn_server(relay.access())
        .with_turn_tls(Arc::new(NoTls))
}

const TALK: Duration = Duration::from_millis(3000);

fn options() -> CallOptions {
    CallOptions {
        duration: Duration::from_millis(3500),
        ..call_options()
    }
}

/// The far end's audio and video, and what its description says of them.
async fn both_of(dtls: bool, muxed: bool) -> ([Far; 2], Vec<String>) {
    let audio = Far {
        shake: dtls.then_some(Shake::Server),
        ..Far::new(muxed).await
    };
    let video = Far {
        shake: dtls.then_some(Shake::Client { early: false }),
        ..Far::video(muxed).await
    };
    let both = [audio, video];
    let lines = lines_of(&both, dtls);
    (both, lines)
}

fn lines_of(both: &[Far], dtls: bool) -> Vec<String> {
    let lines = both.iter().flat_map(|far| match dtls {
        true => far.dtls_lines(far.ufrag()),
        false => far.lines(far.ufrag(), true),
    });
    lines.collect()
}

/// Only what comes from the relay reaches the far end.
async fn talk([audio, video]: [Far; 2], role: Role, ours: &[u8], ice: Ice) {
    let description = text(ours);
    let hears = |far: Far, kind| Far {
        hears_only: relayed(part(&description, kind)),
        ..far
    };
    let (audio, video) = (hears(audio, "audio"), hears(video, "video"));
    let (heard, seen) = tokio::join!(
        audio.talk(role, ice_of(ours, "audio"), None, TALK),
        video.talk(role, ice_of(ours, "video"), None, TALK),
    );
    for (heard, more_than) in [(&heard, 50), (&seen, 10)] {
        assert!(heard.rtp > more_than && heard.rtcp > 0, "{heard:?}");
        assert_eq!(heard.early, 0, "{heard:?}");
        assert_eq!(heard.blocked == 0, ice == Ice::RelayOnly, "{heard:?}");
    }
}

async fn our_call(transport: Transport, ice: Ice, dtls: bool, muxed: bool) {
    let (far, lines) = both_of(dtls, muxed).await;
    let server = server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await;
    let relay = Relay::over(transport).await;
    let client = client(&server, &relay, ice, dtls).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    // DTLS always has RTCP on the port of the media.
    let components = if dtls { 1 } else { 2 };
    let script = async {
        server.answered_offer("video").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        if ice == Ice::RelayOnly {
            names_only_the_relay(&offer, relayed(part(&text(&offer), "audio")).len());
        }
        assert!(relayed(part(&text(&offer), "video")).len() >= components);
        talk(far, Role::Controlled, &offer, ice).await;
    };
    let call = client.call_with_video(server.account(), options(), camera(), progress);
    let (report, ()) = both(call, script).await;
    let report = report.unwrap();
    assert!(report.stats.received > 10, "{report:?}");
    let video = report.video.as_ref().expect("no video");
    assert!(video.stats.rtp_received > 10, "{report:?}");
    relay.gives_back(4).await;
    let streams = if transport == Transport::Udp { 0 } else { 4 };
    assert_eq!(relay.connections(), streams);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn both_go_through_the_relay_when_nothing_direct_does() {
    our_call(Transport::Udp, Ice::On, false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handshake_for_each_goes_through_the_relay() {
    our_call(Transport::Udp, Ice::On, true, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_only_takes_video_and_dtls_and_uses_nothing_else() {
    our_call(Transport::Udp, Ice::RelayOnly, true, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn both_go_through_a_relay_over_tls() {
    our_call(Transport::Tls, Ice::RelayOnly, true, true).await;
}

/// Audio and video without ICE, both at the same address.
fn plain() -> Vec<String> {
    let mut lines = vec!["m=audio PORT RTP/AVP 0", "m=video PORT RTP/AVP 96"];
    lines.extend(H264);
    lines.into_iter().map(String::from).collect()
}

/// Talk like a phone without ICE to the relay's addresses that `description` has, for two seconds:
/// how much audio and video came. All of it has to come from there.
async fn plain_talk(server: &Server, relay: &Relay, description: &[u8]) -> [u32; 2] {
    let description = text(description);
    let [audio, video] = ["audio", "video"].map(|kind| {
        let to = SocketAddr::from(([127, 0, 0, 1], port_of(&description, kind)));
        assert!(!relay.clients().contains(&to), "our own: {description}");
        to
    });
    assert_ne!(audio, video);
    let (mut heard, mut buf) = ([0, 0], [0u8; 2048]);
    for sequence in 0..200 {
        let sound = audio_packet(sequence, None);
        let mut picture = sound.clone();
        picture[1] = 96;
        for (datagram, to) in [(sound, audio), (picture, video)] {
            server.media.send_to(&datagram, to).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        while let Ok((n, from)) = server.media.try_recv_from(&mut buf) {
            assert!(n > 12 && buf[0] >= 0x80, "{:?}", &buf[..n]);
            let of_video = buf[1] & 0x7F == 96;
            assert_eq!(from, if of_video { video } else { audio }, "past the relay");
            heard[usize::from(of_video)] += 1;
        }
    }
    heard
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_only_reaches_a_far_end_without_ice() {
    let server = server_that(Some(Box::new(|_| (200, plain()))), None).await;
    let relay = Relay::new().await;
    let client = client(&server, &relay, Ice::RelayOnly, false).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let stranger = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let script = async {
        server.answered_offer("video").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        let ours = relay.clients();
        assert_eq!(ours.len(), 4);
        for port in ours {
            let datagram = audio_packet(1, None);
            stranger.send_to(&datagram, port).await.unwrap();
        }
        plain_talk(&server, &relay, &offer).await
    };
    let call = client.call_with_video(server.account(), options(), camera(), progress);
    let (report, heard) = both(call, script).await;
    let report = report.unwrap();
    assert!(heard[0] > 50 && heard[1] > 10, "{heard:?} {report:?}");
    let video = report.video.as_ref().expect("no video");
    assert!(video.stats.rtp_received > 10, "{report:?}");
    assert_eq!(report.rtp_foreign, 4, "past the relay: {report:?}");
    relay.gives_back(4).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_only_answers_a_far_end_without_ice() {
    let lines = plain();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let server = server_that(None, Some(&lines)).await;
    let relay = Relay::new().await;
    let client = client(&server, &relay, Ice::RelayOnly, false).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        let ok = server.final_response().await;
        let to = ok.headers.get("To").unwrap().to_string();
        let ack = request(server.port, Method::Ack, 1, &to, "");
        server.send.send(ack).unwrap();
        assert!(!text(&ok.body).contains("candidate"));
        let heard = plain_talk(&server, &relay, &ok.body).await;
        assert!(heard[0] > 50 && heard[1] > 10, "{heard:?}");
    };
    to_its_end(listen_with(&server, client, progress, script)).await;
    relay.gives_back(4).await;
}

async fn their_call(dtls: bool) {
    let ([mut audio, mut video], _) = both_of(dtls, true).await;
    // The other way round than in a call of ours.
    std::mem::swap(&mut audio.shake, &mut video.shake);
    let far = [audio, video];
    let lines = lines_of(&far, dtls);
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let server = server_that(None, Some(&lines)).await;
    let relay = Relay::new().await;
    let client = client(&server, &relay, Ice::RelayOnly, dtls).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        let ok = server.final_response().await;
        assert_eq!(ok.status, 200);
        let to = ok.headers.get("To").unwrap().to_string();
        let ack = request(server.port, Method::Ack, 1, &to, "");
        server.send.send(ack).unwrap();
        names_only_the_relay(&ok.body, 1);
        talk(far, Role::Controlling, &ok.body, Ice::RelayOnly).await;
    };
    to_its_end(listen_with(&server, client, progress, script)).await;
    relay.gives_back(4).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_only_answers_with_video() {
    their_call(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_only_answers_with_dtls() {
    their_call(true).await;
}

/// One of the two has its relay and the other does not get one: its address must not be told, so
/// there is no call, and what we got is given back.
#[tokio::test]
async fn relay_only_makes_no_call_with_a_relay_for_one_stream_only() {
    for few in [1, 2, 3] {
        let (_, lines) = both_of(false, true).await;
        let server = server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await;
        let relay = Relay::new().await;
        relay.most.store(few, Ordering::Relaxed);
        let client = client(&server, &relay, Ice::RelayOnly, false).await;
        let (progress, _steps) = mpsc::unbounded_channel();
        let call = client.call_with_video(server.account(), options(), camera(), progress);
        let error = to_its_end(call).await.unwrap_err();
        assert!(matches!(error, CallError::Relay(_)), "{error:?}");
        assert!(server.requests(Method::Invite).is_empty());
        relay.gives_back(few as usize).await;
    }
}

#[tokio::test]
async fn relay_only_takes_no_call_with_a_relay_for_one_stream_only() {
    let (_, lines) = both_of(false, true).await;
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let server = server_that(None, Some(&lines)).await;
    let relay = Relay::new().await;
    relay.most.store(2, Ordering::Relaxed);
    let client = client(&server, &relay, Ice::RelayOnly, false).await;
    let (progress, mut steps) = mpsc::unbounded_channel();
    let refusal = listen_with(&server, client, progress, server.final_response()).await;
    assert_eq!(refusal.status, 480);
    let refused = std::iter::from_fn(|| steps.try_recv().ok())
        .any(|step| matches!(step, ListenProgress::Rejected { status: 480, .. }));
    assert!(refused);
    relay.gives_back(2).await;
}

type Events = mpsc::UnboundedReceiver<PhoneEvent>;

async fn until_event<T>(events: &mut Events, wanted: impl Fn(PhoneEvent) -> Option<T>) -> T {
    let come = async {
        loop {
            if let Some(found) = wanted(events.recv().await.expect("the phone has stopped")) {
                return found;
            }
        }
    };
    let come = within(Duration::from_secs(10), come).await;
    come.expect("the event did not come")
}

/// The relays last 4 s, and the phone rings for longer. Answered without the video, the call has
/// audio over its own, and what the video had is given back at once.
#[tokio::test]
async fn both_relays_are_kept_while_it_rings_and_the_videos_goes_with_an_answer_without_it() {
    for with_video in [true, false] {
        let ([audio, _video], lines) = both_of(false, true).await;
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let server = server_that(None, Some(&lines)).await;
        let relay = Relay::new().await;
        relay.lifetime.store(4, Ordering::Relaxed);
        let client = client(&server, &relay, Ice::RelayOnly, false).await;
        let config = PhoneConfig {
            account: server.account(),
            media_timeout: Duration::ZERO,
            answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
            session_expires: None,
            message_types: wisesip_core::default_message_types(),
        };
        let media = PhoneMedia {
            audio_feed: AudioFeed::new(),
            audio_tap: None,
            video_feed: VideoFeed::new(),
            video_tap: None,
        };
        let (phone, mut events) = Phone::start(client, config, media);
        let call = until_event(&mut events, |event| match event {
            PhoneEvent::Incoming { call, .. } => Some(call),
            _ => None,
        })
        .await;
        tokio::time::sleep(Duration::from_millis(5000)).await;
        assert!(relay.count(REFRESH) >= 8, "{}", relay.count(REFRESH));
        assert_eq!(relay.allocations(), (4, 0));
        phone.answer(call, with_video).unwrap();
        let ok = server.final_response().await;
        let to = ok.headers.get("To").unwrap().to_string();
        let ack = request(server.port, Method::Ack, 1, &to, "");
        server.send.send(ack).unwrap();
        let answer = text(&ok.body);
        assert_eq!(port_of(&answer, "video") != 0, with_video, "{answer}");
        let time = Duration::from_secs(1);
        let ours = ice_of(&ok.body, "audio");
        let heard = audio.talk(Role::Controlling, ours, None, time).await;
        assert!(heard.rtp > 10, "{heard:?}");
        // Those of the ports for RTCP, which the far end does without, go too.
        let given_back = if with_video { 2 } else { 3 };
        assert_eq!(relay.allocations(), (4, given_back));
        phone.stop();
        relay.gives_back(4).await;
    }
}

/// The log says which way the video took, and neither its passwords nor the relay's.
#[tokio::test]
async fn the_log_has_the_videos_way_and_no_password() {
    let (log, _logging) = Log::start();
    let (far, lines) = both_of(false, true).await;
    let server = server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await;
    let relay = Relay::new().await;
    let client = client(&server, &relay, Ice::RelayOnly, false).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        server.answered_offer("video").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        let secrets = ["audio", "video"].map(|kind| ice_of(&offer, kind).password);
        talk(far, Role::Controlled, &offer, Ice::RelayOnly).await;
        secrets
    };
    let call = client.call_with_video(server.account(), options(), camera(), progress);
    let (report, secrets) = both(call, script).await;
    report.unwrap();
    let log = log.text();
    assert!(log.contains("video"), "nothing of the video in {log}");
    let far = [scripted::far::PASSWORD, PASSWORD].map(String::from);
    for secret in secrets.iter().chain(&far) {
        assert!(!log.contains(secret.as_str()));
    }
}
