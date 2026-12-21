//! Stream round trip: two `VideoStream`s joined in memory, on a stepped clock, exchange pictures
//! and report what the receiver decoded.

use std::time::{Duration, Instant};
use wisesip_h264::{Encoder, EncoderConfig, Frame};
use wisesip_rtp::h264::packetize;
use wisesip_rtp::{RtcpPacket, RtpHeader, RtpPacket, parse_rtcp, write_rtp};
use wisesip_video::{Camera, VideoStream, VideoStreamConfig};

const PAYLOAD_TYPE: u8 = 96;
const SSRC_A: u32 = 0x1111_1111;
const SSRC_B: u32 = 0x2222_2222;
const PICTURES: u32 = 150;
/// Both streams start near the wrap of the sequence number and of the timestamp.
const FIRST_SEQUENCE: u16 = 65_500;
const FIRST_TIMESTAMP: u32 = u32::MAX - 100_000;

fn config(ssrc: u32) -> VideoStreamConfig {
    let mut cfg = VideoStreamConfig::new(PAYLOAD_TYPE, ssrc, "test@wisesip");
    cfg.first_sequence = FIRST_SEQUENCE;
    cfg.first_timestamp = FIRST_TIMESTAMP;
    cfg
}

fn stream(ssrc: u32, now: Instant) -> VideoStream {
    VideoStream::new(config(ssrc), now).expect("stream")
}

/// The time of picture `n` on a stepped 15 fps clock.
fn tick(start: Instant, n: u32) -> Instant {
    start + Duration::from_micros(u64::from(n) * 1_000_000 / 15)
}

/// Everything one run of two joined streams put on the wire.
struct Run {
    a: VideoStream,
    b: VideoStream,
    /// A's RTP packets, in order, and B's.
    rtp_a: Vec<Vec<u8>>,
    rtp_b: Vec<Vec<u8>>,
    /// The RTCP datagrams A sent, and B sent.
    rtcp_a: Vec<Vec<u8>>,
    rtcp_b: Vec<Vec<u8>>,
}

/// Both streams send `PICTURES` camera pictures, one per tick; every packet reaches the other
/// stream at once, `copies` times over, and each side's reports are delivered when due.
fn run_with(copies: usize) -> Run {
    let start = Instant::now();
    let mut run = Run {
        a: stream(SSRC_A, start),
        b: stream(SSRC_B, start),
        rtp_a: Vec::new(),
        rtp_b: Vec::new(),
        rtcp_a: Vec::new(),
        rtcp_b: Vec::new(),
    };
    for n in 0..PICTURES {
        let now = tick(start, n);
        let from_a = run.a.send_frame(&Camera::frame(n)).expect("send a");
        let from_b = run.b.send_frame(&Camera::frame(n)).expect("send b");
        for packet in &from_a {
            for _ in 0..copies {
                run.b.handle_rtp(packet, now).expect("b receives");
            }
        }
        for packet in &from_b {
            for _ in 0..copies {
                run.a.handle_rtp(packet, now).expect("a receives");
            }
        }
        run.rtp_a.extend(from_a);
        run.rtp_b.extend(from_b);
        if let Some(report) = run.a.poll_rtcp(now) {
            run.b.handle_rtcp(&report, now).expect("b reads report");
            run.rtcp_a.push(report);
        }
        if let Some(report) = run.b.poll_rtcp(now) {
            run.a.handle_rtcp(&report, now).expect("a reads report");
            run.rtcp_b.push(report);
        }
    }
    run
}

fn run() -> Run {
    run_with(1)
}

fn parse(packets: &[Vec<u8>]) -> Vec<RtpPacket<'_>> {
    packets
        .iter()
        .map(|p| RtpPacket::parse(p).expect("well-formed RTP"))
        .collect()
}

#[test]
fn a_picture_sent_by_one_stream_is_decoded_by_the_other_with_the_counter_drawn() {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    let mut b = stream(SSRC_B, start);

    let packets = a.send_frame(&Camera::frame(7)).expect("send");
    for packet in &packets {
        b.handle_rtp(packet, start).expect("receive");
    }

    let stats = b.stats();
    assert_eq!(stats.frames_decoded, 1);
    assert_eq!(stats.counter_first, Some(7));
    assert_eq!(stats.counter_last, Some(7));
}

#[test]
fn each_stream_decodes_150_of_150_pictures_with_consecutive_counters() {
    let run = run();
    for (name, stats) in [("a", run.a.stats()), ("b", run.b.stats())] {
        assert_eq!(stats.frames_decoded, 150, "{name} decoded");
        assert_eq!(stats.counter_first, Some(0), "{name} first");
        assert_eq!(stats.counter_last, Some(149), "{name} last");
        assert_eq!(stats.counter_missing, 0, "{name} missing");
        assert_eq!(stats.decode_errors, 0, "{name} decode errors");
        assert_eq!(stats.pictures_lost, 0, "{name} pictures lost");
        assert_eq!(stats.frames_encoded, 150, "{name} encoded");
        assert_eq!(stats.keyframes_sent, 1, "{name} keyframes");
    }
}

#[test]
fn the_decoded_count_is_the_receivers_not_the_senders() {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    for n in 0..10 {
        a.send_frame(&Camera::frame(n)).expect("send");
    }
    // Nothing reaches a peer, and nothing comes back.
    let stats = a.stats();
    assert_eq!(stats.frames_encoded, 10);
    assert_eq!(stats.frames_decoded, 0);
    assert_eq!(stats.counter_first, None);
    assert_eq!(stats.counter_last, None);
}

#[test]
fn timestamps_advance_by_6000_per_picture_and_the_marker_is_on_the_last_packet_only() {
    let run = run();
    for (name, packets) in [("a", &run.rtp_a), ("b", &run.rtp_b)] {
        let packets = parse(packets);
        // Group by picture: a new timestamp starts a new picture.
        let mut pictures: Vec<Vec<&RtpPacket<'_>>> = Vec::new();
        for packet in &packets {
            match pictures.last_mut() {
                Some(group) if group[0].timestamp == packet.timestamp => group.push(packet),
                _ => pictures.push(vec![packet]),
            }
        }
        assert_eq!(pictures.len(), 150, "{name} pictures");
        for (n, group) in pictures.iter().enumerate() {
            assert_eq!(
                group[0].timestamp,
                FIRST_TIMESTAMP.wrapping_add(6_000 * n as u32),
                "{name} picture {n} timestamp"
            );
            let (last, rest) = group.split_last().expect("a picture has packets");
            assert!(
                last.marker,
                "{name} picture {n}: last packet has the marker"
            );
            assert!(
                rest.iter().all(|p| !p.marker),
                "{name} picture {n}: only the last packet has the marker"
            );
        }
        // The wrap of the timestamp happened inside the run.
        assert!(pictures.last().unwrap()[0].timestamp < pictures[0][0].timestamp);
        // The keyframe took several packets, and sequence numbers run on without a gap.
        assert!(pictures[0].len() > 1, "{name} keyframe is fragmented");
        for (i, packet) in packets.iter().enumerate() {
            assert_eq!(packet.sequence, FIRST_SEQUENCE.wrapping_add(i as u16));
            assert_eq!(packet.payload_type, PAYLOAD_TYPE);
        }
    }
}

#[test]
fn no_rtp_payload_is_above_1200_bytes() {
    let run = run();
    let packets = parse(&run.rtp_a);
    let largest = packets.iter().map(|p| p.payload.len()).max().unwrap();
    assert!(largest <= 1_200, "largest payload {largest}");
    // The limit is in use: the keyframe fills packets up to it.
    assert!(largest > 1_000, "largest payload {largest}");
    let sent: usize = packets.iter().map(|p| p.payload.len()).sum();
    assert_eq!(run.a.stats().bytes_sent, sent as u64);
    assert_eq!(run.a.stats().rtp_sent, packets.len() as u64);
}

#[test]
fn sender_and_receiver_reports_are_exchanged_and_describe_the_other_stream() {
    let run = run();
    for (name, stream, own, sent, rtcp) in [
        ("a", &run.a, SSRC_A, &run.rtp_a, &run.rtcp_a),
        ("b", &run.b, SSRC_B, &run.rtp_b, &run.rtcp_b),
    ] {
        let stats = stream.stats();
        // 10 s at 15 fps: the first report at 2.5 s, the next at 7.5 s.
        assert_eq!(stats.rtcp_sent, 2, "{name} sent");
        assert_eq!(stats.rtcp_received, 2, "{name} received");
        let report = stream.peer_report().expect("the peer reported on us");
        assert_eq!(report.ssrc, own, "{name} report is about our stream");
        assert_eq!(report.cumulative_lost, 0, "{name} loss");
        // The second report was due at 7.5 s, which the clock first passes at picture 113; it
        // covers every packet up to that picture's last.
        let through_113 = parse(sent)
            .into_iter()
            .rfind(|p| p.timestamp.wrapping_sub(FIRST_TIMESTAMP) <= 6_000 * 113)
            .expect("packets");
        assert_eq!(
            report.highest_sequence & 0xffff,
            u32::from(through_113.sequence)
        );
        // We sent video, so our reports are sender reports with the packets and octets so far.
        let packets = parse_rtcp(&rtcp[1]).expect("rtcp parses");
        let RtcpPacket::SenderReport {
            ssrc,
            packets: count,
            reports,
            ..
        } = &packets[0]
        else {
            panic!("{name}: expected a sender report, got {:?}", packets[0]);
        };
        assert_eq!(*ssrc, own);
        assert!(*count > 0 && u64::from(*count) <= stats.rtp_sent);
        assert_eq!(reports.len(), 1, "{name} reports on the peer's stream");
        assert!(matches!(packets[1], RtcpPacket::Sdes { .. }));
    }
}

#[test]
fn a_stream_that_has_sent_nothing_sends_a_receiver_report() {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    let report = a.poll_rtcp(start + Duration::from_secs(3)).expect("due");
    let packets = parse_rtcp(&report).expect("parses");
    assert!(matches!(
        packets[0],
        RtcpPacket::ReceiverReport { ssrc: SSRC_A, .. }
    ));
    assert!(a.poll_rtcp(start + Duration::from_secs(4)).is_none());
}

#[test]
fn a_picture_delivered_twice_is_decoded_once() {
    let run = run_with(2);
    for (name, stats) in [("a", run.a.stats()), ("b", run.b.stats())] {
        assert_eq!(stats.frames_decoded, 150, "{name} decoded");
        assert_eq!(stats.counter_missing, 0, "{name} missing");
        assert_eq!(stats.decode_errors, 0, "{name} decode errors");
    }
}

/// The RTP packets of one flat grey picture of `width` x 480, built without a `VideoStream`.
fn foreign_picture(width: u32) -> Vec<Vec<u8>> {
    let mut encoder = Encoder::new(EncoderConfig {
        width,
        height: 480,
        fps: 15,
        bitrate_bps: 900_000,
        fixed_qp: None,
        keyframe_interval: 0,
        max_keyframe_bytes: 0,
    })
    .expect("encoder");
    let samples = (width * 480) as usize;
    let encoded = encoder
        .encode(&Frame {
            width,
            height: 480,
            poc: 0,
            y: vec![128; samples],
            u: vec![128; samples / 4],
            v: vec![128; samples / 4],
        })
        .expect("encode");
    let payloads = packetize(&encoded.nals, 1_200).expect("packetize");
    let last = payloads.len() - 1;
    payloads
        .iter()
        .enumerate()
        .map(|(i, payload)| {
            write_rtp(
                &RtpHeader {
                    marker: i == last,
                    payload_type: PAYLOAD_TYPE,
                    sequence: i as u16,
                    timestamp: 1_000,
                    ssrc: SSRC_A,
                },
                payload,
            )
        })
        .collect()
}

#[test]
fn a_picture_larger_than_640x480_is_a_decode_error_and_is_not_decoded() {
    let start = Instant::now();
    let mut b = stream(SSRC_B, start);
    for packet in foreign_picture(704) {
        b.handle_rtp(&packet, start).expect("receive");
    }
    let stats = b.stats();
    assert!(stats.decode_errors > 0);
    assert_eq!(stats.frames_decoded, 0);
}

#[test]
fn a_640x480_picture_from_another_encoder_is_decoded() {
    // The control for the test above: the same path with a picture that fits the limit.
    let start = Instant::now();
    let mut b = stream(SSRC_B, start);
    for packet in foreign_picture(640) {
        b.handle_rtp(&packet, start).expect("receive");
    }
    let stats = b.stats();
    assert_eq!(stats.decode_errors, 0);
    assert_eq!(stats.frames_decoded, 1);
}

#[test]
fn packets_of_another_payload_type_or_another_source_are_dropped_and_counted() {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    let mut b = stream(SSRC_B, start);
    let mut other_type = VideoStreamConfig::new(PAYLOAD_TYPE + 1, SSRC_A, "x");
    other_type.first_sequence = 0;
    let mut c = VideoStream::new(other_type, start).expect("stream");
    let mut d = VideoStream::new(
        VideoStreamConfig::new(PAYLOAD_TYPE, 0x3333_3333, "y"),
        start,
    )
    .expect("stream");

    // B hears A first, so it keeps A's source and refuses the others.
    for packet in a.send_frame(&Camera::frame(0)).expect("send") {
        b.handle_rtp(&packet, start).expect("receive");
    }
    let refused = c.send_frame(&Camera::frame(1)).expect("send").len()
        + d.send_frame(&Camera::frame(1)).expect("send").len();
    for packet in c
        .send_frame(&Camera::frame(2))
        .expect("send")
        .iter()
        .chain(&d.send_frame(&Camera::frame(2)).expect("send"))
    {
        b.handle_rtp(packet, start).expect("receive");
    }
    let stats = b.stats();
    assert!(stats.rtp_dropped > 0 && refused > 0);
    assert_eq!(stats.frames_decoded, 1);
}

#[test]
fn the_config_holds_the_call_settings_and_the_loss_settings() {
    let cfg = VideoStreamConfig::new(PAYLOAD_TYPE, SSRC_A, "test@wisesip");
    assert_eq!(cfg.payload_type, 96);
    assert_eq!(cfg.ssrc, SSRC_A);
    assert_eq!(cfg.fps, 15);
    assert_eq!(cfg.bitrate_bps, 900_000);
    assert_eq!(cfg.max_keyframe_bytes, 24_000);
    assert_eq!(cfg.keyframe_interval, 150);
    assert_eq!(cfg.max_payload, 1_200);
    assert_eq!(cfg.loss_percent, 0.0);

    // Loss settings are stored and readable (what they do is tested in stream_loss.rs).
    let start = Instant::now();
    let mut lossy = config(SSRC_B);
    lossy.loss_percent = 5.0;
    lossy.loss_seed = 42;
    lossy.loss_from_secs = 2.0;
    lossy.loss_until_secs = 8.0;
    let b = VideoStream::new(lossy.clone(), start).expect("stream");
    assert_eq!(b.config(), &lossy);
}

#[test]
fn the_loss_and_feedback_statistics_stay_zero_without_loss() {
    let run = run();
    for stats in [run.a.stats(), run.b.stats()] {
        assert_eq!(stats.pli_sent, 0);
        assert_eq!(stats.pli_after_drop, 0);
        assert_eq!(stats.pli_received, 0);
        assert_eq!(stats.fir_received, 0);
        assert_eq!(stats.loss_dropped, 0);
        assert_eq!(stats.loss_window, 0);
        assert_eq!(stats.recovery_ms, None);
    }
}

/// A source with its own sequence numbers and clock, as another sender behind a relay would be.
fn other_source(ssrc: u32, start: Instant) -> VideoStream {
    let mut cfg = VideoStreamConfig::new(PAYLOAD_TYPE, ssrc, "other@wisesip");
    cfg.first_sequence = 5_000;
    cfg.first_timestamp = 1_000_000;
    VideoStream::new(cfg, start).expect("stream")
}

#[test]
fn after_five_packets_in_a_row_from_another_source_the_stream_follows_it_and_asks_for_an_idr() {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    let mut c = other_source(0x3333_3333, start);
    let mut b = stream(SSRC_B, start);
    for n in 0..10 {
        for packet in a.send_frame(&Camera::frame(n)).expect("send") {
            b.handle_rtp(&packet, tick(start, n)).expect("receive");
        }
    }
    assert_eq!(b.stats().frames_decoded, 10);
    assert_eq!(b.take_decoded().len(), 10);
    // A's source is gone; C's pictures arrive, its keyframe only on request.
    let mut counters = Vec::new();
    for n in 10..40 {
        let now = tick(start, n);
        for packet in c.send_frame(&Camera::frame(n)).expect("send") {
            b.handle_rtp(&packet, now).expect("receive");
        }
        if let Some(report) = b.poll_rtcp(now) {
            c.handle_rtcp(&report, now).expect("c reads feedback");
        }
        counters.extend(b.take_decoded().iter().filter_map(|d| d.counter));
    }
    let stats = b.stats();
    // The four packets before the switch are refused; the fifth is the first one taken.
    assert_eq!(stats.rtp_dropped, 4, "{stats:?}");
    assert!(stats.pli_sent >= 1, "{stats:?}");
    assert!(c.stats().keyframes_sent >= 2, "{:?}", c.stats());
    assert!(
        counters.len() >= 20 && counters.last() == Some(&39),
        "{counters:?}"
    );
    // C's pictures are never shown on A's reference: the first one shown is an IDR of C.
    assert!(counters.iter().all(|&n| n >= 10), "{counters:?}");
}

#[test]
fn a_stray_packet_now_and_then_from_another_source_changes_nothing() {
    let start = Instant::now();
    let mut a = stream(SSRC_A, start);
    let mut stray = other_source(0x3333_3333, start);
    let mut b = stream(SSRC_B, start);
    let mut strays = 0;
    for n in 0..30 {
        let now = tick(start, n);
        // Four packets of the other source after each picture, never more in a row.
        let mut noise = stray.send_frame(&Camera::frame(n)).expect("send");
        noise.resize(4, noise[0].clone());
        for packet in a.send_frame(&Camera::frame(n)).expect("send") {
            b.handle_rtp(&packet, now).expect("receive");
        }
        for packet in &noise {
            b.handle_rtp(packet, now).expect("receive");
            strays += 1;
        }
    }
    let stats = b.stats();
    assert!(strays > 0);
    assert_eq!(stats.frames_decoded, 30, "{stats:?}");
    assert_eq!(stats.rtp_dropped, strays, "{stats:?}");
    assert_eq!(stats.pictures_lost, 0, "{stats:?}");
}
