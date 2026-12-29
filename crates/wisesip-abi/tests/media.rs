//! Media through the exported functions only, on a `TestProxy`: audio at any rate in and out,
//! pictures of any format in, pictures kept past their callback, and the counters.

#![allow(dead_code)]

use std::{
    ffi::{CString, c_void},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use wisesip::types::*;
use wisesip::*;
use wisesip_testproxy::TestProxy;

const WAIT: Duration = Duration::from_secs(15);

/// One call of `on_audio`, copied.
struct Chunk {
    call: u64,
    count: usize,
    rate: u32,
    samples: Vec<i16>,
}

fn empty_stats() -> WsStats {
    unsafe { std::mem::zeroed() }
}

/// What the callbacks of one phone share with the test.
#[derive(Default)]
struct Seen {
    /// (kind, change) of every event.
    events: Mutex<Vec<(i32, i32)>>,
    audio: Mutex<Vec<Chunk>>,
    audio_calls: AtomicUsize,
    /// While set, `on_audio` takes 1.5 s over each call.
    slow_audio: AtomicBool,
    /// Calls of `on_audio` that have begun and not returned.
    audio_in_flight: AtomicUsize,
    video_calls: AtomicUsize,
    /// Width and height of every frame `on_video` got.
    sizes: Mutex<Vec<(u32, u32)>>,
    /// The newest frame, as RGBA at its own width.
    last_rgba: Mutex<Vec<u8>>,
    /// While set, `on_event` does not return from the first ANSWERED.
    block_answered: AtomicBool,
    /// The phone has more than one call with pictures.
    several_calls: AtomicBool,
    /// The call of every frame `on_video` got.
    pictures_of: Mutex<Vec<u64>>,
    phone: AtomicPtr<WsPhone>,
    /// While set, `on_video` keeps the next frame once.
    keep: AtomicBool,
    /// What `ws_call_stats` answered when it was called inside `on_event` (at the answer) and
    /// inside `on_video`.
    stats_in_event: Mutex<Option<WsStatus>>,
    stats_in_video: Mutex<Option<WsStatus>>,
    /// What `ws_frame_copy` answered, inside `on_video`, to each row of `COPY_ROWS`.
    copy_answers: Mutex<Option<Vec<WsStatus>>>,
    kept: Mutex<Option<Kept>>,
}

/// A frame retained inside `on_video`, and what it held there.
struct Kept {
    borrowed: usize,
    retained: usize,
    retained_again: usize,
    planes: [Vec<u8>; 3],
    strides: [usize; 3],
    rgba: Vec<u8>,
}

/// The three planes of `frame` as `(bytes, stride)`, copied.
unsafe fn read_planes(frame: *const WsFrame) -> ([Vec<u8>; 3], [usize; 3]) {
    let height = unsafe { ws_frame_height(frame) } as usize;
    let mut planes: [Vec<u8>; 3] = Default::default();
    let mut strides = [0usize; 3];
    for plane in 0..3 {
        let rows = if plane == 0 { height } else { height / 2 };
        let data = unsafe { ws_frame_plane(frame, plane as i32, &mut strides[plane]) };
        assert!(!data.is_null());
        planes[plane] = unsafe { std::slice::from_raw_parts(data, strides[plane] * rows) }.to_vec();
    }
    (planes, strides)
}

unsafe fn read_rgba(frame: *const WsFrame) -> Vec<u8> {
    let (width, height) = unsafe { (ws_frame_width(frame), ws_frame_height(frame)) };
    let stride = 4 * width as usize;
    let mut rgba = vec![0u8; stride * height as usize];
    let status =
        unsafe { ws_frame_copy(frame, WS_PIXEL_RGBA, rgba.as_mut_ptr(), rgba.len(), stride) };
    assert_eq!(status, WS_OK);
    rgba
}

impl Seen {
    fn callbacks_so_far(&self) -> usize {
        self.events.lock().unwrap().len()
            + self.audio_calls.load(Ordering::SeqCst)
            + self.video_calls.load(Ordering::SeqCst)
    }
}

unsafe extern "C" fn on_event(context: *mut c_void, event: *const WsEvent) {
    let seen = unsafe { &*(context as *const Seen) };
    let event = unsafe { &*event };
    seen.events.lock().unwrap().push((event.kind, event.change));
    if event.change == WS_CHANGE_ANSWERED {
        let mut stats = empty_stats();
        let status = unsafe { ws_call_stats(seen.phone.load(Ordering::SeqCst), 1, &mut stats) };
        *seen.stats_in_event.lock().unwrap() = Some(status);
        while seen.block_answered.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(1));
        }
    }
}

unsafe extern "C" fn on_audio(
    context: *mut c_void,
    call: WsCallId,
    samples: *const i16,
    count: usize,
    sample_rate: u32,
) {
    let seen = unsafe { &*(context as *const Seen) };
    seen.audio_in_flight.fetch_add(1, Ordering::SeqCst);
    let samples = unsafe { std::slice::from_raw_parts(samples, count) }.to_vec();
    seen.audio.lock().unwrap().push(Chunk {
        call,
        count,
        rate: sample_rate,
        samples,
    });
    seen.audio_calls.fetch_add(1, Ordering::SeqCst);
    if seen.slow_audio.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(1500));
    }
    seen.audio_in_flight.fetch_sub(1, Ordering::SeqCst);
}

/// (format, dst_size, dst_stride, answer) for a 640x480 picture: a format the header does not
/// list for `ws_frame_copy`, and a destination one byte short for each that it does.
const COPY_ROWS: [(i32, usize, usize, WsStatus); 6] = [
    (WS_PIXEL_NV21, 460_800, 640, WS_ERR_UNSUPPORTED),
    (WS_PIXEL_RGBA, 1_228_799, 2560, WS_ERR_INVALID_ARGUMENT),
    (WS_PIXEL_BGRA, 0, 2560, WS_ERR_INVALID_ARGUMENT),
    (WS_PIXEL_NV12, 460_799, 640, WS_ERR_INVALID_ARGUMENT),
    (WS_PIXEL_I420, 460_799, 640, WS_ERR_INVALID_ARGUMENT),
    (WS_PIXEL_I420, 460_800, 640, WS_OK),
];

unsafe extern "C" fn on_video(context: *mut c_void, call: WsCallId, frame: *const WsFrame) {
    let seen = unsafe { &*(context as *const Seen) };
    let several = seen.several_calls.load(Ordering::SeqCst);
    assert!(
        call == 1 || several,
        "the frame names the call it belongs to"
    );
    seen.pictures_of.lock().unwrap().push(call);
    let (width, height) = unsafe { (ws_frame_width(frame), ws_frame_height(frame)) };
    let stride = 4 * width as usize;
    let mut rgba = vec![0u8; stride * height as usize];
    let status =
        unsafe { ws_frame_copy(frame, WS_PIXEL_RGBA, rgba.as_mut_ptr(), rgba.len(), stride) };
    assert_eq!(status, WS_OK);
    seen.sizes.lock().unwrap().push((width, height));
    *seen.last_rgba.lock().unwrap() = rgba;
    if seen.keep.swap(false, Ordering::SeqCst) {
        let (planes, strides) = unsafe { read_planes(frame) };
        let retained = unsafe { ws_frame_retain(frame) };
        let retained_again = unsafe { ws_frame_retain(retained) };
        let rgba = unsafe { read_rgba(frame) };
        *seen.kept.lock().unwrap() = Some(Kept {
            borrowed: frame as usize,
            retained: retained as usize,
            retained_again: retained_again as usize,
            planes,
            strides,
            rgba,
        });
    }
    let mut probe = seen.stats_in_video.lock().unwrap();
    if probe.is_none() {
        let mut stats = empty_stats();
        *probe = Some(unsafe { ws_call_stats(seen.phone.load(Ordering::SeqCst), 1, &mut stats) });
    }
    drop(probe);
    let mut answers = seen.copy_answers.lock().unwrap();
    if answers.is_none() {
        let mut dst = vec![0u8; 4 * 640 * 480];
        *answers = Some(
            COPY_ROWS
                .iter()
                .map(|&(format, size, stride, _)| unsafe {
                    ws_frame_copy(frame, format, dst.as_mut_ptr(), size, stride)
                })
                .collect(),
        );
    }
    drop(answers);
    seen.video_calls.fetch_add(1, Ordering::SeqCst);
}

/// Lets a blocked `on_event` return when the test ends, however it ends: a stop waits for it.
struct OpenAtEnd(Arc<Seen>);

impl Drop for OpenAtEnd {
    fn drop(&mut self) {
        self.0.block_answered.store(false, Ordering::SeqCst);
    }
}

struct Side {
    phone: *mut WsPhone,
    seen: Arc<Seen>,
}

unsafe impl Send for Side {}
unsafe impl Sync for Side {}

impl Side {
    fn start(user: &str, port: u16, playback_rate: u32) -> Side {
        Side::start_on(user, port, playback_rate, ptr::null_mut())
    }

    /// A phone of `bridge`, or a plain one when that is NULL.
    fn start_on(user: &str, port: u16, playback_rate: u32, bridge: *mut WsBridge) -> Side {
        let seen: Arc<Seen> = Arc::default();
        let (user, password, domain) = (
            CString::new(user).unwrap(),
            CString::new("secret").unwrap(),
            CString::new("127.0.0.1").unwrap(),
        );
        let config = WsPhoneConfig {
            struct_size: size_of::<WsPhoneConfig>() as u32,
            transport: WS_TRANSPORT_UDP,
            user: user.as_ptr(),
            password: password.as_ptr(),
            domain: domain.as_ptr(),
            port,
            reserved: 0,
            playback_rate,
            outbound_proxy: ptr::null(),
            ca_file: ptr::null(),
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
            context: Arc::as_ptr(&seen) as *mut c_void,
            on_event: Some(on_event),
            on_audio: Some(on_audio),
            on_video: Some(on_video),
        };
        let mut phone: *mut WsPhone = ptr::null_mut();
        let status = unsafe { ws_phone_start(&config, &callbacks, &mut phone) };
        assert_eq!(status, WS_OK, "ws_phone_start refused a good config");
        seen.phone.store(phone, Ordering::SeqCst);
        Side { phone, seen }
    }

    fn wait_for(&self, what: &str, condition: impl Fn(&Seen) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !condition(&self.seen) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_change(&self, change: i32) {
        self.wait_for(&format!("change {change}"), |seen| {
            let events = seen.events.lock().unwrap();
            events
                .iter()
                .any(|&(kind, c)| kind == WS_EVENT_CALL && c == change)
        });
    }

    fn wait_registered(&self) {
        // The first event of a phone that registers is its registration.
        self.wait_for("the registration", |seen| {
            seen.events
                .lock()
                .unwrap()
                .iter()
                .any(|&(kind, _)| kind == WS_EVENT_REGISTRATION)
        });
    }

    fn stop(&mut self) -> WsStatus {
        let phone = std::mem::replace(&mut self.phone, ptr::null_mut());
        unsafe { ws_phone_stop(phone) }
    }
}

impl Drop for Side {
    fn drop(&mut self) {
        if !self.phone.is_null() {
            unsafe { ws_phone_stop(self.phone) };
        }
    }
}

/// A calls B (with video); both answered; A sends `audio` and `video` (inputs of
/// `ws_phone_set_inputs`). Gives A's call id.
fn call_up(a: &Side, b: &Side, audio: i32, video: i32) -> u64 {
    a.wait_registered();
    b.wait_registered();
    assert_eq!(unsafe { ws_phone_set_inputs(a.phone, audio, video) }, WS_OK);
    let target = CString::new("1003").unwrap();
    let mut id: WsCallId = 0;
    assert_eq!(
        unsafe { ws_phone_dial(a.phone, target.as_ptr(), true, &mut id) },
        WS_OK
    );
    b.wait_change(WS_CHANGE_CREATED);
    assert_eq!(unsafe { ws_call_answer(b.phone, 1, true) }, WS_OK);
    a.wait_change(WS_CHANGE_ANSWERED);
    b.wait_change(WS_CHANGE_ANSWERED);
    id
}

/// Upward zero crossings per second of the loud part of `samples` (above a tenth of full
/// scale), measured from the first loud sample to the last.
fn tone_hz(samples: &[i16], rate: u32) -> f64 {
    let loud = |s: &i16| s.unsigned_abs() > 3_000;
    let first = samples.iter().position(loud).expect("no tone arrived");
    let last = samples.iter().rposition(loud).unwrap();
    let span = &samples[first..=last];
    let crossings = span.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
    crossings as f64 * f64::from(rate) / span.len() as f64
}

#[test]
fn a_tone_pushed_as_48k_stereo_arrives_as_a_tone_at_the_playback_rate() {
    let proxy = TestProxy::start(0).expect("the test proxy starts");
    let port = proxy.addr().port();
    let mut a = Side::start("1001", port, 0);
    let mut b = Side::start("1003", port, 16_000);
    let call = call_up(&a, &b, 0, 0);
    assert_eq!(call, 1);

    // 2 s of 440 Hz as 48000 Hz stereo, 480 sample frames (10 ms) at a time, in real time.
    let begin = Instant::now();
    for piece in 0..200usize {
        let pcm: Vec<i16> = (0..480usize)
            .flat_map(|i| {
                let n = (piece * 480 + i) as f64;
                let s =
                    (8_000.0 * (2.0 * std::f64::consts::PI * 440.0 * n / 48_000.0).sin()) as i16;
                [s, s]
            })
            .collect();
        let status = unsafe { ws_phone_push_audio(a.phone, pcm.as_ptr(), 480, 48_000, 2) };
        assert_eq!(status, WS_OK);
        let due = begin + Duration::from_millis(10 * (piece as u64 + 1));
        thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    thread::sleep(Duration::from_millis(300));

    let chunks = b.seen.audio.lock().unwrap();
    assert!(!chunks.is_empty(), "B's on_audio was never called");
    assert!(
        chunks
            .iter()
            .all(|c| c.count == 320 && c.rate == 16_000 && c.samples.len() == 320),
        "every call carries 320 samples at 16000 Hz"
    );
    assert!(
        chunks.iter().all(|c| c.call == 1),
        "the call id is that of B's call"
    );
    let joined: Vec<i16> = chunks
        .iter()
        .flat_map(|c| c.samples.iter().copied())
        .collect();
    drop(chunks);
    let hz = tone_hz(&joined, 16_000);
    println!(
        "tone: {hz:.1} Hz measured by zero crossings over {} samples at 16000 Hz",
        joined.len()
    );
    assert!((hz - 440.0).abs() <= 20.0, "measured {hz} Hz");

    // The call is up and its audio flows, and a callback is still running when the stop is
    // called: it has returned when ws_phone_stop does, and no callback of any kind follows.
    b.seen.slow_audio.store(true, Ordering::SeqCst);
    b.wait_for("a slow callback", |seen| {
        seen.audio_in_flight.load(Ordering::SeqCst) > 0
    });
    assert_eq!(b.stop(), WS_OK);
    assert_eq!(
        b.seen.audio_in_flight.load(Ordering::SeqCst),
        0,
        "on_audio was still running when ws_phone_stop returned"
    );
    let after = b.seen.callbacks_so_far();
    thread::sleep(Duration::from_millis(500));
    assert_eq!(
        b.seen.callbacks_so_far(),
        after,
        "a callback arrived after ws_phone_stop"
    );
    assert_eq!(a.stop(), WS_OK);
}

/// The eight bars of the colour bars picture, left to right; the fourth and the fifth are not
/// symmetric in red and blue, so a swapped channel shows.
const BARS: [[u8; 3]; 8] = [
    [235, 235, 235],
    [191, 191, 0],
    [0, 191, 191],
    [220, 60, 20],
    [30, 90, 200],
    [0, 191, 0],
    [191, 0, 191],
    [20, 20, 20],
];

/// Y, U and V of an RGB colour, BT.601 video range, worked out here and not by the Core.
fn yuv(rgb: [u8; 3]) -> [u8; 3] {
    let [r, g, b] = rgb.map(f64::from);
    let y = 16.0 + 0.257 * r + 0.504 * g + 0.098 * b;
    let u = 128.0 - 0.148 * r - 0.291 * g + 0.439 * b;
    let v = 128.0 + 0.439 * r - 0.368 * g - 0.071 * b;
    [y, u, v].map(|c| c.round().clamp(0.0, 255.0) as u8)
}

/// 1280x720 colour bars as NV12 with rows padded to `STRIDE` bytes; the padding is not zero.
fn bars_nv12() -> (Vec<u8>, Vec<u8>) {
    const STRIDE: usize = 1344;
    let (mut luma, mut chroma) = (vec![0x7Fu8; STRIDE * 720], vec![0x7Fu8; STRIDE * 360]);
    for x in 0..1280usize {
        let [y, u, v] = yuv(BARS[x / 160]);
        for row in 0..720 {
            luma[row * STRIDE + x] = y;
        }
        if x % 2 == 0 {
            for row in 0..360 {
                chroma[row * STRIDE + x] = u;
                chroma[row * STRIDE + x + 1] = v;
            }
        }
    }
    (luma, chroma)
}

#[test]
fn colour_bars_pushed_as_padded_nv12_arrive_as_640x480_with_the_same_colours() {
    let proxy = TestProxy::start(0).expect("the test proxy starts");
    let port = proxy.addr().port();
    let (mut a, mut b) = (Side::start("1001", port, 0), Side::start("1003", port, 0));
    call_up(&a, &b, 0, 0);

    let (luma, chroma) = bars_nv12();
    let picture = WsPicture {
        struct_size: size_of::<WsPicture>() as u32,
        format: WS_PIXEL_NV12,
        width: 1280,
        height: 720,
        rotation: 0,
        reserved: 0,
        planes: [luma.as_ptr(), chroma.as_ptr(), ptr::null()],
        strides: [1344, 1344, 0],
    };
    let begin = Instant::now();
    for n in 0..30u64 {
        assert_eq!(unsafe { ws_phone_push_video(a.phone, &picture) }, WS_OK);
        let due = begin + Duration::from_millis(1000 * (n + 1) / 15);
        thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    thread::sleep(Duration::from_millis(300));

    let sizes = b.seen.sizes.lock().unwrap().clone();
    assert!(sizes.len() >= 5, "only {} pictures arrived", sizes.len());
    assert!(sizes.iter().all(|&s| s == (640, 480)), "sizes: {sizes:?}");
    let rgba = b.seen.last_rgba.lock().unwrap().clone();
    let at = |x: usize, y: usize| {
        let o = y * 640 * 4 + x * 4;
        [rgba[o], rgba[o + 1], rgba[o + 2]]
    };
    // 1280 wide cropped to 960 shows bars 1 to 6 whole; the middle of the fourth is at 267 of
    // 640 and the middle of the fifth at 373.
    for (x, bar) in [(267, 3), (373, 4)] {
        let got = at(x, 240);
        println!(
            "bar {}: expected {:?}, read RGB {:?}",
            bar + 1,
            BARS[bar],
            got
        );
        for (g, e) in got.iter().zip(BARS[bar]) {
            assert!(
                g.abs_diff(e) <= 40,
                "bar {}: read {got:?}, expected {:?}",
                bar + 1,
                BARS[bar]
            );
        }
    }
    assert_eq!(b.stop(), WS_OK);
    let after = b.seen.callbacks_so_far();
    thread::sleep(Duration::from_millis(500));
    assert_eq!(
        b.seen.callbacks_so_far(),
        after,
        "a callback arrived after ws_phone_stop"
    );
    assert_eq!(a.stop(), WS_OK);
}

#[test]
fn planes_that_end_at_the_last_rows_picture_bytes_are_taken_and_show_the_bars() {
    let proxy = TestProxy::start(0).expect("the test proxy starts");
    let port = proxy.addr().port();
    let (mut a, mut b) = (Side::start("1001", port, 0), Side::start("1003", port, 0));
    call_up(&a, &b, 0, 0);

    // Each plane is its own allocation of exactly stride * (rows - 1) + row bytes.
    let (luma, chroma) = bars_nv12();
    let luma = luma[..1344 * 719 + 1280].to_vec().into_boxed_slice();
    let chroma = chroma[..1344 * 359 + 1280].to_vec().into_boxed_slice();
    let picture = WsPicture {
        struct_size: size_of::<WsPicture>() as u32,
        format: WS_PIXEL_NV12,
        width: 1280,
        height: 720,
        rotation: 0,
        reserved: 0,
        planes: [luma.as_ptr(), chroma.as_ptr(), ptr::null()],
        strides: [1344, 1344, 0],
    };
    let begin = Instant::now();
    for n in 0..30u64 {
        assert_eq!(unsafe { ws_phone_push_video(a.phone, &picture) }, WS_OK);
        let due = begin + Duration::from_millis(1000 * (n + 1) / 15);
        thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    thread::sleep(Duration::from_millis(300));

    let sizes = b.seen.sizes.lock().unwrap().clone();
    assert!(sizes.len() >= 5, "only {} pictures arrived", sizes.len());
    let rgba = b.seen.last_rgba.lock().unwrap().clone();
    for (x, bar) in [(267, 3), (373, 4)] {
        let o = 240 * 640 * 4 + x * 4;
        for (g, e) in rgba[o..o + 3].iter().zip(BARS[bar]) {
            assert!(
                g.abs_diff(e) <= 40,
                "bar {}: read {:?}",
                bar + 1,
                &rgba[o..o + 3]
            );
        }
    }
    assert_eq!(b.stop(), WS_OK);
    assert_eq!(a.stop(), WS_OK);
}

#[test]
fn a_frame_copy_into_a_format_the_header_does_not_list_or_a_buffer_too_small_is_refused() {
    let proxy = TestProxy::start(0).expect("the test proxy starts");
    let port = proxy.addr().port();
    let (mut a, mut b) = (Side::start("1001", port, 0), Side::start("1003", port, 0));
    call_up(&a, &b, 1, 1);
    b.wait_for("the answers of ws_frame_copy", |seen| {
        seen.copy_answers.lock().unwrap().is_some()
    });
    let answers = b.seen.copy_answers.lock().unwrap().take().unwrap();
    let expected: Vec<WsStatus> = COPY_ROWS.iter().map(|row| row.3).collect();
    assert_eq!(
        answers, expected,
        "rows (format, size, stride) of COPY_ROWS"
    );
    assert_eq!(b.stop(), WS_OK);
    assert_eq!(a.stop(), WS_OK);
}

#[test]
fn a_retained_frame_reads_the_same_a_second_after_its_callback() {
    let proxy = TestProxy::start(0).expect("the test proxy starts");
    let port = proxy.addr().port();
    let (mut a, mut b) = (Side::start("1001", port, 0), Side::start("1003", port, 0));
    b.seen.keep.store(true, Ordering::SeqCst);
    call_up(&a, &b, 1, 1);
    b.wait_for("a retained frame", |seen| {
        seen.kept.lock().unwrap().is_some()
    });
    let kept = b.seen.kept.lock().unwrap().take().unwrap();
    // More frames arrive and the callback is long over.
    thread::sleep(Duration::from_secs(1));

    let (retained, again) = (
        kept.retained as *mut WsFrame,
        kept.retained_again as *mut WsFrame,
    );
    assert_ne!(
        kept.retained, kept.borrowed,
        "retaining a callback's frame makes a copy"
    );
    assert_eq!(
        kept.retained, kept.retained_again,
        "retaining a retained frame does not copy"
    );
    let (planes, strides) = unsafe { read_planes(retained) };
    assert_eq!(strides, kept.strides);
    assert!(
        planes == kept.planes,
        "the planes changed after the callback"
    );
    assert_eq!(
        unsafe { read_rgba(retained) },
        kept.rgba,
        "the RGBA copy changed"
    );
    assert_eq!(
        (unsafe { ws_frame_width(retained) }, unsafe {
            ws_frame_height(retained)
        }),
        (640, 480)
    );
    unsafe {
        ws_frame_release(retained);
        // The second reference is still good after the first is let go.
        assert!(read_rgba(again) == kept.rgba);
        ws_frame_release(again);
        ws_frame_release(ptr::null_mut());
    }

    assert_eq!(b.stop(), WS_OK);
    let after = b.seen.callbacks_so_far();
    thread::sleep(Duration::from_millis(500));
    assert_eq!(
        b.seen.callbacks_so_far(),
        after,
        "a callback arrived after ws_phone_stop"
    );
    assert_eq!(a.stop(), WS_OK);
}

fn stats_of(phone: *mut WsPhone, call: u64) -> (WsStatus, WsStats) {
    let mut stats = empty_stats();
    stats.struct_size = size_of::<WsStats>() as u32;
    (unsafe { ws_call_stats(phone, call, &mut stats) }, stats)
}

#[test]
fn the_counters_of_an_answered_call_are_told_and_refused_before_the_answer_and_in_callbacks() {
    let proxy = TestProxy::start(0).expect("the test proxy starts");
    let port = proxy.addr().port();
    let (mut a, mut b) = (Side::start("1001", port, 0), Side::start("1003", port, 0));
    a.wait_registered();
    b.wait_registered();
    for side in [&a, &b] {
        assert_eq!(unsafe { ws_phone_set_inputs(side.phone, 1, 1) }, WS_OK);
    }
    let target = CString::new("1003").unwrap();
    let mut id: WsCallId = 0;
    assert_eq!(
        unsafe { ws_phone_dial(a.phone, target.as_ptr(), true, &mut id) },
        WS_OK
    );
    b.wait_change(WS_CHANGE_CREATED);
    assert_eq!(
        stats_of(a.phone, id).0,
        WS_ERR_WRONG_STATE,
        "before the answer"
    );
    assert_eq!(
        stats_of(a.phone, id + 41).0,
        WS_ERR_NO_SUCH_CALL,
        "a call that is not there"
    );

    assert_eq!(unsafe { ws_call_answer(b.phone, 1, true) }, WS_OK);
    a.wait_change(WS_CHANGE_ANSWERED);
    b.wait_change(WS_CHANGE_ANSWERED);
    let deadline = Instant::now() + WAIT;
    let stats = loop {
        let (status, stats) = stats_of(a.phone, id);
        assert_eq!(status, WS_OK);
        if stats.duration_ms > 0 && stats.audio_rtp_sent > 0 && stats.video_frames_decoded > 0 {
            break stats;
        }
        assert!(Instant::now() < deadline, "the counters stayed at zero");
        thread::sleep(Duration::from_millis(50));
    };
    println!(
        "stats: duration {} ms, audio sent {}, video decoded {}",
        stats.duration_ms, stats.audio_rtp_sent, stats.video_frames_decoded
    );
    assert_eq!(stats.has_video, 1);
    assert_eq!(stats.struct_size, size_of::<WsStats>() as u32);

    b.wait_for("a picture", |seen| {
        seen.stats_in_video.lock().unwrap().is_some()
    });
    assert_eq!(
        *b.seen.stats_in_event.lock().unwrap(),
        Some(WS_ERR_IN_CALLBACK)
    );
    assert_eq!(
        *b.seen.stats_in_video.lock().unwrap(),
        Some(WS_ERR_IN_CALLBACK)
    );
    assert_eq!(b.stop(), WS_OK);
    assert_eq!(a.stop(), WS_OK);
}

/// A 64x32 I420 picture in tight planes.
fn small_i420() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    (vec![100; 64 * 32], vec![128; 32 * 16], vec![128; 32 * 16])
}

fn picture_of(planes: &(Vec<u8>, Vec<u8>, Vec<u8>)) -> WsPicture {
    WsPicture {
        struct_size: size_of::<WsPicture>() as u32,
        format: WS_PIXEL_I420,
        width: 64,
        height: 32,
        rotation: 0,
        reserved: 0,
        planes: [planes.0.as_ptr(), planes.1.as_ptr(), planes.2.as_ptr()],
        strides: [64, 32, 32],
    }
}

#[test]
fn what_the_media_functions_cannot_take_is_refused_with_the_status_the_header_names() {
    let proxy = TestProxy::start(0).expect("the test proxy starts");
    let port = proxy.addr().port();
    let a = Side::start("1001", port, 0);
    let pcm = [0i16; 960];
    let push_audio = |samples: *const i16, rate: u32, channels: u32| unsafe {
        ws_phone_push_audio(a.phone, samples, 480, rate, channels)
    };
    assert_eq!(push_audio(pcm.as_ptr(), 48_000, 2), WS_OK);
    assert_eq!(push_audio(pcm.as_ptr(), 44_100, 1), WS_OK);
    assert_eq!(
        push_audio(pcm.as_ptr(), 22_050, 1),
        WS_ERR_UNSUPPORTED,
        "a rate"
    );
    assert_eq!(
        push_audio(pcm.as_ptr(), 48_000, 3),
        WS_ERR_UNSUPPORTED,
        "channels"
    );
    assert_eq!(
        push_audio(ptr::null(), 48_000, 2),
        WS_ERR_INVALID_ARGUMENT,
        "NULL samples"
    );
    assert_eq!(
        unsafe { ws_phone_push_audio(ptr::null_mut(), pcm.as_ptr(), 480, 48_000, 2) },
        WS_ERR_INVALID_ARGUMENT,
        "NULL phone"
    );

    let planes = small_i420();
    let push = |change: &dyn Fn(&mut WsPicture)| {
        let mut picture = picture_of(&planes);
        change(&mut picture);
        unsafe { ws_phone_push_video(a.phone, &picture) }
    };
    assert_eq!(push(&|_| {}), WS_OK, "the picture itself is good");
    assert_eq!(push(&|p| p.width = 15), WS_ERR_UNSUPPORTED, "15 wide");
    assert_eq!(push(&|p| p.height = 4098), WS_ERR_UNSUPPORTED, "too high");
    assert_eq!(push(&|p| p.format = 9), WS_ERR_UNSUPPORTED, "format 9");
    assert_eq!(push(&|p| p.rotation = 45), WS_ERR_UNSUPPORTED, "a rotation");
    assert_eq!(
        push(&|p| p.planes[0] = ptr::null()),
        WS_ERR_INVALID_ARGUMENT,
        "NULL plane 0"
    );
    assert_eq!(
        push(&|p| p.strides[1] = 8),
        WS_ERR_INVALID_ARGUMENT,
        "a stride too small"
    );
    assert_eq!(
        push(&|p| p.struct_size = 4),
        WS_ERR_INVALID_ARGUMENT,
        "struct_size 4"
    );
    assert_eq!(
        unsafe { ws_phone_push_video(a.phone, ptr::null()) },
        WS_ERR_INVALID_ARGUMENT
    );

    assert_eq!(
        unsafe { ws_phone_set_inputs(a.phone, 7, 0) },
        WS_ERR_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { ws_phone_set_camera_enabled(a.phone, false) },
        WS_OK
    );
    assert_eq!(push(&|_| {}), WS_ERR_WRONG_STATE, "the camera is disabled");
    assert_eq!(unsafe { ws_phone_set_camera_enabled(a.phone, true) }, WS_OK);
    assert_eq!(push(&|_| {}), WS_OK, "the camera is enabled again");

    // A playback rate the Core does not take, with and without an on_audio.
    let (user, password, domain) = (
        CString::new("1002").unwrap(),
        CString::new("secret").unwrap(),
        CString::new("127.0.0.1").unwrap(),
    );
    let start = |rate: u32, on_audio: bool| {
        let config = WsPhoneConfig {
            struct_size: size_of::<WsPhoneConfig>() as u32,
            transport: WS_TRANSPORT_UDP,
            user: user.as_ptr(),
            password: password.as_ptr(),
            domain: domain.as_ptr(),
            port,
            reserved: 0,
            playback_rate: rate,
            outbound_proxy: ptr::null(),
            ca_file: ptr::null(),
            bridge: ptr::null_mut(),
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
            context: Arc::as_ptr(&a.seen) as *mut c_void,
            on_event: Some(on_event),
            on_audio: on_audio.then_some(self::on_audio as _),
            on_video: None,
        };
        let mut phone: *mut WsPhone = std::ptr::dangling_mut::<WsPhone>();
        let status = unsafe { ws_phone_start(&config, &callbacks, &mut phone) };
        (status, phone)
    };
    for on_audio in [false, true] {
        let (status, phone) = start(44_100, on_audio);
        assert_eq!(status, WS_ERR_UNSUPPORTED, "a playback_rate of 44100");
        assert!(phone.is_null(), "*out is NULL after a refusal");
        for rate in [0, 8_000, 16_000, 48_000] {
            let (status, phone) = start(rate, on_audio);
            assert_eq!(status, WS_OK, "a playback_rate of {rate}");
            assert_eq!(unsafe { ws_phone_stop(phone) }, WS_OK);
        }
    }
}

/// A user name that no other phone has, in this process or another. A phone that stops when its
/// test is over unregisters, and its proxy's port may be that of another test's by then.
fn unique(user: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    // It ends in a letter, so that none is the beginning of another.
    format!("{user}p{}n{n}x", std::process::id())
}

/// A plain phone, or one of a bridge of its own, and what an app gives it to send.
struct Sender {
    side: Side,
    bridge: *mut WsBridge,
    user: String,
}

unsafe extern "C" fn no_bridge_audio(_: *mut c_void, _: *const i16, _: usize, _: u32) {}

impl Sender {
    fn start(port: u16, bridged: bool) -> Sender {
        let mut bridge = ptr::null_mut();
        if bridged {
            let config = WsBridgeConfig {
                struct_size: size_of::<WsBridgeConfig>() as u32,
                playback_rate: 0,
                tone_hz: 0,
            };
            let callbacks = WsBridgeCallbacks {
                struct_size: size_of::<WsBridgeCallbacks>() as u32,
                reserved: 0,
                context: ptr::null_mut(),
                on_audio: Some(no_bridge_audio),
                on_mode: None,
            };
            let status = unsafe { ws_bridge_start(&config, &callbacks, &mut bridge) };
            assert_eq!(status, WS_OK);
        }
        let user = unique("1001");
        let side = Side::start_on(&user, port, 0, bridge);
        side.wait_registered();
        Sender { side, bridge, user }
    }

    /// 20 ms of a loud 1000 Hz square wave, or of silence, at 48000 Hz.
    fn push_sound(&self, loud: bool) {
        let level = if loud { 12_000 } else { 0 };
        let samples: Vec<i16> = (0..960)
            .map(|i| if i / 24 % 2 == 0 { level } else { -level })
            .collect();
        let (samples, count) = (samples.as_ptr(), samples.len());
        let status = match self.bridge.is_null() {
            true => unsafe { ws_phone_push_audio(self.side.phone, samples, count, 48_000, 1) },
            false => unsafe { ws_bridge_push_audio(self.bridge, samples, count, 48_000, 1) },
        };
        assert_eq!(status, WS_OK);
    }

    fn push_picture(&self) {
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
        let status = unsafe { ws_phone_push_video(self.side.phone, &picture) };
        assert_eq!(status, WS_OK);
    }

    /// 200 ms of sound and a picture.
    fn push_all(&self) {
        (0..10).for_each(|_| self.push_sound(true));
        self.push_picture();
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        if !self.side.phone.is_null() {
            self.side.stop();
        }
        if !self.bridge.is_null() {
            unsafe { ws_bridge_stop(self.bridge) };
        }
    }
}

impl Seen {
    /// How many frames of sound that is heard came.
    fn sounds(&self) -> usize {
        let heard = |chunk: &&Chunk| chunk.samples.iter().any(|s| s.unsigned_abs() > 100);
        self.audio.lock().unwrap().iter().filter(heard).count()
    }

    fn changes(&self, change: i32) -> usize {
        let events = self.events.lock().unwrap();
        let is = |event: &&(i32, i32)| **event == (WS_EVENT_CALL, change);
        events.iter().filter(is).count()
    }
}

/// What the app pushed before a call, while it rang and after its end reaches neither far end;
/// and not even what the filter of the microphone still has of it.
#[test]
fn a_call_sends_no_sound_or_picture_that_was_pushed_before_its_media_started() {
    let mut old = Vec::new();
    for (bridged, calls) in [(false, true), (false, false), (true, true), (true, false)] {
        let proxy = TestProxy::start(0).expect("the test proxy starts");
        let port = proxy.addr().port();
        let a = Sender::start(port, bridged);
        for n in 1..=2 {
            let case = format!("bridged {bridged}, calls {calls}, call {n}");
            // A far end of its own for each call: what it has got is of this call.
            let b_user = unique("1003");
            let b = Side::start(&b_user, port, 0);
            b.wait_registered();
            a.push_all();
            // Which call of its phone this is, at the caller and at the callee.
            let (caller, callee, target, at_callee) = match calls {
                true => (&a.side, &b, &b_user, 1),
                false => (&b, &a.side, &a.user, n),
            };
            let target = CString::new(target.as_str()).unwrap();
            let mut id: WsCallId = 0;
            let status = unsafe { ws_phone_dial(caller.phone, target.as_ptr(), true, &mut id) };
            assert_eq!(status, WS_OK, "{case}");
            callee.wait_for("the call", |seen| {
                seen.changes(WS_CHANGE_CREATED) == at_callee
            });
            // A picture has time to get as far as it can, and the sound none to run out.
            a.push_all();
            thread::sleep(Duration::from_millis(100));
            a.push_all();
            let status = unsafe { ws_call_answer(callee.phone, at_callee as u64, true) };
            assert_eq!(status, WS_OK, "{case}");
            b.wait_change(WS_CHANGE_ANSWERED);
            a.side
                .wait_for("the answer", |seen| seen.changes(WS_CHANGE_ANSWERED) == n);
            // Silence runs on: it would push what is left in the filter out.
            for _ in 0..25 {
                a.push_sound(false);
                thread::sleep(Duration::from_millis(20));
            }
            let got = (b.seen.sounds(), b.seen.video_calls.load(Ordering::SeqCst));
            if got != (0, 0) {
                old.push(format!("{case}: {got:?} old frames of sound and pictures"));
            }
            // What is new goes out.
            let deadline = Instant::now() + WAIT;
            let new = (got.0 + 5, got.1 + 2);
            while b.seen.sounds() < new.0 || b.seen.video_calls.load(Ordering::SeqCst) < new.1 {
                assert!(Instant::now() < deadline, "{case}: nothing new came");
                a.push_sound(true);
                a.push_picture();
                thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(unsafe { ws_call_hang_up(caller.phone, id) }, WS_OK);
            a.push_all();
            a.side
                .wait_for("the end", |seen| seen.changes(WS_CHANGE_ENDED) == n);
            a.push_all();
        }
    }
    assert!(old.is_empty(), "{old:#?}");
}

/// The far end's counters of the RTP packets of sound and of pictures.
fn received(side: &Side) -> (u64, u64) {
    let mut stats = empty_stats();
    stats.struct_size = size_of::<WsStats>() as u32;
    assert_eq!(unsafe { ws_call_stats(side.phone, 1, &mut stats) }, WS_OK);
    (stats.audio_rtp_received, stats.video_rtp_received)
}

/// The signalling is silent, so that nobody answers the BYE and the far end stays in the call:
/// it gets no more sound and no more pictures, though the end takes 2 s.
#[test]
fn a_hang_up_or_a_stop_sends_nothing_more_though_its_bye_is_not_answered() {
    let mut late = Vec::new();
    for (bridged, stop, calls) in [
        (false, false, true),
        (false, true, false),
        (true, false, false),
        (true, true, true),
        (false, true, true),
        (true, true, false),
    ] {
        let case = format!("bridged {bridged}, stop {stop}, calls {calls}");
        let proxy = TestProxy::start(0).expect("the test proxy starts");
        let port = proxy.addr().port();
        let mut a = Sender::start(port, bridged);
        assert_eq!(unsafe { ws_phone_set_inputs(a.side.phone, 0, 1) }, WS_OK);
        let b_user = unique("1003");
        let b = Side::start(&b_user, port, 0);
        b.wait_registered();
        let (caller, callee, target) = match calls {
            true => (&a.side, &b, &b_user),
            false => (&b, &a.side, &a.user),
        };
        let target = CString::new(target.as_str()).unwrap();
        let mut id: WsCallId = 0;
        let status = unsafe { ws_phone_dial(caller.phone, target.as_ptr(), true, &mut id) };
        assert_eq!(status, WS_OK, "{case}");
        callee.wait_change(WS_CHANGE_CREATED);
        assert_eq!(unsafe { ws_call_answer(callee.phone, 1, true) }, WS_OK);
        a.side.wait_change(WS_CHANGE_ANSWERED);
        b.wait_change(WS_CHANGE_ANSWERED);
        let deadline = Instant::now() + WAIT;
        while received(&b).0 < 20 || received(&b).1 < 20 {
            assert!(Instant::now() < deadline, "{case}: no media");
            thread::sleep(Duration::from_millis(20));
        }
        proxy.set_deaf(true);
        let phone = a.side.phone as usize;
        let mut stopping = None;
        if stop {
            a.side.phone = ptr::null_mut();
            stopping = Some(thread::spawn(move || unsafe {
                ws_phone_stop(phone as *mut WsPhone)
            }));
        } else {
            assert_eq!(unsafe { ws_call_hang_up(a.side.phone, 1) }, WS_OK);
        }
        // What was sent before has arrived by then, and 1 s of the 2 s is left.
        thread::sleep(Duration::from_millis(600));
        let before = received(&b);
        thread::sleep(Duration::from_millis(1000));
        let after = received(&b);
        if after != before {
            late.push(format!("{case}: {before:?}, then {after:?}"));
        }
        match stopping {
            Some(stopping) => assert_eq!(stopping.join().unwrap(), WS_OK, "{case}"),
            None => a.side.wait_change(WS_CHANGE_ENDED),
        }
        // What is left to stop need not wait.
        proxy.set_deaf(false);
    }
    assert!(late.is_empty(), "sent after the end: {late:#?}");
}

/// Two phones of one bridge, each in a call with a plain phone; the second has the focus.
struct Pair {
    // Dropped in this order: the bridge stops last.
    near: [Side; 2],
    far: [Side; 2],
    first: Sender,
    _proxy: TestProxy,
}

impl Pair {
    fn start() -> Pair {
        let proxy = TestProxy::start(0).expect("the test proxy starts");
        let port = proxy.addr().port();
        // Only its bridge is used: the phone stays without a call.
        let first = Sender::start(port, true);
        let side = |bridge| {
            let user = unique("1001");
            let side = Side::start_on(&user, port, 0, bridge);
            side.wait_registered();
            (side, user)
        };
        let calls = [(), ()].map(|()| {
            let (near, _) = side(first.bridge);
            let (far, user) = side(ptr::null_mut());
            let target = CString::new(user).unwrap();
            let mut id = 0;
            let status = unsafe { ws_phone_dial(near.phone, target.as_ptr(), false, &mut id) };
            assert_eq!(status, WS_OK);
            far.wait_change(WS_CHANGE_CREATED);
            assert_eq!(unsafe { ws_call_answer(far.phone, 1, false) }, WS_OK);
            near.wait_change(WS_CHANGE_ANSWERED);
            (near, far)
        });
        let [(near_1, far_1), (near_2, far_2)] = calls;
        let pair = Pair {
            near: [near_1, near_2],
            far: [far_1, far_2],
            first,
            _proxy: proxy,
        };
        pair.near[0].wait_change(WS_CHANGE_HELD);
        pair.hears(1);
        pair
    }

    /// Wait until the far end hears what is pushed, and then until all of it is over.
    fn hears(&self, far: usize) {
        let deadline = Instant::now() + WAIT;
        let before = self.far[far].seen.sounds();
        while self.far[far].seen.sounds() < before + 3 {
            assert!(Instant::now() < deadline, "far end {far} hears nothing");
            self.first.push_sound(true);
            thread::sleep(Duration::from_millis(20));
        }
        self.quiet();
    }

    /// Wait until the Bridge has taken all that was pushed: nothing that is pushed next takes
    /// the place of any of it.
    fn drained(&self) {
        let deadline = Instant::now() + WAIT;
        while unsafe { microphone_queued(self.first.bridge) } > 0 {
            assert!(Instant::now() < deadline, "the Bridge's clock does not run");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn quiet(&self) {
        self.drained();
        for _ in 0..30 {
            self.first.push_sound(false);
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// What was said before a far end could hear the microphone is not heard by it, with nothing
/// but the last push queued and with all that fits. One that could hear it hears all of it.
#[test]
fn a_far_end_hears_nothing_that_was_said_before_it_could_hear_the_microphone() {
    let pair = Pair::start();
    let bridge = pair.first.bridge;
    let [one, two] = [pair.near[0].phone, pair.near[1].phone];
    let mut wrong = Vec::new();
    for case in ["focus", "merge", "resume", "call resume", "unmute"] {
        for pushes in [1, 10] {
            assert_eq!(unsafe { ws_bridge_focus(bridge, two) }, WS_OK);
            pair.hears(1);
            let far = usize::from(!matches!(case, "focus" | "merge"));
            let status = match case {
                "resume" => unsafe { ws_bridge_hold(bridge, two) },
                "call resume" => unsafe { ws_call_hold(two, 1) },
                "unmute" => unsafe { ws_phone_set_muted(two, true) },
                _ => WS_OK,
            };
            assert_eq!(status, WS_OK, "{case}");
            pair.quiet();
            pair.drained();
            let before = [0, 1].map(|n| pair.far[n].seen.sounds());
            (0..pushes).for_each(|_| pair.first.push_sound(true));
            let status = match case {
                "focus" => unsafe { ws_bridge_focus(bridge, one) },
                "merge" => unsafe { ws_bridge_merge(bridge, [one, two].as_ptr(), 2) },
                "resume" => unsafe { ws_bridge_focus(bridge, two) },
                "call resume" => unsafe { ws_call_resume(two, 1) },
                _ => unsafe { ws_phone_set_muted(two, false) },
            };
            assert_eq!(status, WS_OK, "{case}");
            pair.quiet();
            thread::sleep(Duration::from_millis(300));
            let heard = [0, 1].map(|n| pair.far[n].seen.sounds() - before[n]);
            if heard[far] != 0 {
                wrong.push(format!(
                    "{case}, {pushes} pushes: {} old frames",
                    heard[far]
                ));
            }
            if case == "merge" && heard[1] < pushes {
                wrong.push(format!("merge, {pushes} pushes: cut to {}", heard[1]));
            }
            pair.hears(far);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// While the ANSWERED of a call is still being handled, the call ends and the next one is up:
/// what the next far end sends is never given as the first call's.
#[test]
fn the_media_of_a_call_is_never_given_as_that_of_the_call_before() {
    for calls in [true, false] {
        media_is_given_as_its_own_calls(calls);
    }
}

fn media_is_given_as_its_own_calls(calls: bool) {
    let proxy = TestProxy::start(0).expect("the test proxy starts");
    let port = proxy.addr().port();
    let a = Sender::start(port, false);
    let fars = [(), ()].map(|()| {
        let far = Sender::start(port, false);
        let status = unsafe { ws_phone_set_inputs(far.side.phone, 1, 1) };
        assert_eq!(status, WS_OK);
        far
    });
    a.side.seen.several_calls.store(true, Ordering::SeqCst);
    a.side.seen.block_answered.store(true, Ordering::SeqCst);
    let _open = OpenAtEnd(a.side.seen.clone());
    // Its on_event may be blocked, so nothing that it would be told is waited for.
    let call = |far: &Sender, n: u64| {
        let (caller, callee, target, at_callee) = match calls {
            true => (&a.side, &far.side, &far.user, 1),
            false => (&far.side, &a.side, &a.user, n),
        };
        let target = CString::new(target.as_str()).unwrap();
        let mut id = 0;
        let deadline = Instant::now() + WAIT;
        // The call before may still be ending here, and the next not ring yet.
        while unsafe { ws_phone_dial(caller.phone, target.as_ptr(), true, &mut id) } != WS_OK {
            assert!(Instant::now() < deadline, "the dial is refused");
            thread::sleep(Duration::from_millis(5));
        }
        while unsafe { ws_call_answer(callee.phone, at_callee, true) } != WS_OK {
            assert!(Instant::now() < deadline, "the call does not ring");
            thread::sleep(Duration::from_millis(5));
        }
        far.side.wait_change(WS_CHANGE_ANSWERED);
        if calls { id } else { n }
    };
    let first = call(&fars[0], 1);
    a.side.wait_for("the first answer", |seen| {
        seen.changes(WS_CHANGE_ANSWERED) == 1
    });
    let status = unsafe { ws_call_hang_up(fars[0].side.phone, 1) };
    assert_eq!(status, WS_OK);
    fars[0].side.wait_change(WS_CHANGE_ENDED);
    let second = call(&fars[1], 2);
    let deadline = Instant::now() + WAIT;
    // Its media is up, at its far end: what A received is what that one sent.
    while received(&fars[1].side).0 < 50 {
        assert!(Instant::now() < deadline, "no media in the second call");
        thread::sleep(Duration::from_millis(10));
    }
    // All of the first call's has been given by now.
    let given = |call: u64| {
        let audio = a.side.seen.audio.lock().unwrap();
        let of = audio.iter().filter(|chunk| chunk.call == call).count();
        let pictures = a.side.seen.pictures_of.lock().unwrap();
        (of, pictures.iter().filter(|of| **of == call).count())
    };
    let before = given(first);
    thread::sleep(Duration::from_millis(600));
    assert_eq!(given(first), before, "the second call's, as the first's");
    a.side.seen.block_answered.store(false, Ordering::SeqCst);
    a.side.wait_for("the second call's media", |_| {
        let (sound, pictures) = given(second);
        sound > 20 && pictures > 3
    });
    assert_eq!(given(first), before);
}
