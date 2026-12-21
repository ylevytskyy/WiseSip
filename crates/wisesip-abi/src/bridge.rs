//! The Bridge behind the C functions of "include/wisesip.h": the Core's [wisesip_core::Bridge]
//! with a clock thread, the microphone (a tone, or what is pushed), and one events thread that
//! delivers both bridge callbacks from a bounded queue.
//!
//! A [WsBridge] pointer is the pointer of an [Arc] of a [Hub] ([Arc::into_raw]); a bridged phone
//! holds a clone, so the memory outlives a stop that came too early, though the header forbids
//! one: [ws_bridge_stop] answers WS_ERR_WRONG_STATE while a phone is a member.

use crate::{
    callback, in_callback,
    media::{self, Capture},
    phone::WsPhone,
    types::*,
};
use std::{
    collections::VecDeque,
    ffi::c_void,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use wisesip_audio::{Resampler, stream::FRAME_SAMPLES, tone::Tone};
use wisesip_core::{
    AudioFeed, AudioTap, Bridge, BridgeClock, BridgeError, BridgeLeg, CallId, LegId, LegMode,
    PhoneEvent, PhoneHandle,
};

/// The Core's own rate, which everything is brought to and from.
const CORE_RATE: u32 = 8_000;
/// The amplitude of the microphone tone: the Core's own tone amplitude.
const TONE_AMPLITUDE: i16 = 8_000;
/// Chunks of audio kept for the bridge's on_audio; above this the oldest is dropped (500 ms).
const MAX_AUDIO_CHUNKS: usize = 25;
const FRAME: Duration = Duration::from_millis(20);

type OnAudio = unsafe extern "C" fn(*mut c_void, *const i16, usize, u32);
type OnMode = unsafe extern "C" fn(*mut c_void, *mut WsPhone, i32);

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The caller's context and callbacks.
struct Sink {
    context: *mut c_void,
    on_audio: Option<OnAudio>,
    on_mode: Option<OnMode>,
    rate: u32,
}

// The context is the caller's, who is told (in the header) that the callbacks arrive on the
// bridge's events thread.
unsafe impl Send for Sink {}
unsafe impl Sync for Sink {}

enum Item {
    Audio(Vec<i16>),
    /// The leg may have modes to tell.
    Modes(LegId),
}

/// What the events thread delivers, in order. Audio is dropped oldest first above
/// MAX_AUDIO_CHUNKS; of the modes only a word that a leg may have some is here, once per leg.
#[derive(Default)]
struct Queue {
    state: Mutex<(VecDeque<Item>, bool)>,
    wake: Condvar,
}

impl Queue {
    fn push(&self, item: Item) {
        let mut state = locked(&self.state);
        if state.1 {
            return;
        }
        if matches!(item, Item::Audio(_)) {
            let chunks = state
                .0
                .iter()
                .filter(|i| matches!(i, Item::Audio(_)))
                .count();
            if chunks >= MAX_AUDIO_CHUNKS
                && let Some(oldest) = state.0.iter().position(|i| matches!(i, Item::Audio(_)))
            {
                state.0.remove(oldest);
            }
        }
        state.0.push_back(item);
        self.wake.notify_one();
    }

    /// The next item; None once the queue is closed.
    fn next(&self) -> Option<Item> {
        let mut state = locked(&self.state);
        loop {
            if state.1 {
                return None;
            }
            if let Some(item) = state.0.pop_front() {
                return Some(item);
            }
            state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn close(&self) {
        locked(&self.state).1 = true;
        self.wake.notify_all();
    }
}

struct Member {
    leg: LegId,
    /// The phone's pointer; 0 until ws_phone_start has made it.
    phone: usize,
    /// Events of the phone that the routing has taken into account, and those whose on_event
    /// has returned. Each phone counts its own.
    routed: u64,
    delivered: u64,
    /// The call that the modes are of now; 0: none.
    call: u64,
    /// The modes still to be told, in order.
    pending: VecDeque<Kept>,
    /// An Item::Modes of the leg is on the queue.
    woken: bool,
    /// The phone is being stopped: nothing more is told for it.
    leaving: bool,
}

/// A mode still to be told.
struct Kept {
    mode: i32,
    call: u64,
    /// How many of the phone's events have to be delivered before it.
    after: u64,
}

impl Kept {
    /// Neither an idle, which closes a call, nor a mode of another call.
    fn of_call(&self, call: u64) -> bool {
        self.mode != WS_LEG_IDLE && self.call == call
    }
}

impl Member {
    /// Whether the first of the modes kept may be told now.
    fn ready(&self) -> bool {
        let due = |kept: &Kept| kept.after <= self.delivered;
        self.phone != 0 && !self.leaving && self.pending.front().is_some_and(due)
    }

    /// Keep a mode to be told. Of each call at most two are kept besides its idle: the oldest,
    /// so that some mode is told however often the routing changes, and the newest.
    fn keep(&mut self, mode: i32) {
        let call = self.call;
        let kept = self.pending.len();
        if mode != WS_LEG_IDLE
            && kept >= 2
            && self.pending.range(kept - 2..).all(|k| k.of_call(call))
        {
            self.pending.pop_back();
            if self.pending[kept - 2].mode == mode {
                return;
            }
        }
        self.pending.push_back(Kept {
            mode,
            call,
            after: self.routed,
        });
    }
}

#[derive(Default)]
struct Members {
    list: Vec<Member>,
    /// The leg whose on_mode runs now. No lock is held while it does.
    telling: Option<LegId>,
}

impl Members {
    fn of(&mut self, leg: LegId) -> Option<&mut Member> {
        self.list.iter_mut().find(|m| m.leg == leg)
    }
}

/// What the events thread and the speaker share.
struct Shared {
    queue: Queue,
    members: Mutex<Members>,
    /// An on_mode has returned: a phone leaving waits for the one that names it.
    told: Condvar,
    sink: Sink,
}

pub(crate) struct Hub {
    shared: Arc<Shared>,
    bridge: Bridge,
    /// Held while the routing is changed and the modes it changed are queued: threads that route
    /// at once tell the modes in the order of their changes. No callback runs under it.
    routing: Mutex<()>,
    clock: Mutex<Option<BridgeClock>>,
    events: Mutex<Option<JoinHandle<()>>>,
    /// The thread that feeds the microphone tone, and its stop flag.
    pump: Mutex<Option<JoinHandle<()>>>,
    pump_stop: Arc<AtomicBool>,
    tone: bool,
    capture: Mutex<Capture>,
    stopped: AtomicBool,
}

/// A phone's place in a bridge.
#[derive(Clone)]
pub(crate) struct Membership {
    pub(crate) hub: Arc<Hub>,
    pub(crate) leg: LegId,
}

fn mode_number(mode: LegMode) -> i32 {
    match mode {
        LegMode::Idle => WS_LEG_IDLE,
        LegMode::Held => WS_LEG_HELD,
        LegMode::Private => WS_LEG_PRIVATE,
        LegMode::Merged => WS_LEG_MERGED,
    }
}

fn status_of(error: BridgeError) -> WsStatus {
    match error {
        BridgeError::NoSuchLeg => WS_ERR_INVALID_ARGUMENT,
        BridgeError::NoSuchCall => WS_ERR_NO_SUCH_CALL,
        BridgeError::Idle | BridgeError::WrongState => WS_ERR_WRONG_STATE,
        BridgeError::Merged => WS_ERR_MERGED,
        BridgeError::NotMerged | BridgeError::TooFewLegs => WS_ERR_NOT_MERGED,
    }
}

/// The hub behind a pointer the caller got from ws_bridge_start, borrowed.
unsafe fn hub<'a>(bridge: *mut WsBridge) -> Option<&'a Hub> {
    unsafe { bridge.cast::<Hub>().as_ref() }
}

impl Hub {
    /// Keep the modes a change of the routing gave, to be told; the caller holds `routing`.
    fn tell(&self, changes: Vec<(LegId, LegMode)>) {
        for (leg, mode) in changes {
            let mut members = locked(&self.shared.members);
            if let Some(member) = members.of(leg).filter(|m| !m.leaving) {
                member.keep(mode_number(mode));
                self.shared.wake(member);
            }
        }
    }

    /// An event of the phone of the leg, before the phone's caller gets it. The modes told from
    /// here on come after its on_event.
    pub(crate) fn phone_event(&self, leg: LegId, event: &PhoneEvent) {
        let _routing = locked(&self.routing);
        let ended = {
            let mut members = locked(&self.shared.members);
            members.of(leg).is_some_and(|member| {
                member.routed += 1;
                if let PhoneEvent::Answered { call, .. } = event {
                    member.call = call.0;
                }
                matches!(event, PhoneEvent::Ended { call, .. } if call.0 == member.call)
            })
        };
        self.tell(self.bridge.phone_event(leg, event));
        if ended && let Some(member) = locked(&self.shared.members).of(leg) {
            member.call = 0;
        }
    }

    /// The end of the call is about to be delivered. No mode of it but its idle is told from
    /// here on, and none runs when this returns: what comes later cannot be taken for a mode of
    /// the next call. Every mode of the call has been kept by now, as its end has been routed.
    pub(crate) fn call_ending(&self, leg: LegId, call: CallId) {
        let mut members = locked(&self.shared.members);
        if let Some(member) = members.of(leg) {
            member.pending.retain(|kept| !kept.of_call(call.0));
        }
        drop(self.shared.until_told(members, leg));
    }

    /// The next event of the phone of the leg has been delivered: its on_event has returned, or
    /// it told the caller nothing. The bridge's events thread tells what waited for it.
    pub(crate) fn event_delivered(&self, leg: LegId) {
        if let Some(member) = locked(&self.shared.members).of(leg) {
            member.delivered += 1;
            self.shared.wake(member);
        }
    }

    /// Leave the microphone out of what the far end of the leg gets.
    pub(crate) fn set_microphone_muted(&self, leg: LegId, muted: bool) {
        self.bridge.set_microphone_muted(leg, muted);
    }

    pub(crate) fn attach(&self, leg: LegId, phone: PhoneHandle) {
        self.bridge.attach(leg, phone);
    }

    /// ws_call_hold of a bridged phone: the hold of its leg, if `call` is the call it carries.
    pub(crate) fn hold_call(&self, leg: LegId, call: CallId) -> WsStatus {
        self.reroute(|bridge| bridge.hold_call(leg, call))
    }

    /// ws_call_resume of a bridged phone: the focus of its leg, if `call` is held and the call
    /// it carries.
    pub(crate) fn resume_call(&self, leg: LegId, call: CallId) -> WsStatus {
        self.reroute(|bridge| bridge.resume_call(leg, call))
    }

    /// The phone has its pointer: on_mode may name it from now on.
    pub(crate) fn register(&self, leg: LegId, phone: *mut WsPhone) {
        if let Some(member) = locked(&self.shared.members).of(leg) {
            member.phone = phone as usize;
            self.shared.wake(member);
        }
    }

    /// The phone leaves: nothing more is told for it, and when this returns no on_mode that
    /// names it runs. Only one that runs already is waited for.
    pub(crate) fn leave(&self, leg: LegId) {
        {
            let mut members = locked(&self.shared.members);
            if let Some(member) = members.of(leg) {
                member.leaving = true;
            }
            let mut members = self.shared.until_told(members, leg);
            members.list.retain(|m| m.leg != leg);
        }
        let _routing = locked(&self.routing);
        self.tell(self.bridge.remove_leg(leg));
    }

    fn leg_of(&self, phone: *mut WsPhone) -> Result<LegId, WsStatus> {
        let phone = unsafe { phone.as_ref() }.ok_or(WS_ERR_INVALID_ARGUMENT)?;
        match &phone.bridge {
            Some(m) if std::ptr::eq(Arc::as_ptr(&m.hub), self) => Ok(m.leg),
            _ => Err(WS_ERR_INVALID_ARGUMENT),
        }
    }

    /// Change the routing and tell the modes it changed, as one step.
    fn reroute(
        &self,
        change: impl FnOnce(&Bridge) -> Result<Vec<(LegId, LegMode)>, BridgeError>,
    ) -> WsStatus {
        let _routing = locked(&self.routing);
        match change(&self.bridge) {
            Ok(changes) => {
                self.tell(changes);
                WS_OK
            }
            Err(error) => status_of(error),
        }
    }

    fn route(
        &self,
        phone: *mut WsPhone,
        change: impl FnOnce(&Bridge, LegId) -> Result<Vec<(LegId, LegMode)>, BridgeError>,
    ) -> WsStatus {
        match self.leg_of(phone) {
            Ok(leg) => self.reroute(|bridge| change(bridge, leg)),
            Err(status) => status,
        }
    }
}

/// How many samples of the microphone of `bridge`, which runs, wait for its clock. It is not in
/// the C ABI: it exists so a test can wait until they have been taken.
#[doc(hidden)]
pub unsafe fn microphone_queued(bridge: *mut WsBridge) -> usize {
    unsafe { hub(bridge) }.map_or(0, |hub| hub.bridge.microphone().queued())
}

/// The microphone's feed of a bridge whose clock is stopped: nothing takes from it.
#[cfg(test)]
pub(crate) unsafe fn still_microphone(bridge: *mut WsBridge) -> AudioFeed {
    let hub = unsafe { hub(bridge) }.unwrap();
    drop(locked(&hub.clock).take());
    hub.bridge.microphone()
}

/// A new leg for a phone that names a bridge in its config; the phone is a member from here
/// until Hub::leave.
pub(crate) unsafe fn join(bridge: *mut WsBridge) -> Result<(Membership, BridgeLeg), WsStatus> {
    if bridge.is_null() {
        return Err(WS_ERR_INVALID_ARGUMENT);
    }
    let hub = unsafe {
        Arc::increment_strong_count(bridge.cast::<Hub>());
        Arc::from_raw(bridge.cast::<Hub>())
    };
    let mut members = locked(&hub.shared.members);
    if hub.stopped.load(Ordering::SeqCst) {
        return Err(WS_ERR_INVALID_ARGUMENT);
    }
    let leg = hub.bridge.add_leg();
    members.list.push(Member {
        leg: leg.id,
        phone: 0,
        routed: 0,
        delivered: 0,
        call: 0,
        pending: VecDeque::new(),
        woken: false,
        leaving: false,
    });
    drop(members);
    let leg_id = leg.id;
    Ok((Membership { hub, leg: leg_id }, leg))
}

/// The speaker of the bridge: each 20 ms frame to the playback rate, onto the queue.
fn speaker(shared: &Arc<Shared>) -> Option<AudioTap> {
    if shared.sink.on_audio.is_none() {
        return Some(Arc::new(|_| {}));
    }
    let rate = shared.sink.rate;
    let resampler = Resampler::new(CORE_RATE, rate)?;
    let chunk = FRAME_SAMPLES * (rate / CORE_RATE) as usize;
    let shared = Arc::downgrade(shared);
    let state = Mutex::new((resampler, Vec::<i16>::new(), Vec::<i16>::new()));
    Some(Arc::new(move |frame| {
        let Some(shared) = shared.upgrade() else {
            return;
        };
        let mut state = locked(&state);
        let (resampler, pending, scratch) = &mut *state;
        scratch.clear();
        resampler.process(frame, scratch);
        pending.extend_from_slice(scratch);
        while pending.len() >= chunk {
            shared.queue.push(Item::Audio(pending[..chunk].to_vec()));
            pending.drain(..chunk);
        }
    }))
}

impl Shared {
    /// Have the events thread look at the modes of the member, when it may tell one and has not
    /// been asked to yet.
    fn wake(&self, member: &mut Member) {
        if member.ready() && !member.woken {
            member.woken = true;
            self.queue.push(Item::Modes(member.leg));
        }
    }

    /// Wait until no on_mode that names the phone of the leg runs. The lock is given back as it
    /// was when that was seen.
    fn until_told<'a>(
        &self,
        mut members: MutexGuard<'a, Members>,
        leg: LegId,
    ) -> MutexGuard<'a, Members> {
        while members.telling == Some(leg) {
            let woken = self.told.wait(members);
            members = woken.unwrap_or_else(|e| e.into_inner());
        }
        members
    }
}

/// Tell the modes of a leg up to the first that has to wait: for the phone's pointer, or for an
/// event of the phone. Nothing is told for a leg that leaves, and no lock is held while an
/// on_mode runs.
fn deliver_modes(shared: &Shared, leg: LegId) {
    let mut members = locked(&shared.members);
    if let Some(member) = members.of(leg) {
        member.woken = false;
    }
    while let Some(member) = members.of(leg).filter(|m| m.ready()) {
        let Some(kept) = member.pending.pop_front() else {
            return;
        };
        let Some(on_mode) = shared.sink.on_mode else {
            continue;
        };
        let phone = member.phone as *mut WsPhone;
        members.telling = Some(leg);
        drop(members);
        callback(|| unsafe { on_mode(shared.sink.context, phone, kept.mode) });
        members = locked(&shared.members);
        members.telling = None;
        shared.told.notify_all();
    }
}

fn deliver_all(shared: Arc<Shared>) {
    let sink = &shared.sink;
    while let Some(item) = shared.queue.next() {
        match item {
            Item::Audio(samples) => {
                if let Some(on_audio) = sink.on_audio {
                    callback(|| unsafe {
                        on_audio(sink.context, samples.as_ptr(), samples.len(), sink.rate)
                    });
                }
            }
            Item::Modes(leg) => deliver_modes(&shared, leg),
        }
    }
}

/// Feed the bridge's microphone with a tone, 20 ms at a time, until told to stop.
fn pump_tone(feed: AudioFeed, hz: u32, stop: Arc<AtomicBool>) {
    let mut tone = Tone::new(hz, CORE_RATE, TONE_AMPLITUDE);
    let mut next = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        let mut frame = [0i16; FRAME_SAMPLES];
        tone.fill(&mut frame);
        feed.push(&frame);
        next += FRAME;
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}

/// The bytes at the offset of a caller's struct of size bytes, when it reaches them.
unsafe fn field<T: Copy>(base: *const u8, size: u32, offset: usize) -> Option<T> {
    (size as usize >= offset + size_of::<T>())
        .then(|| unsafe { base.add(offset).cast::<T>().read_unaligned() })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_bridge_start(
    config: *const WsBridgeConfig,
    callbacks: *const WsBridgeCallbacks,
    out: *mut *mut WsBridge,
) -> WsStatus {
    if out.is_null() {
        return WS_ERR_INVALID_ARGUMENT;
    }
    unsafe { *out = std::ptr::null_mut() };
    if config.is_null() || callbacks.is_null() {
        return WS_ERR_INVALID_ARGUMENT;
    }
    let (config, given) = (config.cast::<u8>(), callbacks.cast::<u8>());
    let size = |base: *const u8| unsafe { base.cast::<u32>().read_unaligned() };
    let (config_size, callbacks_size) = (size(config), size(given));
    // The rate is needed; the tone is read when the caller's struct reaches it.
    let Some(rate) = (unsafe {
        field::<u32>(
            config,
            config_size,
            std::mem::offset_of!(WsBridgeConfig, playback_rate),
        )
    }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    let tone_hz = unsafe {
        field::<u32>(
            config,
            config_size,
            std::mem::offset_of!(WsBridgeConfig, tone_hz),
        )
    }
    .unwrap_or(0);
    let rate = match rate {
        0 => CORE_RATE,
        8_000 | 16_000 | 48_000 => rate,
        _ => return WS_ERR_UNSUPPORTED,
    };
    let Some(context) = (unsafe {
        field::<*mut c_void>(
            given,
            callbacks_size,
            std::mem::offset_of!(WsBridgeCallbacks, context),
        )
    }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    let on_audio = unsafe {
        field::<Option<OnAudio>>(
            given,
            callbacks_size,
            std::mem::offset_of!(WsBridgeCallbacks, on_audio),
        )
    }
    .flatten();
    let on_mode = unsafe {
        field::<Option<OnMode>>(
            given,
            callbacks_size,
            std::mem::offset_of!(WsBridgeCallbacks, on_mode),
        )
    }
    .flatten();

    let shared = Arc::new(Shared {
        queue: Queue::default(),
        members: Mutex::default(),
        told: Condvar::new(),
        sink: Sink {
            context,
            on_audio,
            on_mode,
            rate,
        },
    });
    let Some(tap) = speaker(&shared) else {
        return WS_ERR_UNSUPPORTED;
    };
    let bridge = Bridge::new(tap);
    let Ok(events) = std::thread::Builder::new()
        .name("wisesip-bridge-events".into())
        .spawn({
            let shared = shared.clone();
            move || deliver_all(shared)
        })
    else {
        return WS_ERR_UNSUPPORTED;
    };
    let pump_stop = Arc::new(AtomicBool::new(false));
    let pump = (tone_hz != 0)
        .then(|| {
            let (feed, stop) = (bridge.microphone(), pump_stop.clone());
            std::thread::Builder::new()
                .name("wisesip-bridge-tone".into())
                .spawn(move || pump_tone(feed, tone_hz, stop))
                .ok()
        })
        .flatten();
    if tone_hz != 0 && pump.is_none() {
        shared.queue.close();
        let _ = events.join();
        return WS_ERR_UNSUPPORTED;
    }
    let clock = bridge.start_clock();
    let hub = Arc::new(Hub {
        shared,
        bridge,
        routing: Mutex::new(()),
        clock: Mutex::new(Some(clock)),
        events: Mutex::new(Some(events)),
        pump: Mutex::new(pump),
        pump_stop,
        tone: tone_hz != 0,
        capture: Mutex::default(),
        stopped: AtomicBool::new(false),
    });
    unsafe { *out = Arc::into_raw(hub).cast_mut().cast::<WsBridge>() };
    WS_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_bridge_stop(bridge: *mut WsBridge) -> WsStatus {
    let Some(hub) = (unsafe { hub(bridge) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    if in_callback() {
        return WS_ERR_IN_CALLBACK;
    }
    {
        let members = locked(&hub.shared.members);
        if !members.list.is_empty() {
            return WS_ERR_WRONG_STATE;
        }
        if hub.stopped.swap(true, Ordering::SeqCst) {
            return WS_ERR_INVALID_ARGUMENT;
        }
    }
    // The clock first, so nothing more is queued; then the events thread, which is told to end.
    drop(locked(&hub.clock).take());
    hub.pump_stop.store(true, Ordering::SeqCst);
    if let Some(pump) = locked(&hub.pump).take() {
        let _ = pump.join();
    }
    hub.shared.queue.close();
    if let Some(events) = locked(&hub.events).take() {
        let _ = events.join();
    }
    // The caller's reference; the memory goes with the last of the phones' clones.
    drop(unsafe { Arc::from_raw(bridge.cast::<Hub>()) });
    WS_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_bridge_push_audio(
    bridge: *mut WsBridge,
    samples: *const i16,
    frames: usize,
    sample_rate: u32,
    channels: u32,
) -> WsStatus {
    let at = media::taken();
    let Some(hub) = (unsafe { hub(bridge) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    if samples.is_null() && frames > 0 {
        return WS_ERR_INVALID_ARGUMENT;
    }
    if !matches!(channels, 1 | 2) {
        return WS_ERR_UNSUPPORTED;
    }
    let Some(count) = frames.checked_mul(channels as usize) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    // A tone microphone takes no audio; what is pushed is dropped.
    if hub.tone {
        return WS_OK;
    }
    let samples = if count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(samples, count) }
    };
    let microphone = hub.bridge.microphone();
    match locked(&hub.capture).push(&microphone, samples, sample_rate, channels, at) {
        Ok(()) => WS_OK,
        Err(status) => status,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_bridge_focus(bridge: *mut WsBridge, phone: *mut WsPhone) -> WsStatus {
    let Some(hub) = (unsafe { hub(bridge) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    hub.route(phone, |bridge, leg| bridge.focus(leg))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_bridge_merge(
    bridge: *mut WsBridge,
    phones: *const *mut WsPhone,
    count: usize,
) -> WsStatus {
    let Some(hub) = (unsafe { hub(bridge) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    if phones.is_null() && count > 0 {
        return WS_ERR_INVALID_ARGUMENT;
    }
    let phones = if count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(phones, count) }
    };
    let legs: Result<Vec<LegId>, WsStatus> = phones.iter().map(|p| hub.leg_of(*p)).collect();
    let legs = match legs {
        Ok(legs) => legs,
        Err(status) => return status,
    };
    hub.reroute(|bridge| bridge.merge(&legs))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_bridge_split(bridge: *mut WsBridge, phone: *mut WsPhone) -> WsStatus {
    let Some(hub) = (unsafe { hub(bridge) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    hub.route(phone, |bridge, leg| bridge.split(leg))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_bridge_hold(bridge: *mut WsBridge, phone: *mut WsPhone) -> WsStatus {
    let Some(hub) = (unsafe { hub(bridge) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    hub.route(phone, |bridge, leg| bridge.hold(leg))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_bridge_focus_call(
    bridge: *mut WsBridge,
    phone: *mut WsPhone,
    call: WsCallId,
) -> WsStatus {
    let Some(hub) = (unsafe { hub(bridge) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    hub.route(phone, |bridge, leg| bridge.focus_named(leg, CallId(call)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_bridge_split_call(
    bridge: *mut WsBridge,
    phone: *mut WsPhone,
    call: WsCallId,
) -> WsStatus {
    let Some(hub) = (unsafe { hub(bridge) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    hub.route(phone, |bridge, leg| bridge.split_named(leg, CallId(call)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_bridge_hold_call(
    bridge: *mut WsBridge,
    phone: *mut WsPhone,
    call: WsCallId,
) -> WsStatus {
    let Some(hub) = (unsafe { hub(bridge) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    hub.route(phone, |bridge, leg| bridge.hold_named(leg, CallId(call)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_bridge_merge_calls(
    bridge: *mut WsBridge,
    phones: *const *mut WsPhone,
    calls: *const WsCallId,
    count: usize,
) -> WsStatus {
    let Some(hub) = (unsafe { hub(bridge) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    if (phones.is_null() || calls.is_null()) && count > 0 {
        return WS_ERR_INVALID_ARGUMENT;
    }
    let (phones, calls): (&[*mut WsPhone], &[WsCallId]) = if count == 0 {
        (&[], &[])
    } else {
        unsafe {
            (
                std::slice::from_raw_parts(phones, count),
                std::slice::from_raw_parts(calls, count),
            )
        }
    };
    let pair = |(phone, call): (&*mut WsPhone, &WsCallId)| Ok((hub.leg_of(*phone)?, CallId(*call)));
    let pairs: Result<Vec<(LegId, CallId)>, WsStatus> =
        phones.iter().zip(calls).map(pair).collect();
    match pairs {
        Ok(pairs) => hub.reroute(|bridge| bridge.merge_named(&pairs)),
        Err(status) => status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn record(context: *mut c_void, phone: *mut WsPhone, mode: i32) {
        let seen = unsafe { &*(context as *const Mutex<Vec<(usize, i32)>>) };
        locked(seen).push((phone as usize, mode));
    }

    fn start_recording(seen: &Mutex<Vec<(usize, i32)>>) -> *mut WsBridge {
        let config = WsBridgeConfig {
            struct_size: size_of::<WsBridgeConfig>() as u32,
            playback_rate: 0,
            tone_hz: 0,
        };
        let callbacks = WsBridgeCallbacks {
            struct_size: size_of::<WsBridgeCallbacks>() as u32,
            reserved: 0,
            context: seen as *const _ as *mut c_void,
            on_audio: None,
            on_mode: Some(record),
        };
        let mut bridge = std::ptr::null_mut();
        let status = unsafe { ws_bridge_start(&config, &callbacks, &mut bridge) };
        assert_eq!(status, WS_OK);
        bridge
    }

    fn answered() -> PhoneEvent {
        PhoneEvent::Answered {
            call: CallId(1),
            video: false,
        }
    }

    /// An event changes the routing and tells its modes as one step against the commands: while
    /// another change is under way it has not begun.
    #[test]
    fn an_event_of_a_phone_changes_no_mode_while_another_change_is_under_way() {
        let seen: Mutex<Vec<(usize, i32)>> = Mutex::default();
        let bridge = start_recording(&seen);
        let (phone, _leg) = unsafe { join(bridge) }.unwrap();
        let hub = &phone.hub;
        std::thread::scope(|scope| {
            let change = locked(&hub.routing);
            let event = scope.spawn(|| hub.phone_event(phone.leg, &answered()));
            std::thread::sleep(Duration::from_millis(300));
            let meanwhile = hub.bridge.mode(phone.leg);
            drop(change);
            event.join().unwrap();
            assert_eq!(meanwhile, Some(LegMode::Idle));
        });
        assert_eq!(hub.bridge.mode(phone.leg), Some(LegMode::Private));
        hub.leave(phone.leg);
        drop(phone);
        assert_eq!(unsafe { ws_bridge_stop(bridge) }, WS_OK);
    }

    /// What an on_mode that takes its time was told: the modes begun, and whether one runs. Never
    /// freed: the bridge of a test that fails goes on using it.
    #[derive(Default)]
    struct Slow {
        begun: Mutex<Vec<i32>>,
        running: AtomicBool,
        /// While true, an on_mode does not return.
        blocked: AtomicBool,
    }

    unsafe extern "C" fn slow(context: *mut c_void, _phone: *mut WsPhone, mode: i32) {
        let slow = unsafe { &*(context as *const Slow) };
        slow.running.store(true, Ordering::SeqCst);
        locked(&slow.begun).push(mode);
        std::thread::sleep(Duration::from_millis(20));
        while slow.blocked.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        slow.running.store(false, Ordering::SeqCst);
    }

    fn start_slow(slow_context: &Slow) -> *mut WsBridge {
        let config = WsBridgeConfig {
            struct_size: size_of::<WsBridgeConfig>() as u32,
            playback_rate: 0,
            tone_hz: 0,
        };
        let callbacks = WsBridgeCallbacks {
            struct_size: size_of::<WsBridgeCallbacks>() as u32,
            reserved: 0,
            context: slow_context as *const _ as *mut c_void,
            on_audio: None,
            on_mode: Some(slow),
        };
        let mut bridge = std::ptr::null_mut();
        let status = unsafe { ws_bridge_start(&config, &callbacks, &mut bridge) };
        assert_eq!(status, WS_OK);
        bridge
    }

    fn wait_for(what: &str, condition: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Several modes may be told when the phone leaves: only the one that runs is waited for,
    /// also when the wait is woken for nothing, and none is begun after it.
    #[test]
    fn leaving_waits_for_the_running_on_mode_only_and_no_other_is_begun() {
        for _ in 0..20 {
            let seen: &Slow = Box::leak(Box::default());
            seen.blocked.store(true, Ordering::SeqCst);
            let bridge = start_slow(seen);
            let (phone, _leg) = unsafe { join(bridge) }.unwrap();
            let hub = &phone.hub;
            hub.register(phone.leg, 0x1000 as *mut WsPhone);
            hub.phone_event(phone.leg, &answered());
            hub.event_delivered(phone.leg);
            wait_for("the first on_mode", || seen.running.load(Ordering::SeqCst));
            hub.reroute(|bridge| bridge.hold(phone.leg));
            hub.reroute(|bridge| bridge.focus(phone.leg));
            hub.reroute(|bridge| bridge.hold(phone.leg));
            let left = AtomicBool::new(false);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    hub.leave(phone.leg);
                    let running = seen.running.load(Ordering::SeqCst);
                    left.store(true, Ordering::SeqCst);
                    assert!(!running, "an on_mode runs after the phone has left");
                });
                for _ in 0..50 {
                    hub.shared.told.notify_all();
                    std::thread::sleep(Duration::from_millis(1));
                }
                let early = left.load(Ordering::SeqCst);
                seen.blocked.store(false, Ordering::SeqCst);
                assert!(!early, "the phone left while its on_mode was running");
            });
            std::thread::sleep(Duration::from_millis(30));
            assert_eq!(*locked(&seen.begun), [WS_LEG_PRIVATE]);
            drop(phone);
            assert_eq!(unsafe { ws_bridge_stop(bridge) }, WS_OK);
        }
    }

    /// The end of a call is told only once the on_mode that runs has returned, also when the wait
    /// is woken for nothing, and no other mode of that call is begun but its idle. The end of
    /// another call (a dial that came too late) drops none.
    #[test]
    fn the_end_of_a_call_waits_for_its_running_on_mode_and_drops_its_other_modes() {
        for _ in 0..10 {
            let seen: &Slow = Box::leak(Box::default());
            seen.blocked.store(true, Ordering::SeqCst);
            let bridge = start_slow(seen);
            let (phone, _leg) = unsafe { join(bridge) }.unwrap();
            let (hub, leg) = (&phone.hub, phone.leg);
            let kept = || locked(&hub.shared.members).of(leg).unwrap().pending.len();
            let ended = |call: u64| PhoneEvent::Ended {
                call: CallId(call),
                end: wisesip_core::CallEnd::Cancelled,
                status: None,
                reason: String::new(),
                report: None,
            };
            hub.register(leg, 0x1000 as *mut WsPhone);
            hub.phone_event(leg, &answered());
            hub.phone_event(leg, &ended(9));
            hub.event_delivered(leg);
            hub.event_delivered(leg);
            wait_for("the first on_mode", || seen.running.load(Ordering::SeqCst));
            hub.reroute(|bridge| bridge.hold(leg));
            let told = AtomicBool::new(false);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    hub.call_ending(leg, CallId(9));
                    let other = kept();
                    hub.phone_event(leg, &ended(1));
                    hub.call_ending(leg, CallId(1));
                    let (running, now) = (seen.running.load(Ordering::SeqCst), kept());
                    told.store(true, Ordering::SeqCst);
                    hub.event_delivered(leg);
                    assert!(!running, "the end is told while an on_mode runs");
                    // The hold is told in the meantime, or was dropped; the idle is kept.
                    assert!(other <= 1 && now == 1, "kept {other}, then {now}");
                });
                for _ in 0..50 {
                    hub.shared.told.notify_all();
                    std::thread::sleep(Duration::from_millis(1));
                }
                let early = told.load(Ordering::SeqCst);
                seen.blocked.store(false, Ordering::SeqCst);
                assert!(!early, "the end did not wait for the on_mode");
            });
            wait_for("the idle", || {
                locked(&seen.begun).last() == Some(&WS_LEG_IDLE)
            });
            hub.leave(leg);
            drop(phone);
            assert_eq!(unsafe { ws_bridge_stop(bridge) }, WS_OK);
        }
    }

    /// The end of one call leaves the modes kept for another.
    #[test]
    fn the_end_of_a_call_drops_the_kept_modes_of_that_call_only() {
        let seen: Mutex<Vec<(usize, i32)>> = Mutex::default();
        let bridge = start_recording(&seen);
        let (phone, _leg) = unsafe { join(bridge) }.unwrap();
        let (hub, leg) = (&phone.hub, phone.leg);
        let kept = || -> Vec<i32> {
            let mut members = locked(&hub.shared.members);
            let pending = &members.of(leg).unwrap().pending;
            pending.iter().map(|k| k.mode).collect()
        };
        hub.register(leg, 0x1000 as *mut WsPhone);
        hub.phone_event(leg, &answered());
        hub.reroute(|bridge| bridge.hold(leg));
        hub.call_ending(leg, CallId(9));
        assert_eq!(kept(), [WS_LEG_PRIVATE, WS_LEG_HELD]);
        hub.call_ending(leg, CallId(1));
        assert_eq!(kept(), Vec::<i32>::new());
        hub.leave(leg);
        drop(phone);
        assert_eq!(unsafe { ws_bridge_stop(bridge) }, WS_OK);
    }

    /// However often the routing changes while on_event or on_mode does not return, few modes
    /// are kept, and the last one told is the mode of the leg.
    #[test]
    fn few_modes_are_kept_while_a_callback_does_not_return_and_the_newest_is_told() {
        for blocked_mode in [false, true] {
            let seen: &Slow = Box::leak(Box::default());
            let bridge = start_slow(seen);
            let (phone, _leg) = unsafe { join(bridge) }.unwrap();
            let hub = &phone.hub;
            hub.register(phone.leg, 0x1000 as *mut WsPhone);
            seen.blocked.store(blocked_mode, Ordering::SeqCst);
            hub.phone_event(phone.leg, &answered());
            if blocked_mode {
                hub.event_delivered(phone.leg);
                wait_for("the first on_mode", || seen.running.load(Ordering::SeqCst));
            }
            for _ in 0..5_000 {
                hub.reroute(|bridge| bridge.hold(phone.leg));
                hub.reroute(|bridge| bridge.focus(phone.leg));
            }
            hub.reroute(|bridge| bridge.hold(phone.leg));
            std::thread::sleep(Duration::from_millis(100));
            let waiting = locked(&hub.shared.queue.state).0.len();
            let kept = locked(&hub.shared.members)
                .of(phone.leg)
                .unwrap()
                .pending
                .len();
            seen.blocked.store(false, Ordering::SeqCst);
            assert!(
                kept + waiting <= 3,
                "on_mode blocked {blocked_mode}: {kept} modes kept, {waiting} items queued"
            );
            if !blocked_mode {
                hub.event_delivered(phone.leg);
            }
            wait_for("the mode it has", || {
                locked(&seen.begun).last() == Some(&WS_LEG_HELD)
            });
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(locked(&seen.begun).last(), Some(&WS_LEG_HELD));
            hub.leave(phone.leg);
            drop(phone);
            assert_eq!(unsafe { ws_bridge_stop(bridge) }, WS_OK);
        }
    }

    /// When modes between two that are the same were not told, the second is not told either: the
    /// modes of a call never repeat back to back, and still end with the mode it has.
    #[test]
    fn the_modes_told_of_a_call_never_repeat_back_to_back() {
        let (private, held) = (WS_LEG_PRIVATE, WS_LEG_HELD);
        // While on_event does not return, then while the on_mode of the private does not: what
        // is told after that many changes, which are a hold and a focus by turns.
        let even: [&[i32]; 2] = [&[private], &[private, held, private]];
        for (blocked_mode, even) in [false, true].into_iter().zip(even) {
            for changes in 1..=7 {
                let seen: &Slow = Box::leak(Box::default());
                let bridge = start_slow(seen);
                let (phone, _leg) = unsafe { join(bridge) }.unwrap();
                let (hub, leg) = (&phone.hub, phone.leg);
                hub.register(leg, 0x1000 as *mut WsPhone);
                seen.blocked.store(blocked_mode, Ordering::SeqCst);
                hub.phone_event(leg, &answered());
                if blocked_mode {
                    hub.event_delivered(leg);
                    wait_for("the first on_mode", || seen.running.load(Ordering::SeqCst));
                }
                for change in 0..changes {
                    let status = match change % 2 {
                        0 => hub.reroute(|bridge| bridge.hold(leg)),
                        _ => hub.reroute(|bridge| bridge.focus(leg)),
                    };
                    assert_eq!(status, WS_OK);
                }
                seen.blocked.store(false, Ordering::SeqCst);
                if !blocked_mode {
                    hub.event_delivered(leg);
                }
                let expected = match changes % 2 {
                    0 => even,
                    _ => &[private, held],
                };
                wait_for("every mode", || locked(&seen.begun).len() >= expected.len());
                // One more would have begun by now: an on_mode takes 20 ms.
                std::thread::sleep(Duration::from_millis(80));
                let told = locked(&seen.begun).clone();
                assert!(
                    told.windows(2).all(|two| two[0] != two[1]),
                    "on_mode blocked {blocked_mode}, {changes} changes: a repeat in {told:?}"
                );
                assert_eq!(
                    told, expected,
                    "on_mode blocked {blocked_mode}, {changes} changes"
                );
                hub.leave(leg);
                drop(phone);
                assert_eq!(unsafe { ws_bridge_stop(bridge) }, WS_OK);
            }
        }
    }

    /// Each phone counts its own events: those of B do not release a mode of A.
    #[test]
    fn a_mode_waits_for_the_events_of_its_own_phone_only() {
        let seen: Mutex<Vec<(usize, i32)>> = Mutex::default();
        let bridge = start_recording(&seen);
        let (a, _a) = unsafe { join(bridge) }.unwrap();
        let (b, _b) = unsafe { join(bridge) }.unwrap();
        let hub = &a.hub;
        let told = |expected: &[(usize, i32)]| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while locked(&seen).len() < expected.len() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(*locked(&seen), expected);
        };
        hub.register(a.leg, 0x1000 as *mut WsPhone);
        hub.register(b.leg, 0x2000 as *mut WsPhone);
        hub.phone_event(a.leg, &answered());
        hub.phone_event(b.leg, &PhoneEvent::Registered { expires: 60 });
        hub.phone_event(b.leg, &answered());
        told(&[]);
        hub.event_delivered(b.leg);
        told(&[]);
        hub.event_delivered(b.leg);
        told(&[(0x2000, WS_LEG_PRIVATE)]);
        hub.event_delivered(a.leg);
        told(&[
            (0x2000, WS_LEG_PRIVATE),
            (0x1000, WS_LEG_PRIVATE),
            (0x1000, WS_LEG_HELD),
        ]);
        hub.leave(a.leg);
        hub.leave(b.leg);
        drop((a, b));
        assert_eq!(unsafe { ws_bridge_stop(bridge) }, WS_OK);
    }

    /// A phone that leaves with modes kept back takes them along: none is told, the bridge stops
    /// and nothing of it stays in memory.
    #[test]
    fn leaving_with_modes_kept_back_tells_none_and_leaks_nothing() {
        let seen: Mutex<Vec<(usize, i32)>> = Mutex::default();
        for round in 0..200 {
            let bridge = start_recording(&seen);
            let (phone, leg) = unsafe { join(bridge) }.unwrap();
            let hub = Arc::downgrade(&phone.hub);
            let shared = Arc::downgrade(&phone.hub.shared);
            phone.hub.register(phone.leg, 0x1000 as *mut WsPhone);
            phone.hub.phone_event(phone.leg, &answered());
            phone.hub.reroute(|bridge| bridge.hold(phone.leg));
            if round % 2 == 0 {
                // With the modes kept back already; else some may still be in the queue.
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(unsafe { ws_bridge_stop(bridge) }, WS_ERR_WRONG_STATE);
            phone.hub.leave(phone.leg);
            phone.hub.event_delivered(phone.leg);
            drop((phone, leg));
            assert_eq!(unsafe { ws_bridge_stop(bridge) }, WS_OK);
            assert!(hub.upgrade().is_none(), "round {round}: the hub is kept");
            assert!(shared.upgrade().is_none(), "round {round}: a queue is kept");
        }
        assert_eq!(*locked(&seen), []);
    }

    /// Threads that route at once: the last mode told of a leg is the mode it has. A leg told
    /// HELD last is not one whose far end hears the microphone.
    #[test]
    fn the_last_mode_told_is_the_mode_of_the_leg_when_threads_route_at_once() {
        let seen: Mutex<Vec<(usize, i32)>> = Mutex::default();
        let config = WsBridgeConfig {
            struct_size: size_of::<WsBridgeConfig>() as u32,
            playback_rate: 0,
            tone_hz: 0,
        };
        let callbacks = WsBridgeCallbacks {
            struct_size: size_of::<WsBridgeCallbacks>() as u32,
            reserved: 0,
            context: &seen as *const _ as *mut c_void,
            on_audio: None,
            on_mode: Some(record),
        };
        let mut bridge = std::ptr::null_mut();
        assert_eq!(
            unsafe { ws_bridge_start(&config, &callbacks, &mut bridge) },
            WS_OK
        );
        let (a, _a) = unsafe { join(bridge) }.unwrap();
        let (b, _b) = unsafe { join(bridge) }.unwrap();
        let (sentinel, _sentinel) = unsafe { join(bridge) }.unwrap();
        let hub = &a.hub;
        hub.register(sentinel.leg, 0x3000 as *mut WsPhone);
        for (pointer, leg) in [(0x1000, a.leg), (0x2000, b.leg)] {
            hub.register(leg, pointer as *mut WsPhone);
            let answered = PhoneEvent::Answered {
                call: CallId(1),
                video: false,
            };
            hub.phone_event(leg, &answered);
            hub.event_delivered(leg);
        }
        for round in 0..200 {
            std::thread::scope(|scope| {
                for thread in 0..4 {
                    scope.spawn(move || {
                        for i in 0..50 {
                            match (thread + i) % 4 {
                                0 => hub.reroute(|bridge| bridge.hold(a.leg)),
                                1 => hub.reroute(|bridge| bridge.focus(a.leg)),
                                2 => hub.reroute(|bridge| bridge.focus(b.leg)),
                                _ => hub.reroute(|bridge| bridge.merge(&[a.leg, b.leg])),
                            };
                        }
                    });
                }
            });
            // Queued after every mode of the round: once it is told, they all have been.
            hub.tell(vec![(sentinel.leg, LegMode::Idle)]);
            let told_to = |pointer| {
                let seen = locked(&seen);
                seen.iter().filter(|(p, _)| *p == pointer).count()
            };
            let deadline = Instant::now() + Duration::from_secs(10);
            while told_to(0x3000) <= round {
                assert!(Instant::now() < deadline, "the sentinel was not told");
                std::thread::sleep(Duration::from_millis(1));
            }
            for (pointer, leg) in [(0x1000, a.leg), (0x2000, b.leg)] {
                let mode = mode_number(hub.bridge.mode(leg).unwrap());
                let told = {
                    let seen = locked(&seen);
                    seen.iter().rfind(|(p, _)| *p == pointer).map(|(_, m)| *m)
                };
                assert_eq!(told, Some(mode), "round {round}: the last mode told");
            }
        }
        hub.leave(a.leg);
        hub.leave(b.leg);
        hub.leave(sentinel.leg);
        drop((a, b, sentinel));
        assert_eq!(unsafe { ws_bridge_stop(bridge) }, WS_OK);
    }

    /// A change of mode that happens before the phone is registered is kept, and delivered in
    /// order with the pointer once it is known.
    #[test]
    fn a_mode_before_the_phone_is_registered_is_delivered_after_it_with_its_pointer() {
        let seen: Mutex<Vec<(usize, i32)>> = Mutex::default();
        let config = WsBridgeConfig {
            struct_size: size_of::<WsBridgeConfig>() as u32,
            playback_rate: 0,
            tone_hz: 0,
        };
        let callbacks = WsBridgeCallbacks {
            struct_size: size_of::<WsBridgeCallbacks>() as u32,
            reserved: 0,
            context: &seen as *const _ as *mut c_void,
            on_audio: None,
            on_mode: Some(record),
        };
        let mut bridge = std::ptr::null_mut();
        assert_eq!(
            unsafe { ws_bridge_start(&config, &callbacks, &mut bridge) },
            WS_OK
        );
        let (membership, _leg) = unsafe { join(bridge) }.unwrap();
        let hub = &membership.hub;
        hub.tell(vec![(membership.leg, LegMode::Private)]);
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            locked(&seen).is_empty(),
            "on_mode ran before the phone had a pointer"
        );
        hub.tell(vec![(membership.leg, LegMode::Held)]);
        hub.register(membership.leg, 0x1000 as *mut WsPhone);
        hub.tell(vec![(membership.leg, LegMode::Idle)]);
        let deadline = Instant::now() + Duration::from_secs(5);
        while locked(&seen).len() < 3 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            *locked(&seen),
            [
                (0x1000, WS_LEG_PRIVATE),
                (0x1000, WS_LEG_HELD),
                (0x1000, WS_LEG_IDLE)
            ]
        );
        hub.leave(membership.leg);
        drop(membership);
        assert_eq!(unsafe { ws_bridge_stop(bridge) }, WS_OK);
    }
}
