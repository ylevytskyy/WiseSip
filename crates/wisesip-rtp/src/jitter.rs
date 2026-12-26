//! A fixed-depth jitter buffer: packets are held for a fixed time after the first one arrives,
//! then played one frame per tick in timestamp order, whatever order they arrived in.
//!
//! When packets keep coming late (the network's delay has grown for good, or the sender's clock is slower than ours), playout
//! pauses once for as long as they are late plus the depth, and goes on from there. Without that every later packet would
//! be too late, and the stream silent, until it restarts. What comes after one stall is not that: it does not add to the
//! delay, however long the stall was, as long as it catches up (a stream loses nothing: everything comes, late).
//! When playout starts anew with a packet that was late, or is more than a second behind the newest one, it skips ahead every
//! half a second by what no packet needed, as long as they come faster than it plays.
//! Once no packet has needed the added delay for ten seconds, playout skips ahead and is as close as before.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

/// Packets came late before this many different ticks...
const LATE_TICKS: usize = 10;
/// ...of the last this many played (one second of 20 ms frames): the delay has grown, and playout follows it.
const LATE_WINDOW: i64 = 50;
/// When every packet of this many played frames (ten seconds, counted block by block) came earlier than it had to, the added
/// delay is taken back: ten to twenty seconds after the network became steady.
const STEADY_WINDOW: i64 = 500;
/// The same after a stall: half a second, until so many in a row had nothing to take back.
const CATCH_UP_WINDOW: i64 = 25;
const CATCH_UP_WINDOWS: u8 = 2;
/// No packet waits that is so many frames (a minute) ahead of playout.
const MOST_AHEAD: i64 = 3000;
/// The added delay of a stream that is behind: not known, so all that no packet needs can go.
const ANY_DELAY: i64 = 1 << 32;

/// What became of a pushed packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushOutcome {
    Queued,
    /// Its place in the stream has already been played (as missing).
    Late,
    /// A packet for the same place is already waiting.
    Duplicate,
}

/// What one playout tick gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Playout {
    /// The payload of the next frame.
    Frame(Vec<u8>),
    /// The next frame did not arrive in time: play silence or conceal.
    Missing,
    /// Nothing has arrived yet, or the buffer is still filling.
    NotStarted,
}

#[derive(Debug)]
struct Stream {
    /// The RTP timestamp of the first packet: frame 0.
    first_timestamp: u32,
    /// When frame 0 plays: the first arrival plus the depth.
    play_from: Instant,
    /// The frame the next tick plays.
    next: i64,
    /// The highest frame number pushed: the sender's next packet is the one after it, even when that was due long ago.
    highest: i64,
    /// The last ticks before which a packet came late: the frame that was next, and by how many frames the packet missed its
    /// place. One entry a tick, so that a burst counts once.
    late: VecDeque<(i64, i64)>,
    /// Ticks that still play nothing, while playout follows a grown delay.
    pause: i64,
    /// The last 64 frames played, the latest in bit 0: set when the packet was there, so that another copy of it is not "late".
    played: u64,
    /// The delay the pauses have added, in frames.
    added: i64,
    /// The frame the current `STEADY_WINDOW` began at, and the least a packet came ahead of playout in it (below 0: late).
    steady_from: i64,
    least_ahead: Option<i64>,
    /// Playout is behind, and packets may come faster than they are played: for so many `CATCH_UP_WINDOW`s more it skips after
    /// each what no packet needed.
    catching_up: u8,
}

impl Stream {
    /// A stream whose frame 0 has this timestamp and plays at `play_from`. `behind`: that frame was late.
    fn new(first_timestamp: u32, play_from: Instant, behind: bool) -> Self {
        Stream {
            first_timestamp,
            play_from,
            next: 0,
            highest: 0,
            late: VecDeque::new(),
            pause: 0,
            played: 0,
            added: if behind { ANY_DELAY } else { 0 },
            steady_from: 0,
            least_ahead: None,
            catching_up: if behind { CATCH_UP_WINDOWS } else { 0 },
        }
    }

    /// Frame `frame` has been played already; was its packet there (or has it come since)?
    fn had(&self, frame: i64) -> bool {
        let back = self.next - 1 - frame;
        (0..64).contains(&back) && self.played >> back & 1 == 1
    }

    /// How many frames playout can skip: the added delay, as far as no packet of the last window needed it.
    fn take_spare(&mut self, depth_frames: i64) -> i64 {
        let window = match self.catching_up {
            0 => STEADY_WINDOW,
            _ => CATCH_UP_WINDOW,
        };
        if self.next - self.steady_from < window {
            return 0;
        }
        self.steady_from = self.next;
        let Some(least) = self.least_ahead.take() else {
            // Nothing came, and that says nothing about what is needed.
            return 0;
        };
        let spare = (least - depth_frames).clamp(0, self.added);
        self.catching_up = match (self.catching_up, spare) {
            (0, _) => 0,
            (left, 0) => left - 1,
            _ => CATCH_UP_WINDOWS,
        };
        spare
    }

    /// A packet came `by` frames after its place was played. When that goes on, playout pauses until packets that are as late
    /// as the least late of these wait `depth_frames` again. The least: one straggler must not set the delay.
    fn came_late(&mut self, by: i64, depth_frames: i64) {
        if self.pause > 0 {
            return;
        }
        self.least_ahead = Some(self.least_ahead.map_or(-by, |a| a.min(-by)));
        match self.late.back_mut() {
            Some((next, least)) if *next == self.next => *least = by.min(*least),
            _ => self.late.push_back((self.next, by)),
        }
        while self
            .late
            .front()
            .is_some_and(|(next, _)| *next <= self.next - LATE_WINDOW)
        {
            self.late.pop_front();
        }
        if self.late.len() >= LATE_TICKS {
            // Packets that waited somewhere, and now come faster than they are played. When they catch up before the pause
            // would be over, it would only add to the silence.
            if let (Some((from, first)), Some((to, last))) = (self.late.front(), self.late.back())
                && first > last
                && last * (to - from) <= (last + depth_frames) * (first - last)
            {
                self.late.pop_front();
                return;
            }
            let least = self.late.iter().map(|(_, by)| *by).min().unwrap_or(0);
            self.pause = least + depth_frames;
            self.added += self.pause;
            self.steady_from = self.next;
            self.least_ahead = None;
            self.late.clear();
        }
    }
}

#[derive(Debug)]
pub struct JitterBuffer {
    depth: Duration,
    /// The depth in frames, rounded up.
    depth_frames: i64,
    /// RTP timestamp units per frame.
    frame_units: i64,
    /// A timestamp this far from the expected one, either way, is a new stream.
    restart_units: i64,
    stream: Option<Stream>,
    /// Waiting payloads by frame number, and when each arrived.
    queue: BTreeMap<i64, (Vec<u8>, Instant)>,
    /// When the frame that was played last arrived.
    played: Option<Instant>,
}

impl JitterBuffer {
    /// `depth` is how long the first packet waits before it plays; `frame` is the duration of
    /// one packet; `clock_rate` is the RTP timestamp rate.
    pub fn new(depth: Duration, frame: Duration, clock_rate: u32) -> Self {
        let frame_units = (frame.as_secs_f64() * f64::from(clock_rate)).round() as i64;
        JitterBuffer {
            depth,
            depth_frames: (depth.as_secs_f64() / frame.as_secs_f64()).ceil() as i64,
            frame_units: frame_units.max(1),
            restart_units: i64::from(clock_rate),
            stream: None,
            queue: BTreeMap::new(),
            played: None,
        }
    }

    /// Take a received packet. The sequence number is not needed: the timestamp places it.
    pub fn push(
        &mut self,
        sequence: u16,
        rtp_timestamp: u32,
        payload: Vec<u8>,
        now: Instant,
    ) -> PushOutcome {
        self.push_marked(sequence, rtp_timestamp, false, payload, now)
    }

    /// Like `push`, with the packet's marker bit. A marker bit starts a talk spurt, after
    /// which the sender may have been silent for any time: the stream restarts with this
    /// packet, whatever its timestamp, unless the packet only continues the stream (the
    /// timestamp after the highest one, not yet played) or repeats a queued one. So it does with
    /// a packet more than a second away both from the one to play next and from the newest one.
    pub fn push_marked(
        &mut self,
        _sequence: u16,
        rtp_timestamp: u32,
        marker: bool,
        payload: Vec<u8>,
        now: Instant,
    ) -> PushOutcome {
        // Whether playout has to catch up when it restarts with this packet.
        let mut behind = false;
        let frame = self.stream.as_ref().and_then(|s| {
            // The signed difference survives the timestamp wrapping.
            let units = i64::from(rtp_timestamp.wrapping_sub(s.first_timestamp) as i32);
            let frame = units.div_euclid(self.frame_units);
            let far = |from: i64| (units - from * self.frame_units).abs() > self.restart_units;
            let continues =
                frame >= s.next && (frame == s.highest + 1 || self.queue.contains_key(&frame));
            // After a stall the newest packet can be far ahead of playout, and this one is close to it.
            let follows = (s.next..s.next + MOST_AHEAD).contains(&frame) && !far(s.highest);
            let kept = (!marker || continues) && (!far(s.next) || follows);
            behind = frame < s.next || s.catching_up > 0;
            kept.then_some((frame, s.next, far(s.next)))
        });
        let Some((frame, next, far)) = frame else {
            // The first packet, a marked one, or one from far away.
            self.restart(rtp_timestamp, payload, now, behind);
            return PushOutcome::Queued;
        };
        if frame < next {
            if let Some(stream) = self.stream.as_mut().filter(|s| !s.had(frame)) {
                stream.highest = stream.highest.max(frame);
                stream.came_late(next - frame, self.depth_frames);
                if (1..=64).contains(&(next - frame)) {
                    stream.played |= 1 << (next - 1 - frame);
                }
            }
            return PushOutcome::Late;
        }
        if self.queue.contains_key(&frame) {
            return PushOutcome::Duplicate;
        }
        self.queue.insert(frame, (payload, now));
        if let Some(stream) = &mut self.stream {
            stream.highest = stream.highest.max(frame);
            if far {
                (stream.added, stream.catching_up) = (ANY_DELAY, CATCH_UP_WINDOWS);
            }
            let ahead = frame - next;
            if stream.pause == 0 && now >= stream.play_from {
                stream.least_ahead = Some(stream.least_ahead.map_or(ahead, |a| a.min(ahead)));
            }
        }
        PushOutcome::Queued
    }

    /// (Re)start the stream with this packet. `behind`: it may have waited, and those that follow have not.
    fn restart(&mut self, rtp_timestamp: u32, payload: Vec<u8>, now: Instant, behind: bool) {
        self.queue.clear();
        self.queue.insert(0, (payload, now));
        self.stream = Some(Stream::new(rtp_timestamp, now + self.depth, behind));
    }

    /// One playout tick: the next frame in order. Call it once per frame duration.
    pub fn pop(&mut self, now: Instant) -> Playout {
        let Some(stream) = &mut self.stream else {
            return Playout::NotStarted;
        };
        if now < stream.play_from {
            return Playout::NotStarted;
        }
        if stream.pause > 0 {
            stream.pause -= 1;
            return Playout::Missing;
        }
        let skip = stream.take_spare(self.depth_frames);
        if skip > 0 {
            stream.added -= skip;
            stream.next += skip;
            stream.steady_from = stream.next;
            // The skipped frames count as had: another copy of one is not late, we threw it away.
            stream.played = !(!stream.played).checked_shl(skip as u32).unwrap_or(0);
            self.queue = self.queue.split_off(&stream.next);
        }
        let frame = stream.next;
        stream.next += 1;
        stream.played = stream.played << 1 | u64::from(self.queue.contains_key(&frame));
        match self.queue.remove(&frame) {
            Some((payload, arrived)) => {
                self.played = Some(arrived);
                Playout::Frame(payload)
            }
            None => Playout::Missing,
        }
    }

    /// When the latest [`Playout::Frame`] arrived, however long it has waited.
    pub fn played_arrival(&self) -> Option<Instant> {
        self.played
    }

    /// Forget everything: the next packet starts a new stream.
    pub fn reset(&mut self) {
        self.stream = None;
        self.queue.clear();
    }
}
