//! The Bridge: a local conference of several phones' calls. Each phone's far-end audio comes in
//! through its leg's [`AudioTap`], and the audio to send goes out through its leg's
//! [`AudioFeed`]. Every 20 ms [`Bridge::tick`] routes one frame per leg by the leg's mode.

#[cfg(test)]
use crate::live::tap_received;
use crate::live::{AudioFeed, AudioTap, tapped_at};
use crate::phone::PhoneHandle;
use crate::state::{CallId, CallInfo, CallState, PhoneEvent};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Condvar, Mutex, MutexGuard, Weak},
    thread::JoinHandle,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;
use wisesip_audio::stream::FRAME_SAMPLES;

/// Frames kept per leg of what was received, and per feed of what is to be sent.
const MAX_FRAMES: usize = 3;
/// The most ticks the clock makes up for at once. With the one that is due they fill an empty feed of [`MAX_FRAMES`]; a feed that
/// still holds a frame drops its oldest.
const CATCH_UP: u32 = MAX_FRAMES as u32 - 1;
/// The tick period.
const TICK: Duration = Duration::from_millis(20);

/// When the tick after the one of `deadline` is due. More than [`CATCH_UP`] ticks behind `now`, the oldest are skipped.
fn next_deadline(deadline: Instant, now: Instant) -> Instant {
    let next = deadline + TICK;
    let late = now.saturating_duration_since(next);
    next + late.saturating_sub(TICK * CATCH_UP)
}

type Frame = [i16; FRAME_SAMPLES];

/// A leg of a [`Bridge`]: one phone's place in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LegId(pub u64);

/// How a leg is routed. One focus at a time: one `Private` leg or the merged group.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LegMode {
    /// No active call: silence both ways; never held or resumed on SIP.
    Idle,
    /// An active call that gets silence and whose audio is dropped.
    Held,
    /// The only call heard and spoken to: the microphone and the speaker.
    Private,
    /// In the conference: hears the microphone and every other merged leg.
    Merged,
}

/// Why a routing change was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BridgeError {
    NoSuchLeg,
    /// The leg has no active call.
    Idle,
    /// The leg is merged (`hold`).
    Merged,
    /// The leg is not merged (`split`).
    NotMerged,
    /// The call is not one of the leg's phone (`hold_call`, `resume_call`): it has ended, or
    /// never was.
    NoSuchCall,
    /// `hold_call` of a held call, or `resume_call` of one that is not held.
    WrongState,
    /// `merge` needs at least two legs with an active call.
    TooFewLegs,
}

/// What a phone's `PhoneMedia` takes: where to send from and where received audio goes.
pub struct BridgeLeg {
    pub id: LegId,
    pub feed: AudioFeed,
    pub tap: AudioTap,
}

struct Leg {
    mode: LegMode,
    /// The call the mode is of, as the phone's events told it.
    call: Option<CallId>,
    /// The phone whose call this leg carries; its SIP hold follows the mode.
    phone: Option<PhoneHandle>,
    /// Received frames and when each was received, oldest first, at most [`MAX_FRAMES`].
    received: VecDeque<(Frame, Instant)>,
    feed: AudioFeed,
    /// The microphone is left out of what this leg's far end gets.
    microphone_muted: bool,
    /// When the far end last came to hear the microphone. It hears nothing captured before. The
    /// queue of the microphone stays as it is: others may hear what is in it.
    microphone_since: Option<Instant>,
    /// When the leg was last merged. What was received before, by it or by another leg, is not
    /// for the two to hear from each other.
    merged_since: Option<Instant>,
    /// The state (`true`: held) last asked of that call, and not yet answered by a phone event.
    /// No event comes when the phone has dropped what it was still to send; the call is in the
    /// state asked for then.
    in_flight: Option<(CallId, bool)>,
    /// SIP holds and resumes sent on this leg (test observation), without changes of one that
    /// is in flight.
    #[cfg(test)]
    sent: u32,
    /// Holds or resumes that failed since the routing last changed this leg, or a command asked
    /// again.
    failures: u8,
    /// When one last failed.
    failed_at: Option<Instant>,
    /// The next attempt is one that a command asked for again: it does not go out before.
    not_before: Option<Instant>,
    /// The legs whose focus or merge holds this one, in order; none when its own hold does.
    held_for: Vec<u64>,
}

impl Leg {
    /// The call that is up, whether the mode wants it held on SIP, and whether it is; `None`
    /// when there is nothing to bring to the mode. That includes a call the mode is not of: the
    /// phone may be on its next call already.
    fn wish(&self) -> Option<(CallId, bool, bool)> {
        let wanted = match self.mode {
            LegMode::Idle => return None,
            LegMode::Held => true,
            LegMode::Private | LegMode::Merged => false,
        };
        let phone = self.phone.as_ref()?;
        let call = phone.current_call()?;
        if self.call.is_some_and(|routed| routed != call) {
            return None;
        }
        let held = phone.state().call(call).is_some_and(|c| c.held);
        Some((call, wanted, held))
    }

    /// Refuse a call that is not the current one of the leg's phone: its newest active call,
    /// else its newest call. The phone is asked, as it knows of an end before the leg does.
    fn check_current(&self, call: CallId) -> Result<(), BridgeError> {
        let phone = self.phone.as_ref().ok_or(BridgeError::NoSuchCall)?;
        let calls = phone.state().calls;
        let active = |c: &&CallInfo| c.state == CallState::Active;
        let newest_active = calls.iter().filter(active).map(|c| c.id).max();
        let current = newest_active.or(calls.iter().map(|c| c.id).max());
        (current == Some(call))
            .then_some(())
            .ok_or(BridgeError::NoSuchCall)
    }

    /// Refuse a current call that the mode is not of: it is not active yet, or its answer has
    /// not reached the leg. The mode may then still be that of the call before it.
    fn check_carried(&self, call: CallId) -> Result<(), BridgeError> {
        (self.call == Some(call))
            .then_some(())
            .ok_or(BridgeError::Idle)
    }

    /// SIP was left behind the mode after a failure: the same command may be given again.
    fn behind(&self) -> bool {
        let differs = |(_, wanted, held)| wanted != held;
        self.failures > 0 && self.in_flight.is_none() && self.wish().is_some_and(differs)
    }

    /// Hold the leg, for the focus or the merge of the legs in `held_for`, or by its own hold
    /// when there are none. A leg that is held already stays held for what it was.
    fn hold_for(&mut self, held_for: &[u64]) {
        if self.mode != LegMode::Held {
            self.mode = LegMode::Held;
            self.held_for = held_for.to_vec();
        }
    }

    /// SIP gave a failure for what was in flight.
    fn count_failure(&mut self) {
        self.in_flight = None;
        self.failures = self.failures.saturating_add(1);
        self.failed_at = Some(Instant::now());
    }

    /// The mode by which the leg's audio goes now. The mode of a call that its phone is no longer
    /// in is for nobody: the phone may be in its next call, whose answer is still to be told.
    fn audio_mode(&self) -> LegMode {
        match (&self.phone, self.call) {
            (Some(phone), Some(call)) if phone.current_call() != Some(call) => LegMode::Idle,
            _ => self.mode,
        }
    }

    /// Take what the next tick needs. When its media started, or went on after a hold, the far
    /// end came to hear everything that is for it.
    fn turn(&mut self, leg: u64) -> Turn {
        let (frame, received) = match self.received.pop_front() {
            Some((frame, received)) => (frame, Some(received)),
            None => ([0; FRAME_SAMPLES], None),
        };
        let sends_since = self.feed.began();
        Turn {
            leg,
            mode: self.audio_mode(),
            frame,
            received,
            muted: self.microphone_muted,
            microphone_since: self.microphone_since.max(sends_since),
            others_since: self.merged_since.max(sends_since),
            merged_since: self.merged_since,
        }
    }

    /// No picture is sent while the leg is held, whatever SIP says.
    fn gate_pictures(&self) {
        if let Some(phone) = &self.phone {
            phone.hold_pictures(self.mode == LegMode::Held);
        }
    }
}

/// A failed hold or resume is retried this many times.
const RETRIES: u8 = 2;
/// A command given again tries again this long after the last failure, and not before: an app
/// may give it at each failure. The first attempt, and the retries above, are not delayed. The
/// call keeps the time, so no clock is needed here.
const RETRY_DISTANCE: Duration = Duration::from_millis(500);

#[derive(Default)]
struct State {
    legs: BTreeMap<u64, Leg>,
    next_id: u64,
}

struct Inner {
    state: Mutex<State>,
    microphone: AudioFeed,
    speaker: AudioTap,
}

/// A conference of legs. Clones share it.
#[derive(Clone)]
pub struct Bridge {
    inner: Arc<Inner>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn saturate(sum: i32) -> i16 {
    sum.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

/// The sum of `first` and the others.
fn mix<'a>(first: Frame, others: impl Iterator<Item = &'a Frame>) -> Frame {
    let mut sum = first.map(i32::from);
    for frame in others {
        for (sum, sample) in sum.iter_mut().zip(frame) {
            *sum += i32::from(*sample);
        }
    }
    sum.map(saturate)
}

/// What one tick needs of a leg.
struct Turn {
    leg: u64,
    mode: LegMode,
    /// What its far end sent, and when it was received.
    frame: Frame,
    received: Option<Instant>,
    muted: bool,
    /// Its far end hears nothing of the microphone from before this.
    microphone_since: Option<Instant>,
    /// Nor anything of the others from before this.
    others_since: Option<Instant>,
    /// Nor do they hear anything of it from before this.
    merged_since: Option<Instant>,
}

impl Turn {
    /// Whether the far end hears the frame of `other`, which is merged as this one is.
    fn hears(&self, other: &Turn) -> bool {
        other.leg != self.leg && other.received >= self.others_since.max(other.merged_since)
    }
}

impl LegMode {
    /// Whether the far end hears the microphone, unless that is muted for it.
    fn has_microphone(self) -> bool {
        matches!(self, LegMode::Private | LegMode::Merged)
    }
}

impl Bridge {
    /// A bridge with no legs. `speaker` receives the frame the local speaker plays; it runs on
    /// the clock thread and must not block.
    pub fn new(speaker: AudioTap) -> Bridge {
        Bridge {
            inner: Arc::new(Inner {
                state: Mutex::new(State::default()),
                microphone: AudioFeed::new(),
                speaker,
            }),
        }
    }

    /// The feed the local microphone pushes into.
    pub fn microphone(&self) -> AudioFeed {
        self.inner.microphone.clone()
    }

    /// Mute or unmute the microphone for one leg: its far end still gets the other merged legs
    /// (or nothing, when it is `Private`) but not the microphone; the other legs keep the
    /// microphone. A leg that does not exist changes nothing.
    pub fn set_microphone_muted(&self, leg: LegId, muted: bool) {
        if let Some(l) = locked(&self.inner.state).legs.get_mut(&leg.0)
            && std::mem::replace(&mut l.microphone_muted, muted)
            && !muted
        {
            l.microphone_since = Some(Instant::now());
        }
    }

    /// A new leg, `Idle`.
    pub fn add_leg(&self) -> BridgeLeg {
        let feed = AudioFeed::new();
        let id = {
            let mut state = locked(&self.inner.state);
            let id = state.next_id;
            state.next_id += 1;
            state.legs.insert(
                id,
                Leg {
                    mode: LegMode::Idle,
                    call: None,
                    phone: None,
                    received: VecDeque::new(),
                    feed: feed.clone(),
                    microphone_muted: false,
                    microphone_since: None,
                    merged_since: None,
                    in_flight: None,
                    failures: 0,
                    failed_at: None,
                    not_before: None,
                    held_for: Vec::new(),
                    #[cfg(test)]
                    sent: 0,
                },
            );
            id
        };
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        let tap: AudioTap = Arc::new(move |frame: &Frame| {
            if let Some(inner) = weak.upgrade() {
                let mut state = locked(&inner.state);
                if let Some(leg) = state.legs.get_mut(&id) {
                    if leg.received.len() == MAX_FRAMES {
                        leg.received.pop_front();
                    }
                    leg.received.push_back((*frame, tapped_at()));
                }
            }
        });
        BridgeLeg {
            id: LegId(id),
            feed,
            tap,
        }
    }

    /// One 20 ms step: take one received frame per leg, route by mode, push to the legs' feeds
    /// and call the speaker.
    ///
    /// The feeds are filled under the bridge's lock, with the modes they are filled by: a hold
    /// that has returned is not followed by a frame of the microphone. The microphone's frame is
    /// taken under it too, so that none is left over from before an answer. The speaker is
    /// called after the lock is released.
    pub fn tick(&self) {
        // A call whose media starts while this runs gets nothing of it.
        let at = Instant::now();
        let speaker_frame = {
            let mut state = locked(&self.inner.state);
            let captured = self.inner.microphone.next_captured();
            let turns: Vec<Turn> = state
                .legs
                .iter_mut()
                .map(|(id, leg)| leg.turn(*id))
                .collect();
            let merged = || turns.iter().filter(|t| t.mode == LegMode::Merged);
            let mut speaker = [0i16; FRAME_SAMPLES];
            for turn in &turns {
                let microphone = if turn.muted {
                    [0; FRAME_SAMPLES]
                } else {
                    captured.since(turn.microphone_since)
                };
                let out = match turn.mode {
                    LegMode::Private => {
                        speaker = turn.frame;
                        microphone
                    }
                    LegMode::Merged => {
                        speaker = mix([0; FRAME_SAMPLES], merged().map(|t| &t.frame));
                        let others = merged().filter(|other| turn.hears(other));
                        mix(microphone, others.map(|t| &t.frame))
                    }
                    LegMode::Held | LegMode::Idle => [0; FRAME_SAMPLES],
                };
                state.legs[&turn.leg]
                    .feed
                    .push_keep_newest(&out, MAX_FRAMES * FRAME_SAMPLES, at);
            }
            speaker
        };
        (self.inner.speaker)(&speaker_frame);
    }

    /// The leg's mode, or `None` when it does not exist.
    pub fn mode(&self, leg: LegId) -> Option<LegMode> {
        locked(&self.inner.state).legs.get(&leg.0).map(|l| l.mode)
    }

    /// Apply `change` to the modes under the lock and return the legs whose mode changed. Then
    /// every leg's SIP hold is brought to its mode ([`sync_sip`](Self::sync_sip)), after the
    /// lock is released.
    fn reroute<T>(&self, change: impl FnOnce(&mut State) -> T) -> (T, Vec<(LegId, LegMode)>) {
        let mut state = locked(&self.inner.state);
        let before: Vec<(u64, LegMode)> = state.legs.iter().map(|(i, l)| (*i, l.mode)).collect();
        let result = change(&mut state);
        // All the far ends that come to hear something now do at one time.
        let at = Instant::now();
        let mut changed = Vec::new();
        for (id, was) in before {
            let Some(leg) = state.legs.get(&id) else {
                continue;
            };
            let now = leg.mode;
            if now == was {
                continue;
            }
            changed.push((LegId(id), now));
            if let Some(leg) = state.legs.get_mut(&id) {
                leg.failures = 0;
                leg.not_before = None;
                if now.has_microphone() && !was.has_microphone() {
                    leg.microphone_since = Some(at);
                }
                if now == LegMode::Merged {
                    leg.merged_since = Some(at);
                }
                leg.gate_pictures();
                if now == LegMode::Held {
                    // What was routed before the hold is not sent after it.
                    leg.feed.clear();
                }
            }
        }
        drop(state);
        self.sync_sip();
        (result, changed)
    }

    /// For every leg with a phone and a call: ask the phone for the SIP hold that the mode wants
    /// (held for `Held`, not held for `Private` and `Merged`, nothing for `Idle`). When nothing
    /// is in flight, only if the call's `held` flag differs and the retries are not used up;
    /// otherwise if something else was asked for. A phone event that settles what is in flight
    /// calls this again. The phone takes it at once, so it is asked under the lock: what is asked
    /// last is what is wanted last, whichever threads ask.
    fn sync_sip(&self) {
        let mut state = locked(&self.inner.state);
        for (id, leg) in state.legs.iter_mut() {
            let (Some(phone), Some((call, wanted, held))) = (leg.phone.clone(), leg.wish()) else {
                continue;
            };
            let ask = match leg.in_flight {
                Some((of, asked)) => of == call && asked != wanted,
                None => held != wanted && leg.failures <= RETRIES,
            };
            if !ask {
                continue;
            }
            #[cfg(test)]
            if leg.in_flight.is_none() {
                leg.sent += 1;
            }
            leg.in_flight = Some((call, wanted));
            if let Err(error) = phone.follow(call, wanted, leg.not_before.take()) {
                // Refused: it counts like a `HoldFailed`. A later event or routing change
                // tries again.
                leg.count_failure();
                tracing::warn!(
                    leg = id,
                    hold = wanted,
                    ?error,
                    "the SIP hold did not follow the routing"
                );
            }
        }
    }

    /// A phone event settled (or failed) the command in flight of `leg`.
    fn command_settled(&self, leg: LegId, failed: bool) {
        let gave_up = {
            let mut state = locked(&self.inner.state);
            let Some(l) = state.legs.get_mut(&leg.0) else {
                return;
            };
            if failed {
                l.count_failure();
            } else {
                l.in_flight = None;
                l.failures = 0;
            }
            failed && l.failures > RETRIES
        };
        if gave_up {
            tracing::warn!(
                ?leg,
                "the SIP hold did not follow the routing after retries"
            );
        }
        self.sync_sip();
    }
}

impl Bridge {
    /// The leg's call became active (answered either way): it is focused (`Private`) and every
    /// other leg with a call is held. Call waiting.
    pub fn call_active(&self, leg: LegId) -> Vec<(LegId, LegMode)> {
        self.reroute(|state| {
            if state.legs.contains_key(&leg.0) {
                self.begin_call(state, leg);
            }
        })
        .1
    }

    /// The leg's call was answered, and its media has started. Nothing captured or received
    /// before is for it: what the microphone and the other legs still have queued is dropped.
    /// Nobody else misses it, as every other call is held now.
    fn begin_call(&self, state: &mut State, leg: LegId) {
        make_private(state, leg);
        self.inner.microphone.begin();
        for (id, other) in state.legs.iter_mut() {
            if *id != leg.0 {
                other.received.clear();
            }
        }
    }

    /// Merge the legs into one conference; every other leg with a call is held.
    pub fn merge(&self, legs: &[LegId]) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        self.merged(legs, &[])
    }

    /// [`merge`](Self::merge) of the legs that carry these calls. Every pair is checked before
    /// anything changes: a call that is not its phone's current one (`NoSuchCall`) comes before
    /// one that is not active yet (`Idle`). The same pair given twice counts once.
    pub fn merge_named(
        &self,
        calls: &[(LegId, CallId)],
    ) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        let legs: Vec<LegId> = calls.iter().map(|(leg, _)| *leg).collect();
        self.merged(&legs, calls)
    }

    /// Merge the legs if each of `calls` is the call its leg carries.
    fn merged(
        &self,
        legs: &[LegId],
        calls: &[(LegId, CallId)],
    ) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        let mut wanted: Vec<u64> = legs.iter().map(|l| l.0).collect();
        wanted.sort_unstable();
        wanted.dedup();
        self.command(&wanted, &wanted, |state| {
            let named = |(leg, call): &(LegId, CallId)| {
                let leg = state.legs.get(&leg.0).ok_or(BridgeError::NoSuchLeg)?;
                Ok((leg, *call))
            };
            for pair in calls {
                let (leg, call) = named(pair)?;
                leg.check_current(call)?;
            }
            for pair in calls {
                let (leg, call) = named(pair)?;
                leg.check_carried(call)?;
            }
            for id in &wanted {
                match state.legs.get(id).map(|l| l.mode) {
                    None => return Err(BridgeError::NoSuchLeg),
                    Some(LegMode::Idle) => return Err(BridgeError::Idle),
                    Some(_) => {}
                }
            }
            if wanted.len() < 2 {
                return Err(BridgeError::TooFewLegs);
            }
            for (id, other) in state.legs.iter_mut() {
                if wanted.contains(id) {
                    other.mode = LegMode::Merged;
                } else if other.mode != LegMode::Idle {
                    other.hold_for(&wanted);
                }
            }
            Ok(())
        })
    }
}

impl Bridge {
    /// The leg's call ended: it becomes `Idle` and its received frames are dropped. When it was
    /// merged and one merged leg remains, that leg becomes `Private`. The other legs stay as
    /// they were (a held call is not resumed).
    pub fn call_ended(&self, leg: LegId) -> Vec<(LegId, LegMode)> {
        self.reroute(|state| {
            end_call(state, leg);
        })
        .1
    }

    /// Remove the leg. Returns the changes of the other legs: a merged group left with one leg
    /// makes it `Private`.
    pub fn remove_leg(&self, leg: LegId) -> Vec<(LegId, LegMode)> {
        self.reroute(|state| {
            if let Some(removed) = state.legs.remove(&leg.0)
                && removed.mode == LegMode::Merged
            {
                lone_merged_leg_becomes_private(state);
            }
        })
        .1
    }

    /// Make a held leg `Private` and hold every other leg with a call (a merged group that loses
    /// focus is dissolved). A merged leg is focused like a split: it becomes `Private`.
    pub fn focus(&self, leg: LegId) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        self.focused(leg, None)
    }

    /// [`focus`](Self::focus), if `call` is the call the leg carries. This and the other
    /// `_named` operations check the call in the same step as they change the routing, and
    /// otherwise change nothing: `NoSuchCall` when it is not the current call of the leg's phone
    /// (it has ended, or never was), `Idle` when it is but is not active yet.
    pub fn focus_named(
        &self,
        leg: LegId,
        call: CallId,
    ) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        self.focused(leg, Some(call))
    }

    fn focused(
        &self,
        leg: LegId,
        call: Option<CallId>,
    ) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        self.routed(
            leg,
            call,
            &[leg.0],
            |_| Ok(()),
            |state| make_private(state, leg),
        )
    }

    /// Make a merged leg `Private` and dissolve the rest of its group into `Held`.
    pub fn split(&self, leg: LegId) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        self.split_off(leg, None)
    }

    /// [`split`](Self::split), if `call` is the call the leg carries.
    pub fn split_named(
        &self,
        leg: LegId,
        call: CallId,
    ) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        self.split_off(leg, Some(call))
    }

    fn split_off(
        &self,
        leg: LegId,
        call: Option<CallId>,
    ) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        self.routed(
            leg,
            call,
            &[leg.0],
            |mode| match mode {
                LegMode::Merged => Ok(()),
                _ => Err(BridgeError::NotMerged),
            },
            |state| make_private(state, leg),
        )
    }

    /// Hold the focused (`Private`) leg.
    pub fn hold(&self, leg: LegId) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        self.held(leg, None)
    }

    /// [`hold`](Self::hold), if `call` is the call the leg carries. Unlike
    /// [`hold_call`](Self::hold_call) it takes a leg that is held already.
    pub fn hold_named(
        &self,
        leg: LegId,
        call: CallId,
    ) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        self.held(leg, Some(call))
    }

    fn held(&self, leg: LegId, call: Option<CallId>) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        self.routed(
            leg,
            call,
            &[],
            |mode| match mode {
                LegMode::Merged => Err(BridgeError::Merged),
                _ => Ok(()),
            },
            |state| {
                if let Some(l) = state.legs.get_mut(&leg.0)
                    && l.mode == LegMode::Private
                {
                    l.hold_for(&[]);
                }
            },
        )
    }

    /// Hold the call `call` of the leg's phone: [`hold`](Self::hold) of a `Private` leg, refused
    /// when the leg is held already (`WrongState`) or `call` is not the call it carries. The call
    /// is checked and the leg held in one step. From the return on, no frame of the microphone
    /// goes into the leg's feed and no picture into the one its phone sends from, whatever the
    /// far end answers on SIP, until a routing that names the leg (`resume_call`, `focus`,
    /// `merge`) or the end of the call. When the SIP hold has failed, a held leg takes the hold
    /// again: it tries SIP again and changes nothing else.
    pub fn hold_call(
        &self,
        leg: LegId,
        call: CallId,
    ) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        self.routed_call(
            leg,
            call,
            &[],
            |leg| match leg.mode {
                LegMode::Private => Ok(()),
                LegMode::Merged => Err(BridgeError::Merged),
                LegMode::Held if leg.behind() => Ok(()),
                LegMode::Held => Err(BridgeError::WrongState),
                LegMode::Idle => Err(BridgeError::Idle),
            },
            |state| {
                if let Some(l) = state.legs.get_mut(&leg.0) {
                    l.hold_for(&[]);
                }
            },
        )
    }

    /// Resume the call `call` of the leg's phone: [`focus`](Self::focus) of a `Held` leg, refused
    /// when the leg is not held (`WrongState`) or `call` is not the call it carries. When the
    /// SIP resume has failed, a `Private` leg takes the resume again, as `hold_call` the hold.
    pub fn resume_call(
        &self,
        leg: LegId,
        call: CallId,
    ) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        self.routed_call(
            leg,
            call,
            &[leg.0],
            |leg| match leg.mode {
                LegMode::Held => Ok(()),
                LegMode::Private if leg.behind() => Ok(()),
                LegMode::Private | LegMode::Merged => Err(BridgeError::WrongState),
                LegMode::Idle => Err(BridgeError::Idle),
            },
            |state| make_private(state, leg),
        )
    }

    /// Check, under one lock, that `call` is the call the leg carries and is still up at its
    /// phone, then `check` the leg, then apply `change`.
    fn routed_call(
        &self,
        leg: LegId,
        call: CallId,
        focus: &[u64],
        check: impl FnOnce(&Leg) -> Result<(), BridgeError>,
        change: impl FnOnce(&mut State),
    ) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        self.command(&[leg.0], focus, |state| {
            let l = state.legs.get(&leg.0).ok_or(BridgeError::NoSuchCall)?;
            let phone = l.phone.as_ref().ok_or(BridgeError::NoSuchCall)?;
            if phone.state().call(call).is_none() {
                return Err(BridgeError::NoSuchCall);
            }
            // It is there, but rings (or its answer has not reached the Bridge).
            if l.call != Some(call) {
                return Err(BridgeError::Idle);
            }
            check(l)?;
            change(state);
            Ok(())
        })
    }

    /// Apply a command that names the legs `named`, and gives the legs `focus` (in order) the
    /// focus. When it is accepted, a SIP hold or resume that has failed is tried again if the
    /// command was for that leg: it names it; or it is the focus or the merge that holds it,
    /// given again, and changes no mode. A leg whose mode changes starts anew anyway.
    fn command(
        &self,
        named: &[u64],
        focus: &[u64],
        change: impl FnOnce(&mut State) -> Result<(), BridgeError>,
    ) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        let (result, changed) = self.reroute(|state| {
            let modes =
                |state: &State| -> Vec<LegMode> { state.legs.values().map(|l| l.mode).collect() };
            let before = modes(state);
            change(state)?;
            let again = !focus.is_empty() && modes(state) == before;
            for (id, leg) in state.legs.iter_mut() {
                let held_by_it = again && leg.mode == LegMode::Held && leg.held_for == focus;
                if (named.contains(id) || held_by_it) && leg.behind() {
                    leg.failures = 0;
                    leg.not_before = leg.failed_at.map(|at| at + RETRY_DISTANCE);
                }
            }
            Ok(())
        });
        result.map(|()| changed)
    }

    /// Check that the leg exists, carries `call` (when one is named) and has a call, then
    /// `check` its mode, then apply `change`.
    fn routed(
        &self,
        leg: LegId,
        call: Option<CallId>,
        focus: &[u64],
        check: impl FnOnce(LegMode) -> Result<(), BridgeError>,
        change: impl FnOnce(&mut State),
    ) -> Result<Vec<(LegId, LegMode)>, BridgeError> {
        self.command(&[leg.0], focus, |state| {
            let l = state.legs.get(&leg.0).ok_or(BridgeError::NoSuchLeg)?;
            if let Some(call) = call {
                l.check_current(call)?;
                l.check_carried(call)?;
            }
            let mode = l.mode;
            if mode == LegMode::Idle {
                return Err(BridgeError::Idle);
            }
            check(mode)?;
            change(state);
            Ok(())
        })
    }
}

fn make_private(state: &mut State, leg: LegId) {
    for (id, other) in state.legs.iter_mut() {
        if *id == leg.0 {
            other.mode = LegMode::Private;
        } else if other.mode != LegMode::Idle {
            other.hold_for(&[leg.0]);
        }
    }
}

fn end_call(state: &mut State, leg: LegId) {
    let Some(ended) = state.legs.get_mut(&leg.0) else {
        return;
    };
    ended.call = None;
    ended.received.clear();
    let was = std::mem::replace(&mut ended.mode, LegMode::Idle);
    if was == LegMode::Merged {
        lone_merged_leg_becomes_private(state);
    }
}

fn lone_merged_leg_becomes_private(state: &mut State) {
    let mut merged = state
        .legs
        .values_mut()
        .filter(|l| l.mode == LegMode::Merged);
    if let (Some(only), None) = (merged.next(), merged.next()) {
        only.mode = LegMode::Private;
    }
}

impl Bridge {
    /// Give the leg its phone: the SIP hold of its current call follows the leg's mode from now
    /// on, and a call it already has is brought to the mode at once. The Bridge keeps the handle until the leg is removed or the Bridge is dropped. A leg
    /// that does not exist drops the handle.
    pub fn attach(&self, leg: LegId, phone: PhoneHandle) {
        if let Some(l) = locked(&self.inner.state).legs.get_mut(&leg.0) {
            l.phone = Some(phone);
            l.gate_pictures();
        }
        self.sync_sip();
    }

    /// An event of the phone of `leg`; the owner of the phone's event receiver forwards every
    /// one. An answer is [`call_active`](Self::call_active), the end of a call is
    /// [`call_ended`](Self::call_ended); a hold, a resume or a failure of one settles the command
    /// in flight and the SIP hold is brought to the leg's mode again (a failure is retried at most
    /// twice, then logged and left). An answer that is told again, and the end of a call other
    /// than the one that is up, change nothing, and neither do the other events. Returns the
    /// changes of mode.
    pub fn phone_event(&self, leg: LegId, event: &PhoneEvent) -> Vec<(LegId, LegMode)> {
        match event {
            PhoneEvent::Answered { call, .. } => {
                self.reroute(|state| {
                    let Some(l) = state.legs.get_mut(&leg.0) else {
                        return;
                    };
                    // Told again: it may have been held since.
                    if l.call == Some(*call) {
                        return;
                    }
                    l.call = Some(*call);
                    l.settle_quietly();
                    self.begin_call(state, leg);
                })
                .1
            }
            PhoneEvent::Ended { call, .. } => {
                self.reroute(|state| {
                    let Some(l) = state.legs.get_mut(&leg.0) else {
                        return;
                    };
                    // A dial that came too late ends while another call is up.
                    if l.call.is_some_and(|up| up != *call) {
                        return;
                    }
                    l.settle_quietly();
                    end_call(state, leg);
                })
                .1
            }
            PhoneEvent::Held { .. } | PhoneEvent::Resumed { .. } => {
                self.command_settled(leg, false);
                Vec::new()
            }
            PhoneEvent::HoldFailed { .. } => {
                self.command_settled(leg, true);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

impl Leg {
    /// A new call or the end of one: what was in flight for the old call is moot.
    fn settle_quietly(&mut self) {
        self.in_flight = None;
        self.failures = 0;
        (self.failed_at, self.not_before) = (None, None);
    }
}

/// Take the events of the phone attached to `leg`, give each to the Bridge
/// ([`Bridge::phone_event`]) and then pass it on: the receiver returned carries every event, in
/// order, and ends when the phone's does. The task holds the Bridge only weakly, so it does not
/// keep the phone alive: dropping the Bridge drops the phone's handle, the phone stops and its
/// events end. Needs a tokio runtime.
pub async fn forward_events(
    bridge: Bridge,
    leg: LegId,
    mut events: mpsc::UnboundedReceiver<PhoneEvent>,
) -> mpsc::UnboundedReceiver<PhoneEvent> {
    let weak = Arc::downgrade(&bridge.inner);
    drop(bridge);
    let (passed_on, out) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if let Some(inner) = weak.upgrade() {
                Bridge { inner }.phone_event(leg, &event);
            }
            // A reader that has gone does not stop the routing.
            let _ = passed_on.send(event);
        }
    });
    out
}

/// Runs [`Bridge::tick`] every 20 ms on its own thread until dropped.
pub struct BridgeClock {
    stop: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl Bridge {
    /// Start a thread that calls [`Bridge::tick`] every 20 ms. Ticks that came late (a phone that
    /// is locked wakes the thread up to some 50 ms late) are made up for, at most two at once;
    /// what a longer stall missed is skipped. The speaker runs on this thread and must not
    /// block. The thread holds the bridge only weakly, so it ends when the last clone is
    /// dropped; dropping the clock stops and joins it.
    pub fn start_clock(&self) -> BridgeClock {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let weak = Arc::downgrade(&self.inner);
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            let (stopped, wake) = &*flag;
            let mut deadline = Instant::now() + TICK;
            loop {
                let mut guard = locked(stopped);
                while !*guard {
                    let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                        break;
                    };
                    guard = wake
                        .wait_timeout(guard, left)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
                if *guard {
                    return;
                }
                drop(guard);
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                Bridge { inner }.tick();
                deadline = next_deadline(deadline, Instant::now());
            }
        });
        BridgeClock {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for BridgeClock {
    fn drop(&mut self) {
        *locked(&self.stop.0) = true;
        self.stop.1.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisesip_audio::tone::{TONE_ABSENT, TONE_PRESENT, Tone, tone_power};

    const AMPLITUDE: i16 = 8000;

    fn collector() -> (AudioTap, Arc<Mutex<Vec<i16>>>) {
        let out = Arc::new(Mutex::new(Vec::new()));
        let sink = out.clone();
        let tap: AudioTap = Arc::new(move |frame: &Frame| locked(&sink).extend_from_slice(frame));
        (tap, out)
    }

    fn drain(feed: &AudioFeed, frames: usize) -> Vec<i16> {
        (0..frames).flat_map(|_| feed.next_frame()).collect()
    }

    /// The Goertzel power at `hz` in the last 400 ms.
    fn power(samples: &[i16], hz: u32) -> f64 {
        tone_power(&samples[samples.len() - 3200..], hz, 8000)
    }

    #[test]
    fn merged_legs_hear_each_other_and_the_microphone_but_not_themselves() {
        let (speaker, heard) = collector();
        let bridge = Bridge::new(speaker);
        let legs: Vec<BridgeLeg> = (0..4).map(|_| bridge.add_leg()).collect();
        for leg in &legs[..3] {
            bridge.call_active(leg.id);
        }
        bridge.call_active(legs[3].id);
        bridge.merge(&[legs[0].id, legs[1].id, legs[2].id]).unwrap();
        // Leg 3 became Private by call_active; merging held it.
        assert_eq!(bridge.mode(legs[3].id), Some(LegMode::Held));
        let mut tones = [600, 800, 1200].map(|hz| Tone::new(hz, 8000, AMPLITUDE));
        let mut microphone = Tone::new(1000, 8000, AMPLITUDE);
        let mut out: Vec<Vec<i16>> = vec![Vec::new(); 4];
        for _ in 0..25 {
            for (tone, leg) in tones.iter_mut().zip(&legs) {
                let mut frame = [0i16; FRAME_SAMPLES];
                tone.fill(&mut frame);
                (leg.tap)(&frame);
            }
            let mut frame = [0i16; FRAME_SAMPLES];
            microphone.fill(&mut frame);
            bridge.microphone().push(&frame);
            bridge.tick();
            for (leg, out) in legs.iter().zip(&mut out) {
                out.extend(drain(&leg.feed, 1));
            }
        }
        let own = [600, 800, 1200];
        for (i, samples) in out[..3].iter().enumerate() {
            for hz in [600, 800, 1200, 1000] {
                let p = power(samples, hz);
                if hz == own[i] {
                    assert!(p < TONE_ABSENT, "leg {i} hears its own {hz}: {p}");
                } else {
                    assert!(p > TONE_PRESENT, "leg {i} misses {hz}: {p}");
                }
                println!("MEASURED leg {i} {hz} Hz = {p}");
            }
        }
        assert!(out[3].iter().all(|s| *s == 0), "the held leg is not silent");
        let speaker = locked(&heard).clone();
        assert_eq!(speaker.len(), 25 * FRAME_SAMPLES);
        for hz in [600, 800, 1200] {
            let p = power(&speaker, hz);
            assert!(p > TONE_PRESENT, "speaker misses {hz}: {p}");
            println!("MEASURED speaker {hz} Hz = {p}");
        }
        let p = power(&speaker, 1000);
        assert!(p < TONE_ABSENT, "speaker hears the microphone: {p}");
        println!("MEASURED speaker 1000 Hz = {p}");
    }

    #[test]
    fn a_leg_with_its_microphone_muted_hears_the_others_but_not_the_microphone() {
        let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
        let legs: Vec<BridgeLeg> = (0..3).map(|_| bridge.add_leg()).collect();
        for leg in &legs {
            bridge.call_active(leg.id);
        }
        bridge.merge(&[legs[0].id, legs[1].id, legs[2].id]).unwrap();
        bridge.set_microphone_muted(legs[0].id, true);
        let mut tones = [600, 800, 1200].map(|hz| Tone::new(hz, 8000, AMPLITUDE));
        let mut microphone = Tone::new(1000, 8000, AMPLITUDE);
        let mut out: Vec<Vec<i16>> = vec![Vec::new(); 3];
        for _ in 0..25 {
            for (tone, leg) in tones.iter_mut().zip(&legs) {
                let mut frame = [0i16; FRAME_SAMPLES];
                tone.fill(&mut frame);
                (leg.tap)(&frame);
            }
            let mut frame = [0i16; FRAME_SAMPLES];
            microphone.fill(&mut frame);
            bridge.microphone().push(&frame);
            bridge.tick();
            for (leg, out) in legs.iter().zip(&mut out) {
                out.extend(drain(&leg.feed, 1));
            }
        }
        for hz in [800, 1200] {
            let p = power(&out[0], hz);
            assert!(p > TONE_PRESENT, "A misses {hz}: {p}");
        }
        let p = power(&out[0], 1000);
        assert!(p < TONE_ABSENT, "A hears the microphone: {p}");
        for (i, own) in [(1, 800), (2, 1200)] {
            let p = power(&out[i], 1000);
            assert!(p > TONE_PRESENT, "leg {i} misses the microphone: {p}");
            let p = power(&out[i], 600);
            assert!(p > TONE_PRESENT, "leg {i} misses A's 600: {p}");
            let p = power(&out[i], own);
            assert!(p < TONE_ABSENT, "leg {i} hears itself: {p}");
        }
        // Unmuted again: A hears the microphone.
        bridge.set_microphone_muted(legs[0].id, false);
        let mut tail = Vec::new();
        for _ in 0..25 {
            let mut frame = [0i16; FRAME_SAMPLES];
            microphone.fill(&mut frame);
            bridge.microphone().push(&frame);
            bridge.tick();
            tail.extend(drain(&legs[0].feed, 1));
        }
        let p = power(&tail, 1000);
        assert!(
            p > TONE_PRESENT,
            "A misses the microphone after unmuting: {p}"
        );
    }

    #[derive(Clone, Copy, Debug)]
    enum Op {
        CallActive(u64),
        CallEnded(u64),
        Focus(u64),
        Merge(&'static [u64]),
        Split(u64),
        Hold(u64),
        Remove(u64),
    }

    type Changes = Vec<(u64, LegMode)>;

    /// A bridge whose legs 0.. have the given modes.
    fn bridge_in(modes: &[LegMode]) -> Bridge {
        let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
        for mode in modes {
            let leg = bridge.add_leg();
            locked(&bridge.inner.state)
                .legs
                .get_mut(&leg.id.0)
                .unwrap()
                .mode = *mode;
        }
        bridge
    }

    fn modes_of(bridge: &Bridge) -> Vec<LegMode> {
        locked(&bridge.inner.state)
            .legs
            .values()
            .map(|l| l.mode)
            .collect()
    }

    fn run(bridge: &Bridge, op: Op) -> Result<Changes, BridgeError> {
        let id = LegId;
        let ids = |legs: &[u64]| legs.iter().map(|l| LegId(*l)).collect::<Vec<_>>();
        let changes = match op {
            Op::CallActive(l) => Ok(bridge.call_active(id(l))),
            Op::CallEnded(l) => Ok(bridge.call_ended(id(l))),
            Op::Focus(l) => bridge.focus(id(l)),
            Op::Merge(legs) => bridge.merge(&ids(legs)),
            Op::Split(l) => bridge.split(id(l)),
            Op::Hold(l) => bridge.hold(id(l)),
            Op::Remove(l) => Ok(bridge.remove_leg(id(l))),
        };
        changes.map(|c| c.into_iter().map(|(l, m)| (l.0, m)).collect())
    }

    #[test]
    fn every_routing_operation_gives_exactly_the_listed_changes_or_error() {
        use LegMode::{Held as H, Idle as I, Merged as M, Private as P};
        use Op::*;
        #[rustfmt::skip]
        type Row = (&'static [LegMode], Op, Result<Changes, BridgeError>, &'static [LegMode]);
        let table: Vec<Row> = vec![
            (&[I, I], CallActive(0), Ok(vec![(0, P)]), &[P, I]),
            (&[P, I], CallActive(1), Ok(vec![(0, H), (1, P)]), &[H, P]),
            (
                &[M, M, I],
                CallActive(2),
                Ok(vec![(0, H), (1, H), (2, P)]),
                &[H, H, P],
            ),
            (&[P, H], CallActive(9), Ok(vec![]), &[P, H]),
            (&[P, H], CallEnded(0), Ok(vec![(0, I)]), &[I, H]),
            (&[M, M, M], CallEnded(0), Ok(vec![(0, I)]), &[I, M, M]),
            (
                &[M, M, H],
                CallEnded(0),
                Ok(vec![(0, I), (1, P)]),
                &[I, P, H],
            ),
            (&[I, H], CallEnded(0), Ok(vec![]), &[I, H]),
            (&[P, H], Focus(1), Ok(vec![(0, H), (1, P)]), &[H, P]),
            (
                &[M, M, H],
                Focus(2),
                Ok(vec![(0, H), (1, H), (2, P)]),
                &[H, H, P],
            ),
            (&[M, M, H], Focus(0), Ok(vec![(0, P), (1, H)]), &[P, H, H]),
            (&[P, H], Focus(0), Ok(vec![]), &[P, H]),
            (&[I, P], Focus(0), Err(BridgeError::Idle), &[I, P]),
            (&[P], Focus(9), Err(BridgeError::NoSuchLeg), &[P]),
            (
                &[P, H, H, I],
                Merge(&[0, 1, 2]),
                Ok(vec![(0, M), (1, M), (2, M)]),
                &[M, M, M, I],
            ),
            (
                &[H, H, P],
                Merge(&[0, 1]),
                Ok(vec![(0, M), (1, M), (2, H)]),
                &[M, M, H],
            ),
            (
                &[M, M, H],
                Merge(&[1, 2]),
                Ok(vec![(0, H), (2, M)]),
                &[H, M, M],
            ),
            (&[P, H], Merge(&[0]), Err(BridgeError::TooFewLegs), &[P, H]),
            (
                &[P, H],
                Merge(&[1, 1]),
                Err(BridgeError::TooFewLegs),
                &[P, H],
            ),
            (&[P, I], Merge(&[0, 1]), Err(BridgeError::Idle), &[P, I]),
            (
                &[P, H],
                Merge(&[0, 9]),
                Err(BridgeError::NoSuchLeg),
                &[P, H],
            ),
            (
                &[M, M, M],
                Split(0),
                Ok(vec![(0, P), (1, H), (2, H)]),
                &[P, H, H],
            ),
            (&[P, H], Split(0), Err(BridgeError::NotMerged), &[P, H]),
            (&[I, H], Split(0), Err(BridgeError::Idle), &[I, H]),
            (&[P], Split(9), Err(BridgeError::NoSuchLeg), &[P]),
            (&[P, H], Hold(0), Ok(vec![(0, H)]), &[H, H]),
            (&[H, P], Hold(0), Ok(vec![]), &[H, P]),
            (&[M, M], Hold(0), Err(BridgeError::Merged), &[M, M]),
            (&[I, P], Hold(0), Err(BridgeError::Idle), &[I, P]),
            (&[P], Hold(9), Err(BridgeError::NoSuchLeg), &[P]),
            (&[M, M, H], Remove(0), Ok(vec![(1, P)]), &[P, H]),
            (&[M, M, M], Remove(0), Ok(vec![]), &[M, M]),
            (&[P, H], Remove(0), Ok(vec![]), &[H]),
            (&[P, H], Remove(9), Ok(vec![]), &[P, H]),
        ];
        for (before, op, expected, after) in table {
            let bridge = bridge_in(before);
            assert_eq!(run(&bridge, op), expected, "{before:?} {op:?}");
            assert_eq!(modes_of(&bridge), after, "{before:?} {op:?}");
        }
    }

    #[test]
    fn full_scale_samples_of_both_signs_saturate_instead_of_wrapping() {
        for level in [i16::MAX, i16::MIN] {
            let (speaker, heard) = collector();
            let bridge = Bridge::new(speaker);
            let legs: Vec<BridgeLeg> = (0..2).map(|_| bridge.add_leg()).collect();
            bridge.call_active(legs[0].id);
            bridge.call_active(legs[1].id);
            bridge.merge(&[legs[0].id, legs[1].id]).unwrap();
            for leg in &legs {
                (leg.tap)(&[level; FRAME_SAMPLES]);
            }
            bridge.microphone().push(&[level; FRAME_SAMPLES]);
            bridge.tick();
            for leg in &legs {
                assert_eq!(
                    drain(&leg.feed, 1),
                    vec![level; FRAME_SAMPLES],
                    "leg at {level}"
                );
            }
            assert_eq!(
                *locked(&heard),
                vec![level; FRAME_SAMPLES],
                "speaker at {level}"
            );
        }
    }

    #[test]
    fn the_clock_makes_up_for_two_late_ticks_and_skips_the_rest() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        for (now, next) in [(0, 20), (20, 20), (50, 20), (60, 20), (61, 21), (220, 180)] {
            assert_eq!(
                next_deadline(start, start + ms(now)),
                start + ms(next),
                "at {now} ms"
            );
        }
    }

    /// A phone that is locked wakes our thread late, again and again: the far ends take a frame every 20 ms all the
    /// same, and hear silence for each one that is missing.
    #[test]
    fn the_clock_makes_up_for_ticks_that_came_a_little_late() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let counted = calls.clone();
        let speaker: AudioTap = Arc::new(move |_: &Frame| {
            let count = {
                let mut calls = locked(&counted);
                calls.push(Instant::now());
                calls.len()
            };
            // Every third tick holds the thread for 50 ms: the next one is 30 ms late.
            if count.is_multiple_of(3) {
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let bridge = Bridge::new(speaker);
        let clock = bridge.start_clock();
        // How long the machine holds up a thread that wants to run as often: the clock's excuse.
        let (start, mut held_up, mut last) = (Instant::now(), Duration::ZERO, Instant::now());
        while start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(TICK);
            held_up += last.elapsed().saturating_sub(TICK * 2);
            last = Instant::now();
        }
        drop(clock);
        let calls = locked(&calls);
        let took = *calls.last().unwrap() - calls[0];
        // The machine may hold the thread for longer than the clock makes up for (two ticks): those
        // ticks are skipped, and not missing.
        let made_up = TICK * (1 + CATCH_UP);
        let skipped: Duration = calls
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).saturating_sub(made_up))
            .sum();
        // A clock that stalls by itself for 250 ms each second skips 380 ms here.
        assert!(
            skipped <= TICK * 10 + held_up * 3,
            "{skipped:?} skipped, and the machine held up another thread for {held_up:?}"
        );
        let due = (took - skipped).as_millis() as usize / 20 + 1;
        assert!(
            calls.len() + 5 >= due,
            "{} ticks in {took:?} with {skipped:?} skipped, {due} were due",
            calls.len()
        );
    }

    #[test]
    fn the_clock_ticks_every_20_ms_skips_a_stall_and_stops_when_dropped() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let speaker: AudioTap = Arc::new(move |_: &Frame| {
            if counted.fetch_add(1, Ordering::SeqCst) == 20 {
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        let bridge = Bridge::new(speaker);
        let leg = bridge.add_leg();
        bridge.call_active(leg.id);
        let clock = bridge.start_clock();
        let running = Arc::new(AtomicBool::new(true));
        let feeder = {
            let (running, tap) = (running.clone(), leg.tap.clone());
            std::thread::spawn(move || {
                let mut next = Instant::now();
                while running.load(Ordering::SeqCst) {
                    tap(&[1000; FRAME_SAMPLES]);
                    next += TICK;
                    std::thread::sleep(next.saturating_duration_since(Instant::now()));
                }
            })
        };
        let started = Instant::now();
        let mut deepest = 0;
        while started.elapsed() < Duration::from_secs(2) {
            bridge.microphone().push(&[500; FRAME_SAMPLES]);
            deepest = deepest.max(leg.feed.queued());
            deepest = deepest
                .max(locked(&bridge.inner.state).legs[&leg.id.0].received.len() * FRAME_SAMPLES);
            std::thread::sleep(Duration::from_millis(3));
        }
        running.store(false, Ordering::SeqCst);
        feeder.join().unwrap();
        drop(clock);
        let total = calls.load(Ordering::SeqCst);
        println!("MEASURED clock calls = {total}, deepest = {deepest} samples");
        assert!((85..=95).contains(&total), "speaker called {total} times");
        assert!(
            deepest <= MAX_FRAMES * FRAME_SAMPLES,
            "a queue held {deepest} samples"
        );
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            total,
            "the clock ticked after it was dropped"
        );
    }

    #[test]
    fn a_private_legs_received_tone_reaches_the_speaker() {
        let (speaker, heard) = collector();
        let bridge = Bridge::new(speaker);
        let leg = bridge.add_leg();
        bridge.call_active(leg.id);
        assert_eq!(bridge.mode(leg.id), Some(LegMode::Private));
        let mut tone = Tone::new(700, 8000, AMPLITUDE);
        for _ in 0..25 {
            let mut frame = [0i16; FRAME_SAMPLES];
            tone.fill(&mut frame);
            (leg.tap)(&frame);
            bridge.tick();
        }
        let speaker = locked(&heard).clone();
        let p = power(&speaker, 700);
        assert!(
            p > TONE_PRESENT,
            "the speaker misses the private leg's 700 Hz: {p}"
        );
    }

    fn answered_event(call: u64) -> PhoneEvent {
        PhoneEvent::Answered {
            call: CallId(call),
            video: false,
        }
    }

    #[test]
    fn a_hold_leaves_none_of_the_microphone_waiting_to_be_sent() {
        let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
        let leg = bridge.add_leg();
        bridge.call_active(leg.id);
        for _ in 0..MAX_FRAMES {
            bridge.microphone().push(&[500; FRAME_SAMPLES]);
            bridge.tick();
        }
        bridge.microphone().push(&[500; FRAME_SAMPLES]);
        assert_eq!(leg.feed.queued(), MAX_FRAMES * FRAME_SAMPLES);
        bridge.hold(leg.id).unwrap();
        assert_eq!(leg.feed.queued(), 0, "microphone left in the feed");
        bridge.tick();
        assert_eq!(drain(&leg.feed, 2), vec![0; 2 * FRAME_SAMPLES]);
    }

    /// Run `one` and `other` at the same time: as often as `rounds` begins with, and on for 5 s or
    /// up to its end; `after` each time when both are over. `one` starts at another moment of `other` each time, all through it.
    /// They wait for each other asleep, but for the last moment before the start: a thread that spins until
    /// another has done something keeps it from doing it on a busy machine.
    fn race(
        rounds: std::ops::Range<u32>,
        mut one: impl FnMut(u32),
        other: impl Fn() + Sync,
        mut after: impl FnMut(),
    ) {
        use std::sync::atomic::{AtomicU32, Ordering};
        // When one side panics its end is dropped, and the other does not wait for ever.
        let (start, started) = std::sync::mpsc::channel();
        let (end, ended) = std::sync::mpsc::channel();
        // The round that `other` is awake for: how long it takes to wake is not left to chance.
        let awake = AtomicU32::new(u32::MAX);
        // How long `other` takes when nothing holds it up.
        let alone = (0..20).map(|_| {
            let begun = Instant::now();
            other();
            let took = begun.elapsed();
            one(0);
            after();
            took
        });
        let alone = alone.min().unwrap();
        std::thread::scope(|scope| {
            let (other, up) = (&other, &awake);
            scope.spawn(move || {
                while let Ok(round) = started.recv() {
                    up.store(round, Ordering::SeqCst);
                    other();
                    end.send(()).unwrap();
                }
            });
            // Dropped before the scope waits for the other thread.
            let start = start;
            let until = Instant::now() + Duration::from_secs(5);
            for round in
                (0..rounds.end).take_while(|round| *round < rounds.start || Instant::now() < until)
            {
                start.send(round).unwrap();
                let spin = |limit: Duration, over: &dyn Fn() -> bool| {
                    let begun = Instant::now();
                    while !over() && begun.elapsed() < limit {
                        std::hint::spin_loop();
                    }
                };
                let up = || awake.load(Ordering::SeqCst) == round;
                spin(Duration::from_micros(200), &up);
                spin(alone * (round % 64) / 64, &|| false);
                one(round);
                ended.recv().unwrap();
                after();
            }
        });
    }

    /// A tick that runs while the hold is accepted must not send the microphone after it.
    #[test]
    fn no_tick_sends_the_microphone_after_a_hold_was_accepted() {
        let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
        // A tick serves these legs first: a hold can come between its look at the modes and
        // what it sends to the leg.
        let _others: Vec<BridgeLeg> = (0..32).map(|_| bridge.add_leg()).collect();
        let leg = bridge.add_leg();
        bridge.call_active(leg.id);
        let ready = || {
            bridge.focus(leg.id).unwrap();
            bridge.microphone().push(&[500; FRAME_SAMPLES]);
        };
        ready();
        let mut leaked = 0;
        race(
            10_000..40_000,
            |_| drop(bridge.hold(leg.id).unwrap()),
            || bridge.tick(),
            || {
                while leg.feed.queued() > 0 {
                    leaked += usize::from(leg.feed.next_frame().iter().any(|s| *s != 0));
                }
                ready();
            },
        );
        assert_eq!(leaked, 0, "frames of the microphone sent after a hold");
    }

    const OLD: [i16; FRAME_SAMPLES] = [700; FRAME_SAMPLES];
    const NEW: [i16; FRAME_SAMPLES] = [500; FRAME_SAMPLES];

    #[test]
    fn an_answered_call_gets_no_sound_from_before_its_answer() {
        let silence = [0; FRAME_SAMPLES];
        for told in [false, true] {
            let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
            let (leg, other) = (bridge.add_leg(), bridge.add_leg());
            bridge.call_active(other.id);
            bridge.microphone().push(&OLD.repeat(10));
            for _ in 0..MAX_FRAMES {
                (other.tap)(&OLD);
            }
            match told {
                true => bridge.phone_event(leg.id, &answered_event(1)),
                false => bridge.call_active(leg.id),
            };
            // Merged at once, as it can be: the other call's far end comes in too.
            bridge.merge(&[leg.id, other.id]).unwrap();
            bridge.tick();
            assert_eq!(leg.feed.next_frame(), silence, "told {told}: old sound");
            (other.tap)(&NEW);
            bridge.microphone().push(&NEW);
            bridge.tick();
            assert_eq!(leg.feed.next_frame(), [1000; FRAME_SAMPLES], "told {told}");
            // The same answer again is not another start.
            bridge.microphone().push(&NEW);
            if told {
                bridge.phone_event(leg.id, &answered_event(1));
                bridge.tick();
                assert_eq!(leg.feed.next_frame(), NEW);
            }
        }
    }

    /// What its own far end has sent since its media started is not old.
    #[test]
    fn an_answer_drops_nothing_of_what_the_call_itself_has_received() {
        let (speaker, heard) = collector();
        let bridge = Bridge::new(speaker);
        let leg = bridge.add_leg();
        (leg.tap)(&NEW);
        bridge.phone_event(leg.id, &answered_event(1));
        bridge.tick();
        assert_eq!(*locked(&heard), NEW);
    }

    /// While a tick waits for the routing, a call is answered or its media starts: the tick has
    /// begun before, and gives that call nothing.
    #[test]
    fn a_tick_that_began_before_an_answer_or_a_media_start_gives_the_call_nothing() {
        for answered in [true, false] {
            let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
            let leg = bridge.add_leg();
            if !answered {
                bridge.call_active(leg.id);
            }
            bridge.microphone().push(&OLD);
            std::thread::scope(|scope| {
                let mut state = locked(&bridge.inner.state);
                let tick = scope.spawn(|| bridge.tick());
                std::thread::sleep(Duration::from_millis(100));
                match answered {
                    true => bridge.begin_call(&mut state, leg.id),
                    false => leg.feed.begin(),
                }
                drop(state);
                tick.join().unwrap();
            });
            assert_eq!(
                leg.feed.next_frame(),
                [0; FRAME_SAMPLES],
                "answered {answered}"
            );
        }
    }

    /// How a far end comes to hear the microphone. Legs: 0 is the one that does, 1 and 2 others.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Gains {
        Focus,
        Merge,
        /// The third of a conference, which the first two are in.
        JoinsLate,
        Unmute,
        UnmuteMerged,
        /// Its hold is undone at once.
        HoldUndone,
        /// Unmuted while held, and focused then.
        UnmutedThenFocus,
        /// Focus goes to another, and back.
        TwoFocuses,
        /// Muted and unmuted again, at once.
        MuteUnmute,
        /// Its far end lets us send again.
        MediaResumes,
    }

    impl Gains {
        const ALL: [Gains; 10] = [
            Gains::Focus,
            Gains::Merge,
            Gains::JoinsLate,
            Gains::Unmute,
            Gains::UnmuteMerged,
            Gains::HoldUndone,
            Gains::UnmutedThenFocus,
            Gains::TwoFocuses,
            Gains::MuteUnmute,
            Gains::MediaResumes,
        ];

        /// Before the sound that leg 0 may not get.
        fn prepare(self, bridge: &Bridge, legs: &[LegId]) {
            match self {
                Gains::Focus | Gains::Merge | Gains::HoldUndone | Gains::TwoFocuses => {}
                Gains::JoinsLate => drop(bridge.merge(&legs[1..]).unwrap()),
                Gains::Unmute => drop(bridge.focus(legs[0]).unwrap()),
                Gains::UnmuteMerged => drop(bridge.merge(legs).unwrap()),
                Gains::UnmutedThenFocus => {}
                Gains::MuteUnmute | Gains::MediaResumes => drop(bridge.focus(legs[0]).unwrap()),
            }
            let muted = [Gains::Unmute, Gains::UnmuteMerged, Gains::UnmutedThenFocus];
            bridge.set_microphone_muted(legs[0], muted.contains(&self));
        }

        fn command(self, bridge: &Bridge, legs: &[LegId], feed: &AudioFeed) {
            match self {
                Gains::Focus => drop(bridge.focus(legs[0]).unwrap()),
                Gains::Merge => drop(bridge.merge(&legs[..2]).unwrap()),
                Gains::JoinsLate => drop(bridge.merge(legs).unwrap()),
                Gains::Unmute | Gains::UnmuteMerged => {
                    bridge.set_microphone_muted(legs[0], false);
                }
                Gains::HoldUndone => {
                    bridge.focus(legs[0]).unwrap();
                    bridge.hold(legs[0]).unwrap();
                    bridge.focus(legs[0]).unwrap();
                }
                Gains::UnmutedThenFocus => {
                    bridge.set_microphone_muted(legs[0], false);
                    bridge.focus(legs[0]).unwrap();
                }
                Gains::TwoFocuses => {
                    bridge.focus(legs[0]).unwrap();
                    bridge.focus(legs[1]).unwrap();
                    bridge.focus(legs[0]).unwrap();
                }
                Gains::MuteUnmute => {
                    bridge.set_microphone_muted(legs[0], true);
                    bridge.set_microphone_muted(legs[0], false);
                }
                Gains::MediaResumes => feed.begin(),
            }
        }
    }

    /// Three legs with calls; the last of them has the focus.
    fn three_legs() -> (Bridge, Vec<BridgeLeg>, Vec<LegId>) {
        let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
        let legs: Vec<BridgeLeg> = (0..3).map(|_| bridge.add_leg()).collect();
        let ids: Vec<LegId> = legs.iter().map(|leg| leg.id).collect();
        ids.iter().for_each(|id| drop(bridge.call_active(*id)));
        (bridge, legs, ids)
    }

    /// The time of a push that is still being converted.
    fn earlier() -> Instant {
        let at = Instant::now();
        std::thread::sleep(Duration::from_millis(1));
        at
    }

    /// Whatever is queued when a far end comes to hear the microphone, up to all that fits, it
    /// hears none of it, not even within one frame; what is new comes right behind.
    #[test]
    fn a_far_end_that_comes_to_hear_the_microphone_hears_nothing_from_before() {
        let mut wrong = Vec::new();
        for gains in Gains::ALL {
            // In samples. With all that fits, what is pushed later takes the place of the oldest.
            for backlog in [0, 60, 160, 1_440, 1_600] {
                let (bridge, legs, ids) = three_legs();
                gains.prepare(&bridge, &ids);
                let converting = earlier();
                bridge.microphone().push(&vec![OLD[0]; backlog]);
                gains.command(&bridge, &ids, &legs[0].feed);
                bridge
                    .microphone()
                    .push_captured(&[OLD[0]; 100], converting);
                bridge.microphone().push(&[NEW[0]; 320]);
                let mut got = Vec::new();
                for _ in 0..12 {
                    bridge.tick();
                    got.extend(legs[0].feed.next_frame());
                }
                let old = got.iter().filter(|s| **s == OLD[0]).count();
                let new = got.iter().filter(|s| **s == NEW[0]).count();
                let first = got.iter().position(|s| *s == NEW[0]);
                let before = (backlog + 100).min(1_600 - 320);
                if (old, new, first) != (0, 320, Some(before)) {
                    wrong.push(format!(
                        "{gains:?}, {backlog} queued: {old} old samples, {new} new, from {first:?}"
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// What was received before the merge may be played only after it, from the jitter buffer.
    #[test]
    fn sound_that_came_before_a_merge_and_is_played_after_it_is_not_told() {
        let (bridge, legs, ids) = three_legs();
        let before = earlier();
        bridge.merge(&ids).unwrap();
        tap_received(Some(before), || (legs[0].tap)(&OLD));
        (legs[0].tap)(&NEW);
        for expected in [[0; FRAME_SAMPLES], NEW] {
            bridge.tick();
            assert_eq!(legs[1].feed.next_frame(), expected);
        }
    }

    /// A far end that lets us send again, after its hold, gets nothing of the others either from
    /// before; the others go on hearing each other.
    #[test]
    fn a_far_end_that_lets_us_send_again_hears_nothing_of_the_others_from_before() {
        let (bridge, legs, ids) = three_legs();
        bridge.merge(&ids).unwrap();
        legs.iter().for_each(|leg| (leg.tap)(&OLD));
        legs[0].feed.begin();
        legs.iter().for_each(|leg| (leg.tap)(&NEW));
        let tick = || {
            bridge.tick();
            legs.iter()
                .map(|l| l.feed.next_frame()[0])
                .collect::<Vec<_>>()
        };
        assert_eq!(tick(), [0, 1_400, 1_400]);
        assert_eq!(tick(), [1_000, 1_000, 1_000]);
    }

    /// A tick and a command that meet: whichever comes first, nothing old is heard, and what
    /// is pushed after both is.
    #[test]
    fn a_command_that_meets_a_tick_lets_nothing_from_before_through() {
        for round in 0..100 {
            let (bridge, legs, ids) = three_legs();
            let unmute = round % 2 == 0;
            if unmute {
                bridge.focus(ids[0]).unwrap();
                bridge.set_microphone_muted(ids[0], true);
            }
            bridge.microphone().push(&OLD.repeat(3));
            std::thread::scope(|scope| {
                let state = locked(&bridge.inner.state);
                scope.spawn(|| bridge.tick());
                scope.spawn(|| match unmute {
                    true => bridge.set_microphone_muted(ids[0], false),
                    false => drop(bridge.focus(ids[0]).unwrap()),
                });
                std::thread::sleep(Duration::from_millis(1));
                drop(state);
            });
            bridge.microphone().push(&NEW);
            let mut got = legs[0].feed.next_frame().to_vec();
            for _ in 0..4 {
                bridge.tick();
                got.extend(legs[0].feed.next_frame());
            }
            assert!(!got.contains(&OLD[0]), "unmute {unmute}: old sound");
            let new = got.iter().filter(|s| **s == NEW[0]).count();
            assert_eq!(new, FRAME_SAMPLES, "unmute {unmute}");
        }
    }

    /// Those that hear the microphone already go on without a gap when another comes to hear
    /// it, when it is told again what it is, or when only their mode changes.
    #[test]
    fn a_far_end_that_hears_the_microphone_already_is_not_cut() {
        type Command = fn(&Bridge, &[LegId]);
        // The legs that are merged at first, and the one that is watched.
        let cases: [(&str, &[usize], usize, Command); 6] = [
            ("another joins", &[0, 1], 0, |b, l| {
                drop(b.merge(l).unwrap())
            }),
            ("merged by name", &[], 2, |b, l| drop(b.merge(l).unwrap())),
            ("the same merge", &[0, 1], 1, |b, l| {
                drop(b.merge(&l[..2]).unwrap())
            }),
            ("split", &[0, 1], 0, |b, l| drop(b.split(l[0]).unwrap())),
            ("the others end", &[0, 1], 0, |b, l| {
                drop(b.call_ended(l[1]))
            }),
            ("unmuted again", &[], 2, |b, l| {
                b.set_microphone_muted(l[2], false)
            }),
        ];
        for (name, merged, watched, command) in cases {
            let (bridge, legs, ids) = three_legs();
            let first: Vec<LegId> = merged.iter().map(|n| ids[*n]).collect();
            if !first.is_empty() {
                bridge.merge(&first).unwrap();
            }
            bridge.microphone().push(&OLD.repeat(5));
            command(&bridge, &ids);
            bridge.microphone().push(&NEW);
            let mut got = Vec::new();
            for _ in 0..6 {
                bridge.tick();
                got.extend(legs[watched].feed.next_frame());
            }
            assert_eq!(got, [OLD.repeat(5), NEW.to_vec()].concat(), "{name}");
        }
    }

    /// Four calls, the last of which joins late. What was received before it joined goes on
    /// between the first three, and to nobody else; the speaker has all of it.
    #[test]
    fn a_call_that_joins_late_hears_and_tells_nothing_from_before() {
        let (speaker, heard) = collector();
        let bridge = Bridge::new(speaker);
        let legs: Vec<BridgeLeg> = (0..4).map(|_| bridge.add_leg()).collect();
        let ids: Vec<LegId> = legs.iter().map(|leg| leg.id).collect();
        ids.iter().for_each(|id| drop(bridge.call_active(*id)));
        bridge.merge(&ids[..3]).unwrap();
        let said = |level: i16| {
            for (leg, own) in legs.iter().zip([1, 10, 100, 1_000]) {
                (leg.tap)(&[own * level; FRAME_SAMPLES]);
            }
        };
        let tick = || {
            bridge.tick();
            let speaker = locked(&heard).split_off(0)[0];
            (
                legs.iter()
                    .map(|l| l.feed.next_frame()[0])
                    .collect::<Vec<_>>(),
                speaker,
            )
        };
        said(1);
        said(2);
        bridge.merge(&ids).unwrap();
        said(3);
        assert_eq!(tick(), (vec![110, 101, 11, 0], 1_111));
        assert_eq!(tick(), (vec![220, 202, 22, 0], 2_222));
        assert_eq!(tick(), (vec![3_330, 3_303, 3_033, 333], 3_333));
        // One that leaves and comes back is new to the others, and they to it.
        said(1);
        bridge.focus(ids[3]).unwrap();
        bridge.merge(&ids).unwrap();
        said(2);
        assert_eq!(tick().0, [0, 0, 0, 0]);
        assert_eq!(tick().0, [2_220, 2_202, 2_022, 222]);
    }

    #[test]
    fn a_repeated_answer_of_a_held_call_does_not_take_back_the_hold() {
        let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
        let leg = bridge.add_leg().id;
        bridge.phone_event(leg, &answered_event(1));
        bridge.hold(leg).unwrap();
        assert_eq!(bridge.phone_event(leg, &answered_event(1)), vec![]);
        assert_eq!(bridge.mode(leg), Some(LegMode::Held));
        // Another call is a new one, and takes the focus.
        bridge.phone_event(leg, &answered_event(2));
        assert_eq!(bridge.mode(leg), Some(LegMode::Private));
    }

    #[test]
    fn the_end_of_another_call_of_the_phone_leaves_the_mode_of_the_call_that_is_up() {
        let ended = |call: u64| PhoneEvent::Ended {
            call: CallId(call),
            end: crate::state::CallEnd::Cancelled,
            status: None,
            reason: String::new(),
            report: None,
        };
        let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
        let leg = bridge.add_leg().id;
        bridge.phone_event(leg, &answered_event(1));
        assert_eq!(bridge.phone_event(leg, &ended(2)), vec![]);
        assert_eq!(bridge.mode(leg), Some(LegMode::Private));
        bridge.phone_event(leg, &ended(1));
        assert_eq!(bridge.mode(leg), Some(LegMode::Idle));
    }

    mod live {
        use super::*;
        use crate::{
            client::{Account, Client, Transport},
            driver::Driver,
            live::VideoFeed,
            phone::{AudioInput, Phone, PhoneConfig, PhoneMedia, VideoInput},
            transport::UdpTransport,
        };
        use std::{
            net::{SocketAddr, UdpSocket},
            sync::atomic::{AtomicBool, Ordering},
        };
        use tokio::sync::mpsc::UnboundedReceiver;
        use wisesip_sip::timers::Timers;
        use wisesip_testproxy::TestProxy;

        /// A request that gets no final answer ends its call after 64 * T1: 3.2 s, so that a
        /// busy machine does not.
        const T1: Duration = Duration::from_millis(50);
        /// For a test of such a request: 1.28 s.
        const SHORT_T1: Duration = Duration::from_millis(20);

        async fn start(
            user: &str,
            port: u16,
            media: PhoneMedia,
        ) -> (PhoneHandle, UnboundedReceiver<PhoneEvent>) {
            start_timed(user, port, media, None, T1).await
        }

        async fn start_timed(
            user: &str,
            port: u16,
            media: PhoneMedia,
            session_expires: Option<crate::SessionTimerConfig>,
            t1: Duration,
        ) -> (PhoneHandle, UnboundedReceiver<PhoneEvent>) {
            let t = UdpTransport::bind("127.0.0.1:0".parse().unwrap())
                .await
                .unwrap();
            let timers = Timers {
                t1,
                t2: t1 * 4,
                t4: t1 * 2,
            };
            let client = Client::new(Driver::start_with_timers(t, timers));
            let (phone, mut events) = Phone::start(
                client,
                PhoneConfig {
                    account: Account {
                        outbound_proxy: None,
                        user: user.into(),
                        password: "secret".into(),
                        domain: "127.0.0.1".into(),
                        port,
                        transport: Transport::Udp,
                    },
                    media_timeout: crate::media::DEFAULT_MEDIA_TIMEOUT,
                    answer_timeout: crate::call::DEFAULT_ANSWER_TIMEOUT,
                    session_expires,
                    message_types: crate::pager::default_message_types(),
                },
                media,
            );
            wait(&mut events, |e| matches!(e, PhoneEvent::Registered { .. })).await;
            (phone, events)
        }

        /// A user name that no other phone has, in this process or another. A phone that stops
        /// when its test is over unregisters, and its proxy's port may be that of another test's
        /// proxy by then: with the same name, it took that test's phone out of the registrar.
        fn unique(user: &str) -> String {
            use std::sync::atomic::{AtomicU32, Ordering};
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            // It ends in a letter, so that none is the beginning of another.
            format!("{user}p{}n{n}x", std::process::id())
        }

        async fn wait(
            events: &mut UnboundedReceiver<PhoneEvent>,
            done: impl Fn(&PhoneEvent) -> bool,
        ) -> PhoneEvent {
            loop {
                let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                    .await
                    .expect("timed out")
                    .expect("events closed");
                if done(&event) {
                    return event;
                }
            }
        }

        /// A phone on a leg of the bridge whose call from a plain phone is answered.
        struct Answered {
            leg: LegId,
            phone: PhoneHandle,
            /// Keeps the caller and the events of the phone alive.
            _caller: (PhoneHandle, UnboundedReceiver<PhoneEvent>),
            _events: UnboundedReceiver<PhoneEvent>,
        }

        /// `forward`: the Bridge hears the phone's events and the phone is attached.
        async fn answered(bridge: &Bridge, port: u16, n: u32, forward: bool) -> Answered {
            let leg = bridge.add_leg();
            let (user, far_user) = (unique(&format!("10{n:02}")), unique(&format!("20{n:02}")));
            let media = PhoneMedia {
                audio_feed: leg.feed.clone(),
                audio_tap: Some(leg.tap.clone()),
                video_feed: VideoFeed::new(),
                video_tap: None,
            };
            let (phone, mut events) = start(&user, port, media).await;
            let caller_media = PhoneMedia {
                audio_feed: AudioFeed::new(),
                audio_tap: None,
                video_feed: VideoFeed::new(),
                video_tap: None,
            };
            let (caller, caller_events) = start(&far_user, port, caller_media).await;
            caller.set_inputs(AudioInput::Tone(600), VideoInput::Feed);
            if forward {
                bridge.attach(leg.id, phone.clone());
                events = forward_events(bridge.clone(), leg.id, events).await;
            }
            caller.dial(&user, false).unwrap();
            let PhoneEvent::Incoming { call, .. } =
                wait(&mut events, |e| matches!(e, PhoneEvent::Incoming { .. })).await
            else {
                unreachable!()
            };
            phone.answer(call, false).unwrap();
            wait(&mut events, |e| matches!(e, PhoneEvent::Answered { .. })).await;
            Answered {
                leg: leg.id,
                phone,
                _caller: (caller, caller_events),
                _events: events,
            }
        }

        fn held(phone: &PhoneHandle) -> bool {
            phone.state().calls.first().is_some_and(|c| c.held)
        }

        fn sent(bridge: &Bridge, leg: LegId) -> u32 {
            locked(&bridge.inner.state).legs[&leg.0].sent
        }

        fn settled(bridge: &Bridge, leg: LegId) -> bool {
            locked(&bridge.inner.state).legs[&leg.0].in_flight.is_none()
        }

        async fn eventually(what: &str, condition: impl Fn() -> bool) {
            let start = Instant::now();
            while !condition() {
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "within 5 s: {what}"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_merge_split_merge_sends_one_command_per_leg_while_one_is_in_flight() {
            let proxy = TestProxy::start(0).unwrap();
            let port = proxy.addr().port();
            let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
            let x1 = answered(&bridge, port, 1, true).await;
            let x2 = answered(&bridge, port, 2, true).await;
            // The second call held the first.
            eventually("X1 held on SIP and settled", || {
                held(&x1.phone) && settled(&bridge, x1.leg)
            })
            .await;
            let before = (sent(&bridge, x1.leg), sent(&bridge, x2.leg));
            assert_eq!(before, (1, 0));
            bridge.merge(&[x1.leg, x2.leg]).unwrap();
            bridge.split(x2.leg).unwrap();
            bridge.merge(&[x1.leg, x2.leg]).unwrap();
            // The resume of X1 is still in flight: nothing else was sent, to either leg.
            assert_eq!(
                (sent(&bridge, x1.leg), sent(&bridge, x2.leg)),
                (before.0 + 1, before.1)
            );
            eventually("neither X held on SIP, both merged", || {
                !held(&x1.phone)
                    && !held(&x2.phone)
                    && settled(&bridge, x1.leg)
                    && settled(&bridge, x2.leg)
            })
            .await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(bridge.mode(x1.leg), Some(LegMode::Merged));
            assert_eq!(bridge.mode(x2.leg), Some(LegMode::Merged));
            assert!(!held(&x1.phone) && !held(&x2.phone));
            assert_eq!(
                (sent(&bridge, x1.leg), sent(&bridge, x2.leg)),
                (before.0 + 1, before.1)
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_idle_leg_gets_no_sip_command_on_any_routing_change() {
            let proxy = TestProxy::start(0).unwrap();
            let port = proxy.addr().port();
            let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
            let x1 = answered(&bridge, port, 1, true).await;
            let x2 = answered(&bridge, port, 2, true).await;
            // X3 has a call that the Bridge was never told of: its leg stays Idle.
            let x3 = answered(&bridge, port, 3, false).await;
            bridge.attach(x3.leg, x3.phone.clone());
            assert_eq!(bridge.mode(x3.leg), Some(LegMode::Idle));
            eventually("X1 held on SIP and settled", || {
                held(&x1.phone) && settled(&bridge, x1.leg)
            })
            .await;
            let settle = || async {
                eventually("every leg settled", || {
                    [x1.leg, x2.leg].iter().all(|l| settled(&bridge, *l))
                })
                .await;
            };
            bridge.merge(&[x1.leg, x2.leg]).unwrap();
            settle().await;
            bridge.split(x1.leg).unwrap();
            settle().await;
            bridge.hold(x1.leg).unwrap();
            settle().await;
            bridge.focus(x2.leg).unwrap();
            settle().await;
            bridge.call_active(x1.leg);
            settle().await;
            assert_eq!(sent(&bridge, x3.leg), 0);
            assert!(!held(&x3.phone));
            assert!(sent(&bridge, x1.leg) > 1, "the routing sent nothing at all");
        }

        /// Between X and the proxy. It can catch the next re-INVITE of X, with its repeats, until
        /// it is told what becomes of it; everything else is handed on. With `x_refreshes` the
        /// INVITE that comes to X names X, the listener, as the one that refreshes.
        struct Relay(Arc<Wires>);

        /// What the relay and its two threads share.
        struct Wires {
            /// Where X sends to, and where the proxy does.
            near: UdpSocket,
            far: UdpSocket,
            proxy: SocketAddr,
            state: Mutex<Catch>,
            client: Mutex<Option<SocketAddr>>,
            stop: AtomicBool,
        }

        impl std::ops::Deref for Relay {
            type Target = Wires;

            fn deref(&self) -> &Wires {
                &self.0
            }
        }

        #[derive(Default)]
        struct Catch {
            armed: bool,
            /// The CSeqs of the re-INVITEs so far: a repeat is not the next one; and whether each
            /// says that X holds the call.
            seen: Vec<String>,
            holding: Vec<bool>,
            caught: Option<Caught>,
        }

        /// The re-INVITE that was caught.
        struct Caught {
            cseq: String,
            /// Whether it and its repeats wait (`None`), pass (0) or are refused.
            verdict: Option<u16>,
            /// The one that waits, and who sent it: what becomes of it does not wait for a
            /// repeat, which may come late, or after the call has given up.
            waiting: Option<(Vec<u8>, std::net::SocketAddr)>,
        }

        fn header(text: &str, name: &str) -> String {
            let line = text.lines().find(|l| l.starts_with(name));
            line.unwrap_or_default().to_string()
        }

        impl Relay {
            /// X is `user`. Only its messages are taken from its side: one for a phone of
            /// another test, which had this port before, would make that phone X.
            ///
            /// Each side has a thread that sleeps until something comes. Dozens of these run at
            /// once: when they looked every few ms, they kept the phones from running.
            fn start(proxy: &TestProxy, x_refreshes: bool, user: &str) -> Relay {
                let socket = || UdpSocket::bind("127.0.0.1:0").unwrap();
                let relay = Relay(Arc::new(Wires {
                    near: socket(),
                    far: socket(),
                    proxy: proxy.addr(),
                    state: Mutex::default(),
                    client: Mutex::default(),
                    stop: AtomicBool::new(false),
                }));
                let (ours, user) = (relay.0.clone(), user.to_string());
                std::thread::spawn(move || {
                    let mut buf = vec![0u8; 65535];
                    while let Some((n, from)) = ours.next(&ours.near, &mut buf) {
                        let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                        if text.contains(&user) {
                            *locked(&ours.client) = Some(from);
                            ours.take_from_x(&buf[..n], &text, from);
                        }
                    }
                });
                let theirs = relay.0.clone();
                std::thread::spawn(move || {
                    let mut buf = vec![0u8; 65535];
                    while let Some((n, _)) = theirs.next(&theirs.far, &mut buf) {
                        let mut out = buf[..n].to_vec();
                        if x_refreshes && out.starts_with(b"INVITE ") {
                            let text = String::from_utf8_lossy(&out).replace(
                                "Session-Expires: 12\r\n",
                                "Session-Expires: 12;refresher=uas\r\n",
                            );
                            out = text.into_bytes();
                        }
                        let client = *locked(&theirs.client);
                        if let Some(client) = client {
                            let _ = theirs.near.send_to(&out, client);
                        }
                    }
                });
                relay
            }
        }

        impl Wires {
            fn port(&self) -> u16 {
                self.near.local_addr().unwrap().port()
            }

            /// The next message at `socket`; `None` once the relay has been dropped.
            fn next(&self, socket: &UdpSocket, buf: &mut [u8]) -> Option<(usize, SocketAddr)> {
                loop {
                    let heard = socket.recv_from(buf);
                    if self.stop.load(Ordering::SeqCst) {
                        return None;
                    }
                    if let Ok(heard) = heard {
                        return Some(heard);
                    }
                }
            }

            fn take_from_x(&self, message: &[u8], text: &str, from: SocketAddr) {
                let again = text.starts_with("INVITE ") && header(text, "To:").contains("tag=");
                let cseq = header(text, "CSeq:");
                let mut catch = locked(&self.state);
                if again && !catch.seen.contains(&cseq) {
                    catch.seen.push(cseq.clone());
                    catch.holding.push(text.contains("a=sendonly"));
                    if std::mem::take(&mut catch.armed) {
                        catch.caught = Some(Caught {
                            cseq: cseq.clone(),
                            verdict: None,
                            waiting: Some((message.to_vec(), from)),
                        });
                    }
                }
                let verdict = match &catch.caught {
                    Some(caught) if again && caught.cseq == cseq => caught.verdict,
                    _ => Some(0),
                };
                drop(catch);
                if let Some(verdict) = verdict {
                    self.answer(message, from, verdict);
                }
            }

            /// Pass (0) or refuse a message of X.
            fn answer(&self, message: &[u8], from: SocketAddr, verdict: u16) {
                if verdict == 0 {
                    let _ = self.far.send_to(message, self.proxy);
                    return;
                }
                let text = String::from_utf8_lossy(message);
                let mut no = format!("SIP/2.0 {verdict} Refused\r\n");
                for name in ["Via:", "From:", "To:", "Call-ID:", "CSeq:"] {
                    no += &format!("{}\r\n", header(&text, name));
                }
                no += "Content-Length: 0\r\n\r\n";
                let _ = self.near.send_to(no.as_bytes(), from);
            }

            fn decide(&self, verdict: u16) {
                let waiting = locked(&self.state).caught.as_mut().and_then(|caught| {
                    caught.verdict = Some(verdict);
                    caught.waiting.take()
                });
                if let Some((message, from)) = waiting {
                    self.answer(&message, from, verdict);
                }
            }
        }

        impl Drop for Relay {
            fn drop(&mut self) {
                self.stop.store(true, Ordering::SeqCst);
                // Wake both threads: they see the stop.
                for socket in [&self.near, &self.far] {
                    let _ = socket.send_to(&[], socket.local_addr().unwrap());
                }
            }
        }

        /// A call of X, on a leg of a bridge without a clock and behind a relay, with a plain phone.
        struct Relayed {
            x: PhoneHandle,
            events: UnboundedReceiver<PhoneEvent>,
            bridge: Bridge,
            leg: LegId,
            relay: Relay,
            /// Keeps the far end and the proxy alive.
            _far: (PhoneHandle, UnboundedReceiver<PhoneEvent>),
            _proxy: TestProxy,
        }

        impl Relayed {
            /// `listener`: X is called, else it calls. With `held` X holds the call at first.
            async fn start(
                listener: bool,
                timer: Option<crate::SessionTimerConfig>,
                t1: Duration,
                held: bool,
            ) -> Relayed {
                let proxy = TestProxy::start(0).unwrap();
                let (user, far_user) = (unique("1001"), unique("2001"));
                let relay = Relay::start(&proxy, listener, &user);
                let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
                let leg = bridge.add_leg();
                let media = |feed: AudioFeed, tap| PhoneMedia {
                    audio_feed: feed,
                    audio_tap: tap,
                    video_feed: VideoFeed::new(),
                    video_tap: None,
                };
                let x_media = media(leg.feed.clone(), Some(leg.tap.clone()));
                let (x, events) = start_timed(&user, relay.port(), x_media, timer, t1).await;
                let far_media = media(AudioFeed::new(), None);
                let far_port = proxy.addr().port();
                let (far, mut far_events) =
                    start_timed(&far_user, far_port, far_media, timer, t1).await;
                bridge.attach(leg.id, x.clone());
                let mut events = forward_events(bridge.clone(), leg.id, events).await;
                let incoming = |e: &PhoneEvent| matches!(e, PhoneEvent::Incoming { .. });
                if listener {
                    far.dial(&user, false).unwrap();
                    wait(&mut events, incoming).await;
                    x.answer(x.state().calls[0].id, false).unwrap();
                } else {
                    x.dial(&far_user, false).unwrap();
                    wait(&mut far_events, incoming).await;
                    far.answer(far.state().calls[0].id, false).unwrap();
                }
                wait(&mut events, |e| matches!(e, PhoneEvent::Answered { .. })).await;
                if held {
                    bridge.hold(leg.id).unwrap();
                    wait(&mut events, |e| matches!(e, PhoneEvent::Held { .. })).await;
                }
                Relayed {
                    x,
                    events,
                    bridge,
                    leg: leg.id,
                    relay,
                    _far: (far, far_events),
                    _proxy: proxy,
                }
            }

            /// Wait until the next re-INVITE of X has been caught.
            async fn caught(&self, case: &str) {
                let start = Instant::now();
                while locked(&self.relay.state).caught.is_none() {
                    let waited = start.elapsed();
                    assert!(waited < Duration::from_secs(8), "{case}: no re-INVITE");
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }

            fn route(&self, hold: bool) {
                let changed = match hold {
                    true => self.bridge.hold(self.leg),
                    false => self.bridge.focus(self.leg),
                };
                assert_eq!(changed.map(|c| c.len()), Ok(1));
            }

            fn told(&mut self) -> Vec<PhoneEvent> {
                std::iter::from_fn(|| self.events.try_recv().ok()).collect()
            }

            /// How often X's re-INVITEs went from one state to the other, from `held` on. A
            /// refresh repeats the state there is.
            fn turns(&self, held: bool) -> usize {
                let mut states = vec![held];
                states.extend(&locked(&self.relay.state).holding);
                states.windows(2).filter(|two| two[0] != two[1]).count()
            }
        }

        /// X's refresh is caught; holds (`true`) and resumes are asked for; then the refresh is
        /// answered (0), refused with the status, or (`None`) never answered. Only the last is
        /// followed, if SIP is not there already, and nothing is told of the others.
        async fn changes_during_a_refresh(
            listener: bool,
            changes: &'static [bool],
            verdict: Option<u16>,
        ) {
            let case = format!("listener {listener}, changes {changes:?}, refresh {verdict:?}");
            // They go to and fro: the state at first is not the first of them.
            let (first, last) = (!changes[0], changes[changes.len() - 1]);
            // X refreshes after half of these 12 s. When that is refused and nothing else is sent,
            // the far end gives up 2 s later, before X refreshes again: all this is over by then.
            let timer = Some(crate::SessionTimerConfig {
                interval: 12,
                min_se: 1,
            });
            let t1 = if verdict.is_some() { T1 } else { SHORT_T1 };
            let mut call = Relayed::start(listener, timer, t1, first).await;
            locked(&call.relay.state).holding.clear();
            locked(&call.relay.state).armed = true;
            call.caught(&case).await;
            for hold in changes {
                call.route(*hold);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            // Nothing is told while the refresh is unanswered.
            tokio::time::sleep(Duration::from_millis(300)).await;
            let told = call.told();
            assert!(told.is_empty(), "{case}: told during the refresh: {told:?}");
            assert_eq!(held(&call.x), first, "{case}");
            if let Some(verdict) = verdict {
                call.relay.decide(verdict);
            }
            let Some(_) = verdict else {
                let event = wait(&mut call.events, |_| true).await;
                let ended = matches!(event, PhoneEvent::Ended { .. });
                assert!(ended, "{case}: {event:?}");
                return;
            };
            if first != last {
                let what = format!("{case}: followed");
                eventually(&what, || held(&call.x) == last).await;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            let told = call.told();
            let expected = match (first, last) {
                (false, true) => matches!(told[..], [PhoneEvent::Held { .. }]),
                (true, false) => matches!(told[..], [PhoneEvent::Resumed { .. }]),
                _ => told.is_empty(),
            };
            assert!(expected, "{case}: told {told:?}");
            assert_eq!(held(&call.x), last, "{case}");
            let turns = call.turns(first);
            assert_eq!(turns, usize::from(first != last), "{case}: re-INVITEs");
            // The last one is not lost, and the next is followed.
            call.route(!last);
            let what = format!("{case}: the next change");
            eventually(&what, || held(&call.x) != last).await;
        }

        async fn changes_during_refreshes(listener: bool) {
            let sequences: [&'static [bool]; 8] = [
                &[true],
                &[false],
                &[true, false],
                &[false, true],
                &[true, false, true],
                &[false, true, false],
                &[true, false, true, false],
                &[false, true, false, true],
            ];
            let mut wrong = Vec::new();
            for some in sequences.chunks(4) {
                let mut cases = tokio::task::JoinSet::new();
                for changes in some {
                    for verdict in [Some(0), Some(500), Some(491), None] {
                        cases.spawn(changes_during_a_refresh(listener, changes, verdict));
                    }
                }
                while let Some(result) = cases.join_next().await {
                    if let Err(error) = result {
                        let panic = error.into_panic();
                        let text = panic.downcast_ref::<String>().cloned();
                        wrong.push(text.unwrap_or_else(|| "a panic with no text".into()));
                    }
                }
            }
            assert!(wrong.is_empty(), "{wrong:#?}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_callers_last_hold_or_resume_waits_untold_for_its_refresh_however_that_ends() {
            changes_during_refreshes(false).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_listeners_last_hold_or_resume_waits_untold_for_its_refresh_however_that_ends() {
            changes_during_refreshes(true).await;
        }

        /// A hold meets a 491, and the call is resumed: while the hold is out, or while it waits to
        /// be sent once more. What X then sent, and what it told; the next hold is followed.
        async fn resumed_around_a_491(
            listener: bool,
            while_out: bool,
        ) -> (Vec<bool>, Vec<PhoneEvent>) {
            let case = format!("listener {listener}, resumed while it is out {while_out}");
            let mut call = Relayed::start(listener, None, T1, false).await;
            locked(&call.relay.state).armed = true;
            call.route(true);
            call.caught(&case).await;
            if while_out {
                call.route(false);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            call.relay.decide(491);
            tokio::time::sleep(Duration::from_millis(50)).await;
            if !while_out {
                call.route(false);
            }
            // The wait is 4 s at most.
            tokio::time::sleep(Duration::from_millis(4500)).await;
            let sent = locked(&call.relay.state).holding.clone();
            let told = call.told();
            call.route(true);
            let what = format!("{case}: the next hold");
            eventually(&what, || held(&call.x)).await;
            (sent, told)
        }

        /// A hold that meets a 491 is sent once more after a wait, but not when the call has been
        /// resumed by then.
        async fn is_not_sent_again(listener: bool, while_out: bool) {
            // The wait of a phone that was called is any from 0 to 2 s: the hold may have gone
            // out again before the resume. Then this says nothing, and is done again.
            let tries = if listener && !while_out { 6 } else { 1 };
            let mut last = None;
            for _ in 0..tries {
                let (sent, told) = resumed_around_a_491(listener, while_out).await;
                if sent == [true] {
                    assert!(told.is_empty(), "told {told:?}");
                    return;
                }
                last = Some(sent);
            }
            panic!("listener {listener}, resumed while it is out {while_out}: sent {last:?}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_hold_that_met_a_491_is_not_sent_again_after_a_resume() {
            tokio::join!(
                is_not_sent_again(false, true),
                is_not_sent_again(true, true),
                is_not_sent_again(false, false),
                is_not_sent_again(true, false),
            );
        }

        /// While an attempt is under way the same command is no retry: nothing is sent, and the
        /// failures so far still count.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_command_given_again_while_an_attempt_is_under_way_is_no_retry() {
            let proxy = TestProxy::start(0).unwrap();
            let port = proxy.addr().port();
            let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
            let x1 = answered(&bridge, port, 1, false).await;
            let up = x1.phone.current_call().unwrap();
            {
                let mut state = locked(&bridge.inner.state);
                let leg = state.legs.get_mut(&x1.leg.0).unwrap();
                (leg.mode, leg.call) = (LegMode::Held, Some(up));
                (leg.failures, leg.in_flight) = (1, Some((up, true)));
            }
            bridge.attach(x1.leg, x1.phone.clone());
            let again = bridge.hold_call(x1.leg, up);
            assert_eq!(again, Err(BridgeError::WrongState));
            assert_eq!(bridge.hold(x1.leg), Ok(vec![]));
            assert_eq!(bridge.hold_named(x1.leg, up), Ok(vec![]));
            let failures = locked(&bridge.inner.state).legs[&x1.leg.0].failures;
            assert_eq!((failures, sent(&bridge, x1.leg)), (1, 0));
        }

        /// The camera is held in the same step as the leg: nobody can see the leg held, or route
        /// it again, while the camera still goes on.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_camera_is_held_before_anyone_can_see_the_leg_held() {
            let proxy = TestProxy::start(0).unwrap();
            let port = proxy.addr().port();
            let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
            let x1 = answered(&bridge, port, 1, true).await;
            assert_eq!(bridge.mode(x1.leg), Some(LegMode::Private));
            std::thread::scope(|scope| {
                // The hold stops at the camera.
                let camera = x1.phone.pictures().lock();
                let hold = scope.spawn(|| bridge.hold(x1.leg).map(|c| c.len()));
                let mut seen_held = false;
                let start = Instant::now();
                while start.elapsed() < Duration::from_millis(300) {
                    if let Ok(state) = bridge.inner.state.try_lock() {
                        seen_held |= state.legs[&x1.leg.0].mode == LegMode::Held;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                drop(camera);
                assert_eq!(hold.join().unwrap(), Ok(1));
                assert!(!seen_held, "the leg is held and the camera goes on");
            });
            assert!(x1.phone.pictures_held());
        }

        /// What the phone is asked last is what the Bridge wanted last: a thread that is slow to
        /// ask cannot bring back what another has changed since.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_phone_is_asked_last_for_what_is_wanted_last_when_threads_route_at_once() {
            let proxy = TestProxy::start(0).unwrap();
            let port = proxy.addr().port();
            let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
            // No event comes to the Bridge: something stays in flight, and every change is asked.
            let x1 = answered(&bridge, port, 1, false).await;
            bridge.attach(x1.leg, x1.phone.clone());
            bridge.call_active(x1.leg);
            bridge.hold(x1.leg).unwrap();
            let leg = x1.leg;
            let rounds = 4_000;
            let start = std::sync::Barrier::new(5);
            let end = std::sync::Barrier::new(5);
            std::thread::scope(|scope| {
                for thread in 0..4 {
                    let (bridge, start, end) = (&bridge, &start, &end);
                    scope.spawn(move || {
                        for _ in 0..rounds {
                            start.wait();
                            let _ = match thread % 2 {
                                0 => bridge.hold(leg),
                                _ => bridge.focus(leg),
                            };
                            end.wait();
                        }
                    });
                }
                let mut wrong = 0;
                for _ in 0..rounds {
                    start.wait();
                    end.wait();
                    let wanted = bridge.mode(leg) == Some(LegMode::Held);
                    wrong += usize::from(x1.phone.followed() != Some(wanted));
                }
                assert_eq!(
                    wrong, 0,
                    "rounds that ended with the phone asked for another state"
                );
            });
        }

        /// Longer than a re-INVITE of these phones can be out: one that is not answered for
        /// 64 * T1 ends the call.
        const QUIET: Duration = Duration::from_millis(64 * T1.as_millis() as u64 + 300);

        impl Relayed {
            /// The last requests that the proxy got: what, whose, and which.
            fn requests(&self) -> Vec<String> {
                let one = |text: &String| {
                    let method = text.split(' ').next().unwrap_or_default();
                    let (from, cseq) = (header(text, "From:"), header(text, "CSeq:"));
                    format!("{method} {from} {cseq}")
                };
                let all = self._proxy.received();
                all.iter().rev().take(16).rev().map(one).collect()
            }

            /// Wait until no re-INVITE of X, no event and no change of its hold has come for
            /// [`QUIET`], so that nothing is out or still to be sent; whatever comes starts the
            /// wait again. Then X's SIP hold, its last re-INVITE (if there was one) and the far
            /// end are as `wanted`, and each re-INVITE had its one event, the answer. A far end
            /// that is not done with the one before may answer 500 (RFC 3261 section 14.2): the
            /// Bridge tries again, and it has to end up as `wanted` all the same.
            async fn settles(&mut self, wanted: bool, answers: &mut usize, case: &str) {
                let start = Instant::now();
                let mut seen = (0, 0, !wanted);
                let mut quiet = Instant::now();
                while quiet.elapsed() < QUIET {
                    for event in self.told() {
                        let answer = match event {
                            PhoneEvent::HoldFailed { status, .. } => status == Some(500),
                            PhoneEvent::Held { .. } | PhoneEvent::Resumed { .. } => true,
                            _ => false,
                        };
                        assert!(answer, "{case}: {event:?}; {:#?}", self.requests());
                        *answers += 1;
                    }
                    let sent = locked(&self.relay.state).holding.len();
                    let now = (sent, *answers, held(&self.x));
                    if now != seen {
                        (seen, quiet) = (now, Instant::now());
                    }
                    let took = start.elapsed();
                    assert!(
                        took < Duration::from_secs(30),
                        "{case}: never quiet, {now:?}"
                    );
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                let holding = locked(&self.relay.state).holding.clone();
                let far = self._far.0.state().calls.first().map(|c| c.remote_held);
                assert_eq!(held(&self.x), wanted, "{case}: X, with nothing under way");
                assert_eq!(far, Some(wanted), "{case}: the far end");
                assert_eq!(
                    holding.last().copied().unwrap_or(false),
                    wanted,
                    "{case}: sent"
                );
                assert_eq!(holding.len(), *answers, "{case}: re-INVITEs and answers");
            }
        }

        /// Threads that hold and focus at once. The camera is held when the leg is, and only
        /// then, as soon as they are done. SIP need not be yet, even when it has the state that
        /// is wanted: a hold or resume that has gone out is not taken back, so its answer can
        /// still turn the call, and the Bridge then turns it back. But it ends up as the last of
        /// them wanted it, at the far end too, and nothing is sent after that.
        async fn threads_route_at_once(listener: bool) -> usize {
            let mut call = Relayed::start(listener, None, T1, false).await;
            let (leg, mut answers) = (call.leg, 0);
            for round in 0..60 {
                std::thread::scope(|scope| {
                    for thread in 0..4 {
                        let bridge = &call.bridge;
                        scope.spawn(move || {
                            for i in 0..20 {
                                let _ = match (thread + i) % 2 {
                                    0 => bridge.hold(leg),
                                    _ => bridge.focus(leg),
                                };
                            }
                        });
                    }
                });
                let case = format!("listener {listener}, round {round}");
                let wanted = call.bridge.mode(leg) == Some(LegMode::Held);
                assert_eq!(call.x.pictures_held(), wanted, "{case}");
                if round % 20 == 19 {
                    call.settles(wanted, &mut answers, &case).await;
                }
            }
            // It can be 0: when the last wish is the state there is, nothing is sent.
            answers
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_camera_at_once_and_sip_in_the_end_are_held_as_the_leg_is() {
            let mut calls = tokio::task::JoinSet::new();
            for n in 0..8 {
                calls.spawn(threads_route_at_once(n % 2 == 0));
            }
            let mut sent = 0;
            while let Some(call) = calls.join_next().await {
                sent += call.unwrap();
            }
            assert!(sent > 0, "no re-INVITE in any call");
        }

        /// A hold (or a resume) has gone out, and the opposite is wanted before it is answered:
        /// the call is in the wanted state already, but only until that answer. Then the opposite
        /// is sent, once, and the call ends up as wanted.
        async fn the_opposite_is_out(listener: bool, wanted: bool) {
            let case = format!("listener {listener}, wanted {wanted}");
            let mut call = Relayed::start(listener, None, T1, wanted).await;
            let mut answers = locked(&call.relay.state).holding.len();
            locked(&call.relay.state).armed = true;
            call.route(!wanted);
            call.caught(&case).await;
            call.route(wanted);
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(held(&call.x), wanted, "{case}: a match, but not for good");
            assert!(call.told().is_empty(), "{case}: told before the answer");
            let before = locked(&call.relay.state).holding.len();
            call.relay.decide(0);
            wait(&mut call.events, |e| match e {
                PhoneEvent::Held { .. } => !wanted,
                PhoneEvent::Resumed { .. } => wanted,
                _ => false,
            })
            .await;
            answers += 1;
            call.settles(wanted, &mut answers, &case).await;
            let holding = locked(&call.relay.state).holding.clone();
            assert_eq!(holding[before - 1..], [!wanted, wanted], "{case}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn what_is_wanted_while_the_opposite_is_out_follows_when_that_is_answered() {
            tokio::join!(
                the_opposite_is_out(false, true),
                the_opposite_is_out(true, true),
                the_opposite_is_out(false, false),
                the_opposite_is_out(true, false),
            );
        }

        /// A hold waits to be sent again after a 491. One thread wants a resume and is slow to
        /// tell the phone; another wants the hold again. Were the resume told after it, the phone
        /// would drop the hold and tell nothing, and the call would stay as it is for good.
        async fn a_slow_thread_wants_the_opposite(listener: bool) {
            let case = format!("listener {listener}");
            let mut call = Relayed::start(listener, None, T1, false).await;
            locked(&call.relay.state).armed = true;
            call.route(true);
            call.caught(&case).await;
            call.relay.decide(491);
            tokio::time::sleep(Duration::from_millis(150)).await;
            let (bridge, x, leg) = (&call.bridge, &call.x, call.leg);
            x.stall_follow(Some(false));
            std::thread::scope(|scope| {
                scope.spawn(|| bridge.focus(leg));
                std::thread::sleep(Duration::from_millis(100));
                scope.spawn(|| bridge.hold(leg));
                std::thread::sleep(Duration::from_millis(100));
                x.stall_follow(None);
            });
            assert_eq!(bridge.mode(leg), Some(LegMode::Held), "{case}");
            // The 491 was told to nobody: the hold was to be sent again.
            let mut answers = 1;
            call.settles(true, &mut answers, &case).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn sip_ends_up_as_wanted_when_a_thread_is_slow_to_tell_the_phone() {
            tokio::join!(
                a_slow_thread_wants_the_opposite(false),
                a_slow_thread_wants_the_opposite(true),
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_mode_of_a_call_that_has_ended_is_not_brought_to_the_phones_next_call() {
            let proxy = TestProxy::start(0).unwrap();
            let port = proxy.addr().port();
            let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
            let x1 = answered(&bridge, port, 1, false).await;
            {
                // Held for a call before the one that is up, whose end is still to be told.
                let mut state = locked(&bridge.inner.state);
                let leg = state.legs.get_mut(&x1.leg.0).unwrap();
                (leg.mode, leg.call) = (LegMode::Held, Some(CallId(99)));
            }
            bridge.attach(x1.leg, x1.phone.clone());
            assert_eq!(sent(&bridge, x1.leg), 0, "the next call was held");
            // Neither call can be held or resumed through the other's mode.
            let up = x1.phone.current_call().unwrap();
            let refused = |call| bridge.resume_call(x1.leg, call).unwrap_err();
            assert_eq!(refused(up), BridgeError::Idle);
            assert_eq!(refused(CallId(99)), BridgeError::NoSuchCall);
            assert_eq!(bridge.mode(x1.leg), Some(LegMode::Held));
        }

        /// Its media runs before its answer is told to the Bridge, which still has the mode of
        /// the call before: nothing goes by that mode, of the microphone or of other calls.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_mode_of_a_call_that_has_ended_routes_no_sound_of_the_phones_next_call() {
            let proxy = TestProxy::start(0).unwrap();
            let port = proxy.addr().port();
            let (speaker, heard) = collector();
            let bridge = Bridge::new(speaker);
            let other = bridge.add_leg();
            bridge.call_active(other.id);
            let mut x1 = answered(&bridge, port, 1, false).await;
            let call = x1.phone.current_call().unwrap();
            bridge.attach(x1.leg, x1.phone.clone());
            // The frames of the call itself are not for this test.
            let routed = |carried: CallId, mode: LegMode| {
                let mut state = locked(&bridge.inner.state);
                let leg = state.legs.get_mut(&x1.leg.0).unwrap();
                (leg.mode, leg.call, leg.feed) = (mode, Some(carried), AudioFeed::new());
                leg.received = [(NEW, Instant::now())].into();
                let feed = leg.feed.clone();
                let mix = state.legs.get_mut(&other.id.0).unwrap();
                mix.mode = LegMode::Merged;
                mix.received = [(NEW, Instant::now())].into();
                drop(state);
                locked(&heard).clear();
                bridge.microphone().push(&NEW);
                bridge.tick();
                let speaker = *locked(&heard).iter().max().unwrap();
                (feed.next_frame()[0], speaker)
            };
            assert_eq!(routed(CallId(99), LegMode::Private), (0, 500));
            assert_eq!(routed(CallId(99), LegMode::Merged), (0, 500));
            // Control: the call that the phone is in.
            assert_eq!(routed(call, LegMode::Merged), (1000, 1000));
            x1.phone.hang_up(call).unwrap();
            wait(&mut x1._events, |e| matches!(e, PhoneEvent::Ended { .. })).await;
            assert_eq!(routed(call, LegMode::Merged), (0, 500), "it has ended");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_phone_keeps_nothing_of_a_call_that_has_ended() {
            let proxy = TestProxy::start(0).unwrap();
            let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
            let mut x1 = answered(&bridge, proxy.addr().port(), 1, false).await;
            let call = x1.phone.current_call().unwrap();
            assert_eq!(x1.phone.gates(), 1);
            x1.phone.hang_up(call).unwrap();
            wait(&mut x1._events, |e| matches!(e, PhoneEvent::Ended { .. })).await;
            assert_eq!(x1.phone.gates(), 0);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_named_command_takes_only_the_current_call_that_the_leg_carries() {
            let proxy = TestProxy::start(0).unwrap();
            let port = proxy.addr().port();
            let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
            let x1 = answered(&bridge, port, 1, true).await;
            let x2 = answered(&bridge, port, 2, true).await;
            eventually("X1 held on SIP and settled", || {
                held(&x1.phone) && settled(&bridge, x1.leg)
            })
            .await;
            let up = x1.phone.current_call().unwrap();
            let other = x2.phone.current_call().unwrap();
            let refusals = |call| {
                let pairs = [(x2.leg, other), (x1.leg, call)];
                [
                    bridge.focus_named(x1.leg, call),
                    bridge.split_named(x1.leg, call),
                    bridge.hold_named(x1.leg, call),
                    bridge.merge_named(&pairs),
                ]
            };
            // A dial that came too late is a call of the phone, but not its current one.
            let late = x1.phone.dial_unchecked("2099", false);
            for refused in refusals(late) {
                assert_eq!(refused, Err(BridgeError::NoSuchCall));
            }
            // The call is the phone's, but the leg's mode is still that of the call before.
            let carry = |call| {
                let mut state = locked(&bridge.inner.state);
                state.legs.get_mut(&x1.leg.0).unwrap().call = Some(call);
            };
            carry(CallId(99));
            for refused in refusals(up) {
                assert_eq!(refused, Err(BridgeError::Idle));
            }
            for refused in refusals(CallId(99)) {
                assert_eq!(refused, Err(BridgeError::NoSuchCall));
            }
            assert_eq!(bridge.mode(x1.leg), Some(LegMode::Held));
            assert_eq!(bridge.mode(x2.leg), Some(LegMode::Private));
            carry(up);
            let modes = bridge.merge_named(&[(x1.leg, up), (x2.leg, other), (x1.leg, up)]);
            let merged = [(x1.leg, LegMode::Merged), (x2.leg, LegMode::Merged)];
            assert_eq!(modes, Ok(merged.to_vec()));
        }

        /// A named command checks its call and changes the routing in one step: between the two
        /// the leg cannot pass to the next call, which would then be changed.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_named_command_never_changes_a_call_that_the_leg_took_over_after_its_check() {
            let proxy = TestProxy::start(0).unwrap();
            let port = proxy.addr().port();
            let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
            for merge in [false, true] {
                // Calls of its own: on a busy machine one may end during a race.
                let x1 = answered(&bridge, port, 1, true).await;
                let x2 = answered(&bridge, port, 2, true).await;
                let up = x1.phone.current_call().unwrap();
                let other = x2.phone.current_call().unwrap();
                let take_over = |call| {
                    let event = PhoneEvent::Answered { call, video: false };
                    bridge.phone_event(x1.leg, &event)
                };
                let command = || match merge {
                    false => bridge.hold_named(x1.leg, up).map(drop),
                    true => bridge
                        .merge_named(&[(x1.leg, up), (x2.leg, other)])
                        .map(drop),
                };
                // Which comes first in the race is up to the machine: a busy one may let the same
                // side win every round. So each order is seen once before it.
                take_over(up);
                assert!(command().is_ok(), "merge {merge}: not taken");
                take_over(CallId(999));
                assert!(command().is_err(), "merge {merge}: taken too late");
                take_over(up);
                let mut changed = 0;
                race(
                    1_000..40_000,
                    // The leg carries another call, which no command names, and has the focus.
                    |round| drop(take_over(CallId(1000 + u64::from(round)))),
                    || _ = command(),
                    || {
                        changed += usize::from(bridge.mode(x1.leg) != Some(LegMode::Private));
                        take_over(up);
                    },
                );
                assert_eq!(changed, 0, "merge {merge}: the next call was changed");
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn attaching_a_phone_brings_its_call_to_the_legs_mode_at_once() {
            let proxy = TestProxy::start(0).unwrap();
            let port = proxy.addr().port();
            let bridge = Bridge::new(Arc::new(|_: &Frame| {}));
            let x1 = answered(&bridge, port, 1, false).await;
            locked(&bridge.inner.state)
                .legs
                .get_mut(&x1.leg.0)
                .unwrap()
                .mode = LegMode::Held;
            assert_eq!(sent(&bridge, x1.leg), 0);
            assert!(!x1.phone.pictures_held());
            bridge.attach(x1.leg, x1.phone.clone());
            assert!(x1.phone.pictures_held(), "the camera goes on");
            assert_eq!(sent(&bridge, x1.leg), 1, "attach sent no hold");
            eventually("the call is held on SIP", || held(&x1.phone)).await;
        }
    }
}
