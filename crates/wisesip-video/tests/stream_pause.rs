//! A stream that was paused and resumed sends an IDR picture first, on a stepped clock with two
//! streams joined in memory. The keyframe interval is longer than any test here.

use std::time::{Duration, Instant};
use wisesip_rtp::{RtcpPacket, write_rtcp};
use wisesip_video::{Camera, VideoStream, VideoStreamConfig};

const PAYLOAD_TYPE: u8 = 96;
const SSRC_A: u32 = 0x1111_1111;
const SSRC_B: u32 = 0x2222_2222;
const SSRC_NEW: u32 = 0x4444_4444;

fn stream(ssrc: u32, now: Instant) -> VideoStream {
    let mut cfg = VideoStreamConfig::new(PAYLOAD_TYPE, ssrc, "test@wisesip");
    cfg.keyframe_interval = 0;
    VideoStream::new(cfg, now).expect("stream")
}

/// The time of picture `n` on a stepped 15 fps clock.
fn tick(start: Instant, n: u32) -> Instant {
    start + Duration::from_micros(u64::from(n) * 1_000_000 / 15)
}

/// Rewrite the source identifier of an RTP packet, as a relay that changed its source would.
fn with_ssrc(packet: &[u8], ssrc: u32) -> Vec<u8> {
    let mut out = packet.to_vec();
    out[8..12].copy_from_slice(&ssrc.to_be_bytes());
    out
}

/// A sends the pictures `first..first + count`, one per tick, and B takes each packet at once,
/// with the source rewritten if `rewrite` is set. B's reports go back to A. Returns the counters
/// B decoded.
fn exchange(
    a: &mut VideoStream,
    b: &mut VideoStream,
    start: Instant,
    first: u32,
    count: u32,
    rewrite: Option<u32>,
) -> Vec<u32> {
    let mut counters = Vec::new();
    for n in first..first + count {
        let now = tick(start, n);
        for packet in a.send_frame(&Camera::frame(n)).expect("send") {
            let packet = rewrite.map_or(packet.clone(), |ssrc| with_ssrc(&packet, ssrc));
            b.handle_rtp(&packet, now).expect("receive");
        }
        if let Some(report) = b.poll_rtcp(now) {
            a.handle_rtcp(&report, now).expect("a reads feedback");
        }
        counters.extend(b.take_decoded().iter().filter_map(|d| d.counter));
    }
    counters
}

#[test]
fn the_first_picture_after_a_resume_is_a_keyframe_although_the_interval_has_not_run_out() {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    let mut b = stream(SSRC_B, start);
    exchange(&mut a, &mut b, start, 0, 30, None);
    assert_eq!(a.stats().keyframes_sent, 1);

    let paused = tick(start, 30);
    a.pause(paused);
    a.resume(paused + Duration::from_secs(3));
    a.send_frame(&Camera::frame(30)).expect("send");

    assert_eq!(a.stats().keyframes_sent, 2, "{:?}", a.stats());
}

#[test]
fn after_a_pause_the_receiver_decodes_the_keyframe_and_30_more_with_consecutive_counters_and_no_feedback()
 {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    let mut b = stream(SSRC_B, start);
    let before = exchange(&mut a, &mut b, start, 0, 30, None);
    assert_eq!(before, (0..30).collect::<Vec<_>>());

    let paused = tick(start, 30);
    a.pause(paused);
    a.resume(paused + Duration::from_secs(3));
    // The stepped clock goes on three seconds later: 45 pictures on.
    let after = exchange(&mut a, &mut b, start, 75, 31, None);

    assert_eq!(after, (75..106).collect::<Vec<_>>());
    let stats = b.stats();
    assert_eq!(stats.pli_sent, 0, "{stats:?}");
    assert_eq!(stats.pictures_lost, 0, "{stats:?}");
    assert_eq!(stats.decode_errors, 0, "{stats:?}");
    assert_eq!(a.stats().pli_received, 0);
    assert_eq!(a.stats().keyframes_sent, 2, "{:?}", a.stats());
}

#[test]
fn a_resume_without_a_pause_sends_no_keyframe() {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    let mut b = stream(SSRC_B, start);
    exchange(&mut a, &mut b, start, 0, 10, None);
    for n in 10..20 {
        a.resume(tick(start, n));
        a.send_frame(&Camera::frame(n)).expect("send");
    }
    assert_eq!(a.stats().keyframes_sent, 1, "{:?}", a.stats());
}

#[test]
fn a_second_resume_after_one_pause_sends_only_one_keyframe() {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    let mut b = stream(SSRC_B, start);
    exchange(&mut a, &mut b, start, 0, 10, None);
    a.pause(tick(start, 10));
    a.resume(tick(start, 40));
    a.resume(tick(start, 41));
    for n in 41..50 {
        a.send_frame(&Camera::frame(n)).expect("send");
    }
    assert_eq!(a.stats().keyframes_sent, 2, "{:?}", a.stats());
}

#[test]
fn a_keyframe_asked_for_by_the_far_end_a_moment_before_the_resume_does_not_swallow_it() {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    let mut b = stream(SSRC_B, start);
    exchange(&mut a, &mut b, start, 0, 10, None);
    // The far end asks for a picture and A answers with its second keyframe.
    let asked = tick(start, 10);
    let pli = write_rtcp(&[
        RtcpPacket::ReceiverReport {
            ssrc: SSRC_B,
            reports: Vec::new(),
        },
        RtcpPacket::PictureLossIndication {
            sender_ssrc: SSRC_B,
            media_ssrc: SSRC_A,
        },
    ]);
    a.handle_rtcp(&pli, asked).expect("pli");
    a.send_frame(&Camera::frame(10)).expect("send");
    assert_eq!(a.stats().keyframes_sent, 2);

    // 100 ms later the call is held and resumed: inside the 250 ms of the request.
    a.pause(asked + Duration::from_millis(50));
    a.resume(asked + Duration::from_millis(100));
    a.send_frame(&Camera::frame(11)).expect("send");

    assert_eq!(a.stats().keyframes_sent, 3, "{:?}", a.stats());
}

#[test]
fn packets_of_a_new_source_after_a_resume_are_followed_with_a_picture_loss_indication_and_decoded_again()
 {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    let mut b = stream(SSRC_B, start);
    exchange(&mut a, &mut b, start, 0, 30, None);

    let paused = tick(start, 30);
    a.pause(paused);
    a.resume(paused + Duration::from_secs(3));
    // The relay changed the source: the first IDR loses its first four packets.
    let after = exchange(&mut a, &mut b, start, 75, 30, Some(SSRC_NEW));

    let stats = b.stats();
    assert!(stats.pli_sent >= 1, "{stats:?}");
    // Decoding is back within 2 s of stream time (30 pictures) of the resume.
    assert!(after.len() >= 20 && after.last() == Some(&104), "{after:?}");
    assert!(after.first().is_some_and(|&n| n < 75 + 30), "{after:?}");
    assert!(a.stats().keyframes_sent <= 3, "{:?}", a.stats());
}

/// A sends picture `n` and B never hears it: a relay that was already holding the call dropped it.
fn send_unheard(a: &mut VideoStream, n: u32) {
    a.send_frame(&Camera::frame(n)).expect("send");
}

#[test]
fn a_keyframe_whole_after_a_picture_that_never_arrived_is_decoded_at_once_and_asks_for_nothing() {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    let mut b = stream(SSRC_B, start);
    exchange(&mut a, &mut b, start, 0, 10, None);
    // The picture sent as the call was put on hold is dropped on the way; then the resume.
    send_unheard(&mut a, 10);
    a.pause(tick(start, 10));
    a.resume(tick(start, 40));
    let after = exchange(&mut a, &mut b, start, 40, 5, None);

    // The keyframe is whole and opens with its parameter sets: nothing of it can be missing, and
    // it needs no earlier picture.
    assert_eq!(after, (40..45).collect::<Vec<_>>());
    let stats = b.stats();
    assert_eq!(stats.pictures_lost, 0, "{stats:?}");
    assert_eq!(stats.pli_sent, 0, "{stats:?}");
    assert_eq!(stats.decode_errors, 0, "{stats:?}");
}

#[test]
fn a_predicted_picture_after_a_picture_that_never_arrived_is_still_lost_and_asked_for_again() {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    let mut b = stream(SSRC_B, start);
    exchange(&mut a, &mut b, start, 0, 10, None);
    send_unheard(&mut a, 10);
    // Picture 11 is a P picture on top of the one that never arrived: it must not be shown.
    let after = exchange(&mut a, &mut b, start, 11, 3, None);

    // The indication it sends is answered at once, so the keyframe that follows is shown.
    assert_eq!(after, [12, 13]);
    let stats = b.stats();
    assert_eq!(stats.pictures_lost, 1, "{stats:?}");
    assert_eq!(stats.pli_sent, 1, "{stats:?}");
}

/// A stream whose first report (due at 2.5 s) has been taken, so the next is due at 7.5 s.
fn after_first_report() -> (VideoStream, Instant) {
    let start = Instant::now();
    let mut stream = stream(SSRC_A, start);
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

/// What B did in a run of `PLI_RUN` of stepped time after a loss.
struct PliRun {
    /// When each indication left B, from the start of the run.
    indications: Vec<Duration>,
    /// When any report left B, indications included.
    reports: Vec<Duration>,
    /// The counters B decoded.
    decoded: Vec<u32>,
}

const STEP: Duration = Duration::from_millis(10);
const PLI_RUN: Duration = Duration::from_secs(3);

/// A sends a picture every 70 ms for 3 s and B takes each one, except the first, which is lost on
/// the way. When `pause` is set, both streams were paused and resume at the start of the run, as
/// in a hold. B's reports are polled every 10 ms; they are lost on the way too, except the first
/// indication that leaves at or after `answer_from`, which reaches A.
fn pli_run(pause: bool, answer_from: Option<Duration>) -> PliRun {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    let mut b = stream(SSRC_B, start);
    exchange(&mut a, &mut b, start, 0, 10, None);
    let began = tick(start, 10) + Duration::from_secs(3);
    if pause {
        for s in [&mut a, &mut b] {
            s.pause(tick(start, 10));
            s.resume(began);
        }
    }
    let mut run = PliRun {
        indications: Vec::new(),
        reports: Vec::new(),
        decoded: Vec::new(),
    };
    let mut answered = false;
    let mut pictures = 0u32;
    let mut at = Duration::ZERO;
    while at < PLI_RUN {
        let now = began + at;
        if at.as_millis().is_multiple_of(70) {
            let packets = a.send_frame(&Camera::frame(100 + pictures)).expect("send");
            if pictures > 0 {
                for packet in packets {
                    b.handle_rtp(&packet, now).expect("receive");
                }
            }
            pictures += 1;
        }
        let before = b.stats().pli_sent;
        if let Some(report) = b.poll_rtcp(now) {
            run.reports.push(at);
            if b.stats().pli_sent > before {
                run.indications.push(at);
                if !answered && answer_from.is_some_and(|from| at >= from) {
                    answered = true;
                    a.handle_rtcp(&report, now).expect("a reads the indication");
                }
            }
        }
        run.decoded
            .extend(b.take_decoded().iter().filter_map(|d| d.counter));
        at += STEP;
    }
    run
}

#[test]
fn after_a_resume_an_unanswered_indication_is_repeated_every_100_ms_for_one_second_and_then_every_500_ms()
 {
    let run = pli_run(true, None);
    let within = run
        .indications
        .iter()
        .filter(|at| **at < Duration::from_secs(1))
        .count();
    assert!((8..=11).contains(&within), "{:?}", run.indications);
    // Up to the window's end the gaps are 100 ms; after it they are 500 ms.
    for pair in run.indications.windows(2) {
        let gap = pair[1] - pair[0];
        if pair[1] < Duration::from_secs(1) {
            assert_eq!(gap, Duration::from_millis(100), "{:?}", run.indications);
        } else if pair[0] >= Duration::from_secs(1) {
            assert_eq!(gap, Duration::from_millis(500), "{:?}", run.indications);
        }
    }
    assert!(run.indications.len() >= 12, "{:?}", run.indications);
}

#[test]
fn without_a_pause_an_unanswered_indication_is_repeated_every_500_ms() {
    let run = pli_run(false, None);
    assert!(run.indications.len() >= 5, "{:?}", run.indications);
    for pair in run.indications.windows(2) {
        assert_eq!(
            pair[1] - pair[0],
            Duration::from_millis(500),
            "{:?}",
            run.indications
        );
    }
}

#[test]
fn an_indication_answered_after_300_ms_gets_a_keyframe_that_is_decoded_and_the_indications_stop() {
    let run = pli_run(true, Some(Duration::from_millis(300)));
    let last = *run.indications.last().expect("indications");
    assert!(
        last < Duration::from_millis(500),
        "indications went on to {last:?}: {:?}",
        run.indications
    );
    // The reports of the resume's burst go on, at 500 ms and 1 s, though no indication is due.
    for slot in [500, 1000] {
        let slot = Duration::from_millis(slot);
        assert!(
            run.reports
                .iter()
                .any(|at| *at >= slot && *at < slot + STEP * 2),
            "{:?}",
            run.reports
        );
    }
    // The keyframe answers the indication sent at 300 ms; pictures from it on are decoded.
    assert!(run.decoded.len() >= 20, "{:?}", run.decoded);
    assert!(
        run.decoded.last().is_some_and(|&n| n >= 140),
        "{:?}",
        run.decoded
    );
}
