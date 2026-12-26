//! Live audio and video in and out of the Core: a feed on one side of two real loopback media
//! sessions, a tap on the other.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};
use wisesip_core::{
    AudioFeed, AudioSink, AudioSource, AudioTap, MediaSession, VideoFeed, VideoHandle, VideoIo,
    VideoOptions, VideoSession, VideoSource, VideoTap,
};
use wisesip_sdp::{AudioFormat, Direction, Negotiated, VideoNegotiated};
use wisesip_video::{Camera, Frame, read_counter};

const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn negotiated(remote_port: u16) -> Negotiated {
    Negotiated {
        format: AudioFormat::Pcmu,
        payload_type: AudioFormat::Pcmu.payload_type(),
        remote: SocketAddr::new(LOCAL, remote_port),
        direction: Direction::SendRecv,
        event_payload_type: None,
        crypto: None,
        rtcp_mux: false,
        ice: None,
    }
}

/// Two audio sessions on loopback: `feed` is the source of the first, and the second's sink is a
/// tap that collects every sample it is given. Returns the samples and the two handles.
async fn pair(
    feed: &AudioFeed,
) -> (
    Arc<Mutex<Vec<i16>>>,
    wisesip_core::MediaHandle,
    wisesip_core::MediaHandle,
) {
    let a = MediaSession::bind(LOCAL).await.unwrap();
    let b = MediaSession::bind(LOCAL).await.unwrap();
    let (a_port, b_port) = (a.local_port(), b.local_port());
    let heard = Arc::new(Mutex::new(Vec::new()));
    let store = heard.clone();
    let tap: AudioTap = Arc::new(move |frame| store.lock().unwrap().extend_from_slice(frame));
    let sender = a.start(
        &negotiated(b_port),
        AudioSource::Live(feed.clone()),
        AudioSink::Null,
        "a@test".into(),
    );
    let receiver = b.start(
        &negotiated(a_port),
        AudioSource::Null,
        AudioSink::Live(tap),
        "b@test".into(),
    );
    (heard, sender, receiver)
}

/// The ramp the tests push: sample i is `100 + 3 i`, so it never reads as silence.
fn ramp(len: usize) -> Vec<i16> {
    (0..len).map(|i| 100 + 3 * i as i16).collect()
}

#[tokio::test]
async fn one_second_of_a_ramp_pushed_to_a_live_source_reaches_the_far_tap_within_g711_error() {
    let feed = AudioFeed::new();
    let (heard, sender, receiver) = pair(&feed).await;
    let sent = ramp(8000);
    // A little ahead of the tick, then one 20 ms frame per 20 ms, as a microphone delivers.
    feed.push(&sent[..480]);
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    for chunk in sent[480..].chunks(160) {
        tick.tick().await;
        feed.push(chunk);
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    sender.stop().await;
    receiver.stop().await;

    let got = heard.lock().unwrap().clone();
    let start = got
        .iter()
        .position(|s| s.abs() > 50)
        .expect("the ramp arrived");
    let got = &got[start..];
    assert!(got.len() >= sent.len(), "{} of {}", got.len(), sent.len());
    for (i, (want, have)) in sent.iter().zip(got).enumerate() {
        // G.711 u-law keeps about 6 bits of mantissa: the error is under 1/16 of the level.
        let allowed = i32::from(*want) / 16 + 16;
        assert!(
            (i32::from(*want) - i32::from(*have)).abs() <= allowed,
            "sample {i}: sent {want}, received {have}"
        );
    }
}

#[tokio::test]
async fn a_feed_with_more_than_200_ms_queued_sends_the_newest_200_ms_and_drops_the_oldest() {
    let feed = AudioFeed::new();
    let sent = ramp(4000);
    feed.push(&sent);
    let (heard, sender, receiver) = pair(&feed).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    sender.stop().await;
    receiver.stop().await;

    let got = heard.lock().unwrap().clone();
    let first = got.iter().find(|s| **s != 0).expect("audio arrived");
    // 1,600 samples are kept: the first one sent is sample 2400 of the 4000 pushed.
    let want = i32::from(sent[2400]);
    assert!(
        (want - i32::from(*first)).abs() <= want / 16 + 16,
        "first sample received {first}, wanted about {want}"
    );
    let last = got.iter().rev().find(|s| **s != 0).unwrap();
    let want = i32::from(sent[3999]);
    assert!(
        (want - i32::from(*last)).abs() <= want / 16 + 16,
        "last sample received {last}, wanted about {want}"
    );
    let nonzero = got.iter().filter(|s| **s != 0).count();
    assert_eq!(nonzero, 1600, "exactly the newest 200 ms went out");
}

#[tokio::test]
async fn a_muted_feed_sends_silence_and_leaves_nothing_queued_for_after_the_mute() {
    let feed = AudioFeed::new();
    feed.set_muted(true);
    let (heard, sender, receiver) = pair(&feed).await;
    let chunk = ramp(160);
    for _ in 0..10 {
        feed.push(&chunk);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // What was pushed while muted must not come out when the mute ends.
    tokio::time::sleep(Duration::from_millis(100)).await;
    feed.set_muted(false);
    tokio::time::sleep(Duration::from_millis(300)).await;
    sender.stop().await;
    receiver.stop().await;

    let got = heard.lock().unwrap().clone();
    assert!(got.len() >= 160 * 10, "{} samples heard", got.len());
    assert!(got.iter().all(|s| *s == 0), "the far tap heard audio");
}

const PICTURE: Duration = Duration::from_millis(1000 / 15);

fn video_negotiated(remote_port: u16) -> VideoNegotiated {
    VideoNegotiated {
        payload_type: 96,
        remote: SocketAddr::new(LOCAL, remote_port),
        direction: Direction::SendRecv,
        packetization_mode: 1,
        crypto: None,
        rtcp_mux: false,
        ice: None,
    }
}

/// What a video tap saw: the size and the counter of each picture.
type Seen = Arc<Mutex<Vec<(u32, u32, Option<u32>)>>>;

/// Two video sessions on loopback: `feed` sends from the first, and the second's tap records
/// every picture it is given.
async fn video_pair(feed: &VideoFeed) -> (Seen, VideoHandle, VideoHandle) {
    let a = VideoSession::bind(LOCAL).await.unwrap();
    let b = VideoSession::bind(LOCAL).await.unwrap();
    let (a_port, b_port) = (a.local_port(), b.local_port());
    let seen = Seen::default();
    let store = seen.clone();
    let tap: VideoTap = Arc::new(move |frame: &Frame| {
        store
            .lock()
            .unwrap()
            .push((frame.width, frame.height, read_counter(frame)));
    });
    let options = VideoOptions {
        source: VideoSource::Camera,
        ..VideoOptions::default()
    };
    let sender = a
        .start_with(
            &video_negotiated(b_port),
            VideoSource::Camera,
            &options,
            "a@test".into(),
            VideoIo {
                feed: Some(feed.clone()),
                tap: None,
            },
        )
        .unwrap();
    let receiver = b
        .start_with(
            &video_negotiated(a_port),
            VideoSource::None,
            &options,
            "b@test".into(),
            VideoIo {
                feed: None,
                tap: Some(tap),
            },
        )
        .unwrap();
    (seen, sender, receiver)
}

/// Push one synthetic picture and wait until the far tap has it (at most 5 s), so that the next
/// push cannot replace it in the feed, which keeps only the newest picture.
async fn push_and_wait(feed: &VideoFeed, seen: &Seen, counter: u32) {
    let before = seen.lock().unwrap().len();
    feed.push(Camera::frame(counter));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while seen.lock().unwrap().len() == before && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Push the synthetic pictures `counters` at 15 fps. A debug build cannot encode 640x480 at
/// that rate (the verify script runs the video stages on release builds for that reason), so
/// there each picture waits until the far tap has the previous one.
async fn push_pictures(feed: &VideoFeed, seen: &Seen, counters: std::ops::Range<u32>) {
    let mut tick = tokio::time::interval(PICTURE);
    for counter in counters {
        if cfg!(debug_assertions) {
            push_and_wait(feed, seen, counter).await;
        } else {
            tick.tick().await;
            feed.push(Camera::frame(counter));
        }
    }
}

#[tokio::test]
async fn fifteen_pictures_pushed_at_15_fps_reach_the_far_tap_as_640_by_480_with_rising_counters() {
    let feed = VideoFeed::new();
    let (seen, sender, receiver) = video_pair(&feed).await;
    push_pictures(&feed, &seen, 0..15).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    sender.stop().await.expect("sender report");
    let report = receiver.stop().await.expect("receiver report");

    let seen = seen.lock().unwrap().clone();
    assert!(seen.len() >= 10, "{} pictures: {seen:?}", seen.len());
    assert!(seen.iter().all(|(w, h, _)| (*w, *h) == (640, 480)));
    let counters: Vec<u32> = seen.iter().map(|(_, _, c)| c.expect("a counter")).collect();
    assert!(counters.windows(2).all(|w| w[0] < w[1]), "{counters:?}");
    assert_eq!(report.stats.frames_decoded, seen.len() as u64);
}

#[tokio::test]
async fn a_picture_that_is_not_640_by_480_is_rejected_by_push_and_never_sent() {
    let feed = VideoFeed::new();
    let (seen, sender, receiver) = video_pair(&feed).await;
    let mut small = Camera::frame(0);
    small.width = 320;
    small.height = 240;
    small.y.truncate(320 * 240);
    small.u.truncate(320 * 240 / 4);
    small.v.truncate(320 * 240 / 4);
    assert!(!feed.push(small));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(seen.lock().unwrap().is_empty());
    push_and_wait(&feed, &seen, 1).await;
    push_and_wait(&feed, &seen, 2).await;
    assert_eq!(seen.lock().unwrap().len(), 2);
    let sent = sender.stop().await.expect("sender report");
    receiver.stop().await.expect("receiver report");
    assert_eq!(sent.stats.frames_encoded, 2, "{:?}", sent.stats);
}

#[tokio::test]
async fn a_disabled_feed_sends_no_picture_and_the_first_one_after_enabling_is_a_keyframe() {
    let feed = VideoFeed::new();
    let (seen, sender, receiver) = video_pair(&feed).await;
    push_and_wait(&feed, &seen, 0).await;
    push_and_wait(&feed, &seen, 1).await;
    assert_eq!(seen.lock().unwrap().len(), 2);

    feed.set_enabled(false);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!feed.push(Camera::frame(2)));
    assert!(!feed.push(Camera::frame(3)));
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(
        seen.lock().unwrap().len(),
        2,
        "a picture left while disabled"
    );

    feed.set_enabled(true);
    push_and_wait(&feed, &seen, 4).await;
    assert_eq!(seen.lock().unwrap().len(), 3);
    let sent = sender.stop().await.expect("sender report");
    receiver.stop().await.expect("receiver report");
    assert_eq!(sent.stats.frames_encoded, 3, "{:?}", sent.stats);
    // The first picture, and the first after the camera came back; the interval is 150.
    assert_eq!(sent.stats.keyframes_sent, 2, "{:?}", sent.stats);
}
