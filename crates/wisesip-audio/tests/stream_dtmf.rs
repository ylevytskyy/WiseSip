//! Digits ride the audio stream as RFC 4733 events: 160 ms per digit, one packet per 20 ms in
//! place of the audio packet, the end packet three times, 100 ms before the next digit.
use std::time::{Duration, Instant};
use wisesip_audio::stream::{AudioStream, AudioStreamConfig, DtmfQueueError, FRAME_SAMPLES};
use wisesip_audio::{Law, g711};
use wisesip_rtp::dtmf::DtmfEvent;
use wisesip_rtp::{RtpHeader, RtpPacket, write_rtp};

const TICK: Duration = Duration::from_millis(20);
const EVENT_PT: u8 = 101;
const LEVEL: i16 = 2000;
/// Ticks of one digit: seven packets, the end packet three times, 100 ms of audio.
const DIGIT_TICKS: usize = 7 + 3 + 5;

fn config(ssrc: u32, event: Option<u8>) -> AudioStreamConfig {
    AudioStreamConfig {
        law: Law::Mu,
        payload_type: 0,
        event_payload_type: event,
        ssrc,
        first_sequence: 65_530,
        first_timestamp: u32::MAX - 1000,
        cname: format!("{ssrc}@test"),
    }
}

/// Two streams joined back to back on a stepped clock; `drop` decides which packets are lost.
struct Call {
    a: AudioStream,
    b: AudioStream,
    now: Instant,
    /// Every packet `a` sent.
    sent: Vec<Vec<u8>>,
    drop: Box<dyn FnMut(&RtpPacket<'_>) -> bool>,
    /// The frames `b` played.
    played: Vec<[i16; FRAME_SAMPLES]>,
}

impl Call {
    fn new() -> Self {
        Self::with(Some(EVENT_PT), Some(EVENT_PT))
    }

    fn with(a_event: Option<u8>, b_event: Option<u8>) -> Self {
        let now = Instant::now();
        Call {
            a: AudioStream::new(config(0xaaaa_0001, a_event), now),
            b: AudioStream::new(config(0xbbbb_0002, b_event), now),
            now,
            sent: Vec::new(),
            drop: Box::new(|_| false),
            played: Vec::new(),
        }
    }

    fn tick(&mut self) {
        let packet = self.a.send_frame(&[LEVEL; FRAME_SAMPLES]);
        let lost = (self.drop)(&RtpPacket::parse(&packet).unwrap());
        if !lost {
            self.b.handle_rtp(&packet, self.now).unwrap();
        }
        self.sent.push(packet);
        self.played.push(self.b.pull_frame(self.now));
        self.now += TICK;
    }

    fn run(&mut self, ticks: usize) {
        for _ in 0..ticks {
            self.tick();
        }
    }

    fn packet(&self, index: usize) -> RtpPacket<'_> {
        RtpPacket::parse(&self.sent[index]).unwrap()
    }
}

/// Send `digits` after 20 ticks of audio and 20 more after them.
fn send_digits(call: &mut Call, digits: &str) {
    call.run(20);
    call.a.queue_dtmf(digits).unwrap();
    call.run(digits.chars().count() * DIGIT_TICKS + 20);
}

#[test]
fn digits_queued_on_one_stream_are_reported_in_order_by_the_other() {
    let mut call = Call::new();
    send_digits(&mut call, "123#");
    assert_eq!(call.b.dtmf_received(), "123#");
    assert_eq!(call.a.dtmf_sent(), "123#");
    assert_eq!(call.a.dtmf_received(), "");
}

#[test]
fn all_sixteen_digits_are_reported() {
    let mut call = Call::new();
    send_digits(&mut call, "0123456789*#ABCD");
    assert_eq!(call.b.dtmf_received(), "0123456789*#ABCD");
}

#[test]
fn an_event_has_one_timestamp_a_marker_on_the_first_packet_and_an_end_packet_three_times() {
    let mut call = Call::new();
    send_digits(&mut call, "#");
    let audio_before = call.packet(19);
    let first_ts = audio_before.timestamp.wrapping_add(160);
    // Ten event packets: durations 160 to 1280, then the end packet twice more.
    let mut durations = Vec::new();
    for i in 0..10 {
        let p = call.packet(20 + i);
        assert_eq!(p.payload_type, EVENT_PT, "packet {i}");
        assert_eq!(p.ssrc, 0xaaaa_0001);
        assert_eq!(p.marker, i == 0, "marker of packet {i}");
        assert_eq!(p.timestamp, first_ts, "one timestamp for the event");
        assert_eq!(
            p.sequence,
            audio_before.sequence.wrapping_add(1 + i as u16),
            "sequence runs on from the audio"
        );
        let e = DtmfEvent::parse(p.payload).unwrap();
        assert_eq!(e.digit(), Some('#'));
        assert_eq!(e.end, i >= 7, "end bit of packet {i}");
        durations.push(e.duration);
    }
    assert_eq!(
        durations,
        [160, 320, 480, 640, 800, 960, 1120, 1280, 1280, 1280]
    );
    // Then 100 ms of audio, the audio clock having run on 160 per call all along.
    for i in 10..15 {
        let p = call.packet(20 + i);
        assert_eq!(p.payload_type, 0, "packet {i} is audio");
        assert!(!p.marker, "packet {i}");
        assert_eq!(
            p.timestamp,
            audio_before.timestamp.wrapping_add(160 * (i as u32 + 1))
        );
        assert_eq!(p.sequence, audio_before.sequence.wrapping_add(1 + i as u16));
    }
}

#[test]
fn the_next_digit_starts_100_ms_after_the_last_end_packet() {
    let mut call = Call::new();
    send_digits(&mut call, "12");
    let second = call.packet(20 + DIGIT_TICKS);
    assert_eq!(second.payload_type, EVENT_PT);
    assert!(second.marker);
    assert_eq!(
        second.timestamp,
        call.packet(20)
            .timestamp
            .wrapping_add(160 * DIGIT_TICKS as u32)
    );
}

#[test]
fn a_digit_is_reported_once_when_every_second_event_packet_is_lost() {
    let mut call = Call::new();
    let mut n = 0;
    call.drop = Box::new(move |p| {
        if p.payload_type != EVENT_PT {
            return false;
        }
        n += 1;
        n % 2 == 0
    });
    send_digits(&mut call, "45");
    assert_eq!(call.b.dtmf_received(), "45");
}

#[test]
fn a_digit_is_reported_once_when_every_end_packet_is_lost() {
    let mut call = Call::new();
    call.drop =
        Box::new(|p| p.payload_type == EVENT_PT && DtmfEvent::parse(p.payload).unwrap().end);
    send_digits(&mut call, "45");
    assert_eq!(call.b.dtmf_received(), "45");
}

#[test]
fn a_digit_is_reported_once_though_its_end_packet_arrives_three_times() {
    let mut call = Call::new();
    send_digits(&mut call, "7");
    assert_eq!(call.b.dtmf_received(), "7");
}

#[test]
fn the_same_digit_twice_is_reported_twice() {
    let mut call = Call::new();
    send_digits(&mut call, "11");
    assert_eq!(call.b.dtmf_received(), "11");
}

#[test]
fn a_late_end_packet_of_an_earlier_digit_does_not_report_it_again() {
    let mut b = AudioStream::new(config(0xbbbb_0002, Some(EVENT_PT)), Instant::now());
    let now = Instant::now();
    let event = |sequence: u16, timestamp: u32, code: u8, end: bool| {
        let payload = DtmfEvent {
            event: code,
            end,
            volume: 10,
            duration: 1280,
        }
        .write();
        write_rtp(
            &RtpHeader {
                marker: false,
                payload_type: EVENT_PT,
                sequence,
                timestamp,
                ssrc: 7,
            },
            &payload,
        )
    };
    b.handle_rtp(&event(1, 1000, 1, false), now).unwrap();
    b.handle_rtp(&event(2, 3400, 2, false), now).unwrap();
    b.handle_rtp(&event(3, 1000, 1, true), now).unwrap();
    assert_eq!(b.dtmf_received(), "12");
}

#[test]
fn audio_before_and_after_the_digits_decodes_as_sent() {
    let mut call = Call::new();
    send_digits(&mut call, "123#");
    assert_eq!(call.b.dtmf_received(), "123#");
    let expected = g711::decode_sample(Law::Mu, g711::encode_sample(Law::Mu, LEVEL));
    let sounding = |f: &[i16; FRAME_SAMPLES]| f.iter().all(|s| *s == expected);
    // Frames 3..20 are the audio before the digits (the jitter buffer starts at 3).
    assert!(call.played[3..20].iter().all(sounding));
    // The 20 ticks after the last gap, allowing the buffer's depth, play the audio again.
    let end = call.played.len();
    assert!(call.played[end - 17..].iter().all(sounding));
    assert_eq!(call.b.stats().late, 0);
}

#[test]
fn event_packets_are_not_counted_as_audio_loss() {
    let mut call = Call::new();
    send_digits(&mut call, "123#");
    assert_eq!(call.b.dtmf_received(), "123#");
    let b = call.b.stats();
    assert_eq!(b.lost, 0, "{b:?}");
    assert_eq!(b.received, call.a.stats().sent);
}

#[test]
fn event_packets_do_not_enter_the_jitter_buffer() {
    // Every packet during the event is an event packet: none of them may play as sound, and
    // the silence of the event slots lasts the event's length.
    let mut call = Call::new();
    send_digits(&mut call, "5");
    let silent = call.played[20..40]
        .iter()
        .filter(|f| f.iter().all(|s| *s == 0))
        .count();
    assert!(silent >= 10, "{silent}");
}

#[test]
fn without_an_agreed_event_payload_type_nothing_is_sent() {
    let mut call = Call::with(None, Some(EVENT_PT));
    call.run(5);
    assert_eq!(
        call.a.queue_dtmf("123"),
        Err(DtmfQueueError::NoEventPayloadType)
    );
    call.run(60);
    assert!(call.sent.iter().all(|p| p[1] & 0x7f == 0));
    assert_eq!(call.a.dtmf_sent(), "");
    assert_eq!(call.b.dtmf_received(), "");
}

#[test]
fn without_an_agreed_event_payload_type_event_packets_received_are_dropped() {
    let mut sender = Call::new();
    send_digits(&mut sender, "1");
    let mut b = AudioStream::new(config(0xbbbb_0002, None), Instant::now());
    let events: Vec<&Vec<u8>> = sender
        .sent
        .iter()
        .filter(|p| p[1] & 0x7f == EVENT_PT)
        .collect();
    assert_eq!(events.len(), 10);
    for p in &events {
        b.handle_rtp(p, Instant::now()).unwrap();
    }
    assert_eq!(b.stats().dropped, 10);
    assert_eq!(b.dtmf_received(), "");
}

#[test]
fn a_character_outside_the_digits_is_refused_and_nothing_is_queued() {
    let mut call = Call::new();
    assert_eq!(
        call.a.queue_dtmf("12x3"),
        Err(DtmfQueueError::BadDigit('x'))
    );
    assert_eq!(call.a.queue_dtmf("e"), Err(DtmfQueueError::BadDigit('e')));
    assert_eq!(call.a.queue_dtmf("a"), Err(DtmfQueueError::BadDigit('a')));
    call.run(60);
    assert_eq!(call.a.dtmf_sent(), "");
    assert!(call.sent.iter().all(|p| p[1] & 0x7f == 0));
}

/// A one-packet event of `code` (an end packet) from source `ssrc`, on the event payload type.
fn event_packet(ssrc: u32, sequence: u16, timestamp: u32, code: u8) -> Vec<u8> {
    let header = RtpHeader {
        marker: true,
        payload_type: EVENT_PT,
        sequence,
        timestamp,
        ssrc,
    };
    let block = DtmfEvent {
        event: code,
        end: true,
        volume: 10,
        duration: 160,
    };
    write_rtp(&header, &block.write())
}

#[test]
fn no_more_than_256_digits_are_kept_and_the_rest_are_dropped() {
    let mut b = AudioStream::new(config(0xbbbb_0002, Some(EVENT_PT)), Instant::now());
    let now = Instant::now();
    for i in 0..300u16 {
        let packet = event_packet(7, i, u32::from(i) * 1600, (i % 10) as u8);
        b.handle_rtp(&packet, now).unwrap();
    }
    assert_eq!(b.dtmf_received().len(), 256);
    // The first 256 events, in order: 0123456789 repeated.
    let expected: String = (0..256)
        .map(|i| char::from(b'0' + (i % 10) as u8))
        .collect();
    assert_eq!(b.dtmf_received(), expected);
    assert_eq!(b.stats().dropped, 44);
}

/// The report block `b` sends, with the clock moved on past the first report's time.
fn report_block_of(b: &mut AudioStream, now: Instant) -> wisesip_rtp::ReportBlock {
    let packets = wisesip_rtp::parse_rtcp(&b.poll_rtcp(now).expect("a report")).unwrap();
    match &packets[0] {
        wisesip_rtp::RtcpPacket::ReceiverReport { reports, .. }
        | wisesip_rtp::RtcpPacket::SenderReport { reports, .. } => reports[0],
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_receiver_report_shows_no_loss_for_a_digit_that_arrived() {
    let mut call = Call::new();
    send_digits(&mut call, "123#");
    assert_eq!(call.b.dtmf_received(), "123#");
    let block = report_block_of(&mut call.b, call.now + Duration::from_secs(10));
    assert_eq!(block.cumulative_lost, 0, "{block:?}");
    assert_eq!(block.fraction_lost, 0, "{block:?}");
    let last = call.packet(call.sent.len() - 1).sequence;
    assert_eq!(block.highest_sequence & 0xffff, u32::from(last));
}

#[test]
fn a_lost_event_packet_shows_in_the_report_as_loss() {
    let mut call = Call::new();
    // Lose the third packet of the first event (packet 22 of the stream).
    let mut index = 0;
    call.drop = Box::new(move |_| {
        index += 1;
        index == 23
    });
    send_digits(&mut call, "1");
    let block = report_block_of(&mut call.b, call.now + Duration::from_secs(10));
    assert_eq!(block.cumulative_lost, 1, "{block:?}");
    assert_eq!(call.b.stats().lost, 1);
}
#[test]
fn a_pause_in_the_middle_of_a_digit_ends_the_event_at_once() {
    let mut call = Call::new();
    call.run(20);
    call.a.queue_dtmf("5").unwrap();
    call.run(4);
    let event_ts = call.packet(20).timestamp;
    call.a.pause(call.now);
    call.now += Duration::from_secs(2);
    call.a.resume(call.now);
    let before = call.sent.len();
    call.run(20);
    for (i, p) in call.sent[before..].iter().enumerate() {
        let p = RtpPacket::parse(p).unwrap();
        assert_eq!(p.payload_type, 0, "packet {i} after the resume is audio");
        assert_eq!(p.marker, i == 0, "marker of packet {i} after the resume");
        assert_ne!(p.timestamp, event_ts);
    }
    assert_eq!(call.a.dtmf_sent(), "5");
}

#[test]
fn digits_not_started_before_a_pause_go_out_after_the_resume() {
    let mut call = Call::new();
    call.run(20);
    call.a.queue_dtmf("56").unwrap();
    call.run(4);
    call.a.pause(call.now);
    call.now += Duration::from_secs(2);
    call.a.resume(call.now);
    let before = call.sent.len();
    call.run(2 * DIGIT_TICKS);
    let after: Vec<_> = call.sent[before..]
        .iter()
        .map(|p| RtpPacket::parse(p).unwrap())
        .collect();
    assert!(after[0].marker, "the first packet after the resume");
    let events: Vec<_> = after
        .iter()
        .filter(|p| p.payload_type == EVENT_PT)
        .collect();
    assert_eq!(events.len(), 10, "all of the digit 6 and nothing of the 5");
    assert!(events.iter().all(|p| p.timestamp == events[0].timestamp));
    assert!(
        events
            .iter()
            .all(|p| DtmfEvent::parse(p.payload).unwrap().digit() == Some('6'))
    );
    assert_eq!(call.a.dtmf_sent(), "56");
}

#[test]
fn the_marker_after_a_resume_goes_on_the_first_packet_though_it_is_an_event() {
    let mut call = Call::new();
    call.run(20);
    call.a.pause(call.now);
    call.now += Duration::from_secs(1);
    call.a.queue_dtmf("7").unwrap();
    call.a.resume(call.now);
    let before = call.sent.len();
    call.run(DIGIT_TICKS + 5);
    let after: Vec<_> = call.sent[before..]
        .iter()
        .map(|p| RtpPacket::parse(p).unwrap())
        .collect();
    assert_eq!(after[0].payload_type, EVENT_PT);
    let marked = after.iter().filter(|p| p.marker).count();
    assert_eq!(marked, 1, "only the first packet of the event is marked");
}
