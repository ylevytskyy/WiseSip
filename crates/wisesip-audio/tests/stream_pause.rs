//! A paused audio stream resumes with a marker bit and a timestamp that has moved on by the
//! pause, and a receiver follows a new source after five packets in a row.
use std::time::{Duration, Instant};
use wisesip_audio::stream::{AudioStream, AudioStreamConfig, FRAME_SAMPLES};
use wisesip_audio::{Law, g711};
use wisesip_rtp::{RtpHeader, RtpPacket, write_rtp};

const TICK: Duration = Duration::from_millis(20);
/// A constant level: every frame the sender sends decodes to something other than silence.
const LEVEL: i16 = 2000;

fn config(ssrc: u32) -> AudioStreamConfig {
    AudioStreamConfig {
        law: Law::Mu,
        payload_type: 0,
        event_payload_type: None,
        ssrc,
        first_sequence: 65_530,
        first_timestamp: u32::MAX - 1000,
        cname: format!("{ssrc}@test"),
    }
}

/// Two streams joined back to back with no delay, on a clock the test steps.
struct Call {
    a: AudioStream,
    b: AudioStream,
    now: Instant,
    /// Every packet `a` sent.
    sent: Vec<Vec<u8>>,
}

impl Call {
    fn new() -> Self {
        let now = Instant::now();
        Call {
            a: AudioStream::new(config(0xaaaa_0001), now),
            b: AudioStream::new(config(0xbbbb_0002), now),
            now,
            sent: Vec::new(),
        }
    }

    /// One 20 ms tick: `a` sends when `sending`, `b` plays. True when `b` played sound.
    fn tick(&mut self, sending: bool) -> bool {
        if sending {
            let packet = self.a.send_frame(&[LEVEL; FRAME_SAMPLES]);
            self.b.handle_rtp(&packet, self.now).unwrap();
            self.sent.push(packet);
        }
        let played = self.b.pull_frame(self.now);
        self.now += TICK;
        played.iter().any(|s| *s != 0)
    }

    fn talk(&mut self, ticks: usize) {
        for _ in 0..ticks {
            self.tick(true);
        }
    }

    /// `a` is paused for `pause` of stepped time (`b` keeps playing), then resumed.
    fn pause_for(&mut self, pause: Duration) {
        self.a.pause(self.now);
        for _ in 0..(pause.as_millis() / TICK.as_millis()) {
            self.tick(false);
        }
        self.a.resume(self.now);
    }

    fn packet(&self, index: usize) -> RtpPacket<'_> {
        RtpPacket::parse(&self.sent[index]).unwrap()
    }
}

#[test]
fn after_a_pause_of_3_s_the_receivers_first_frame_is_the_senders_and_nothing_is_late() {
    let mut call = Call::new();
    call.talk(50);
    call.pause_for(Duration::from_secs(3));
    // The buffer waits its 60 ms depth (three ticks) and plays the first frame on the fourth.
    let first_sound = (0..10).position(|_| call.tick(true));
    assert!(
        first_sound.is_some_and(|ticks| ticks <= 3),
        "{first_sound:?}"
    );
    assert_eq!(call.b.stats().late, 0);
}

/// 50 ticks of talk, a pause, 10 more ticks; checks what went on the wire and what arrived.
fn check_pause(pause: Duration) {
    let mut call = Call::new();
    call.talk(50);
    call.pause_for(pause);
    call.talk(10);
    let before = call.packet(49);
    let (seq, ts) = (before.sequence, before.timestamp);
    let first = call.packet(50);
    assert!(
        first.marker,
        "the first packet after the pause has the marker"
    );
    assert_eq!(first.sequence, seq.wrapping_add(1), "sequence continues");
    // The next packet would have followed at +160; the pause moves it on by its length in
    // samples at 8 kHz.
    let moved = (pause.as_millis() * 8) as u32;
    assert_eq!(first.timestamp, ts.wrapping_add(160 + moved));
    for i in 51..60 {
        let p = call.packet(i);
        assert!(!p.marker, "packet {i}");
        assert_eq!(p.sequence, seq.wrapping_add(1 + (i as u16 - 50)));
        assert_eq!(
            p.timestamp,
            first.timestamp.wrapping_add(160 * (i as u32 - 50))
        );
    }
    let stats = call.b.stats();
    assert_eq!((stats.late, stats.lost), (0, 0), "{stats:?}");
    assert_eq!(stats.received, 60);
}

/// A packet of `LEVEL` from a hand-made source.
fn handmade(ssrc: u32, sequence: u16, timestamp: u32, marker: bool) -> Vec<u8> {
    let header = RtpHeader {
        marker,
        payload_type: 0,
        sequence,
        timestamp,
        ssrc,
    };
    write_rtp(
        &header,
        &[g711::encode_sample(Law::Mu, LEVEL); FRAME_SAMPLES],
    )
}

#[test]
fn a_marked_packet_after_a_gap_is_played_even_when_the_senders_timestamp_stood_still() {
    let mut b = AudioStream::new(config(0xbbbb_0002), Instant::now());
    let mut now = Instant::now();
    for i in 0..20u16 {
        b.handle_rtp(&handmade(7, i, u32::from(i) * 160, false), now)
            .unwrap();
        b.pull_frame(now);
        now += TICK;
    }
    // 200 ms of nothing; the receiver keeps ticking.
    for _ in 0..10 {
        b.pull_frame(now);
        now += TICK;
    }
    // The sender went on from where it stopped: the place is long played.
    b.handle_rtp(&handmade(7, 20, 20 * 160, true), now).unwrap();
    assert_eq!(b.stats().late, 0);
    let first_sound = (0..10).position(|_| {
        let played = b.pull_frame(now);
        now += TICK;
        played.iter().any(|s| *s != 0)
    });
    assert_eq!(first_sound, Some(3));
}

/// `b` hears 20 packets from source 7, then `strays` packets from source 9 (sequence numbers
/// and timestamps of its own), each followed by one more packet of source 7 when `mixed`.
/// Returns `b` and the time.
fn hear_a_second_source(strays: u16, mixed: bool) -> (AudioStream, Instant) {
    let mut now = Instant::now();
    let mut b = AudioStream::new(config(0xbbbb_0002), now);
    let mut first = 0u16;
    let mut tick = |b: &mut AudioStream, packet: Vec<u8>| {
        b.handle_rtp(&packet, now).unwrap();
        b.pull_frame(now);
        now += TICK;
    };
    for i in 0..20u16 {
        tick(&mut b, handmade(7, i, u32::from(i) * 160, false));
        first = i + 1;
    }
    for i in 0..strays {
        tick(
            &mut b,
            handmade(9, 500 + i, 90_000 + u32::from(i) * 160, false),
        );
        if mixed {
            tick(&mut b, handmade(7, first, u32::from(first) * 160, false));
            first += 1;
        }
    }
    (b, now)
}

#[test]
fn a_second_source_heard_five_times_in_a_row_is_followed() {
    let (mut b, now) = hear_a_second_source(5, false);
    let stats = b.stats();
    // Four dropped; the fifth is the first of the new source.
    assert_eq!((stats.dropped, stats.received), (4, 21), "{stats:?}");
    assert_eq!((stats.lost, stats.late), (0, 0), "{stats:?}");
    // The old source is now the stranger.
    b.handle_rtp(&handmade(7, 20, 20 * 160, false), now)
        .unwrap();
    assert_eq!(b.stats().dropped, 5);
    assert_eq!(b.stats().received, 21);
    // And the new one plays on.
    b.handle_rtp(&handmade(9, 505, 90_000 + 5 * 160, false), now)
        .unwrap();
    assert_eq!(b.stats().received, 22);
}

#[test]
fn a_second_source_heard_four_times_is_not_followed() {
    let (mut b, now) = hear_a_second_source(4, false);
    assert_eq!((b.stats().dropped, b.stats().received), (4, 20));
    b.handle_rtp(&handmade(7, 20, 20 * 160, false), now)
        .unwrap();
    assert_eq!((b.stats().dropped, b.stats().received), (4, 21));
}

#[test]
fn a_second_source_heard_in_turns_with_the_first_is_never_followed() {
    let (b, _) = hear_a_second_source(12, true);
    let stats = b.stats();
    assert_eq!((stats.dropped, stats.received), (12, 32), "{stats:?}");
}

#[test]
fn a_pause_of_200_ms_resumes_with_a_marker_and_a_moved_timestamp() {
    check_pause(Duration::from_millis(200));
}

#[test]
fn a_pause_of_3_s_resumes_with_a_marker_and_a_moved_timestamp() {
    check_pause(Duration::from_secs(3));
}

/// A stream whose first report (due at 2.5 s) has been taken, so the next is due at 7.5 s.
fn after_first_report() -> (AudioStream, Instant) {
    let start = Instant::now();
    let mut stream = AudioStream::new(config(0xaaaa_0001), start);
    assert!(
        stream
            .poll_rtcp(start + Duration::from_millis(2500))
            .is_some()
    );
    (stream, start)
}

#[test]
fn a_resume_makes_a_report_due_at_once_although_the_regular_one_is_not() {
    let (mut stream, start) = after_first_report();
    let paused = start + Duration::from_secs(3);
    let resumed = paused + Duration::from_secs(3);
    stream.pause(paused);
    assert!(stream.poll_rtcp(resumed).is_none(), "7.5 s is not reached");
    stream.resume(resumed);
    assert!(stream.poll_rtcp(resumed).is_some());
    assert!(stream.poll_rtcp(resumed).is_none(), "one report per resume");
}

#[test]
fn after_the_report_of_a_resume_three_more_follow_at_250_500_and_1000_ms_and_then_a_full_interval_later()
 {
    let (mut stream, start) = after_first_report();
    let paused = start + Duration::from_secs(3);
    let resumed = paused + Duration::from_secs(3);
    stream.pause(paused);
    stream.resume(resumed);
    let at = |ms: u64| resumed + Duration::from_millis(ms);
    assert!(stream.poll_rtcp(at(0)).is_some());
    for due in [250, 500, 1000] {
        assert!(stream.poll_rtcp(at(due - 1)).is_none(), "early for +{due}");
        assert!(stream.poll_rtcp(at(due)).is_some(), "nothing at +{due}");
    }
    // The old schedule would have sent at 7.5 s.
    assert!(
        stream
            .poll_rtcp(start + Duration::from_millis(7500))
            .is_none()
    );
    assert!(stream.poll_rtcp(at(5999)).is_none());
    assert!(stream.poll_rtcp(at(6000)).is_some());
}

#[test]
fn a_late_poll_after_a_resume_returns_one_report_not_the_backlog_of_the_burst() {
    let (mut stream, start) = after_first_report();
    let paused = start + Duration::from_secs(3);
    let resumed = paused + Duration::from_secs(3);
    stream.pause(paused);
    stream.resume(resumed);
    let late = resumed + Duration::from_secs(2);
    assert!(stream.poll_rtcp(late).is_some());
    assert!(stream.poll_rtcp(late).is_none());
    assert!(
        stream
            .poll_rtcp(late + Duration::from_millis(1000))
            .is_none()
    );
    assert!(stream.poll_rtcp(late + Duration::from_secs(5)).is_some());
}

#[test]
fn a_second_pause_and_resume_during_the_burst_restarts_it() {
    let (mut stream, start) = after_first_report();
    let paused = start + Duration::from_secs(3);
    let resumed = paused + Duration::from_secs(3);
    stream.pause(paused);
    stream.resume(resumed);
    assert!(stream.poll_rtcp(resumed).is_some());
    let again = resumed + Duration::from_millis(300);
    stream.pause(resumed + Duration::from_millis(100));
    stream.resume(again);
    let at = |ms: u64| again + Duration::from_millis(ms);
    assert!(stream.poll_rtcp(at(0)).is_some());
    for due in [250, 500, 1000] {
        assert!(stream.poll_rtcp(at(due - 1)).is_none(), "early for +{due}");
        assert!(stream.poll_rtcp(at(due)).is_some(), "nothing at +{due}");
    }
    assert!(stream.poll_rtcp(at(5999)).is_none());
    assert!(stream.poll_rtcp(at(6000)).is_some());
}

#[test]
fn a_resume_without_a_pause_makes_no_report_due() {
    let (mut stream, start) = after_first_report();
    let now = start + Duration::from_secs(4);
    stream.resume(now);
    assert!(stream.poll_rtcp(now).is_none());
    assert!(
        stream
            .poll_rtcp(start + Duration::from_millis(7500))
            .is_some()
    );
}

#[test]
fn reports_before_a_pause_keep_their_schedule() {
    let (mut stream, start) = after_first_report();
    assert!(
        stream
            .poll_rtcp(start + Duration::from_millis(7499))
            .is_none()
    );
    assert!(
        stream
            .poll_rtcp(start + Duration::from_millis(7500))
            .is_some()
    );
    assert!(
        stream
            .poll_rtcp(start + Duration::from_millis(12_499))
            .is_none()
    );
    assert!(
        stream
            .poll_rtcp(start + Duration::from_millis(12_500))
            .is_some()
    );
}
