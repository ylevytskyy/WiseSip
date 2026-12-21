//! Loss, feedback and recovery: two `VideoStream`s joined in memory on a stepped clock, the
//! receiver dropping packets from a seeded generator, the sender answering its feedback.

use std::time::{Duration, Instant};
use wisesip_rtp::{RtcpPacket, parse_rtcp};
use wisesip_video::{Camera, VideoStream, VideoStreamConfig};

const PAYLOAD_TYPE: u8 = 96;
const SSRC_A: u32 = 0x1111_1111;
const SSRC_B: u32 = 0x2222_2222;
const FIRST_SEQUENCE: u16 = 65_500;
const FIRST_TIMESTAMP: u32 = u32::MAX - 100_000;

fn config(ssrc: u32) -> VideoStreamConfig {
    let mut cfg = VideoStreamConfig::new(PAYLOAD_TYPE, ssrc, "test@wisesip");
    cfg.first_sequence = FIRST_SEQUENCE;
    cfg.first_timestamp = FIRST_TIMESTAMP;
    // Longer than any test here: only feedback can bring a second keyframe.
    cfg.keyframe_interval = 1_000;
    cfg
}

/// The time of picture `n` on a stepped 15 fps clock.
fn tick(start: Instant, n: u32) -> Instant {
    start + Duration::from_micros(u64::from(n) * 1_000_000 / 15)
}

fn indications(datagram: &[u8]) -> usize {
    parse_rtcp(datagram)
        .expect("rtcp parses")
        .iter()
        .filter(|p| matches!(p, RtcpPacket::PictureLossIndication { .. }))
        .count()
}

#[test]
fn a_dropped_picture_makes_the_receiver_send_a_report_then_an_indication_at_once() {
    let start = Instant::now();
    let mut a = VideoStream::new(config(SSRC_A), start).expect("stream a");
    let mut cfg_b = config(SSRC_B);
    // Everything arriving between 0.2 s and 0.25 s of stream time is dropped: picture 3 only.
    cfg_b.loss_percent = 100.0;
    cfg_b.loss_from_secs = 0.2;
    cfg_b.loss_until_secs = 0.25;
    let mut b = VideoStream::new(cfg_b, start).expect("stream b");

    let mut feedback = Vec::new();
    let mut packets_of_3 = 0;
    for n in 0..8 {
        let now = tick(start, n);
        let packets = a.send_frame(&Camera::frame(n)).expect("send");
        if n == 3 {
            packets_of_3 = packets.len() as u64;
        }
        for packet in &packets {
            b.handle_rtp(packet, now).expect("receive");
        }
        if let Some(datagram) = b.poll_rtcp(now) {
            feedback.push((n, datagram));
        }
    }

    // Exactly the packets of picture 3 are dropped, and they are all that arrived in the window.
    assert!(packets_of_3 > 0);
    assert_eq!(b.stats().loss_dropped, packets_of_3);
    assert_eq!(b.stats().loss_window, packets_of_3);
    // Picture 3 is gone; picture 4 shows it (a gap), so the indication leaves at step 4.
    assert_eq!(
        feedback.len(),
        1,
        "one compound packet, not on the 5 s timer"
    );
    let (step, datagram) = &feedback[0];
    assert_eq!(*step, 4);
    let packets = parse_rtcp(datagram).expect("parses");
    assert!(matches!(
        packets[0],
        RtcpPacket::SenderReport { ssrc: SSRC_B, .. }
            | RtcpPacket::ReceiverReport { ssrc: SSRC_B, .. }
    ));
    assert_eq!(
        packets.last(),
        Some(&RtcpPacket::PictureLossIndication {
            sender_ssrc: SSRC_B,
            media_ssrc: SSRC_A
        })
    );
    assert_eq!(indications(datagram), 1);
    assert_eq!(b.stats().pli_sent, 1);
    assert_eq!(b.stats().pli_after_drop, 1);
}

/// Before each of the next pictures `a` sends, it is handed that step's datagram (if any), steps
/// 300 ms apart (a keyframe is made at most once in 250 ms); the keyframes it has sent so far are
/// listed after each picture.
fn keyframes_after_each(a: &mut VideoStream, steps: &[Vec<u8>]) -> Vec<u64> {
    let start = Instant::now();
    let mut keyframes = Vec::new();
    for (n, datagram) in (1..).zip(steps) {
        if !datagram.is_empty() {
            let now = start + Duration::from_millis(300 * u64::from(n));
            a.handle_rtcp(datagram, now).expect("rtcp");
        }
        a.send_frame(&Camera::frame(n)).expect("send");
        keyframes.push(a.stats().keyframes_sent);
    }
    keyframes
}

fn compound(request: RtcpPacket) -> Vec<u8> {
    wisesip_rtp::write_rtcp(&[
        RtcpPacket::ReceiverReport {
            ssrc: SSRC_B,
            reports: Vec::new(),
        },
        request,
    ])
}

fn pli() -> Vec<u8> {
    compound(RtcpPacket::PictureLossIndication {
        sender_ssrc: SSRC_B,
        media_ssrc: SSRC_A,
    })
}

fn fir(sequence: u8) -> Vec<u8> {
    compound(RtcpPacket::FullIntraRequest {
        sender_ssrc: SSRC_B,
        media_ssrc: 0,
        entry_ssrc: SSRC_A,
        sequence,
    })
}

#[test]
fn the_sender_answers_an_indication_and_a_full_intra_request_each_with_one_idr() {
    let mut a = VideoStream::new(config(SSRC_A), Instant::now()).expect("stream a");
    a.send_frame(&Camera::frame(0)).expect("first picture");
    assert_eq!(a.stats().keyframes_sent, 1);
    // Per step: nothing, indication, nothing, full intra request 7, nothing.
    let steps = [Vec::new(), pli(), Vec::new(), fir(7), Vec::new()];
    let keyframes = keyframes_after_each(&mut a, &steps);
    assert_eq!(keyframes, [1, 2, 2, 3, 3]);
    assert_eq!(a.stats().pli_received, 1);
    assert_eq!(a.stats().fir_received, 1);
}

#[test]
fn a_repeated_full_intra_request_with_the_same_sequence_number_is_ignored() {
    let mut a = VideoStream::new(config(SSRC_A), Instant::now()).expect("stream a");
    a.send_frame(&Camera::frame(0)).expect("first picture");
    // Request 7, a repeat of 7 after its IDR went out, then a new request 8.
    let steps = [fir(7), Vec::new(), fir(7), fir(8)];
    let keyframes = keyframes_after_each(&mut a, &steps);
    assert_eq!(keyframes, [2, 2, 2, 3]);
    assert_eq!(a.stats().fir_received, 2);
}

/// One picture dropped at the receiver `b` (picture 3, as above), no feedback ever reaching `a`.
fn deaf_sender_run(pictures: u32) -> (VideoStream, Vec<(u32, Vec<u8>)>) {
    let start = Instant::now();
    let mut a = VideoStream::new(config(SSRC_A), start).expect("stream a");
    let mut cfg_b = config(SSRC_B);
    cfg_b.loss_percent = 100.0;
    cfg_b.loss_from_secs = 0.2;
    cfg_b.loss_until_secs = 0.25;
    let mut b = VideoStream::new(cfg_b, start).expect("stream b");
    let mut feedback = Vec::new();
    for n in 0..pictures {
        let now = tick(start, n);
        for packet in a.send_frame(&Camera::frame(n)).expect("send") {
            b.handle_rtp(&packet, now).expect("receive");
        }
        if let Some(datagram) = b.poll_rtcp(now) {
            feedback.push((n, datagram));
        }
    }
    (b, feedback)
}

#[test]
fn the_indication_repeats_every_500_ms_while_no_idr_comes() {
    // 2 s of stream time, picture 30 is the last.
    let (b, feedback) = deaf_sender_run(31);
    let steps: Vec<u32> = feedback
        .iter()
        .filter(|(_, d)| indications(d) == 1)
        .map(|(n, _)| *n)
        .collect();
    // From the first at step 4 (0.267 s), then each time 500 ms have passed: steps 12, 20, 28.
    assert_eq!(steps, [4, 12, 20, 28]);
    assert_eq!(b.stats().pli_sent, 4);
    assert_eq!(b.stats().pli_after_drop, 4);
    for pair in steps.windows(2) {
        let gap_ms = u64::from(pair[1] - pair[0]) * 1_000 / 15;
        assert!(gap_ms >= 500, "gap {gap_ms} ms");
    }
}

#[test]
fn no_picture_is_delivered_after_a_loss_until_an_idr_arrives() {
    let (mut b, _) = deaf_sender_run(31);
    let delivered = b.take_decoded();
    let counters: Vec<Option<u32>> = delivered.iter().map(|d| d.counter).collect();
    // Pictures 0, 1, 2 arrived whole; 3 was dropped; 4 follows a gap; 5.. are predicted from a
    // picture that is missing, so none of them is shown.
    assert_eq!(counters, [Some(0), Some(1), Some(2)]);
    assert_eq!(b.stats().frames_decoded, 3);
    // They are not even offered to the decoder, which would refuse or mis-predict them.
    assert_eq!(b.stats().decode_errors, 0);
    assert!(b.stats().pictures_lost >= 1);
    assert_eq!(b.stats().recovery_ms, None);
}

const LONG_RUN_PICTURES: u32 = 300;

/// What the 20 s run with loss for 10 s left behind.
struct Recovery {
    a: VideoStream,
    b: VideoStream,
    /// The time of each datagram `b` sent that carried an indication.
    indications: Vec<Instant>,
    /// How many of those left before `b` had dropped its first packet.
    indications_before_drop: usize,
}

/// `a` sends 300 pictures to `b`, which drops `loss_percent` of the packets arriving between 3 s
/// and 13 s of stream time. Each side's feedback and reports reach the other at once.
fn recovery_run(loss_percent: f64) -> Recovery {
    let start = Instant::now();
    let mut a = VideoStream::new(config(SSRC_A), start).expect("stream a");
    let mut cfg_b = config(SSRC_B);
    cfg_b.loss_percent = loss_percent;
    cfg_b.loss_seed = 20_261_118;
    cfg_b.loss_from_secs = 3.0;
    cfg_b.loss_until_secs = 13.0;
    let mut b = VideoStream::new(cfg_b, start).expect("stream b");
    let mut indications_sent = Vec::new();
    let mut before_drop = 0;
    for n in 0..LONG_RUN_PICTURES {
        let now = tick(start, n);
        for packet in a.send_frame(&Camera::frame(n)).expect("send") {
            b.handle_rtp(&packet, now).expect("receive");
        }
        if let Some(datagram) = b.poll_rtcp(now) {
            if indications(&datagram) > 0 {
                indications_sent.push(now);
                before_drop += usize::from(b.stats().loss_dropped == 0);
            }
            a.handle_rtcp(&datagram, now).expect("a reads feedback");
        }
        if let Some(datagram) = a.poll_rtcp(now) {
            b.handle_rtcp(&datagram, now).expect("b reads report");
        }
    }
    Recovery {
        a,
        b,
        indications: indications_sent,
        indications_before_drop: before_drop,
    }
}

#[test]
fn five_percent_loss_for_a_window_is_recovered_by_feedback_within_2_s() {
    let mut run = recovery_run(5.0);
    let (a, b) = (run.a.stats(), run.b.stats());
    eprintln!(
        "dropped {} of {} window packets; pli sent {} (after drop {}), received {}; keyframes {}; recovery {:?} ms; decoded {} of {LONG_RUN_PICTURES}; pictures lost {}",
        b.loss_dropped,
        b.loss_window,
        b.pli_sent,
        b.pli_after_drop,
        a.pli_received,
        a.keyframes_sent,
        b.recovery_ms,
        b.frames_decoded,
        b.pictures_lost,
    );

    // The keyframe interval is longer than the run, so only feedback produces another IDR.
    assert!(run.a.config().keyframe_interval > LONG_RUN_PICTURES);
    // Packets were dropped: 2 to 8 percent of those inside the window.
    assert!(b.loss_dropped > 0);
    assert!(
        b.loss_dropped * 100 >= 2 * b.loss_window && b.loss_dropped * 100 <= 8 * b.loss_window,
        "{} dropped of {}",
        b.loss_dropped,
        b.loss_window
    );
    // Indications: after the first drop and not before, never closer than 500 ms.
    assert!(b.pli_sent > 0);
    assert_eq!(run.indications_before_drop, 0);
    assert_eq!(b.pli_after_drop, b.pli_sent);
    assert_eq!(run.indications.len() as u64, b.pli_sent);
    for pair in run.indications.windows(2) {
        let gap = pair[1].duration_since(pair[0]);
        assert!(gap >= Duration::from_millis(500), "gap {gap:?}");
    }
    // The sender saw each one and sent an IDR for it, besides its first.
    assert_eq!(a.pli_received, b.pli_sent);
    assert_eq!(a.fir_received, 0);
    assert_eq!(a.keyframes_sent, 1 + a.pli_received);
    // Decoding resumed within 2 s of the last dropped packet.
    let recovery = b
        .recovery_ms
        .expect("a picture decoded after the last drop");
    assert!(recovery <= 2_000, "recovery {recovery} ms");
    // Every picture delivered carries the counter of the picture it is: counter n is the
    // picture sent at timestamp FIRST_TIMESTAMP + 6000 n.
    let delivered = run.b.take_decoded();
    assert!(!delivered.is_empty());
    for picture in &delivered {
        let expected = picture.timestamp.wrapping_sub(FIRST_TIMESTAMP) / 6_000;
        assert_eq!(
            picture.counter,
            Some(expected),
            "picture at {}",
            picture.timestamp
        );
    }
    assert_eq!(delivered.len() as u64, b.frames_decoded);
    // Pictures were lost in the window, and the stream carried on to its end.
    assert!(b.frames_decoded < u64::from(LONG_RUN_PICTURES));
    assert_eq!(b.counter_last, Some(LONG_RUN_PICTURES - 1));
}

#[test]
fn without_loss_nothing_is_dropped_and_no_indication_is_sent() {
    let run = recovery_run(0.0);
    let b = run.b.stats();
    assert_eq!(b.loss_dropped, 0);
    assert!(b.loss_window > 0);
    assert_eq!(b.pli_sent, 0);
    assert_eq!(run.a.stats().keyframes_sent, 1);
    assert_eq!(b.frames_decoded, u64::from(LONG_RUN_PICTURES));
    assert_eq!(b.recovery_ms, None);
}

/// The packets of 45 pictures from `a`, each with the time it is sent.
fn sent_packets() -> (Instant, Vec<(Instant, Vec<u8>)>) {
    let start = Instant::now();
    let mut a = VideoStream::new(config(SSRC_A), start).expect("stream a");
    let mut sent = Vec::new();
    for n in 0..45 {
        for packet in a.send_frame(&Camera::frame(n)).expect("send") {
            sent.push((tick(start, n), packet));
        }
    }
    (start, sent)
}

/// How many packets a fresh receiver drops of `sent`, and how many arrived in its window.
fn dropped_by(
    start: Instant,
    sent: &[(Instant, Vec<u8>)],
    percent: f64,
    seed: u64,
    window: (f64, f64),
) -> (u64, u64) {
    let mut cfg = config(SSRC_B);
    cfg.loss_percent = percent;
    cfg.loss_seed = seed;
    cfg.loss_from_secs = window.0;
    cfg.loss_until_secs = window.1;
    let mut b = VideoStream::new(cfg, start).expect("stream b");
    for (now, packet) in sent {
        b.handle_rtp(packet, *now).expect("receive");
    }
    (b.stats().loss_dropped, b.stats().loss_window)
}

#[test]
fn only_packets_inside_the_window_of_stream_time_are_dropped() {
    let (start, sent) = sent_packets();
    // Stream time is read off the timestamps: 1 s is 90,000 ticks after the first packet's.
    let inside = sent
        .iter()
        .filter(|(_, p)| {
            let ts = wisesip_rtp::RtpPacket::parse(p).expect("rtp").timestamp;
            (90_000..180_000).contains(&ts.wrapping_sub(FIRST_TIMESTAMP))
        })
        .count() as u64;
    assert!(inside > 10, "the window holds packets");
    let all = dropped_by(start, &sent, 100.0, 1, (1.0, 2.0));
    assert_eq!(all, (inside, inside));
    // At 0% the window still counts its packets and none is dropped.
    assert_eq!(dropped_by(start, &sent, 0.0, 1, (1.0, 2.0)), (0, inside));
}

#[test]
fn the_same_seed_drops_the_same_packets_and_another_seed_others() {
    let (start, sent) = sent_packets();
    let run = |seed| dropped_by(start, &sent, 30.0, seed, (0.0, 3.0));
    let first = run(5);
    assert!(first.0 > 0 && first.0 < first.1);
    assert_eq!(run(5), first);
    // Over hundreds of packets at 30%, ten other seeds do not all drop the same number.
    let counts: Vec<u64> = (6..16).map(|seed| run(seed).0).collect();
    assert!(counts.iter().any(|&c| c != first.0));
}

#[test]
fn at_most_one_keyframe_request_in_250_ms_is_honoured_the_others_are_only_counted() {
    let start = Instant::now();
    let mut a = VideoStream::new(config(SSRC_A), start).expect("stream a");
    a.send_frame(&Camera::frame(0)).expect("first picture");
    // A flood of requests: an indication or a new full intra request every 10 ms for 1 s.
    let mut honoured_at = Vec::new();
    for ms in (0..1_000u64).step_by(10) {
        let before = a.stats().keyframes_sent;
        let request = if ms % 20 == 0 {
            pli()
        } else {
            fir((ms / 10) as u8)
        };
        a.handle_rtcp(&request, start + Duration::from_millis(ms))
            .expect("rtcp");
        a.send_frame(&Camera::frame(1 + (ms / 10) as u32))
            .expect("send");
        if a.stats().keyframes_sent > before {
            honoured_at.push(ms);
        }
    }
    // The first at once, then the first request 250 ms or more after each honoured one.
    assert_eq!(honoured_at, [0, 250, 500, 750], "{:?}", a.stats());
    // Every one of them was received and counted.
    assert_eq!(a.stats().pli_received + a.stats().fir_received, 100);
}

#[test]
fn the_recovery_is_counted_from_the_latest_drop_not_the_first() {
    let start = Instant::now();
    let mut a = VideoStream::new(config(SSRC_A), start).expect("stream a");
    let mut cfg_b = config(SSRC_B);
    // Everything in 0.2 s .. 0.25 s of stream time is dropped: picture 3 (3 * 6000 ticks).
    cfg_b.loss_percent = 100.0;
    cfg_b.loss_from_secs = 0.2;
    cfg_b.loss_until_secs = 0.25;
    let mut b = VideoStream::new(cfg_b, start).expect("stream b");
    let mut dropped_picture = Vec::new();
    for n in 0..10 {
        let now = tick(start, n);
        let packets = a.send_frame(&Camera::frame(n)).expect("send");
        if n == 3 {
            dropped_picture = packets.clone();
        }
        for packet in &packets {
            b.handle_rtp(packet, now).expect("receive");
        }
        if n == 5 {
            // The indication for the picture lost makes picture 6 an IDR.
            let report = b.poll_rtcp(now).expect("an indication is due");
            a.handle_rtcp(&report, now).expect("a reads it");
        }
        if n == 6 {
            // Picture 6 was decoded 3 pictures (200 ms) after picture 3 was dropped. Then a
            // reordered packet from inside the window, 3000 ticks later than picture 3, is
            // dropped as well.
            assert_eq!(b.stats().recovery_ms, Some(200), "{:?}", b.stats());
            let mut late = dropped_picture[0].clone();
            let timestamp = u32::from_be_bytes(late[4..8].try_into().unwrap()) + 3_000;
            late[4..8].copy_from_slice(&timestamp.to_be_bytes());
            let dropped = b.stats().loss_dropped;
            b.handle_rtp(&late, now).expect("receive");
            assert_eq!(b.stats().loss_dropped, dropped + 1);
            assert_eq!(b.stats().recovery_ms, None);
        }
    }
    // Picture 7 is the first decoded after the second drop, 21,000 ticks after it (not 24,000, as
    // from the first drop).
    assert_eq!(b.stats().recovery_ms, Some(233), "{:?}", b.stats());
}
