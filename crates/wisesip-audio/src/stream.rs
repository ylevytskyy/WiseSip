//! One G.711 audio stream of a call, both directions: frames of PCM in, RTP packets out; RTP
//! packets in, frames of PCM out through a jitter buffer; and the RTCP reports about both.
//!
//! Sans-IO: the caller owns the sockets and the 20 ms tick.

use crate::g711::{self, Law};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use wisesip_rtp::dtmf::{self, DtmfEvent};
use wisesip_rtp::{
    JitterBuffer, Playout, PushOutcome, ReceiveStats, ReportBlock, RtcpError, RtcpPacket, RtpError,
    RtpHeader, RtpPacket, parse_rtcp, write_rtcp, write_rtp,
};

/// G.711 runs at 8 kHz.
const CLOCK_RATE: u32 = 8000;
/// One packet carries 20 ms.
const FRAME: Duration = Duration::from_millis(20);
/// Samples in one 20 ms frame at 8 kHz.
pub const FRAME_SAMPLES: usize = 160;
/// How long the first packet waits before it plays (the MVP's fixed jitter buffer depth).
const JITTER_DEPTH: Duration = Duration::from_millis(60);
/// How many packets in a row from another source, on the agreed payload type, make the stream
/// follow that source.
const SWITCH_AFTER: u32 = 5;
/// A digit is sent as events of 160 ms: eight packets of 20 ms.
const EVENT_PACKETS: u8 = 8;
/// The end packet goes out three times (RFC 4733 section 2.5.1.4), each in its own 20 ms slot.
const END_PACKETS: u8 = 3;
/// Audio runs for 100 ms between one digit and the next.
const DIGIT_GAP_SLOTS: u8 = 5;
/// Volume of events sent, in -dBm0 (RFC 4733 section 2.3.4): 10 dBm0 below full scale.
const EVENT_VOLUME: u8 = 10;
/// How many recent event timestamps the reader remembers, to report each event once.
const EVENTS_REMEMBERED: usize = 8;
/// How many received digits are kept; later events are dropped.
const MAX_RECEIVED_DIGITS: usize = 256;
/// How often a report is sent (RFC 3550's minimum interval, without its randomisation).
const RTCP_INTERVAL: Duration = Duration::from_secs(5);
/// After a resume, reports follow the first one at these delays from it: the far end may only
/// learn our RTCP address a moment after it answered.
const RESUME_BURST: [Duration; 3] = [
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_secs(1),
];

#[derive(Debug, Clone)]
pub struct AudioStreamConfig {
    pub law: Law,
    /// The payload type number agreed in the offer/answer for `law`.
    pub payload_type: u8,
    /// The payload type agreed for `telephone-event` (RFC 4733), if the far end accepted it.
    /// Without one no digit is sent, and event packets received are dropped.
    pub event_payload_type: Option<u8>,
    /// Our synchronisation source identifier; random per stream.
    pub ssrc: u32,
    /// Where our sequence numbers and timestamps start; random per stream.
    pub first_sequence: u16,
    pub first_timestamp: u32,
    /// Our canonical name for RTCP, for example `user@host`.
    pub cname: String,
}

/// Counters of one stream, for the end-of-call summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StreamStats {
    /// RTP packets sent.
    pub sent: u64,
    /// RTP packets received from the peer's source and accepted.
    pub received: u64,
    /// Packets the peer sent that never arrived (negative when duplicates arrived).
    pub lost: i64,
    /// Packets that arrived after their place had been played.
    pub late: u64,
    /// Packets refused: another payload type, or another source than the one followed.
    pub dropped: u64,
    pub rtcp_sent: u64,
    pub rtcp_received: u64,
}

/// The digit being sent: its event code, the timestamp of its first packet, and how many
/// packets of it have gone out.
#[derive(Debug, Clone, Copy)]
struct SendingEvent {
    code: u8,
    timestamp: u32,
    packets: u8,
}

#[derive(Debug)]
pub struct AudioStream {
    cfg: AudioStreamConfig,
    created: Instant,
    sequence: u16,
    timestamp: u32,
    sent: u32,
    sent_octets: u32,
    /// When the pause we are in began.
    paused_since: Option<Instant>,
    /// The next packet sent starts a talk spurt: it carries the marker bit.
    talk_spurt_start: bool,
    /// The source we are receiving: the first one heard on the agreed payload type, until another
    /// one is heard `SWITCH_AFTER` times in a row.
    remote_ssrc: Option<u32>,
    /// The next packet is from the far end, whatever its source.
    follow_next: bool,
    /// Another source on the agreed payload type, and how many packets in a row it has sent.
    candidate: Option<(u32, u32)>,
    receive: ReceiveStats,
    /// Packets received and lost from the sources followed before the present one.
    received_before: u64,
    lost_before: i64,
    jitter: JitterBuffer,
    late: u64,
    dropped: u64,
    /// Reports still to follow the one a resume made due, each at its time.
    resume_burst: VecDeque<Instant>,
    next_report: Instant,
    rtcp_sent: u64,
    rtcp_received: u64,
    /// The peer's latest report about our stream.
    peer_report: Option<ReportBlock>,
    /// Digits waiting to be sent, as event codes.
    dtmf_queue: VecDeque<u8>,
    /// The digit going out, if any.
    sending_event: Option<SendingEvent>,
    /// Slots of audio still to go before the next digit may start.
    gap_slots: u8,
    dtmf_sent: String,
    dtmf_received: String,
    /// Timestamps of the latest events heard from the followed source.
    heard_events: VecDeque<u32>,
    /// Event packets heard before any audio: no sequence run to take them from.
    standalone_events: u64,
}

/// Why digits were not queued.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DtmfQueueError {
    #[error("{0:?} is not a digit of 0-9 * # A-D")]
    BadDigit(char),
    #[error("no telephone-event payload type was agreed")]
    NoEventPayloadType,
}

impl AudioStream {
    pub fn new(cfg: AudioStreamConfig, now: Instant) -> Self {
        AudioStream {
            sequence: cfg.first_sequence,
            timestamp: cfg.first_timestamp,
            cfg,
            created: now,
            sent: 0,
            sent_octets: 0,
            paused_since: None,
            talk_spurt_start: false,
            remote_ssrc: None,
            follow_next: false,
            candidate: None,
            receive: ReceiveStats::new(CLOCK_RATE),
            received_before: 0,
            lost_before: 0,
            jitter: JitterBuffer::new(JITTER_DEPTH, FRAME, CLOCK_RATE),
            late: 0,
            dropped: 0,
            // The first report waits half the interval (RFC 3550 section 6.2).
            next_report: now + RTCP_INTERVAL / 2,
            resume_burst: VecDeque::new(),
            rtcp_sent: 0,
            rtcp_received: 0,
            peer_report: None,
            dtmf_queue: VecDeque::new(),
            sending_event: None,
            gap_slots: 0,
            dtmf_sent: String::new(),
            dtmf_received: String::new(),
            heard_events: VecDeque::new(),
            standalone_events: 0,
        }
    }

    /// Encode one 20 ms frame into the next RTP packet. While a digit goes out, the packet is
    /// the next event packet instead and the frame is not sent; the audio clock runs on all
    /// the same, so the audio after the digit is on time.
    pub fn send_frame(&mut self, pcm: &[i16; FRAME_SAMPLES]) -> Vec<u8> {
        if self.sending_event.is_none() && self.gap_slots == 0 {
            self.start_next_digit();
        }
        // The first packet after a pause starts a talk spurt, whichever kind it is.
        let spurt_start = std::mem::take(&mut self.talk_spurt_start);
        let (payload_type, marker, timestamp, payload) = match self.sending_event {
            Some(event) => {
                let (payload_type, first, timestamp, payload) = self.next_event_packet(event);
                (payload_type, first || spurt_start, timestamp, payload)
            }
            None => {
                self.gap_slots = self.gap_slots.saturating_sub(1);
                let payload: Vec<u8> = pcm
                    .iter()
                    .map(|s| g711::encode_sample(self.cfg.law, *s))
                    .collect();
                // The start of a talk spurt: the first packet, and the first after a pause.
                let marker = self.sent == 0 || spurt_start;
                (self.cfg.payload_type, marker, self.timestamp, payload)
            }
        };
        let header = RtpHeader {
            marker,
            payload_type,
            sequence: self.sequence,
            timestamp,
            ssrc: self.cfg.ssrc,
        };
        self.sequence = self.sequence.wrapping_add(1);
        self.timestamp = self.timestamp.wrapping_add(FRAME_SAMPLES as u32);
        self.sent = self.sent.wrapping_add(1);
        self.sent_octets = self.sent_octets.wrapping_add(payload.len() as u32);
        write_rtp(&header, &payload)
    }

    /// Begin the next queued digit at the timestamp of the packet about to go out.
    fn start_next_digit(&mut self) {
        let Some(code) = self.dtmf_queue.pop_front() else {
            return;
        };
        self.sending_event = Some(SendingEvent {
            code,
            timestamp: self.timestamp,
            packets: 0,
        });
        self.dtmf_sent.extend(dtmf::code_digit(code));
    }

    /// The packet of `event` to send now: payload type, marker, timestamp and payload. Packets
    /// 1 to 7 carry the duration so far, the eighth is the end packet and goes out three times.
    fn next_event_packet(&mut self, mut event: SendingEvent) -> (u8, bool, u32, Vec<u8>) {
        let sent = event.packets;
        event.packets += 1;
        let block = DtmfEvent {
            event: event.code,
            end: sent >= EVENT_PACKETS - 1,
            volume: EVENT_VOLUME,
            duration: u16::from(sent.min(EVENT_PACKETS - 1) + 1) * FRAME_SAMPLES as u16,
        };
        if event.packets == EVENT_PACKETS - 1 + END_PACKETS {
            self.sending_event = None;
            self.gap_slots = DIGIT_GAP_SLOTS;
        } else {
            self.sending_event = Some(event);
        }
        // `queue_dtmf` refuses digits without an event payload type: this is only reached with one.
        let payload_type = self.cfg.event_payload_type.unwrap_or(self.cfg.payload_type);
        (
            payload_type,
            sent == 0,
            event.timestamp,
            block.write().to_vec(),
        )
    }

    /// Queue digits (`0-9 * # A-D`) to send, one after the other. Nothing is queued when one
    /// character is not a digit, or when no event payload type was agreed.
    pub fn queue_dtmf(&mut self, digits: &str) -> Result<(), DtmfQueueError> {
        let codes = digits
            .chars()
            .map(|d| dtmf::digit_code(d).ok_or(DtmfQueueError::BadDigit(d)))
            .collect::<Result<Vec<u8>, _>>()?;
        if self.cfg.event_payload_type.is_none() {
            return Err(DtmfQueueError::NoEventPayloadType);
        }
        self.dtmf_queue.extend(codes);
        Ok(())
    }

    /// The digits sent so far, in order: a digit is added when its first packet goes out.
    pub fn dtmf_sent(&self) -> &str {
        &self.dtmf_sent
    }

    /// The digits received so far, in order, each once per event, on its first packet.
    pub fn dtmf_received(&self) -> &str {
        &self.dtmf_received
    }

    /// The caller stops sending frames (a hold began). Time passes without packets until
    /// `resume`.
    pub fn pause(&mut self, now: Instant) {
        // A second pause keeps the first one's start.
        self.paused_since.get_or_insert(now);
        // A digit in progress ends here: its rest would go out seconds late under an old
        // timestamp. Digits still queued wait for the resume.
        if self.sending_event.take().is_some() {
            self.gap_slots = DIGIT_GAP_SLOTS;
        }
    }

    /// The caller sends frames again. The first packet after this one has the marker bit, and
    /// its timestamp has moved on by the length of the pause, so it keeps the stream's clock.
    pub fn resume(&mut self, now: Instant) {
        let Some(since) = self.paused_since.take() else {
            return;
        };
        let paused = now.saturating_duration_since(since);
        let samples = paused.as_nanos() * u128::from(CLOCK_RATE) / 1_000_000_000;
        // The timestamp is 32 bits and wraps.
        self.timestamp = self.timestamp.wrapping_add(samples as u32);
        self.talk_spurt_start = true;
        // A report goes out at once: a relay that forgot where to send our RTCP learns it from
        // this one. The interval runs from it.
        self.next_report = now;
        self.resume_burst = RESUME_BURST.iter().map(|d| now + *d).collect();
    }

    /// The next audio packet is from the far end even if its source is another, as it is encrypted
    /// under keys that have just been agreed: the stream goes on with that source at once.
    pub fn follow_next_source(&mut self) {
        self.follow_next = true;
    }

    /// Take a datagram from the RTP socket. A well-formed packet that is not ours to play (the
    /// wrong payload type, or a second source) is counted as dropped, not an error.
    pub fn handle_rtp(&mut self, packet: &[u8], now: Instant) -> Result<(), RtpError> {
        let packet = RtpPacket::parse(packet)?;
        if packet.payload_type != self.cfg.payload_type
            && self.cfg.event_payload_type == Some(packet.payload_type)
        {
            self.handle_event(&packet);
            return Ok(());
        }
        if packet.payload_type != self.cfg.payload_type {
            self.dropped += 1;
            return Ok(());
        }
        let follow = std::mem::take(&mut self.follow_next);
        match self.remote_ssrc {
            Some(ssrc) if ssrc != packet.ssrc => {
                let heard = match self.candidate {
                    Some((candidate, heard)) if candidate == packet.ssrc => heard + 1,
                    _ => 1,
                };
                if heard < SWITCH_AFTER && !follow {
                    self.candidate = Some((packet.ssrc, heard));
                    self.dropped += 1;
                    return Ok(());
                }
                // A relay changed its source: start over with this one, this packet first.
                self.received_before += self.receive.received();
                self.lost_before += self.receive.lost();
                self.heard_events.clear();
                self.receive = ReceiveStats::new(CLOCK_RATE);
                self.jitter.reset();
            }
            _ => {}
        }
        self.candidate = None;
        self.remote_ssrc = Some(packet.ssrc);
        self.receive
            .on_packet(packet.sequence, packet.timestamp, now);
        let outcome = self.jitter.push_marked(
            packet.sequence,
            packet.timestamp,
            packet.marker,
            packet.payload.to_vec(),
            now,
        );
        if outcome == PushOutcome::Late {
            self.late += 1;
        }
        Ok(())
    }

    /// An event packet: its digit is reported on the first packet heard of its event. It is
    /// kept out of the jitter buffer. From a source other than the followed one it is dropped.
    fn handle_event(&mut self, packet: &RtpPacket<'_>) {
        if self.remote_ssrc.is_some_and(|ssrc| ssrc != packet.ssrc) {
            self.dropped += 1;
            return;
        }
        let Ok(block) = DtmfEvent::parse(packet.payload) else {
            self.dropped += 1;
            return;
        };
        if !self.heard_events.contains(&packet.timestamp)
            && self.dtmf_received.len() >= MAX_RECEIVED_DIGITS
        {
            self.dropped += 1;
            return;
        }
        if self.remote_ssrc.is_some() {
            // Event packets share the source's sequence space: the loss count sees them.
            self.receive.on_untimed_packet(packet.sequence);
        } else {
            self.standalone_events += 1;
        }
        if self.heard_events.contains(&packet.timestamp) {
            return;
        }
        if self.heard_events.len() == EVENTS_REMEMBERED {
            self.heard_events.pop_front();
        }
        self.heard_events.push_back(packet.timestamp);
        self.dtmf_received.extend(block.digit());
    }

    /// One playout tick: the next 20 ms to play. Silence when the frame is missing or playout
    /// has not started; a short payload is padded with silence.
    pub fn pull_frame(&mut self, now: Instant) -> [i16; FRAME_SAMPLES] {
        let mut frame = [0i16; FRAME_SAMPLES];
        if let Playout::Frame(payload) = self.jitter.pop(now) {
            for (sample, code) in frame.iter_mut().zip(&payload) {
                *sample = g711::decode_sample(self.cfg.law, *code);
            }
        }
        frame
    }

    /// When the sound that [`pull_frame`](Self::pull_frame) gave last arrived: it has waited in
    /// the jitter buffer since. `None` before the first.
    pub fn frame_arrival(&self) -> Option<Instant> {
        self.jitter.played_arrival()
    }

    /// Take a datagram from the RTCP socket.
    pub fn handle_rtcp(&mut self, packet: &[u8], now: Instant) -> Result<(), RtcpError> {
        let packets = parse_rtcp(packet)?;
        self.rtcp_received += 1;
        for packet in &packets {
            let reports = match packet {
                RtcpPacket::SenderReport {
                    ssrc, ntp, reports, ..
                } => {
                    if self.remote_ssrc.is_none_or(|remote| remote == *ssrc) {
                        self.receive.on_sender_report(*ntp, now);
                    }
                    reports
                }
                RtcpPacket::ReceiverReport { reports, .. } => reports,
                _ => continue,
            };
            if let Some(ours) = reports.iter().find(|r| r.ssrc == self.cfg.ssrc) {
                self.peer_report = Some(*ours);
            }
        }
        Ok(())
    }

    /// When the report after one sent at `now` is due: the next of the burst a resume began that
    /// is still ahead, else a full interval on. A late poll skips the burst times already past.
    fn schedule_after(&mut self, now: Instant) -> Instant {
        self.resume_burst.retain(|at| *at > now);
        self.resume_burst.pop_front().unwrap_or(now + RTCP_INTERVAL)
    }

    /// The report to send, when one is due: a sender report if we have sent audio, else a
    /// receiver report, with a block about the peer's stream once we hear it, and our CNAME.
    pub fn poll_rtcp(&mut self, now: Instant) -> Option<Vec<u8>> {
        if now < self.next_report {
            return None;
        }
        self.next_report = self.schedule_after(now);
        let reports: Vec<ReportBlock> = self
            .remote_ssrc
            .map(|ssrc| self.receive.report_block(ssrc, now))
            .into_iter()
            .collect();
        let report = if self.sent > 0 {
            RtcpPacket::SenderReport {
                ssrc: self.cfg.ssrc,
                ntp: self.ntp(now),
                // The timestamp of the next packet is the stream's "now".
                rtp_timestamp: self.timestamp,
                packets: self.sent,
                octets: self.sent_octets,
                reports,
            }
        } else {
            RtcpPacket::ReceiverReport {
                ssrc: self.cfg.ssrc,
                reports,
            }
        };
        let sdes = RtcpPacket::Sdes {
            ssrc: self.cfg.ssrc,
            cname: self.cfg.cname.clone(),
        };
        self.rtcp_sent += 1;
        Some(write_rtcp(&[report, sdes]))
    }

    /// The peer's latest report about the stream we send, if it has sent one.
    pub fn peer_report(&self) -> Option<ReportBlock> {
        self.peer_report
    }

    pub fn stats(&self) -> StreamStats {
        StreamStats {
            sent: u64::from(self.sent),
            received: self.received_before + self.receive.received() + self.standalone_events,
            lost: self.lost_before + self.receive.lost(),
            late: self.late,
            dropped: self.dropped,
            rtcp_sent: self.rtcp_sent,
            rtcp_received: self.rtcp_received,
        }
    }

    /// A timestamp in NTP's 32.32 format. It counts from the creation of the stream, not from
    /// 1900: nothing here has a wall clock, and peers only echo it back for round-trip time.
    fn ntp(&self, now: Instant) -> u64 {
        let elapsed = now.saturating_duration_since(self.created);
        let fraction = (u64::from(elapsed.subsec_nanos()) << 32) / 1_000_000_000;
        (elapsed.as_secs() << 32) | fraction
    }
}
