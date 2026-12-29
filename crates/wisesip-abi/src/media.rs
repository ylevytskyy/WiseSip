//! Live media across the C ABI: the audio and the pictures a platform pushes in, and the audio
//! and the pictures the far end's call hands out through `on_audio` and `on_video`.

use crate::{callback, frame::WsFrame, in_callback, phone::WsPhone, types::*};
use std::{
    collections::VecDeque,
    ffi::c_void,
    sync::{Arc, Mutex, MutexGuard, RwLock, RwLockWriteGuard},
    time::Instant,
};
use wisesip_audio::{Resampler, downmix, stream::FRAME_SAMPLES};
use wisesip_core::{
    AudioFeed, AudioTap, CallId, CallSnapshot, CommandError, VideoTap, live::tapped_call,
};
use wisesip_video::{Frame, Picture, PixelFormat, Rotation, to_frame};

/// The Core's own rate, which everything is brought to and from.
const CORE_RATE: u32 = 8_000;
/// The only size of picture a call carries.
const PICTURE_WIDTH: u32 = 640;
const PICTURE_HEIGHT: u32 = 480;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// What decides whether a media callback may run: the call it belongs to, and whether the
/// phone still delivers at all. The callbacks hold the gate open while they run (a read lock), so
/// a change of the gate waits for those that are running and none starts after it.
pub(crate) struct Gate {
    state: RwLock<GateState>,
}

struct GateState {
    open: bool,
    /// The calls told as created and not yet ended, oldest first. Only their media is given.
    live: Vec<WsCallId>,
}

impl Gate {
    pub(crate) fn new() -> Arc<Gate> {
        Arc::new(Gate {
            state: RwLock::new(GateState {
                open: true,
                live: Vec::new(),
            }),
        })
    }

    fn write(&self) -> RwLockWriteGuard<'_, GateState> {
        self.state.write().unwrap_or_else(|e| e.into_inner())
    }

    /// The call was told as created (its CREATED callback has returned); its media may run.
    pub(crate) fn created(&self, call: WsCallId) {
        let mut state = self.write();
        if call != 0 && !state.live.contains(&call) {
            state.live.push(call);
        }
    }

    /// The call is over. Returns when no media callback of it runs any more, and none starts;
    /// call it before the call's ENDED event is delivered.
    pub(crate) fn ended(&self, call: WsCallId) {
        self.write().live.retain(|&live| live != call);
    }

    /// No media callback runs after this returns.
    pub(crate) fn close(&self) {
        self.write().open = false;
    }

    /// Run a callback of the caller's for media of `call`, when that lives and the gate is open.
    /// The next call's media may come before the end of the call before has been told, and is
    /// dropped until the call has been told itself. Media that no call is known of (in a test) is
    /// the oldest live call's.
    fn run(&self, call: Option<CallId>, deliver: impl FnOnce(WsCallId)) {
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        let live = match call {
            Some(CallId(call)) => state.live.contains(&call).then_some(call),
            None => state.live.first().copied(),
        };
        if let (true, Some(call)) = (state.open, live) {
            callback(|| deliver(call));
        }
    }
}

pub(crate) type OnAudio = unsafe extern "C" fn(*mut c_void, WsCallId, *const i16, usize, u32);

/// The caller's context and audio callback.
struct AudioSink {
    context: *mut c_void,
    on_audio: OnAudio,
}

// The context is the caller's, who is told (in the header) that the callbacks arrive on the
// Core's threads.
unsafe impl Send for AudioSink {}
unsafe impl Sync for AudioSink {}

impl AudioSink {
    fn deliver(&self, call: WsCallId, samples: &[i16], rate: u32) {
        unsafe { (self.on_audio)(self.context, call, samples.as_ptr(), samples.len(), rate) };
    }
}

/// Audio of the far end on its way to `on_audio`: from the Core's 8 kHz to the playback rate,
/// cut into whole frames of 20 ms.
struct Playback {
    /// The call all of this is of; 0 before the first.
    call: WsCallId,
    resampler: Resampler,
    pending: Vec<i16>,
    scratch: Vec<i16>,
}

/// The tap that hands the received audio to `on_audio`, at `rate`, 20 ms at a time.
pub(crate) fn audio_tap(
    gate: &Arc<Gate>,
    context: *mut c_void,
    on_audio: OnAudio,
    rate: u32,
) -> Option<AudioTap> {
    let resampler = Resampler::new(CORE_RATE, rate)?;
    let sink = AudioSink { context, on_audio };
    let gate = gate.clone();
    let chunk = FRAME_SAMPLES * (rate / CORE_RATE) as usize;
    let state = Mutex::new(Playback {
        call: 0,
        resampler,
        pending: Vec::new(),
        scratch: Vec::new(),
    });
    Some(Arc::new(move |frame| {
        gate.run(tapped_call(), |call| {
            let mut state = locked(&state);
            // The resampler remembers the end of the call before: none of it is this call's.
            if state.call != call
                && let Some(resampler) = Resampler::new(CORE_RATE, rate)
            {
                state.call = call;
                state.resampler = resampler;
                state.pending.clear();
            }
            let Playback {
                resampler,
                pending,
                scratch,
                ..
            } = &mut *state;
            scratch.clear();
            resampler.process(frame, scratch);
            pending.extend_from_slice(scratch);
            while pending.len() >= chunk {
                sink.deliver(call, &pending[..chunk], rate);
                pending.drain(..chunk);
            }
        });
    }))
}

/// Where a push is on its way into a feed, for a test that has a call start just then.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Taken,
    Converted,
}

#[cfg(test)]
type OnStep = Box<dyn Fn(Step)>;

#[cfg(test)]
thread_local! {
    static ON_STEP: std::cell::RefCell<Option<OnStep>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn step(step: Step) {
    ON_STEP.with_borrow(|on_step| {
        if let Some(on_step) = on_step {
            on_step(step);
        }
    });
}

/// When a push was called, which is what counts for the call that it is sent in: converting it
/// takes time, and it may have to wait for another push.
pub(crate) fn taken() -> Instant {
    let at = Instant::now();
    #[cfg(test)]
    step(Step::Taken);
    at
}

/// Audio a platform pushed: mixed to mono and resampled, on its way to the feed. The
/// resampler is kept while the rate stays the same, and no call's media starts.
#[derive(Default)]
pub(crate) struct Capture {
    resampler: Option<(u32, Resampler)>,
    /// When the far end last came to hear the feed, as the resampler knows it.
    began: Option<Instant>,
    /// How many samples each of the last pushes gave, and its time: those that the resampler may
    /// still have something of.
    recent: VecDeque<(usize, Instant)>,
    /// Of `converted`: how many samples have nothing in them from before which time.
    runs: Vec<(usize, Instant)>,
    mono: Vec<i16>,
    converted: Vec<i16>,
}

impl Capture {
    pub(crate) fn push(
        &mut self,
        feed: &AudioFeed,
        samples: &[i16],
        rate: u32,
        channels: u32,
        at: Instant,
    ) -> Result<(), WsStatus> {
        // The resampler remembers the last samples: none of those before a call's media started
        // is sent in it, nor is what was pushed before and comes here only now.
        let began = feed.began();
        if self.began != began {
            self.began = began;
            self.resampler = None;
        }
        if self
            .resampler
            .as_ref()
            .is_none_or(|(have, _)| *have != rate)
        {
            let resampler = Resampler::new(rate, CORE_RATE).ok_or(WS_ERR_UNSUPPORTED)?;
            self.resampler = Some((rate, resampler));
            self.recent.clear();
        }
        let Some((_, resampler)) = &mut self.resampler else {
            return Err(WS_ERR_UNSUPPORTED);
        };
        if began.is_some_and(|began| at < began) {
            return Ok(());
        }
        self.mono.clear();
        downmix(samples, channels, &mut self.mono);
        self.converted.clear();
        resampler.process(&self.mono, &mut self.converted);
        let memory = resampler.memory();
        if !self.mono.is_empty() {
            self.date(memory, at);
        }
        #[cfg(test)]
        step(Step::Converted);
        feed.push_filtered(&self.converted, at, &self.runs);
        Ok(())
    }

    /// Find the runs of `converted`, which was pushed at `at`: the first `memory` samples have
    /// something in them of the pushes before. Their times need not be in order.
    fn date(&mut self, memory: usize, at: Instant) {
        self.runs.clear();
        let count = self.converted.len();
        let mixed = count.min(memory);
        for n in 0..mixed {
            let mut left = memory - n;
            let mut oldest = at;
            for (len, pushed) in self.recent.iter().rev() {
                oldest = oldest.min(*pushed);
                left = left.saturating_sub(*len);
                if left == 0 {
                    break;
                }
            }
            self.runs.push((1, oldest));
        }
        self.runs.push((count - mixed, at));
        self.recent.push_back((count, at));
        let mut kept: usize = self.recent.iter().map(|(len, _)| len).sum();
        while let Some((len, _)) = self.recent.front()
            && kept - len >= memory
        {
            kept -= len;
            self.recent.pop_front();
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_phone_push_audio(
    phone: *mut WsPhone,
    samples: *const i16,
    frames: usize,
    sample_rate: u32,
    channels: u32,
) -> WsStatus {
    let at = taken();
    let Some(phone) = (unsafe { phone.as_ref() }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    // A bridged phone's audio is its leg's.
    if phone.bridge.is_some() {
        return WS_ERR_WRONG_STATE;
    }
    if samples.is_null() && frames > 0 {
        return WS_ERR_INVALID_ARGUMENT;
    }
    if !matches!(channels, 1 | 2) {
        return WS_ERR_UNSUPPORTED;
    }
    let Some(count) = frames.checked_mul(channels as usize) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    let samples = if count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(samples, count) }
    };
    match locked(&phone.capture).push(&phone.audio, samples, sample_rate, channels, at) {
        Ok(()) => WS_OK,
        Err(status) => status,
    }
}

pub(crate) type OnVideo = unsafe extern "C" fn(*mut c_void, WsCallId, *const WsFrame);

/// The caller's context and video callback.
struct VideoSink {
    context: *mut c_void,
    on_video: OnVideo,
}

unsafe impl Send for VideoSink {}
unsafe impl Sync for VideoSink {}

impl VideoSink {
    fn deliver(&self, call: WsCallId, frame: &WsFrame) {
        unsafe { (self.on_video)(self.context, call, frame) };
    }
}

/// The tap that hands each decoded picture to `on_video`, borrowed for the callback.
pub(crate) fn video_tap(gate: &Arc<Gate>, context: *mut c_void, on_video: OnVideo) -> VideoTap {
    let sink = VideoSink { context, on_video };
    let gate = gate.clone();
    Arc::new(move |frame: &Frame| {
        // The header promises planes with no padding, of exactly these lengths.
        let (width, height) = (frame.width as usize, frame.height as usize);
        let (luma, chroma) = (width * height, (width / 2) * (height / 2));
        if frame.y.len() < luma || frame.u.len() < chroma || frame.v.len() < chroma {
            return;
        }
        let borrowed = WsFrame::borrowed(frame);
        gate.run(tapped_call(), |call| sink.deliver(call, &borrowed));
    })
}

/// The bytes the Core reads of a plane: `stride * (rows - 1) + row` (the last row's padding is
/// not read); `None` when the stride is below the row or the length overflows.
fn plane_len(stride: usize, row: usize, rows: usize) -> Option<usize> {
    if stride < row {
        return None;
    }
    match rows.checked_sub(1) {
        None => Some(0),
        Some(n) => stride.checked_mul(n)?.checked_add(row),
    }
}

/// The side of a picture the Core takes: even, from 16 to 4096.
fn side_ok(side: u32) -> bool {
    (16..=4096).contains(&side) && side.is_multiple_of(2)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_phone_push_video(
    phone: *mut WsPhone,
    picture: *const WsPicture,
) -> WsStatus {
    let at = taken();
    let (Some(phone), Some(given)) = (unsafe { (phone.as_ref(), picture.as_ref()) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    if (given.struct_size as usize) < size_of::<WsPicture>() {
        return WS_ERR_INVALID_ARGUMENT;
    }
    let format = match given.format {
        WS_PIXEL_I420 => PixelFormat::I420,
        WS_PIXEL_NV12 => PixelFormat::Nv12,
        WS_PIXEL_NV21 => PixelFormat::Nv21,
        WS_PIXEL_BGRA => PixelFormat::Bgra,
        WS_PIXEL_RGBA => PixelFormat::Rgba,
        _ => return WS_ERR_UNSUPPORTED,
    };
    let rotation = match given.rotation {
        0 => Rotation::R0,
        90 => Rotation::R90,
        180 => Rotation::R180,
        270 => Rotation::R270,
        _ => return WS_ERR_UNSUPPORTED,
    };
    if !side_ok(given.width) || !side_ok(given.height) {
        return WS_ERR_UNSUPPORTED;
    }
    let (w, h) = (given.width as usize, given.height as usize);
    // Bytes in a row and rows, of each plane the format uses.
    let shapes: &[(usize, usize)] = match format {
        PixelFormat::I420 => &[(w, h), (w / 2, h / 2), (w / 2, h / 2)],
        PixelFormat::Nv12 | PixelFormat::Nv21 => &[(w, h), (w, h / 2)],
        PixelFormat::Bgra | PixelFormat::Rgba => &[(4 * w, h)],
    };
    let mut planes: [&[u8]; 3] = [&[], &[], &[]];
    let mut strides = [0usize; 3];
    for (i, &(row, rows)) in shapes.iter().enumerate() {
        let (data, stride) = (given.planes[i], given.strides[i]);
        let Some(len) = plane_len(stride, row, rows) else {
            return WS_ERR_INVALID_ARGUMENT;
        };
        if data.is_null() {
            return WS_ERR_INVALID_ARGUMENT;
        }
        // The caller's plane ends at the last row's picture bytes, with no padding after it.
        planes[i] = unsafe { std::slice::from_raw_parts(data, len) };
        strides[i] = stride;
    }
    if !phone.video.is_enabled() {
        return WS_ERR_WRONG_STATE;
    }
    let converted = to_frame(
        &Picture {
            format,
            width: given.width,
            height: given.height,
            planes,
            strides,
            rotation,
        },
        PICTURE_WIDTH,
        PICTURE_HEIGHT,
    );
    #[cfg(test)]
    step(Step::Converted);
    match converted {
        // A camera disabled since the check drops the picture; the caller is told so.
        Ok(frame) if phone.video.is_enabled() => {
            phone.video.push_captured(frame, at);
            WS_OK
        }
        Ok(_) => WS_ERR_WRONG_STATE,
        Err(_) => WS_ERR_INVALID_ARGUMENT,
    }
}

fn stats_of(snapshot: &CallSnapshot) -> WsStats {
    let video = snapshot.video.unwrap_or_default();
    WsStats {
        struct_size: size_of::<WsStats>() as u32,
        has_video: i32::from(snapshot.video.is_some()),
        duration_ms: u64::try_from(snapshot.duration.as_millis()).unwrap_or(u64::MAX),
        audio_rtp_sent: snapshot.audio_rtp_sent,
        audio_rtp_received: snapshot.audio.received,
        audio_rtp_lost: u64::try_from(snapshot.audio.lost).unwrap_or(0),
        video_rtp_sent: video.rtp_sent,
        video_rtp_received: video.rtp_received,
        video_frames_encoded: video.frames_encoded,
        video_frames_decoded: video.frames_decoded,
        video_keyframes_sent: video.keyframes_sent,
        video_pli_sent: video.pli_sent,
        video_pli_received: video.pli_received,
        video_bytes_sent: video.bytes_sent,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_call_stats(
    phone: *mut WsPhone,
    call: WsCallId,
    out: *mut WsStats,
) -> WsStatus {
    let (Some(phone), false) = (unsafe { phone.as_ref() }, out.is_null()) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    if in_callback() {
        return WS_ERR_IN_CALLBACK;
    }
    let Some(handle) = phone.running() else {
        return WS_ERR_NO_SUCH_CALL;
    };
    let answer = phone.run_and_wait(async move { handle.snapshot(CallId(call)).await });
    match answer {
        Some(Ok(snapshot)) => {
            unsafe { out.write(stats_of(&snapshot)) };
            WS_OK
        }
        Some(Err(CommandError::NoSuchCall)) => WS_ERR_NO_SUCH_CALL,
        Some(Err(CommandError::Stopped)) | None => WS_ERR_STOPPED,
        Some(Err(_)) => WS_ERR_WRONG_STATE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::{thread, time::Duration};

    /// The call a media callback would be given now, or `None` when none runs.
    fn media_call(gate: &Gate) -> Option<u64> {
        let mut seen = None;
        gate.run(None, |call| seen = Some(call));
        seen
    }

    /// The same, for media that is known to be of `call`.
    fn media_of(gate: &Gate, call: u64) -> Option<u64> {
        let mut seen = None;
        gate.run(Some(CallId(call)), |call| seen = Some(call));
        seen
    }

    #[test]
    fn media_is_given_as_its_own_calls_and_only_while_that_one_lives() {
        let gate = Gate::new();
        gate.created(1);
        assert_eq!(media_of(&gate, 1), Some(1));
        assert_eq!(media_of(&gate, 2), None, "not told yet");
        gate.created(2);
        assert_eq!((media_of(&gate, 1), media_of(&gate, 2)), (Some(1), Some(2)));
        gate.ended(1);
        assert_eq!((media_of(&gate, 1), media_of(&gate, 2)), (None, Some(2)));
        gate.close();
        assert_eq!(media_of(&gate, 2), None);
    }

    #[test]
    fn a_dial_the_core_refuses_late_does_not_take_the_media_from_the_call_that_runs() {
        let gate = Gate::new();
        assert_eq!(
            media_call(&gate),
            None,
            "nothing runs before a call is created"
        );
        gate.created(1);
        gate.created(2);
        gate.ended(2);
        assert_eq!(media_call(&gate), Some(1));
        gate.ended(1);
        assert_eq!(media_call(&gate), None);
    }

    #[test]
    fn a_call_taken_out_waits_for_the_callback_in_flight_and_none_starts_after_it() {
        let gate = Gate::new();
        gate.created(1);
        let (inside_tx, inside_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let runner = {
            let gate = gate.clone();
            thread::spawn(move || {
                gate.run(None, |_| {
                    inside_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                });
            })
        };
        inside_rx.recv().unwrap();
        let returned = Arc::new(AtomicBool::new(false));
        let clearer = {
            let (gate, returned) = (gate.clone(), returned.clone());
            thread::spawn(move || {
                gate.ended(1);
                returned.store(true, Ordering::SeqCst);
            })
        };
        thread::sleep(Duration::from_millis(200));
        assert!(
            !returned.load(Ordering::SeqCst),
            "the call was taken out while a callback of it was still running"
        );
        release_tx.send(()).unwrap();
        clearer.join().unwrap();
        runner.join().unwrap();
        assert_eq!(media_call(&gate), None, "a callback started after the end");
    }

    /// The phone of a push: it never reaches a server, as no call is needed. Nor are events.
    fn phone(bridge: *mut WsBridge) -> *mut WsPhone {
        unsafe extern "C" fn on_event(_: *mut c_void, _: *const WsEvent) {}
        let config = WsPhoneConfig {
            struct_size: size_of::<WsPhoneConfig>() as u32,
            transport: WS_TRANSPORT_UDP,
            user: c"1001".as_ptr(),
            password: c"secret".as_ptr(),
            domain: c"127.0.0.1".as_ptr(),
            port: 9,
            reserved: 0,
            playback_rate: 0,
            outbound_proxy: std::ptr::null(),
            ca_file: std::ptr::null(),
            bridge,
            tone_hz: 0,
            message_types: std::ptr::null(),
            e2e_key: std::ptr::null(),
            e2e_state: std::ptr::null(),
            e2e_state_len: 0,
            media_encryption: 0,
            key_exchange: 0,
            ice: 0,
            ice_reserved: 0,
            ice_servers: std::ptr::null(),
            ice_server_count: 0,
            network_changes: 0,
            network_reserved: 0,
        };
        let callbacks = WsCallbacks {
            struct_size: size_of::<WsCallbacks>() as u32,
            reserved: 0,
            context: std::ptr::null_mut(),
            on_event: Some(on_event),
            on_audio: None,
            on_video: None,
        };
        let mut phone = std::ptr::null_mut();
        let status = unsafe { crate::ws_phone_start(&config, &callbacks, &mut phone) };
        assert_eq!(status, WS_OK);
        phone
    }

    /// Have `begin` run at `wanted` of every push of this thread.
    fn at_step(wanted: Step, begin: impl Fn() + 'static) {
        ON_STEP.set(Some(Box::new(move |step| {
            if step == wanted {
                thread::sleep(Duration::from_millis(1));
                begin();
            }
        })));
    }

    const LOUD: [i16; 960] = [12_000; 960];

    #[test]
    fn sound_whose_push_began_before_a_calls_media_is_not_sent_in_the_call() {
        let phone = phone(std::ptr::null_mut());
        let feed = unsafe { &(*phone).audio };
        let push = |samples: &[i16]| unsafe {
            ws_phone_push_audio(phone, samples.as_ptr(), samples.len(), 48_000, 1)
        };
        for wanted in [Step::Taken, Step::Converted] {
            let started = feed.clone();
            at_step(wanted, move || started.begin());
            assert_eq!(push(&LOUD), WS_OK);
            assert_eq!(feed.next_frame(), [0; FRAME_SAMPLES], "{wanted:?}");
            ON_STEP.set(None);
            // Nor does the filter bring any of it.
            assert_eq!(push(&[0; 960]), WS_OK);
            assert_eq!(
                feed.next_frame(),
                [0; FRAME_SAMPLES],
                "{wanted:?}: after it"
            );
            assert_eq!(push(&LOUD), WS_OK);
            assert_ne!(feed.next_frame(), [0; FRAME_SAMPLES], "{wanted:?}: new");
        }
        unsafe { crate::ws_phone_stop(phone) };
    }

    #[test]
    fn sound_whose_push_into_a_bridge_began_before_an_answer_is_not_sent_after_it() {
        let config = WsBridgeConfig {
            struct_size: size_of::<WsBridgeConfig>() as u32,
            playback_rate: 0,
            tone_hz: 0,
        };
        let callbacks = WsBridgeCallbacks {
            struct_size: size_of::<WsBridgeCallbacks>() as u32,
            reserved: 0,
            context: std::ptr::null_mut(),
            on_audio: None,
            on_mode: None,
        };
        let mut bridge = std::ptr::null_mut();
        let status = unsafe { crate::ws_bridge_start(&config, &callbacks, &mut bridge) };
        assert_eq!(status, WS_OK);
        let feed = unsafe { crate::bridge::still_microphone(bridge) };
        let push =
            || unsafe { crate::ws_bridge_push_audio(bridge, LOUD.as_ptr(), LOUD.len(), 48_000, 1) };
        for wanted in [Step::Taken, Step::Converted] {
            let started = feed.clone();
            at_step(wanted, move || started.begin());
            assert_eq!(push(), WS_OK);
            assert_eq!(feed.next_frame(), [0; FRAME_SAMPLES], "{wanted:?}");
            ON_STEP.set(None);
            assert_eq!(push(), WS_OK);
            assert_ne!(feed.next_frame(), [0; FRAME_SAMPLES], "{wanted:?}: new");
        }
        assert_eq!(unsafe { crate::ws_bridge_stop(bridge) }, WS_OK);
    }

    #[test]
    fn a_picture_whose_push_began_before_a_calls_video_is_not_sent_in_the_call() {
        let phone = phone(std::ptr::null_mut());
        let feed = unsafe { &(*phone).video };
        let (luma, chroma) = (vec![200u8; 640 * 480], vec![128u8; 320 * 240]);
        let picture = WsPicture {
            struct_size: size_of::<WsPicture>() as u32,
            format: WS_PIXEL_I420,
            width: 640,
            height: 480,
            rotation: 0,
            reserved: 0,
            planes: [luma.as_ptr(), chroma.as_ptr(), chroma.as_ptr()],
            strides: [640, 320, 320],
        };
        for wanted in [Step::Taken, Step::Converted] {
            let started = feed.clone();
            at_step(wanted, move || started.begin());
            assert_eq!(unsafe { ws_phone_push_video(phone, &picture) }, WS_OK);
            assert!(feed.take().1.is_none(), "{wanted:?}");
            ON_STEP.set(None);
            assert_eq!(unsafe { ws_phone_push_video(phone, &picture) }, WS_OK);
            assert!(feed.take().1.is_some(), "{wanted:?}: new");
        }
        unsafe { crate::ws_phone_stop(phone) };
    }

    /// Whether a push is refused is what the feed says, which is what is sent: the two cannot
    /// disagree, however many threads switch the camera at once.
    #[test]
    fn a_picture_is_refused_exactly_while_the_feed_is_off() {
        let phone = phone(std::ptr::null_mut());
        let feed = unsafe { &(*phone).video };
        let (luma, chroma) = ([200u8; 256], [128u8; 64]);
        let picture = WsPicture {
            struct_size: size_of::<WsPicture>() as u32,
            format: WS_PIXEL_I420,
            width: 16,
            height: 16,
            rotation: 0,
            reserved: 0,
            planes: [luma.as_ptr(), chroma.as_ptr(), chroma.as_ptr()],
            strides: [16, 8, 8],
        };
        let push = || unsafe { ws_phone_push_video(phone, &picture) };
        // Switched off while the picture is converted: the caller is told.
        let switched = feed.clone();
        at_step(Step::Converted, move || switched.set_enabled(false));
        assert_eq!(push(), WS_ERR_WRONG_STATE, "off meanwhile");
        ON_STEP.set(None);
        feed.set_enabled(true);
        // Off when it was pushed, and on again while it would be converted.
        feed.set_enabled(false);
        let switched = feed.clone();
        at_step(Step::Converted, move || switched.set_enabled(true));
        assert_eq!(push(), WS_ERR_WRONG_STATE, "off at the push");
        ON_STEP.set(None);
        // As two threads that cross may leave them.
        feed.set_enabled(false);
        assert_eq!(push(), WS_ERR_WRONG_STATE, "off");
        feed.set_enabled(true);
        assert_eq!(push(), WS_OK, "on");
        let switch = |on| unsafe { crate::ws_phone_set_camera_enabled(phone, on) };
        switch(false);
        feed.set_enabled(true);
        assert_eq!(push(), WS_OK, "on again");
        let address = phone as usize;
        for _ in 0..500 {
            let start = std::sync::Barrier::new(2);
            thread::scope(|scope| {
                for on in [false, true] {
                    let start = &start;
                    scope.spawn(move || {
                        start.wait();
                        let phone = address as *mut WsPhone;
                        unsafe { crate::ws_phone_set_camera_enabled(phone, on) };
                    });
                }
            });
            let on = feed.take().0;
            assert_eq!(push() == WS_OK, on, "the feed is on: {on}");
        }
        unsafe { crate::ws_phone_stop(phone) };
    }

    /// A push that waits for its turn was called before: the filter must not get it either.
    #[test]
    fn the_filter_takes_nothing_from_before_a_calls_media() {
        let feed = AudioFeed::new();
        let mut capture = Capture::default();
        let before = Instant::now();
        thread::sleep(Duration::from_millis(1));
        capture.push(&feed, &LOUD, 48_000, 1, before).unwrap();
        feed.begin();
        capture.push(&feed, &LOUD, 48_000, 1, before).unwrap();
        let refused = capture.push(&feed, &LOUD, 1234, 1, before);
        assert_eq!(refused, Err(WS_ERR_UNSUPPORTED));
        capture
            .push(&feed, &[0; 960], 48_000, 1, Instant::now())
            .unwrap();
        assert_eq!(feed.next_frame(), [0; FRAME_SAMPLES]);
        // Between two pushes of one call the filter is kept.
        capture
            .push(&feed, &LOUD, 48_000, 1, Instant::now())
            .unwrap();
        feed.next_frame();
        capture
            .push(&feed, &[0; 960], 48_000, 1, Instant::now())
            .unwrap();
        assert_ne!(feed.next_frame(), [0; FRAME_SAMPLES]);
    }

    /// Several far ends hear a bridge's microphone, so its filter goes on when one more comes to:
    /// that one does not get what the filter remembers either, however small the pushes are and
    /// in whatever order they come, and new sound is there within a frame.
    #[test]
    fn a_far_end_gets_nothing_from_before_out_of_the_filter() {
        for rate in [16_000usize, 44_100, 48_000] {
            for piece in [rate / 50, rate / 1_000, 7] {
                let case = format!("{rate} Hz, {piece} at a time");
                let bridge = wisesip_core::Bridge::new(Arc::new(|_| {}));
                let legs = [bridge.add_leg(), bridge.add_leg()];
                legs.iter().for_each(|leg| drop(bridge.call_active(leg.id)));
                bridge.merge(&legs.each_ref().map(|leg| leg.id)).unwrap();
                let mut capture = Capture::default();
                let mut push = |level: i16, count: usize, at: &dyn Fn() -> Instant| {
                    for piece in vec![level; count].chunks(piece) {
                        let rate = rate as u32;
                        let pushed = capture.push(&bridge.microphone(), piece, rate, 1, at());
                        pushed.unwrap();
                    }
                };
                let frame = || {
                    bridge.tick();
                    legs.each_ref().map(|leg| leg.feed.next_frame())
                };
                let now = || Instant::now();
                bridge.set_microphone_muted(legs[0].id, true);
                let waited = now();
                thread::sleep(Duration::from_millis(1));
                push(0, rate / 50, &now);
                frame();
                // The last of it waited for its turn since before the rest.
                push(12_000, rate / 50 - 2 * piece.min(rate / 100), &now);
                push(12_000, 2 * piece.min(rate / 100), &|| waited);
                let muted = now();
                thread::sleep(Duration::from_millis(1));
                bridge.set_microphone_muted(legs[0].id, false);
                assert!(muted > waited);
                push(0, rate / 25, &now);
                let frames = [frame(), frame(), frame()];
                let loud = |leg: usize| {
                    let heard =
                        |frame: &&[[i16; FRAME_SAMPLES]; 2]| frame[leg].iter().any(|s| *s != 0);
                    frames.iter().filter(heard).count()
                };
                assert_eq!(loud(0), 0, "{case}: old sound");
                // Control: the filter brings some of it in the frame after it.
                assert_eq!(loud(1), 2, "{case}: the other");
                // New sound is late by the length of the filter at most.
                bridge.set_microphone_muted(legs[0].id, true);
                while legs[0].feed.next_frame() != frame()[0] {}
                bridge.set_microphone_muted(legs[0].id, false);
                push(12_000, rate / 25, &now);
                let [first, other] = frame();
                let starts = |frame: [i16; FRAME_SAMPLES]| frame.iter().position(|s| *s > 6_000);
                let late = starts(first).unwrap() - starts(other).unwrap();
                println!("MEASURED {case}: new sound {late} samples late");
                assert!(late < 40, "{case}: {late} samples late");
            }
        }
    }

    /// A push from before that waited until after newer ones: what the filter mixes of it into
    /// the next is as old as it, though a new push is further back.
    #[test]
    fn a_push_that_waited_is_the_oldest_wherever_it_is_in_the_filter() {
        let bridge = wisesip_core::Bridge::new(Arc::new(|_| {}));
        let legs = [bridge.add_leg(), bridge.add_leg()];
        legs.iter().for_each(|leg| drop(bridge.call_active(leg.id)));
        bridge.merge(&legs.each_ref().map(|leg| leg.id)).unwrap();
        bridge.set_microphone_muted(legs[0].id, true);
        let waited = Instant::now();
        thread::sleep(Duration::from_millis(1));
        bridge.set_microphone_muted(legs[0].id, false);
        let mut capture = Capture::default();
        // The one that waited is shorter than the filter.
        for (level, count, at) in [(0, 960, None), (12_000, 48, Some(waited)), (0, 960, None)] {
            let at = at.unwrap_or_else(Instant::now);
            let samples = vec![level; count];
            let pushed = capture.push(&bridge.microphone(), &samples, 48_000, 1, at);
            pushed.unwrap();
        }
        let mut got = [Vec::new(), Vec::new()];
        for _ in 0..3 {
            bridge.tick();
            for (leg, got) in legs.iter().zip(&mut got) {
                got.extend(leg.feed.next_frame());
            }
        }
        assert!(got[0].iter().all(|s| *s == 0), "old sound");
        assert!(got[1].iter().any(|s| *s != 0), "the other hears it");
    }

    /// With a new call the filter starts anew, and what it gives is new from the first sample.
    #[test]
    fn the_first_sound_of_a_call_does_not_wait_for_a_filter_that_was_dropped() {
        let bridge = wisesip_core::Bridge::new(Arc::new(|_| {}));
        let leg = bridge.add_leg();
        let mut capture = Capture::default();
        let mut push = || {
            let pushed = capture.push(&bridge.microphone(), &LOUD, 48_000, 1, Instant::now());
            pushed.unwrap();
        };
        push();
        thread::sleep(Duration::from_millis(1));
        bridge.call_active(leg.id);
        push();
        bridge.tick();
        let loud = leg.feed.next_frame().iter().position(|s| *s > 6_000);
        assert!(loud.is_some_and(|first| first < 25), "{loud:?}");
    }

    /// What `on_audio` was given: the call, and the samples.
    type Given = Mutex<Vec<(WsCallId, Vec<i16>)>>;

    unsafe extern "C" fn keep(
        context: *mut c_void,
        call: WsCallId,
        samples: *const i16,
        count: usize,
        _rate: u32,
    ) {
        let samples = unsafe { std::slice::from_raw_parts(samples, count) }.to_vec();
        locked(unsafe { &*(context as *const Given) }).push((call, samples));
    }

    #[test]
    fn a_call_is_given_no_sound_of_the_call_before_it() {
        for rate in [8_000, 16_000, 48_000] {
            let given = Given::default();
            let gate = Gate::new();
            let context = &given as *const Given as *mut c_void;
            let tap = audio_tap(&gate, context, keep, rate).unwrap();
            let loud = [12_000; FRAME_SAMPLES];
            gate.created(1);
            tap(&loud);
            tap(&loud);
            gate.ended(1);
            // The media of the next call may run before its call has been told.
            tap(&loud);
            gate.created(2);
            tap(&[0; FRAME_SAMPLES]);
            tap(&loud);
            tap(&[0; FRAME_SAMPLES]);
            let given = locked(&given);
            let calls: Vec<WsCallId> = given.iter().map(|(call, _)| *call).collect();
            assert_eq!(calls, [1, 1, 2, 2, 2], "{rate}");
            let count = FRAME_SAMPLES * rate as usize / 8_000;
            assert!(given.iter().all(|(_, s)| s.len() == count), "{rate}");
            assert!(given[2].1.iter().all(|s| *s == 0), "{rate}: old sound");
            // Within a call the resampler is kept.
            let kept = given[4].1.iter().any(|s| *s != 0);
            assert_eq!(kept, rate != 8_000, "{rate}");
        }
    }

    #[test]
    fn a_plane_is_read_up_to_the_last_rows_picture_bytes_and_no_further() {
        assert_eq!(plane_len(1344, 1280, 720), Some(1344 * 719 + 1280));
        assert_eq!(plane_len(1280, 1280, 720), Some(1280 * 720));
        assert_eq!(plane_len(8, 4, 1), Some(4));
        assert_eq!(plane_len(8, 4, 0), Some(0));
        assert_eq!(plane_len(3, 4, 2), None);
        assert_eq!(plane_len(usize::MAX, 4, 3), None);
        assert_eq!(plane_len(usize::MAX / 2 + 1, usize::MAX / 2 + 1, 2), None);
    }
}
