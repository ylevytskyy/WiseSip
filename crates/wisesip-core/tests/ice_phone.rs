//! What a phone tells of a call whose way is lost, comes back or is never found. These tests take as
//! long as the real limits do: 15 s until the app is told, 30 s until nothing more is sent.

mod scripted;

use scripted::far::{Far, ice_in};
use scripted::*;
use std::{
    ops::Range,
    time::{Duration, Instant},
};
use wisesip_core::{
    AudioFeed, CallEnd, Ice, IceStream, MediaEncryption, Phone, PhoneConfig, PhoneEvent,
    PhoneMedia, VideoFeed,
};
use wisesip_ice::Role;
use wisesip_sip::Method;

const LONG: Duration = Duration::from_secs(55);

/// What a phone told of ICE and of the end of its call, and when after the answer. The far end takes
/// no check for `deaf`; the call is ours or theirs.
async fn told(ours: bool, deaf: Range<u64>, until: usize) -> Vec<(PhoneEvent, f32)> {
    let far = Far {
        deaf: Duration::from_secs(deaf.start)..Duration::from_secs(deaf.end),
        ..Far::new(true).await
    };
    let lines = far.lines(far.ufrag, true);
    let server = if ours {
        server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await
    } else {
        let offer: Vec<&str> = lines.iter().map(String::as_str).collect();
        server_that(None, Some(&offer)).await
    };
    let client = server.client_with(MediaEncryption::Off).await.0;
    let config = PhoneConfig {
        account: server.account(),
        // Longer than it takes to tell: a far end without a way is silent.
        media_timeout: Duration::from_secs(20),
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
    let (phone, mut events) = Phone::start(client.with_ice(Ice::On), config, media);
    let mut call = None;
    let mut told = Vec::new();
    let mut answered = Instant::now();
    let listening = async {
        while told.len() < until {
            let event = events.recv().await.expect("the phone has stopped");
            match event {
                PhoneEvent::Registered { .. } if ours => {
                    call = Some(phone.dial("1003", false).unwrap());
                }
                PhoneEvent::Incoming { call: id, .. } => {
                    call = Some(id);
                    phone.answer(id, false).unwrap();
                }
                PhoneEvent::Answered { .. } => answered = Instant::now(),
                PhoneEvent::IceInterrupted { call: of, .. }
                | PhoneEvent::IceFailed { call: of, .. }
                | PhoneEvent::IceRestored { call: of, .. }
                | PhoneEvent::Ended { call: of, .. } => {
                    assert_eq!(Some(of), call);
                    told.push((event, answered.elapsed().as_secs_f32()));
                }
                _ => {}
            }
        }
    };
    let talking = async {
        let (role, theirs) = if ours {
            server.first_answered_offer("audio").await;
            let offer = server.requests(Method::Invite).remove(0).body;
            (Role::Controlled, ice_in(&offer))
        } else {
            let ok = server.final_response().await;
            let to = ok.headers.get("To").unwrap().to_string();
            let ack = request(server.port, Method::Ack, 1, &to, "");
            server.send.send(ack).unwrap();
            (Role::Controlling, ice_in(&ok.body))
        };
        far.talk(role, theirs, None, LONG).await
    };
    tokio::select! {
        come = within(LONG, listening) => come.expect("it is told"),
        _ = talking => panic!("nothing was told"),
    }
    told
}

#[tokio::test]
async fn a_phone_tells_of_a_way_that_is_lost_and_comes_back() {
    let (ours, theirs) = tokio::join!(told(true, 4..24, 2), told(false, 4..24, 2));
    for told in [ours, theirs] {
        let [
            (PhoneEvent::IceInterrupted { stream: lost, .. }, at),
            (PhoneEvent::IceRestored { stream: back, .. }, again),
        ] = &told[..]
        else {
            panic!("{told:?}");
        };
        assert_eq!((*lost, *back), (IceStream::Audio, IceStream::Audio));
        assert!((14.9..20.0).contains(at), "{told:?}");
        assert!((23.9..31.0).contains(again), "{told:?}");
    }
}

#[tokio::test]
async fn a_phone_tells_that_no_way_is_found_and_then_the_call_ends() {
    let (ours, theirs) = tokio::join!(told(true, 0..60, 2), told(false, 0..60, 2));
    for told in [ours, theirs] {
        let [
            (PhoneEvent::IceFailed { stream, .. }, at),
            (PhoneEvent::Ended { end, .. }, over),
        ] = &told[..]
        else {
            panic!("{told:?}");
        };
        assert_eq!((*stream, *end), (IceStream::Audio, CallEnd::MediaTimeout));
        assert!((14.9..17.0).contains(at), "{told:?}");
        assert!((19.9..23.0).contains(over), "{told:?}");
    }
}
