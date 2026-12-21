//! One H.264 video stream of a call, both directions: camera pictures in, RTP packets out; RTP
//! packets in, decoded pictures read for their counter; and the RTCP reports about both.
//!
//! Sans-IO: the caller owns the sockets and the clock. Time is the `Instant` it passes in.

use crate::camera::read_counter;
use crate::loss::LossSimulator;
use std::collections::VecDeque;
use std::fmt;
use std::io::Write;
use std::time::{Duration, Instant};
use wisesip_h264::{Decoder, EncodeError, Encoder, EncoderConfig, Frame};
use wisesip_rtp::h264::{H264PayloadError, packetize};
use wisesip_rtp::video_assembly::{Assembled, Picture, VideoAssembly};
use wisesip_rtp::{
    ReceiveStats, ReportBlock, RtcpError, RtcpPacket, RtpError, RtpHeader, RtpPacket, parse_rtcp,
    write_rtcp, write_rtp,
};

/// H.264 runs at 90 kHz on RTP.
const CLOCK_RATE: u32 = 90_000;
/// The camera's picture size, which is also the largest picture the decoder accepts.
const WIDTH: u32 = 640;
const HEIGHT: u32 = 480;
/// How often a report is sent (RFC 3550's minimum interval, without its randomisation).
const RTCP_INTERVAL: Duration = Duration::from_secs(5);
/// After a resume, reports follow the first one at these delays from it: the far end may only
/// learn our RTCP address a moment after it answered.
const RESUME_BURST: [Duration; 3] = [
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_secs(1),
];
/// The NAL unit type of a slice of an IDR picture.
const NAL_IDR: u8 = 5;
/// The least time between two picture loss indications.
const PLI_INTERVAL: Duration = Duration::from_millis(500);
/// For this long after a resume the far end's relay may not be ready to pass an indication on, so
/// an unanswered one is repeated at `PLI_INTERVAL_AFTER_RESUME`.
const RESUME_WINDOW: Duration = Duration::from_secs(1);
/// For this long after a resume a missing picture is not held against the stream: the relay may
/// not pass pictures yet.
const SETTLE_AFTER_RESUME: Duration = Duration::from_secs(1);
const PLI_INTERVAL_AFTER_RESUME: Duration = Duration::from_millis(100);
/// The least time between two requests for a keyframe that are acted on.
const KEYFRAME_REQUEST_INTERVAL: Duration = Duration::from_millis(250);
/// How many packets in a row from another source, on the agreed payload type, make the stream
/// follow that source.
const SWITCH_AFTER: u32 = 5;
/// How many delivered pictures are kept for `take_decoded` if nobody takes them.
const DECODED_KEPT: usize = 1_024;

/// The call settings of a video stream and its loss simulation.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoStreamConfig {
    /// The payload type number agreed in the offer/answer for H.264.
    pub payload_type: u8,
    /// Our synchronisation source identifier; random per stream.
    pub ssrc: u32,
    /// Where our sequence numbers and timestamps start; random per stream.
    pub first_sequence: u16,
    pub first_timestamp: u32,
    /// Our canonical name for RTCP, for example `user@host`.
    pub cname: String,
    /// Pictures per second; one picture advances the RTP timestamp by `90000 / fps`.
    pub fps: u32,
    pub bitrate_bps: u32,
    /// Largest keyframe in bytes; 0: no cap.
    pub max_keyframe_bytes: u32,
    /// A keyframe every this many pictures; 0: only the first and on request.
    pub keyframe_interval: u32,
    /// Largest RTP payload in bytes.
    pub max_payload: usize,
    /// Loss simulation at the receiver: the share of incoming packets dropped, in percent.
    pub loss_percent: f64,
    /// Seed of the generator that picks the dropped packets.
    pub loss_seed: u64,
    /// The window of received stream time, in seconds on the incoming RTP timestamps, in which
    /// packets may be dropped.
    pub loss_from_secs: f64,
    pub loss_until_secs: f64,
}

impl VideoStreamConfig {
    /// The call settings: 15 fps, 900,000 bit/s, keyframes capped at 24,000 bytes and every 150
    /// pictures, payloads of at most 1,200 bytes, no loss. Sequence and timestamp start at 0.
    pub fn new(payload_type: u8, ssrc: u32, cname: impl Into<String>) -> Self {
        VideoStreamConfig {
            payload_type,
            ssrc,
            first_sequence: 0,
            first_timestamp: 0,
            cname: cname.into(),
            fps: 15,
            bitrate_bps: 900_000,
            max_keyframe_bytes: 24_000,
            keyframe_interval: 150,
            max_payload: 1_200,
            loss_percent: 0.0,
            loss_seed: 0,
            loss_from_secs: 0.0,
            loss_until_secs: 0.0,
        }
    }
}

/// Counters of one stream, one behind each `video_*` field of the end-of-call report (the field
/// name is the one here with `video_` in front), plus the counters the tests and diagnosis need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VideoStats {
    /// RTP packets sent.
    pub rtp_sent: u64,
    /// RTP packets received from the peer's source, after the loss simulation.
    pub rtp_received: u64,
    /// RTP payload bytes sent.
    pub bytes_sent: u64,
    pub frames_encoded: u64,
    pub keyframes_sent: u64,
    /// Pictures the decoder delivered, counted at the receiver.
    pub frames_decoded: u64,
    /// The first and the latest counter read from a decoded picture.
    pub counter_first: Option<u32>,
    pub counter_last: Option<u32>,
    /// Counters between the first and the latest read that were never read.
    pub counter_missing: u64,
    /// The same without the counters that were due in the first second after a resume, when a
    /// relay may not pass pictures yet; at most the pictures of that second are left out per gap. A
    /// missing counter is taken to have been due one picture interval before the one after it.
    pub counter_missing_settled: u64,
    pub pli_sent: u64,
    /// Picture loss indications sent after the first simulated drop.
    pub pli_after_drop: u64,
    pub pli_received: u64,
    pub fir_received: u64,
    pub loss_dropped: u64,
    /// Packets that arrived inside the loss window, dropped ones included.
    pub loss_window: u64,
    /// Milliseconds on the sender's clock from the last dropped packet to the first picture
    /// decoded after it; `None` if nothing decoded afterwards.
    pub recovery_ms: Option<u64>,
    /// NAL units or pictures the decoder refused.
    pub decode_errors: u64,
    /// Pictures the assembly reported lost.
    pub pictures_lost: u64,
    /// Well-formed RTP packets refused: another payload type, or another source than the one
    /// followed (a source that persists is followed instead after five packets in a row).
    pub rtp_dropped: u64,
    pub rtcp_sent: u64,
    pub rtcp_received: u64,
}

/// A picture the decoder delivered: its RTP timestamp and the counter read from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodedPicture {
    pub timestamp: u32,
    pub counter: Option<u32>,
}

/// Why a picture could not be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoError {
    Encode(EncodeError),
    Payload(H264PayloadError),
}

impl fmt::Display for VideoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VideoError::Encode(e) => write!(f, "encoder: {e}"),
            VideoError::Payload(e) => write!(f, "packetizer: {e}"),
        }
    }
}

impl std::error::Error for VideoError {}

impl From<EncodeError> for VideoError {
    fn from(e: EncodeError) -> Self {
        VideoError::Encode(e)
    }
}

impl From<H264PayloadError> for VideoError {
    fn from(e: H264PayloadError) -> Self {
        VideoError::Payload(e)
    }
}

/// What `VideoStream::on_picture` takes: a callable that sees each decoded picture.
pub type PictureTap = Box<dyn FnMut(&Frame) + Send>;

pub struct VideoStream {
    cfg: VideoStreamConfig,
    created: Instant,
    encoder: Encoder,
    decoder: Decoder,
    assembly: VideoAssembly,
    sequence: u16,
    timestamp: u32,
    timestamp_step: u32,
    sent_octets: u32,
    /// The source we are receiving: the first one heard on the agreed payload type, until another
    /// one is heard five times in a row.
    remote_ssrc: Option<u32>,
    /// Another source heard on the agreed payload type, and how many packets of it in a row.
    candidate: Option<(u32, u32)>,
    receive: ReceiveStats,
    /// Reports still to follow the one a resume made due, each at its time.
    resume_burst: VecDeque<Instant>,
    /// The end of the window after a resume in which indications are repeated faster.
    fast_pli_until: Option<Instant>,
    next_report: Instant,
    /// The peer's latest report about our stream.
    peer_report: Option<ReportBlock>,
    stats: VideoStats,
    loss: LossSimulator,
    /// The RTP timestamp of the latest packet the simulator dropped.
    last_dropped: Option<u32>,
    /// A picture was lost or failed to decode: nothing is decoded until an IDR picture arrives,
    /// and a picture loss indication is sent every 500 ms meanwhile.
    awaiting_idr: bool,
    last_pli: Option<Instant>,
    /// The sender and sequence number of the latest full intra request acted on.
    last_fir: Option<(u32, u8)>,
    /// When the latest keyframe request that was acted on arrived.
    last_keyframe_request: Option<Instant>,
    /// `pause` was called and `resume` has not been since.
    paused: bool,
    /// The end of the time after the latest resume in which a missing counter is not settled.
    unsettled_until: Option<Instant>,
    decoded: VecDeque<DecodedPicture>,
    /// Where the pictures received are written as Annex B, if anywhere (a capture for tests).
    dump: Option<Box<dyn Write + Send>>,
    /// Called with every picture the decoder delivers, if set.
    on_picture: Option<PictureTap>,
}

impl VideoStream {
    pub fn new(cfg: VideoStreamConfig, now: Instant) -> Result<Self, EncodeError> {
        let encoder = Encoder::new(EncoderConfig {
            width: WIDTH,
            height: HEIGHT,
            fps: cfg.fps,
            bitrate_bps: cfg.bitrate_bps,
            fixed_qp: None,
            keyframe_interval: cfg.keyframe_interval,
            max_keyframe_bytes: cfg.max_keyframe_bytes,
        })?;
        let loss = LossSimulator::new(
            cfg.loss_percent,
            cfg.loss_seed,
            cfg.loss_from_secs,
            cfg.loss_until_secs,
        );
        Ok(VideoStream {
            sequence: cfg.first_sequence,
            timestamp: cfg.first_timestamp,
            timestamp_step: CLOCK_RATE / cfg.fps,
            cfg,
            created: now,
            encoder,
            // A call cannot wait out a picture buffer for a peer that sends Baseline without a VUI.
            decoder: Decoder::with_max_picture_size(WIDTH, HEIGHT).releasing_baseline_at_once(),
            assembly: VideoAssembly::new(),
            sent_octets: 0,
            remote_ssrc: None,
            candidate: None,
            receive: ReceiveStats::new(CLOCK_RATE),
            // The first report waits half the interval (RFC 3550 section 6.2).
            next_report: now + RTCP_INTERVAL / 2,
            resume_burst: VecDeque::new(),
            fast_pli_until: None,
            peer_report: None,
            stats: VideoStats::default(),
            loss,
            last_dropped: None,
            awaiting_idr: false,
            last_pli: None,
            last_fir: None,
            last_keyframe_request: None,
            paused: false,
            unsettled_until: None,
            decoded: VecDeque::new(),
            dump: None,
            on_picture: None,
        })
    }

    pub fn config(&self) -> &VideoStreamConfig {
        &self.cfg
    }

    /// The call is put on hold: the caller sends no pictures until `resume`. The stream notes
    /// the pause so that `resume` knows the far end's picture is out of date.
    pub fn pause(&mut self, _now: Instant) {
        self.paused = true;
    }

    /// The hold ended: the next picture sent is an IDR picture, whatever the keyframe interval.
    /// It does not count as a request from the far end, so the 250 ms limit on those does not
    /// apply to it. A `resume` that follows no `pause` changes nothing.
    ///
    /// The next `poll_rtcp` also returns a report, so a relay that forgot where to send our RTCP
    /// learns it from that one; the regular interval restarts from it.
    pub fn resume(&mut self, now: Instant) {
        if std::mem::take(&mut self.paused) {
            self.encoder.request_keyframe();
            self.next_report = now;
            self.fast_pli_until = Some(now + RESUME_WINDOW);
            self.unsettled_until = Some(now + SETTLE_AFTER_RESUME);
            self.resume_burst = RESUME_BURST.iter().map(|d| now + *d).collect();
        }
    }

    /// Encode one camera picture into the RTP packets that carry it, in order. They share one
    /// timestamp; the last has the marker bit.
    pub fn send_frame(&mut self, frame: &Frame) -> Result<Vec<Vec<u8>>, VideoError> {
        let encoded = self.encoder.encode(frame)?;
        let payloads = packetize(&encoded.nals, self.cfg.max_payload)?;
        self.stats.frames_encoded += 1;
        self.stats.keyframes_sent += u64::from(encoded.keyframe);
        let last = payloads.len().saturating_sub(1);
        let packets = payloads
            .iter()
            .enumerate()
            .map(|(i, payload)| {
                let header = RtpHeader {
                    marker: i == last,
                    payload_type: self.cfg.payload_type,
                    sequence: self.sequence,
                    timestamp: self.timestamp,
                    ssrc: self.cfg.ssrc,
                };
                self.sequence = self.sequence.wrapping_add(1);
                self.sent_octets = self.sent_octets.wrapping_add(payload.len() as u32);
                self.stats.bytes_sent += payload.len() as u64;
                self.stats.rtp_sent += 1;
                write_rtp(&header, payload)
            })
            .collect();
        self.timestamp = self.timestamp.wrapping_add(self.timestamp_step);
        Ok(packets)
    }

    /// Take a datagram from the RTP socket. A well-formed packet that is not ours to decode (the
    /// wrong payload type, or a second source) is counted as dropped, not an error. A second
    /// source heard [`SWITCH_AFTER`] times in a row, with no packet of the first between, replaces
    /// the first (a relay changed its source): the packets before the fifth stay dropped, and the
    /// fifth is the first of the new source.
    pub fn handle_rtp(&mut self, packet: &[u8], now: Instant) -> Result<(), RtpError> {
        let packet = RtpPacket::parse(packet)?;
        if packet.payload_type != self.cfg.payload_type {
            self.stats.rtp_dropped += 1;
            return Ok(());
        }
        match self.remote_ssrc {
            Some(ssrc) if ssrc != packet.ssrc => {
                let heard = match self.candidate {
                    Some((candidate, heard)) if candidate == packet.ssrc => heard + 1,
                    _ => 1,
                };
                if heard < SWITCH_AFTER {
                    self.candidate = Some((packet.ssrc, heard));
                    self.stats.rtp_dropped += 1;
                    return Ok(());
                }
                self.follow(packet.ssrc);
            }
            _ => self.candidate = None,
        }
        self.remote_ssrc = Some(packet.ssrc);
        let verdict = self.loss.judge(packet.timestamp);
        self.stats.loss_window += u64::from(verdict.in_window);
        if verdict.dropped {
            self.stats.loss_dropped += 1;
            self.last_dropped = Some(packet.timestamp);
            // The recovery is measured from the last drop, so an earlier figure is void.
            self.stats.recovery_ms = None;
            return Ok(());
        }
        self.stats.rtp_received += 1;
        self.receive
            .on_packet(packet.sequence, packet.timestamp, now);
        for assembled in self.assembly.push(&packet) {
            match assembled {
                Assembled::Picture(picture) => {
                    self.write_dump(&picture);
                    self.decode(&picture, now);
                }
                Assembled::Lost { .. } => {
                    self.stats.pictures_lost += 1;
                    self.awaiting_idr = true;
                }
            }
        }
        Ok(())
    }

    /// Call `tap` with every picture the decoder delivers, in order, on the thread that feeds
    /// the stream. It replaces a tap set before.
    pub fn on_picture(&mut self, tap: PictureTap) {
        self.on_picture = Some(tap);
    }

    /// Write every picture received, before it is decoded, to `out` as Annex B with four-byte
    /// start codes. A write that fails ends the capture and nothing else.
    pub fn dump_received(&mut self, out: Box<dyn Write + Send>) {
        self.dump = Some(out);
    }

    fn write_dump(&mut self, picture: &Picture) {
        let Some(out) = self.dump.as_mut() else {
            return;
        };
        let written = picture.nals.iter().try_for_each(|nal| {
            out.write_all(&[0, 0, 0, 1])?;
            out.write_all(nal)
        });
        if written.and_then(|()| out.flush()).is_err() {
            self.dump = None;
        }
    }

    /// Take `ssrc` as the source to receive: a new assembly and new receive statistics, and no
    /// picture is shown until it sends an IDR picture, which the next report asks for.
    fn follow(&mut self, ssrc: u32) {
        self.remote_ssrc = Some(ssrc);
        self.candidate = None;
        self.assembly = VideoAssembly::new();
        self.receive = ReceiveStats::new(CLOCK_RATE);
        self.awaiting_idr = true;
        self.last_pli = None;
    }

    /// Decode one whole picture and read the counter of every frame the decoder returns. After a
    /// loss or a failure only an IDR picture is decoded, so no picture is shown on a reference
    /// that is missing or damaged.
    fn decode(&mut self, picture: &Picture, now: Instant) {
        let idr = picture
            .nals
            .iter()
            .any(|nal| nal.first().is_some_and(|b| b & 0x1f == NAL_IDR));
        if self.awaiting_idr && !idr {
            return;
        }
        let mut failed = false;
        for nal in &picture.nals {
            failed |= self.decoder.decode_nal(nal).is_err();
        }
        failed |= self.decoder.end_picture().is_err();
        self.stats.decode_errors += u64::from(failed);
        let mut delivered = false;
        while let Some(frame) = self.decoder.next_frame() {
            if failed {
                continue;
            }
            delivered = true;
            self.stats.frames_decoded += 1;
            if let Some(tap) = self.on_picture.as_mut() {
                tap(&frame);
            }
            let counter = read_counter(&frame);
            if let Some(counter) = counter {
                self.note_counter(counter, now);
            }
            if self.decoded.len() == DECODED_KEPT {
                self.decoded.pop_front();
            }
            self.decoded.push_back(DecodedPicture {
                timestamp: picture.timestamp,
                counter,
            });
        }
        if failed {
            self.awaiting_idr = true;
        } else if idr && delivered {
            self.awaiting_idr = false;
        }
        if delivered
            && self.stats.recovery_ms.is_none()
            && let Some(dropped) = self.last_dropped
        {
            let ticks = picture.timestamp.wrapping_sub(dropped) as i32;
            if ticks > 0 {
                self.stats.recovery_ms = Some(u64::from(ticks.unsigned_abs()) * 1_000 / 90_000);
            }
        }
    }

    fn note_counter(&mut self, counter: u32, now: Instant) {
        match self.stats.counter_last {
            Some(last) if counter > last => {
                let missing = u64::from(counter - last - 1);
                self.stats.counter_missing += missing;
                self.stats.counter_missing_settled += self.settled(missing, now);
                self.stats.counter_last = Some(counter);
            }
            Some(_) => {}
            None => {
                self.stats.counter_first = Some(counter);
                self.stats.counter_last = Some(counter);
            }
        }
    }

    /// How many of the `missing` counters before a picture decoded at `now` are settled: all of
    /// them, without those due in the time after the latest resume. A picture that arrives while
    /// the stream is paused was sent before the far end stopped, so its gap counts in full.
    fn settled(&self, missing: u64, now: Instant) -> u64 {
        let Some(until) = self.unsettled_until else {
            return missing;
        };
        // The counter `n` places before the decoded one was due `n` picture intervals before
        // `now`, at the stream's own picture rate: it is settled if that is after `until`.
        let fps = u128::from(self.cfg.fps);
        let since = now.saturating_duration_since(until).as_micros();
        let after = u64::try_from((since * fps).saturating_sub(1) / 1_000_000).unwrap_or(u64::MAX);
        // Of the older ones, no more than the time after a resume holds are left out. Whether
        // they were lost before the pause or after the resume cannot be told: the far end's
        // counter stands still in between.
        // That time holds one picture more than its length times the rate: the one due at the
        // resume itself and the one due at its end are both in it.
        let window = u64::try_from(SETTLE_AFTER_RESUME.as_micros() * fps / 1_000_000)
            .map_or(u64::MAX, |pictures| pictures.saturating_add(1));
        missing - missing.saturating_sub(after).min(window)
    }

    /// Take a datagram from the RTCP socket.
    pub fn handle_rtcp(&mut self, packet: &[u8], now: Instant) -> Result<(), RtcpError> {
        let packets = parse_rtcp(packet)?;
        self.stats.rtcp_received += 1;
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
                // Any request for a new picture is answered, whichever source it names: a relay
                // may rewrite the source fields.
                RtcpPacket::PictureLossIndication { .. } => {
                    self.stats.pli_received += 1;
                    self.request_keyframe(now);
                    continue;
                }
                RtcpPacket::FullIntraRequest {
                    sender_ssrc,
                    sequence,
                    ..
                } => {
                    // A repeat of a request keeps its sequence number and is not a new request.
                    if self.last_fir != Some((*sender_ssrc, *sequence)) {
                        self.last_fir = Some((*sender_ssrc, *sequence));
                        self.stats.fir_received += 1;
                        self.request_keyframe(now);
                    }
                    continue;
                }
                _ => continue,
            };
            if let Some(ours) = reports.iter().find(|r| r.ssrc == self.cfg.ssrc) {
                self.peer_report = Some(*ours);
            }
        }
        Ok(())
    }

    /// Make the next picture a keyframe, unless one was asked for in the last 250 ms: a peer, or
    /// anyone who can reach the port, cannot make every picture a keyframe.
    fn request_keyframe(&mut self, now: Instant) {
        let recent = self
            .last_keyframe_request
            .is_some_and(|at| now.saturating_duration_since(at) < KEYFRAME_REQUEST_INTERVAL);
        if !recent {
            self.last_keyframe_request = Some(now);
            self.encoder.request_keyframe();
        }
    }

    /// When the report after one sent at `now` is due: the next of the burst a resume began that
    /// is still ahead, else a full interval on. A late poll skips the burst times already past.
    fn schedule_after(&mut self, now: Instant) -> Instant {
        self.resume_burst.retain(|at| *at > now);
        self.resume_burst
            .front()
            .copied()
            .unwrap_or(now + RTCP_INTERVAL)
    }

    /// The report to send, when one is due: a sender report if we have sent video, else a
    /// receiver report, with a block about the peer's stream once we hear it, and our CNAME.
    pub fn poll_rtcp(&mut self, now: Instant) -> Option<Vec<u8>> {
        let pli_interval = if self.fast_pli_until.is_some_and(|until| now < until) {
            PLI_INTERVAL_AFTER_RESUME
        } else {
            PLI_INTERVAL
        };
        let pli_due = self.awaiting_idr
            && self
                .last_pli
                .is_none_or(|sent| now.saturating_duration_since(sent) >= pli_interval);
        if now < self.next_report && !pli_due {
            return None;
        }
        self.next_report = self.schedule_after(now);
        let reports: Vec<ReportBlock> = self
            .remote_ssrc
            .map(|ssrc| self.receive.report_block(ssrc, now))
            .into_iter()
            .collect();
        let report = if self.stats.rtp_sent > 0 {
            RtcpPacket::SenderReport {
                ssrc: self.cfg.ssrc,
                ntp: self.ntp(now),
                // The timestamp of the next picture is the stream's "now".
                rtp_timestamp: self.timestamp,
                packets: self.stats.rtp_sent as u32,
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
        let mut packets = vec![report, sdes];
        if pli_due {
            packets.push(RtcpPacket::PictureLossIndication {
                sender_ssrc: self.cfg.ssrc,
                media_ssrc: self.remote_ssrc.unwrap_or(0),
            });
            self.last_pli = Some(now);
            self.stats.pli_sent += 1;
            self.stats.pli_after_drop += u64::from(self.stats.loss_dropped > 0);
        }
        self.stats.rtcp_sent += 1;
        Some(write_rtcp(&packets))
    }

    /// The peer's latest report about the stream we send, if it has sent one.
    pub fn peer_report(&self) -> Option<ReportBlock> {
        self.peer_report
    }

    /// The pictures delivered since the last call, oldest first (at most the latest 1,024).
    pub fn take_decoded(&mut self) -> Vec<DecodedPicture> {
        self.decoded.drain(..).collect()
    }

    pub fn stats(&self) -> VideoStats {
        self.stats
    }

    /// A timestamp in NTP's 32.32 format. It counts from the creation of the stream, not from
    /// 1900: nothing here has a wall clock, and peers only echo it back for round-trip time.
    fn ntp(&self, now: Instant) -> u64 {
        let elapsed = now.saturating_duration_since(self.created);
        let fraction = (u64::from(elapsed.subsec_nanos()) << 32) / 1_000_000_000;
        (elapsed.as_secs() << 32) | fraction
    }
}
