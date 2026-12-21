//! Receive statistics (RFC 3550 Appendix A.1, A.3 and A.8) with hand-worked numbers.
use std::time::{Duration, Instant};
use wisesip_rtp::ReceiveStats;

/// Feed sequence numbers 20 ms apart, as an 8 kHz stream with 160 samples per packet.
fn feed(stats: &mut ReceiveStats, t0: Instant, sequences: impl IntoIterator<Item = u16>) {
    for (i, sequence) in sequences.into_iter().enumerate() {
        let i = i as u32;
        stats.on_packet(sequence, i * 160, t0 + Duration::from_millis(20) * i);
    }
}

#[test]
fn ten_packets_missing_out_of_a_hundred() {
    let t0 = Instant::now();
    let mut stats = ReceiveStats::new(8000);
    // 0..=99 without 5, 15, ..., 95.
    feed(&mut stats, t0, (0..100u16).filter(|s| s % 10 != 5));
    assert_eq!(stats.received(), 90);
    assert_eq!(stats.lost(), 10);
    let block = stats.report_block(0xabcd, t0 + Duration::from_secs(2));
    assert_eq!(block.ssrc, 0xabcd);
    assert_eq!(block.cumulative_lost, 10);
    // 10 lost of 100 expected in the interval: 10 * 256 / 100, rounded down.
    assert_eq!(block.fraction_lost, 25);
    assert_eq!(block.highest_sequence, 99);
    // No sender report seen yet.
    assert_eq!((block.last_sr, block.delay_since_last_sr), (0, 0));

    // The next interval has no loss: the fraction falls to 0, the total stays.
    feed(&mut stats, t0, 100..150u16);
    let block = stats.report_block(0xabcd, t0 + Duration::from_secs(4));
    assert_eq!((block.fraction_lost, block.cumulative_lost), (0, 10));
    assert_eq!(block.highest_sequence, 149);
}

#[test]
fn the_sequence_number_wrapping_extends_the_highest_sequence() {
    let t0 = Instant::now();
    let mut stats = ReceiveStats::new(8000);
    feed(&mut stats, t0, (65_530..=65_535u16).chain(0..=5));
    assert_eq!(stats.received(), 12);
    assert_eq!(stats.lost(), 0);
    let block = stats.report_block(1, t0 + Duration::from_secs(1));
    assert_eq!(block.highest_sequence, 65_541);
    assert_eq!((block.fraction_lost, block.cumulative_lost), (0, 0));
}

#[test]
fn reordered_packets_are_not_lost_and_duplicates_make_the_loss_negative() {
    let t0 = Instant::now();
    let mut reordered = ReceiveStats::new(8000);
    feed(&mut reordered, t0, [1, 3, 2, 4]);
    assert_eq!(reordered.lost(), 0);
    assert_eq!(reordered.report_block(1, t0).highest_sequence, 4);

    let mut duplicated = ReceiveStats::new(8000);
    feed(&mut duplicated, t0, [1, 1, 2]);
    assert_eq!(duplicated.received(), 3);
    assert_eq!(duplicated.lost(), -1);
    let block = duplicated.report_block(1, t0);
    assert_eq!((block.fraction_lost, block.cumulative_lost), (0, -1));
}

#[test]
fn a_late_packet_from_before_a_wrap_does_not_count_another_cycle() {
    let t0 = Instant::now();
    let mut stats = ReceiveStats::new(8000);
    feed(&mut stats, t0, [65_534, 65_535, 0, 65_533, 1]);
    assert_eq!(stats.report_block(1, t0).highest_sequence, 65_537);
}

#[test]
fn interarrival_jitter_follows_appendix_a8() {
    let t0 = Instant::now();
    let mut stats = ReceiveStats::new(8000);
    // RTP timestamps 0, 160, 320, 480; arrivals at 0, 20, 50 and 60 ms, which are 0, 160, 400
    // and 480 timestamp units. Transit: 0, 0, 80, 0. |D|: 0, 80, 80.
    // J = 0; J += (0 - 0)/16 = 0; J += (80 - 0)/16 = 5; J += (80 - 5)/16 = 9.6875.
    for (i, arrival_ms) in [0u64, 20, 50, 60].into_iter().enumerate() {
        stats.on_packet(
            i as u16,
            i as u32 * 160,
            t0 + Duration::from_millis(arrival_ms),
        );
    }
    assert_eq!(stats.jitter(), 9);
    assert_eq!(stats.report_block(1, t0).jitter, 9);
}

#[test]
fn a_steady_stream_has_no_jitter() {
    let t0 = Instant::now();
    let mut stats = ReceiveStats::new(8000);
    feed(&mut stats, t0, 0..50u16);
    assert_eq!(stats.jitter(), 0);
}

#[test]
fn the_report_names_the_last_sender_report_and_the_delay_since() {
    let t0 = Instant::now();
    let mut stats = ReceiveStats::new(8000);
    feed(&mut stats, t0, 0..3u16);
    // LSR is the middle 32 bits of the NTP timestamp; DLSR counts 1/65536 s.
    stats.on_sender_report(0x0001_0002_0003_0004, t0 + Duration::from_secs(1));
    let block = stats.report_block(1, t0 + Duration::from_millis(2500));
    assert_eq!(block.last_sr, 0x0002_0003);
    assert_eq!(block.delay_since_last_sr, 98_304);
}

#[test]
fn nothing_received_reports_nothing_lost() {
    let mut stats = ReceiveStats::new(8000);
    assert_eq!((stats.received(), stats.lost(), stats.jitter()), (0, 0, 0));
    let block = stats.report_block(1, Instant::now());
    assert_eq!(
        (
            block.fraction_lost,
            block.cumulative_lost,
            block.highest_sequence
        ),
        (0, 0, 0)
    );
}

#[test]
fn a_jump_far_ahead_restarts_the_count_instead_of_reporting_thousands_lost() {
    let t0 = Instant::now();
    let mut stats = ReceiveStats::new(8000);
    feed(&mut stats, t0, [10, 11, 12, 40_000, 40_001]);
    assert_eq!(stats.lost(), 0);
    assert_eq!(stats.report_block(1, t0).highest_sequence, 40_001);
}

#[test]
fn a_steady_stream_has_no_jitter_when_the_rtp_timestamp_wraps() {
    // The first timestamp is random, so the 32-bit counter can wrap in any call.
    let t0 = Instant::now();
    let mut stats = ReceiveStats::new(8000);
    for i in 0..50u32 {
        let timestamp = (u32::MAX - 800).wrapping_add(i * 160);
        stats.on_packet(i as u16, timestamp, t0 + Duration::from_millis(20) * i);
    }
    assert_eq!(stats.jitter(), 0);
}

#[test]
fn more_sequence_number_wraps_than_the_counter_holds_do_not_panic() {
    // 65,536 wraps overflow the 16 bits kept for them; a sender can do that with crafted
    // numbers (steps just under the restart threshold), about 1.5 million packets.
    let t0 = Instant::now();
    let mut stats = ReceiveStats::new(8000);
    // Not from 0: once the wrap count starts again, the highest number is below the first.
    let mut sequence = 5000u16;
    let mut packets = 0u64;
    for _ in 0..(65_537u32 * 23) {
        stats.on_packet(sequence, 0, t0);
        // Reading the counts must not panic either, whatever they are worth by then.
        let _ = (stats.lost(), stats.report_block(1, t0));
        sequence = sequence.wrapping_add(2999);
        packets += 1;
    }
    assert_eq!(stats.received(), packets);
}
