//! Two audio streams joined back to back on a fake clock: what one sends, the other plays.
use std::time::{Duration, Instant};
use wisesip_audio::stream::{AudioStream, AudioStreamConfig, FRAME_SAMPLES, StreamStats};
use wisesip_audio::tone::{Tone, analyze};
use wisesip_audio::{Law, g711};
use wisesip_rtp::{RtcpPacket, RtpHeader, RtpPacket, parse_rtcp, write_rtp};

const TICK: Duration = Duration::from_millis(20);

fn config(law: Law, ssrc: u32) -> AudioStreamConfig {
    AudioStreamConfig {
        law,
        payload_type: if law == Law::Mu { 0 } else { 8 },
        event_payload_type: None,
        ssrc,
        first_sequence: 65_530,
        first_timestamp: u32::MAX - 1000,
        cname: format!("{ssrc}@test"),
    }
}

fn frame_of(tone: &mut Tone) -> [i16; FRAME_SAMPLES] {
    let mut frame = [0i16; FRAME_SAMPLES];
    tone.fill(&mut frame);
    frame
}

#[test]
fn packets_carry_the_negotiated_identity_and_count_up_from_the_first_values() {
    let t0 = Instant::now();
    let mut stream = AudioStream::new(config(Law::A, 0xaaaa_0001), t0);
    let mut tone = Tone::new(440, 8000, 8000);
    let frames: Vec<[i16; FRAME_SAMPLES]> = (0..8).map(|_| frame_of(&mut tone)).collect();
    let packets: Vec<Vec<u8>> = frames.iter().map(|f| stream.send_frame(f)).collect();
    for (i, bytes) in packets.iter().enumerate() {
        let p = RtpPacket::parse(bytes).unwrap();
        assert_eq!(p.payload_type, 8);
        assert_eq!(p.ssrc, 0xaaaa_0001);
        // The marker is set on the first packet of the talk spurt only.
        assert_eq!(p.marker, i == 0, "packet {i}");
        // Both counters wrap.
        assert_eq!(p.sequence, 65_530u16.wrapping_add(i as u16));
        assert_eq!(p.timestamp, (u32::MAX - 1000).wrapping_add(i as u32 * 160));
        let expected: Vec<u8> = frames[i]
            .iter()
            .map(|s| g711::encode_sample(Law::A, *s))
            .collect();
        assert_eq!(p.payload, expected);
    }
    assert_eq!(stream.stats().sent, 8);
}

/// 5 seconds of a 440 Hz tone from `a` to `b` with no network delay, dropping the packets
/// whose index `dropped` selects. Returns what `b` played and both streams.
fn talk(
    law: Law,
    dropped: impl Fn(usize) -> bool,
) -> (Vec<i16>, AudioStream, AudioStream, Instant) {
    let t0 = Instant::now();
    let mut a = AudioStream::new(config(law, 0xaaaa_0001), t0);
    let mut b = AudioStream::new(config(law, 0xbbbb_0002), t0);
    let mut tone = Tone::new(440, 8000, 8000);
    let mut played = Vec::new();
    for tick in 0..260usize {
        let now = t0 + TICK * tick as u32;
        if tick < 250 {
            let packet = a.send_frame(&frame_of(&mut tone));
            if !dropped(tick) {
                b.handle_rtp(&packet, now).unwrap();
            }
        }
        played.extend_from_slice(&b.pull_frame(now));
    }
    (played, a, b, t0)
}

#[test]
fn a_tone_crosses_the_stream_unharmed() {
    for law in [Law::Mu, Law::A] {
        let (played, a, b, _) = talk(law, |_| false);
        let report = analyze(&played, 8000);
        assert_eq!(report.dominant_hz, 440, "{law:?}");
        assert_eq!(report.active_ms, 5000, "{law:?}");
        // Played 60 ms after it was sent: three frames of silence first.
        assert!(played[..480].iter().all(|s| *s == 0));
        assert_ne!(played[480..640], [0i16; 160]);
        assert_eq!(a.stats().sent, 250);
        assert_eq!(
            b.stats(),
            StreamStats {
                received: 250,
                ..StreamStats::default()
            }
        );
    }
}

#[test]
fn lost_packets_are_counted_and_played_as_silence() {
    // 13 of 250 packets (about 5%), never the first or the last.
    let dropped = |i: usize| i % 20 == 7;
    let (played, a, b, _) = talk(Law::Mu, dropped);
    let report = analyze(&played, 8000);
    assert!((430..=450).contains(&report.dominant_hz), "{report:?}");
    assert_eq!(report.active_ms, 5000 - 13 * 20);
    assert_eq!(a.stats().sent, 250);
    let stats = b.stats();
    assert_eq!((stats.received, stats.lost, stats.late), (237, 13, 0));
    // The frame of the first dropped packet (index 7, played three ticks later) is silence.
    assert_eq!(played[(7 + 3) * 160..(8 + 3) * 160], [0i16; 160]);
}

#[test]
fn reports_cross_and_tell_the_sender_about_the_loss() {
    let (_, mut a, mut b, t0) = talk(Law::Mu, |i| i % 20 == 7);
    // Nobody polled during the talk, so the first report is overdue by now.
    let at = t0 + Duration::from_secs(5);
    let from_a = a.poll_rtcp(at).expect("a sender report is due");
    assert_eq!(a.poll_rtcp(at), None, "only one per interval");
    let parsed = parse_rtcp(&from_a).unwrap();
    assert!(
        matches!(
            parsed.as_slice(),
            [
                RtcpPacket::SenderReport { ssrc: 0xaaaa_0001, packets: 250, octets: 40_000, reports, .. },
                RtcpPacket::Sdes { ssrc: 0xaaaa_0001, cname },
            ] if reports.is_empty() && cname == "2863267841@test"
        ),
        "{parsed:?}"
    );
    b.handle_rtcp(&from_a, at).unwrap();

    // `b` sent no audio, so it reports as a receiver, half a second after hearing from `a`.
    let later = at + Duration::from_millis(500);
    let from_b = b.poll_rtcp(later).expect("a receiver report is due");
    let parsed = parse_rtcp(&from_b).unwrap();
    let RtcpPacket::ReceiverReport { ssrc, reports } = &parsed[0] else {
        panic!("expected a receiver report first: {parsed:?}");
    };
    assert_eq!(*ssrc, 0xbbbb_0002);
    assert_eq!(reports.len(), 1);
    let block = reports[0];
    assert_eq!(block.ssrc, 0xaaaa_0001);
    assert_eq!(block.cumulative_lost, 13);
    // 13 of 250: 13 * 256 / 250.
    assert_eq!(block.fraction_lost, 13);
    assert_ne!(block.last_sr, 0);
    // Half a second, in 1/65536 s.
    assert_eq!(block.delay_since_last_sr, 32_768);
    assert!(matches!(
        &parsed[1],
        RtcpPacket::Sdes {
            ssrc: 0xbbbb_0002,
            ..
        }
    ));

    a.handle_rtcp(&from_b, later).unwrap();
    assert_eq!(a.peer_report(), Some(block));
    assert_eq!((a.stats().rtcp_sent, a.stats().rtcp_received), (1, 1));
    assert_eq!((b.stats().rtcp_sent, b.stats().rtcp_received), (1, 1));
}

#[test]
fn packets_of_another_payload_type_or_source_are_dropped_and_never_played() {
    let t0 = Instant::now();
    let mut b = AudioStream::new(config(Law::Mu, 0xbbbb_0002), t0);
    let loud = [g711::encode_sample(Law::Mu, 20_000); 160];
    let header = |payload_type, ssrc, sequence: u16| RtpHeader {
        marker: false,
        payload_type,
        sequence,
        timestamp: u32::from(sequence) * 160,
        ssrc,
    };
    // Another payload type first, then the real source, then an intruder with another SSRC.
    b.handle_rtp(&write_rtp(&header(8, 1, 0), &loud), t0)
        .unwrap();
    let quiet = [g711::encode_sample(Law::Mu, 0); 160];
    b.handle_rtp(&write_rtp(&header(0, 1, 0), &quiet), t0)
        .unwrap();
    b.handle_rtp(&write_rtp(&header(0, 2, 1), &loud), t0)
        .unwrap();
    let stats = b.stats();
    assert_eq!((stats.received, stats.dropped), (1, 2));
    let mut played = Vec::new();
    for tick in 0..6 {
        played.extend_from_slice(&b.pull_frame(t0 + TICK * tick));
    }
    assert!(
        played.iter().all(|s| *s == 0),
        "only the quiet packet may play"
    );
}

#[test]
fn garbage_is_an_error_and_a_short_payload_plays_padded_with_silence() {
    let t0 = Instant::now();
    let mut b = AudioStream::new(config(Law::Mu, 0xbbbb_0002), t0);
    assert!(b.handle_rtp(&[1, 2, 3], t0).is_err());
    assert!(b.handle_rtcp(&[1, 2, 3], t0).is_err());
    assert_eq!(b.stats(), StreamStats::default());

    let header = RtpHeader {
        marker: true,
        payload_type: 0,
        sequence: 1,
        timestamp: 0,
        ssrc: 9,
    };
    let short = [g711::encode_sample(Law::Mu, 1000); 80];
    b.handle_rtp(&write_rtp(&header, &short), t0).unwrap();
    let frame = b.pull_frame(t0 + Duration::from_millis(60));
    assert_eq!(frame[..80], [988i16; 80]);
    assert_eq!(frame[80..], [0i16; 80]);
}

#[test]
fn the_first_report_goes_out_after_half_the_interval_and_then_every_five_seconds() {
    // RFC 3550 section 6.2: the first report waits half the minimum interval. A peer behind
    // a NAT-aware server learns where to send its own reports from ours, so sooner matters.
    let t0 = Instant::now();
    let mut stream = AudioStream::new(config(Law::Mu, 1), t0);
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    assert_eq!(stream.poll_rtcp(at(2499)), None);
    assert!(stream.poll_rtcp(at(2500)).is_some());
    assert_eq!(stream.poll_rtcp(at(7499)), None);
    assert!(stream.poll_rtcp(at(7500)).is_some());
    assert_eq!(stream.stats().rtcp_sent, 2);
}

/// Another source is followed after a few packets, so that a stray one is not; but at once when
/// the caller knows that the next packet is the far end's.
#[test]
fn a_source_that_is_known_to_be_the_far_end_is_followed_at_once() {
    let t0 = Instant::now();
    let mut stream = AudioStream::new(config(Law::Mu, 1), t0);
    let send = |stream: &mut AudioStream, ssrc: u32, count: usize| {
        let mut far = AudioStream::new(config(Law::Mu, ssrc), t0);
        for _ in 0..count {
            let packet = far.send_frame(&[0; FRAME_SAMPLES]);
            stream.handle_rtp(&packet, t0).unwrap();
        }
        (stream.stats().received, stream.stats().dropped)
    };
    assert_eq!(send(&mut stream, 2, 3), (3, 0));
    assert_eq!(send(&mut stream, 3, 1), (3, 1));
    stream.follow_next_source();
    assert_eq!(send(&mut stream, 4, 3), (6, 1));
    // Only the next one.
    assert_eq!(send(&mut stream, 5, 1), (6, 2));
}
