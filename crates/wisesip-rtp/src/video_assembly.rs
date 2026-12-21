//! Video frame assembly: RTP packets of one H.264 stream in, whole pictures or "picture lost" out.
//!
//! Packets of one picture share an RTP timestamp and the last one carries the marker bit. A
//! picture is delivered the moment its packets are contiguous up to the marker, whatever order
//! they arrived in. A picture that is not complete when a packet of a newer picture arrives is
//! reported lost, once, and never delivered in part. That also covers a lost marker packet: the
//! next picture's arrival settles the previous one. No clock is used.
//!
//! Sequence numbers (16 bit) and timestamps (32 bit) are compared modulo their range. One stream
//! (one SSRC, one payload type) is assumed; the caller filters, and starts a new assembly for a
//! new stream. A packet whose timestamp is not newer than the picture already settled or being
//! assembled is late or a duplicate and is ignored.
//!
//! A timestamp more than [`RESTART_DISTANCE`] (10 s) from the newest, ahead or behind, is not
//! ordered against it. One such packet, or a few that a nearer packet interrupts, is a stray and
//! changes nothing. [`RESTART_AFTER`] in a row that lie near one another are a restart of the
//! sender's clock: the picture being assembled is reported lost, the stream starts afresh at the
//! third of them, and its first picture is reported lost too (where it began is not known).
//!
//! Whole pictures that were never seen at all are not reported. A picture that starts after a
//! sequence gap from the one before is reported lost, because its first packets may be the
//! missing ones; except a keyframe whose first packet opens with an SPS and that holds an IDR
//! slice, which nothing can precede and which needs no earlier picture. The same holds after a picture that was lost without its marker packet seen (or
//! over the size caps): where it ended is unknown, so the next picture is reported lost when it
//! settles, and the one after it is judged from that picture's own marker. Only the first picture
//! of the stream is not checked for a gap.
//!
//! # Memory bound
//!
//! Only one picture is held at a time: at most [`MAX_PICTURE_BYTES`] payload bytes in at most
//! [`MAX_PICTURE_PACKETS`] packets, plus a fixed per-packet overhead. A picture that would exceed
//! either is reported lost at once and the rest of its packets are ignored. This bound on the
//! payload also bounds every NAL unit the [`Depacketizer`] rebuilds, which has no cap of its own.

use std::collections::BTreeMap;

use crate::h264::Depacketizer;
use crate::packet::RtpPacket;

/// The most payload bytes of one picture that are held (256 KiB; a keyframe is capped far lower).
pub const MAX_PICTURE_BYTES: usize = 256 * 1024;
/// The most packets of one picture that are held.
pub const MAX_PICTURE_PACKETS: usize = 512;

/// A timestamp more than this many ticks (10 s at 90 kHz) from the newest one, in either
/// direction, is not an ordinary newer or older picture.
pub const RESTART_DISTANCE: u32 = 900_000;
/// How many such packets in a row, each within [`RESTART_DISTANCE`] of the one before, restart the
/// stream. A packet that is near the newest timestamp in between starts the count again.
pub const RESTART_AFTER: u32 = 3;

/// One complete picture: its RTP timestamp and its bare NAL units, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub timestamp: u32,
    pub nals: Vec<Vec<u8>>,
}

/// What a push settled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Assembled {
    Picture(Picture),
    /// The picture with this timestamp cannot be delivered; said once per picture.
    Lost {
        timestamp: u32,
    },
}

#[derive(Debug)]
struct Pending {
    timestamp: u32,
    /// The sequence number of the first packet seen; keys are offsets from it, as signed
    /// distances, so a wrap inside the picture sorts right.
    base: u16,
    packets: BTreeMap<i32, Held>,
    bytes: usize,
}

#[derive(Debug)]
struct Held {
    marker: bool,
    payload: Vec<u8>,
}

impl Pending {
    fn key(&self, sequence: u16) -> i32 {
        i32::from(sequence.wrapping_sub(self.base) as i16)
    }

    fn sequence_of(&self, key: i32) -> u16 {
        self.base.wrapping_add(key as u16)
    }

    fn first_sequence(&self) -> Option<u16> {
        let (&key, _) = self.packets.first_key_value()?;
        Some(self.sequence_of(key))
    }

    /// The sequence number after the last packet held, when that packet is a marker.
    fn after_marker(&self) -> Option<u16> {
        let (&key, held) = self.packets.last_key_value()?;
        held.marker.then(|| self.sequence_of(key).wrapping_add(1))
    }

    /// Contiguous from its first packet to a marker that is the last one.
    fn is_complete(&self) -> bool {
        let (Some((&first, _)), Some((&last, held))) = (
            self.packets.first_key_value(),
            self.packets.last_key_value(),
        ) else {
            return false;
        };
        held.marker && (last - first) as usize + 1 == self.packets.len()
    }
}

/// Where the last settled picture ended.
#[derive(Debug, Clone, Copy, Default)]
enum Boundary {
    /// Nothing settled yet: the first picture of the stream is not checked for a gap.
    #[default]
    StreamStart,
    /// The marker packet was seen; the next picture must start at this sequence number.
    Known(u16),
    /// The last picture was lost without its end being seen, so whether the next picture is
    /// missing packets at its start cannot be told.
    Unknown,
}

impl Boundary {
    fn after(end: Option<u16>) -> Boundary {
        end.map_or(Boundary::Unknown, Boundary::Known)
    }
}

#[derive(Debug, Default)]
pub struct VideoAssembly {
    pending: Option<Pending>,
    /// The timestamp of the picture last delivered or reported lost.
    settled: Option<u32>,
    /// Where the last settled picture ended, which the next picture must start after.
    boundary: Boundary,
    /// The latest packet far from the newest timestamp, and how many such packets in a row lie
    /// near one another.
    far: Option<(u32, u32)>,
}

impl VideoAssembly {
    pub fn new() -> VideoAssembly {
        VideoAssembly::default()
    }

    /// Take one packet; the pictures and losses it settles come back in timestamp order.
    pub fn push(&mut self, packet: &RtpPacket<'_>) -> Vec<Assembled> {
        let mut out = Vec::new();
        let mut newest = self.pending.as_ref().map(|p| p.timestamp).or(self.settled);
        if let Some(latest) = newest {
            let distance = packet.timestamp.wrapping_sub(latest) as i32;
            if distance.unsigned_abs() > RESTART_DISTANCE {
                if !self.far_packet(packet.timestamp) {
                    return out;
                }
                // The clock restarted: what was being assembled can no longer be finished, and
                // where the new stream began is not known.
                self.settle_pending_as_lost(&mut out);
                self.settled = None;
                self.boundary = Boundary::Unknown;
                newest = None;
            } else {
                self.far = None;
            }
        }
        if let Some(newest) = newest {
            match packet.timestamp.wrapping_sub(newest) as i32 {
                0 if self.pending.is_none() => return out,
                0 => {}
                d if d < 0 => return out,
                _ => self.settle_pending_as_lost(&mut out),
            }
        }
        let pending = self.pending.get_or_insert_with(|| Pending {
            timestamp: packet.timestamp,
            base: packet.sequence,
            packets: BTreeMap::new(),
            bytes: 0,
        });
        let key = pending.key(packet.sequence);
        if pending.packets.contains_key(&key) {
            return out;
        }
        if pending.packets.len() == MAX_PICTURE_PACKETS
            || pending.bytes + packet.payload.len() > MAX_PICTURE_BYTES
        {
            self.pending = None;
            self.settled = Some(packet.timestamp);
            self.boundary = Boundary::Unknown;
            out.push(Assembled::Lost {
                timestamp: packet.timestamp,
            });
            return out;
        }
        pending.bytes += packet.payload.len();
        pending.packets.insert(
            key,
            Held {
                marker: packet.marker,
                payload: packet.payload.to_vec(),
            },
        );
        if pending.is_complete()
            && let Some(done) = self.pending.take()
        {
            self.settle(done, &mut out);
        }
        out
    }

    /// Count a packet whose timestamp is far from the newest. True when it is the
    /// [`RESTART_AFTER`]th in a row that lies within [`RESTART_DISTANCE`] of the one before it:
    /// the stream has restarted. Fewer are strays, which change nothing.
    fn far_packet(&mut self, timestamp: u32) -> bool {
        let heard = match self.far {
            Some((last, heard))
                if (timestamp.wrapping_sub(last) as i32).unsigned_abs() <= RESTART_DISTANCE =>
            {
                heard + 1
            }
            _ => 1,
        };
        if heard >= RESTART_AFTER {
            self.far = None;
            return true;
        }
        self.far = Some((timestamp, heard));
        false
    }

    fn settle_pending_as_lost(&mut self, out: &mut Vec<Assembled>) {
        if let Some(p) = self.pending.take() {
            self.settled = Some(p.timestamp);
            self.boundary = Boundary::after(p.after_marker());
            out.push(Assembled::Lost {
                timestamp: p.timestamp,
            });
        }
    }

    /// A complete picture: deliver it, unless it starts after a gap or its payloads are bad.
    fn settle(&mut self, p: Pending, out: &mut Vec<Assembled>) {
        let gap = match (self.boundary, p.first_sequence()) {
            (Boundary::StreamStart, _) => false,
            (Boundary::Unknown, _) => true,
            (Boundary::Known(expected), Some(first)) => (first.wrapping_sub(expected) as i16) > 0,
            (Boundary::Known(_), None) => false,
        };
        self.settled = Some(p.timestamp);
        self.boundary = Boundary::after(p.after_marker());
        let nals = depacketize(&p).filter(|nals| !gap || is_whole_keyframe(&p, nals));
        out.push(match nals {
            Some(nals) => Assembled::Picture(Picture {
                timestamp: p.timestamp,
                nals,
            }),
            None => Assembled::Lost {
                timestamp: p.timestamp,
            },
        });
    }
}

/// The NAL unit type of an SPS, and of an IDR slice.
const NAL_SPS: u8 = 7;
const NAL_IDR: u8 = 5;
/// The NAL unit type of a STAP-A aggregation packet.
const NAL_STAP_A: u8 = 24;

/// Whether a complete picture is a keyframe that cannot be missing a packet at its start: its
/// first packet opens with an SPS (alone or first in a STAP-A), which only an access unit's first
/// packet can, and it holds an IDR slice, which needs no earlier picture. A gap before such a
/// picture hides other pictures, not part of this one.
fn is_whole_keyframe(p: &Pending, nals: &[Vec<u8>]) -> bool {
    let opens_with_sps = p.packets.values().next().is_some_and(|first| {
        match first.payload.first().map(|b| b & 0x1f) {
            Some(NAL_SPS) => true,
            // The first aggregated unit follows the STAP-A header and its 16-bit size.
            Some(NAL_STAP_A) => first.payload.get(3).is_some_and(|b| b & 0x1f == NAL_SPS),
            _ => false,
        }
    });
    opens_with_sps
        && nals
            .iter()
            .any(|nal| nal.first().is_some_and(|b| b & 0x1f == NAL_IDR))
}

/// The NAL units of a complete picture, or `None` if a payload is rejected or the last FU-A
/// never ends.
fn depacketize(p: &Pending) -> Option<Vec<Vec<u8>>> {
    let mut depacketizer = Depacketizer::new();
    let mut nals = Vec::new();
    for held in p.packets.values() {
        nals.extend(depacketizer.push(&held.payload).ok()?);
    }
    // The depacketizer does not say whether an FU-A is still open. A continuation fragment is
    // accepted only if one is: with none open it is an error.
    if depacketizer.push(&[0x1c, 0x01, 0x00]).is_ok() {
        return None;
    }
    (!nals.is_empty()).then_some(nals)
}
