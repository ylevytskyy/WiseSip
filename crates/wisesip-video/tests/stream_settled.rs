//! The settled count of missing counters: the pictures that never arrived, without those that
//! were due in a hold or in the first second after its resume. Two streams joined in memory on a
//! stepped 15 fps clock; a relay that is not ready yet is played by not delivering pictures.

use std::ops::Range;
use std::time::{Duration, Instant};
use wisesip_video::{Camera, VideoStream, VideoStreamConfig};

const PAYLOAD_TYPE: u8 = 96;
const HOLD: Duration = Duration::from_secs(3);

fn stream(ssrc: u32, now: Instant) -> VideoStream {
    let mut cfg = VideoStreamConfig::new(PAYLOAD_TYPE, ssrc, "test@wisesip");
    cfg.keyframe_interval = 0;
    VideoStream::new(cfg, now).expect("stream")
}

/// The time picture `n` is due on a stepped 15 fps clock that began at `start`.
fn tick(start: Instant, n: u32) -> Instant {
    start + Duration::from_micros(u64::from(n) * 1_000_000 / 15)
}

/// A sends the pictures of `pictures`, one per tick of a clock that began at `start` with
/// picture `pictures.start`; B takes each at once unless its counter is in `undelivered`. B's
/// feedback goes back to A. Returns the counters B decoded.
fn exchange(
    a: &mut VideoStream,
    b: &mut VideoStream,
    start: Instant,
    pictures: Range<u32>,
    undelivered: Range<u32>,
) -> Vec<u32> {
    let mut counters = Vec::new();
    for n in pictures.clone() {
        let now = tick(start, n - pictures.start);
        let packets = a.send_frame(&Camera::frame(n)).expect("send");
        if !undelivered.contains(&n) {
            for packet in packets {
                b.handle_rtp(&packet, now).expect("receive");
            }
        }
        if let Some(report) = b.poll_rtcp(now) {
            a.handle_rtcp(&report, now).expect("a reads feedback");
        }
        counters.extend(b.take_decoded().iter().filter_map(|d| d.counter));
    }
    counters
}

/// How many counters of `range` are not in `decoded`.
fn absent(range: Range<u32>, decoded: &[u32]) -> u64 {
    range.filter(|n| !decoded.contains(n)).count() as u64
}

#[test]
fn without_a_hold_every_missing_counter_is_in_the_settled_count() {
    let start = Instant::now();
    let mut a = stream(1, start);
    let mut b = stream(2, start);

    let decoded = exchange(&mut a, &mut b, start, 0..60, 10..15);

    let last = *decoded.last().expect("decoded");
    let missing = absent(0..last, &decoded);
    assert!(missing >= 5, "{decoded:?}");
    let stats = b.stats();
    assert_eq!(stats.counter_missing, missing, "{stats:?}");
    assert_eq!(stats.counter_missing_settled, missing, "{stats:?}");
}

#[test]
fn counters_missing_in_the_first_second_after_a_resume_are_not_in_the_settled_count() {
    let start = Instant::now();
    let mut a = stream(1, start);
    let mut b = stream(2, start);
    exchange(&mut a, &mut b, start, 0..30, 0..0);
    let paused = tick(start, 30);
    a.pause(paused);
    b.pause(paused);
    let resumed = paused + HOLD;
    a.resume(resumed);
    b.resume(resumed);

    // The first five pictures after the resume, a third of a second, do not get through.
    let decoded = exchange(&mut a, &mut b, resumed, 30..60, 30..35);

    let last = *decoded.last().expect("decoded");
    assert!(last >= 55, "{decoded:?}");
    let missing = absent(30..last, &decoded);
    assert!(missing >= 5, "{decoded:?}");
    let stats = b.stats();
    assert_eq!(stats.counter_missing, missing, "{stats:?}");
    assert_eq!(stats.counter_missing_settled, 0, "{stats:?}");
}

#[test]
fn of_a_gap_that_runs_past_the_first_second_only_the_counters_due_after_it_are_settled() {
    let start = Instant::now();
    let mut a = stream(1, start);
    let mut b = stream(2, start);
    exchange(&mut a, &mut b, start, 0..30, 0..0);
    let paused = tick(start, 30);
    a.pause(paused);
    b.pause(paused);
    let resumed = paused + HOLD;
    a.resume(resumed);
    // B resumed 10 ms before A's first picture, so no picture is due exactly at the second's end.
    b.resume(resumed - Duration::from_millis(10));

    // Twenty pictures do not get through: 30..45 are due in the first second, 45..50 after it.
    let decoded = exchange(&mut a, &mut b, resumed, 30..75, 30..50);

    let last = *decoded.last().expect("decoded");
    assert!(last >= 70, "{decoded:?}");
    let stats = b.stats();
    assert_eq!(
        stats.counter_missing,
        absent(30..last, &decoded),
        "{stats:?}"
    );
    assert_eq!(
        stats.counter_missing_settled,
        absent(45..last, &decoded),
        "{stats:?}"
    );
    assert!(stats.counter_missing_settled >= 5, "{stats:?}");
    assert!(
        stats.counter_missing >= stats.counter_missing_settled + 15,
        "{stats:?}"
    );
}

#[test]
fn counters_missing_more_than_a_second_after_a_resume_are_all_in_the_settled_count() {
    let start = Instant::now();
    let mut a = stream(1, start);
    let mut b = stream(2, start);
    exchange(&mut a, &mut b, start, 0..30, 0..0);
    let paused = tick(start, 30);
    a.pause(paused);
    b.pause(paused);
    let resumed = paused + HOLD;
    a.resume(resumed);
    b.resume(resumed);

    // Pictures 60..65 are due two seconds after the resume.
    let decoded = exchange(&mut a, &mut b, resumed, 30..90, 60..65);

    let last = *decoded.last().expect("decoded");
    let missing = absent(30..last, &decoded);
    assert!(missing >= 5, "{decoded:?}");
    let stats = b.stats();
    assert_eq!(stats.counter_missing, missing, "{stats:?}");
    assert_eq!(stats.counter_missing_settled, missing, "{stats:?}");
}

#[test]
fn a_counter_due_exactly_at_the_end_of_the_first_second_is_not_in_the_settled_count() {
    let start = Instant::now();
    let mut a = stream(1, start);
    let mut b = stream(2, start);
    exchange(&mut a, &mut b, start, 0..30, 0..0);
    let paused = tick(start, 30);
    a.pause(paused);
    b.pause(paused);
    let resumed = paused + HOLD;
    a.resume(resumed);
    b.resume(resumed);

    // Picture 45 is due exactly one second after the resume, 46..50 after it.
    let decoded = exchange(&mut a, &mut b, resumed, 30..75, 30..50);

    let last = *decoded.last().expect("decoded");
    assert!(last >= 70, "{decoded:?}");
    let stats = b.stats();
    assert_eq!(
        stats.counter_missing_settled,
        absent(46..last, &decoded),
        "{stats:?}"
    );
    assert!(stats.counter_missing_settled >= 4, "{stats:?}");
}

#[test]
fn counters_found_missing_by_a_picture_that_arrives_in_the_hold_are_in_the_settled_count() {
    let start = Instant::now();
    let mut a = stream(1, start);
    let mut b = stream(2, start);
    exchange(&mut a, &mut b, start, 0..20, 0..0);
    // B is told of the hold while A's last pictures are still on their way, five of them lost.
    b.pause(tick(start, 20));

    let decoded = exchange(&mut a, &mut b, start, 20..40, 20..25);

    let last = *decoded.last().expect("decoded");
    let missing = absent(20..last, &decoded);
    assert!(missing >= 5, "{decoded:?}");
    let stats = b.stats();
    assert_eq!(stats.counter_missing, missing, "{stats:?}");
    assert_eq!(stats.counter_missing_settled, missing, "{stats:?}");
}

#[test]
fn of_a_gap_found_at_the_resume_no_more_than_the_pictures_of_one_second_are_left_out() {
    let start = Instant::now();
    let mut a = stream(1, start);
    let mut b = stream(2, start);
    // The last twenty pictures before the hold do not get through: B finds out at the resume,
    // and cannot tell them from pictures lost just after it.
    exchange(&mut a, &mut b, start, 0..30, 10..30);
    let paused = tick(start, 30);
    a.pause(paused);
    b.pause(paused);
    let resumed = paused + HOLD;
    a.resume(resumed);
    b.resume(resumed);

    let decoded = exchange(&mut a, &mut b, resumed, 30..60, 0..0);

    assert_eq!(decoded, (30..60).collect::<Vec<_>>());
    let stats = b.stats();
    assert_eq!(stats.counter_missing, 20, "{stats:?}");
    // The sixteen pictures due from the resume to one second after it, both ends in, are left
    // out; the other four are counted.
    assert_eq!(stats.counter_missing_settled, 4, "{stats:?}");
}
