//! The Bridge through the exported functions only, on a TestProxy: two phones of one WsBridge
//! (microphone 1000 Hz) answer two plain phones that send 600 and 800 Hz; the routing is heard at
//! the plain phones and at the bridge's on_audio.

#![allow(dead_code)]

use std::{
    ffi::{CString, c_void},
    mem::offset_of,
    ptr,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use wisesip::types::*;
use wisesip::*;
use wisesip_audio::tone::{TONE_ABSENT, TONE_PRESENT, tone_power};
use wisesip_testproxy::TestProxy;

const WAIT: Duration = Duration::from_secs(15);
const WINDOW: Duration = Duration::from_millis(400);
const SETTLE: Duration = Duration::from_secs(2);

/// A lock that a failed assertion may have poisoned. A callback must not panic for that: it
/// cannot unwind, so the process would abort, and hide that assertion and every other result.
trait Locked<T> {
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T> Locked<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the callbacks of one phone (or of the bridge) share with the test.
#[derive(Default)]
struct Ctx {
    /// (kind, change, call id) of every event.
    events: Mutex<Vec<(i32, i32, u64)>>,
    registered: Mutex<bool>,
    heard: Mutex<Vec<(Instant, Vec<i16>)>>,
    /// The bridge's modes: (phone pointer, mode).
    modes: Mutex<Vec<(usize, i32)>>,
    /// While non-null, the next on_mode calls ws_bridge_stop on it and keeps the answer.
    stop_in_mode: AtomicPtr<WsBridge>,
    /// What that `ws_bridge_stop` answered, stored after `stop_in_mode` is cleared: 0 until then.
    stop_answer: AtomicI32,
    mode_calls: AtomicUsize,
    /// How many on_mode calls are through with the check of `block_mode`: one that has recorded its
    /// mode may still block, if `block_mode` is set before the check.
    modes_checked: AtomicUsize,
    /// While true, on_mode records the phone it names in `blocked_on` and waits.
    block_mode: AtomicBool,
    blocked_on: AtomicUsize,
    /// on_event takes this long, in milliseconds.
    event_delay: AtomicU64,
    /// While not null, on_event holds its call again at each HOLD_FAILED, and counts what is
    /// accepted.
    hold_again: AtomicPtr<WsPhone>,
    held_again: AtomicUsize,
    /// While not null, a callback that waits at its gate pushes audio into this bridge; how
    /// often that was taken, and how often not.
    push_to: AtomicPtr<WsBridge>,
    pushed: AtomicUsize,
    push_refused: AtomicUsize,
    /// While true, on_event waits, and says so in `event_blocked`.
    block_event: AtomicBool,
    event_blocked: AtomicBool,
    /// on_mode takes this long, in milliseconds.
    mode_delay: AtomicU64,
    /// When each picture arrived.
    pictures: Mutex<Vec<Instant>>,
    /// The callback (`GATE_*`) that waits while this names it, and whether one does.
    gate: AtomicI32,
    inside: AtomicBool,
    /// The phone's events as their on_event returns and the modes as their on_mode begins, in
    /// one order. Set by `Phone::story`.
    story: Mutex<Option<Arc<Mutex<Vec<Told>>>>>,
}

const GATE_EVENT: i32 = 1;
const GATE_AUDIO: i32 = 2;
const GATE_VIDEO: i32 = 3;
const GATE_MODE: i32 = 4;
/// Plus a mode: only the on_mode of that mode waits.
const GATE_MODE_OF: i32 = 10;

impl Ctx {
    fn wait_at(&self, gate: i32) {
        while self.gate.load(Ordering::SeqCst) == gate {
            let bridge = self.push_to.load(Ordering::SeqCst);
            if !bridge.is_null() {
                let samples = [500i16; 320];
                let status =
                    unsafe { ws_bridge_push_audio(bridge, samples.as_ptr(), 320, 16000, 1) };
                let count = match status {
                    WS_OK => &self.pushed,
                    _ => &self.push_refused,
                };
                count.fetch_add(1, Ordering::SeqCst);
            }
            self.inside.store(true, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(1));
        }
    }
}

/// Opens the gate when the test ends, however it ends: a stop waits for a blocked callback.
struct Gate<'a>(&'a Ctx);

impl Drop for Gate<'_> {
    fn drop(&mut self) {
        self.0.gate.store(0, Ordering::SeqCst);
    }
}

unsafe extern "C" fn on_phone_video(context: *mut c_void, _call: WsCallId, _frame: *const WsFrame) {
    let ctx = unsafe { &*(context as *const Ctx) };
    ctx.wait_at(GATE_VIDEO);
    ctx.pictures.locked().push(Instant::now());
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Told {
    /// (change, call)
    Event(i32, u64),
    /// (phone pointer, mode)
    Mode(usize, i32),
}

impl Ctx {
    /// The power at hz of the audio that arrived in the last 400 ms.
    fn power(&self, hz: u32) -> f64 {
        let from = Instant::now() - WINDOW;
        let samples: Vec<i16> = self
            .heard
            .locked()
            .iter()
            .filter(|(at, _)| *at >= from)
            .flat_map(|(_, s)| s.iter().copied())
            .collect();
        tone_power(&samples, hz, 8000)
    }

    fn present(&self, hz: u32) -> bool {
        self.power(hz) > TONE_PRESENT
    }

    fn absent(&self, hz: u32) -> bool {
        self.power(hz) < TONE_ABSENT
    }

    /// The power at hz of everything that arrived since that moment.
    fn power_since(&self, hz: u32, from: Instant) -> f64 {
        let samples: Vec<i16> = self
            .heard
            .locked()
            .iter()
            .filter(|(at, _)| *at >= from)
            .flat_map(|(_, s)| s.iter().copied())
            .collect();
        tone_power(&samples, hz, 8000)
    }

    /// The HELD, RESUMED and HOLD_FAILED of the call, in order.
    fn hold_changes(&self, call: u64) -> Vec<i32> {
        self.events
            .locked()
            .iter()
            .filter(|e| e.0 == WS_EVENT_CALL && e.2 == call)
            .map(|e| e.1)
            .filter(|c| [WS_CHANGE_HELD, WS_CHANGE_RESUMED, WS_CHANGE_HOLD_FAILED].contains(c))
            .collect()
    }

    /// Whether we hold the call on SIP, as its events tell it.
    fn held(&self, call: u64) -> bool {
        self.hold_changes(call)
            .into_iter()
            .rfind(|c| *c != WS_CHANGE_HOLD_FAILED)
            == Some(WS_CHANGE_HELD)
    }

    fn incoming(&self) -> Option<u64> {
        self.events
            .locked()
            .iter()
            .find(|e| e.0 == WS_EVENT_CALL && e.1 == WS_CHANGE_CREATED)
            .map(|e| e.2)
    }

    fn has_change(&self, change: i32) -> bool {
        self.events
            .locked()
            .iter()
            .any(|e| e.0 == WS_EVENT_CALL && e.1 == change)
    }
}

unsafe extern "C" fn on_event(context: *mut c_void, event: *const WsEvent) {
    let ctx = unsafe { &*(context as *const Ctx) };
    let event = unsafe { &*event };
    let call = if event.call.is_null() {
        0
    } else {
        unsafe { (*event.call).id }
    };
    if event.kind == WS_EVENT_REGISTRATION
        && unsafe { (*event.registration).state } == WS_REG_REGISTERED
    {
        *ctx.registered.locked() = true;
    }
    ctx.events.locked().push((event.kind, event.change, call));
    let again = ctx.hold_again.load(Ordering::SeqCst);
    if event.change == WS_CHANGE_HOLD_FAILED && !again.is_null() {
        let accepted = unsafe { ws_call_hold(again, call) } == WS_OK;
        ctx.held_again
            .fetch_add(accepted as usize, Ordering::SeqCst);
    }
    thread::sleep(Duration::from_millis(
        ctx.event_delay.load(Ordering::SeqCst),
    ));
    ctx.wait_at(GATE_EVENT);
    while ctx.block_event.load(Ordering::SeqCst) {
        ctx.event_blocked.store(true, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(1));
    }
    if event.kind == WS_EVENT_CALL
        && let Some(story) = &*ctx.story.locked()
    {
        story.locked().push(Told::Event(event.change, call));
    }
}

unsafe extern "C" fn on_phone_audio(
    context: *mut c_void,
    _call: WsCallId,
    samples: *const i16,
    count: usize,
    _rate: u32,
) {
    let ctx = unsafe { &*(context as *const Ctx) };
    ctx.wait_at(GATE_AUDIO);
    let samples = unsafe { std::slice::from_raw_parts(samples, count) }.to_vec();
    ctx.heard.locked().push((Instant::now(), samples));
}

unsafe extern "C" fn on_bridge_audio(
    context: *mut c_void,
    samples: *const i16,
    count: usize,
    rate: u32,
) {
    assert_eq!(rate, 8000);
    let ctx = unsafe { &*(context as *const Ctx) };
    ctx.wait_at(GATE_AUDIO);
    let samples = unsafe { std::slice::from_raw_parts(samples, count) }.to_vec();
    ctx.heard.locked().push((Instant::now(), samples));
}

unsafe extern "C" fn on_mode(context: *mut c_void, phone: *mut WsPhone, mode: i32) {
    let ctx = unsafe { &*(context as *const Ctx) };
    ctx.modes.locked().push((phone as usize, mode));
    if let Some(story) = &*ctx.story.locked() {
        story.locked().push(Told::Mode(phone as usize, mode));
    }
    thread::sleep(Duration::from_millis(ctx.mode_delay.load(Ordering::SeqCst)));
    ctx.mode_calls.fetch_add(1, Ordering::SeqCst);
    ctx.wait_at(GATE_MODE);
    ctx.wait_at(GATE_MODE_OF + mode);
    if ctx.block_mode.load(Ordering::SeqCst) {
        ctx.blocked_on.store(phone as usize, Ordering::SeqCst);
        while ctx.block_mode.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(5));
        }
    }
    ctx.modes_checked.fetch_add(1, Ordering::SeqCst);
    let bridge = ctx.stop_in_mode.swap(ptr::null_mut(), Ordering::SeqCst);
    if !bridge.is_null() {
        let answer = unsafe { ws_bridge_stop(bridge) };
        ctx.stop_answer.store(answer, Ordering::SeqCst);
    }
}

fn wait_until(what: &str, within: Duration, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + within;
    while !condition() {
        assert!(Instant::now() < deadline, "within {within:?}: {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

struct Bridge {
    ptr: *mut WsBridge,
    ctx: Arc<Ctx>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            let status = unsafe { ws_bridge_stop(self.ptr) };
            // In a test that has failed a second panic would abort the process. Its phones may
            // still be on the bridge.
            assert!(status == WS_OK || thread::panicking(), "stop: {status}");
        }
    }
}

/// Lets the blocked callbacks of a bridge go when a test ends, also when it fails: a test that fails
/// while an on_mode is blocked must fail, not hang in the stop of the phone that on_mode names.
struct Unblock(Arc<Ctx>);

impl Drop for Unblock {
    fn drop(&mut self) {
        self.0.block_mode.store(false, Ordering::SeqCst);
    }
}

impl Bridge {
    fn start(tone_hz: u32) -> Bridge {
        let ctx: Arc<Ctx> = Arc::default();
        let config = WsBridgeConfig {
            struct_size: size_of::<WsBridgeConfig>() as u32,
            playback_rate: 0,
            tone_hz,
        };
        let callbacks = WsBridgeCallbacks {
            struct_size: size_of::<WsBridgeCallbacks>() as u32,
            reserved: 0,
            context: Arc::as_ptr(&ctx) as *mut c_void,
            on_audio: Some(on_bridge_audio),
            on_mode: Some(on_mode),
        };
        let mut ptr = ptr::null_mut();
        assert_eq!(
            unsafe { ws_bridge_start(&config, &callbacks, &mut ptr) },
            WS_OK,
            "ws_bridge_start refused a good config"
        );
        assert!(!ptr.is_null());
        Bridge { ptr, ctx }
    }
}

struct Phone {
    ptr: *mut WsPhone,
    ctx: Arc<Ctx>,
}

impl Phone {
    /// A phone at the proxy; bridge NULL: a plain phone that hears through on_audio.
    fn start(user: &str, port: u16, bridge: *mut WsBridge, tone_hz: u32) -> Phone {
        Phone::start_sized(user, port, bridge, tone_hz, size_of::<WsPhoneConfig>())
    }

    fn start_sized(
        user: &str,
        port: u16,
        bridge: *mut WsBridge,
        tone_hz: u32,
        size: usize,
    ) -> Phone {
        let ctx: Arc<Ctx> = Arc::default();
        let (user, password, domain) = (
            CString::new(user).unwrap(),
            CString::new("secret").unwrap(),
            CString::new("127.0.0.1").unwrap(),
        );
        let config = WsPhoneConfig {
            struct_size: size as u32,
            transport: WS_TRANSPORT_UDP,
            user: user.as_ptr(),
            password: password.as_ptr(),
            domain: domain.as_ptr(),
            port,
            reserved: 0,
            playback_rate: 0,
            outbound_proxy: ptr::null(),
            ca_file: ptr::null(),
            bridge,
            tone_hz,
            message_types: ptr::null(),
            e2e_key: ptr::null(),
            e2e_state: ptr::null(),
            e2e_state_len: 0,
            media_encryption: 0,
            key_exchange: 0,
            ice: 0,
            ice_reserved: 0,
            ice_servers: ptr::null(),
            ice_server_count: 0,
            network_changes: 0,
            network_reserved: 0,
        };
        let callbacks = WsCallbacks {
            struct_size: size_of::<WsCallbacks>() as u32,
            reserved: 0,
            context: Arc::as_ptr(&ctx) as *mut c_void,
            on_event: Some(on_event),
            on_audio: Some(on_phone_audio),
            on_video: Some(on_phone_video),
        };
        let mut phone = ptr::null_mut();
        assert_eq!(
            unsafe { ws_phone_start(&config, &callbacks, &mut phone) },
            WS_OK
        );
        let phone = Phone { ptr: phone, ctx };
        wait_until("the registration", WAIT, || *phone.ctx.registered.locked());
        phone
    }

    /// A plain phone whose audio input 1 is on.
    fn plain(user: &str, port: u16, tone_hz: u32) -> Phone {
        let phone = Phone::start(user, port, ptr::null_mut(), tone_hz);
        assert_eq!(unsafe { ws_phone_set_inputs(phone.ptr, 1, 0) }, WS_OK);
        phone
    }

    fn dial(&self, target: &str) {
        let target = CString::new(target).unwrap();
        let mut id = 0;
        assert_eq!(
            unsafe { ws_phone_dial(self.ptr, target.as_ptr(), false, &mut id) },
            WS_OK
        );
    }

    fn answer_incoming(&self) {
        wait_until("an incoming call", WAIT, || self.ctx.incoming().is_some());
        let id = self.ctx.incoming().unwrap();
        assert_eq!(unsafe { ws_call_answer(self.ptr, id, false) }, WS_OK);
        wait_until("the answer", WAIT, || {
            self.ctx.has_change(WS_CHANGE_ANSWERED)
        });
    }

    fn modes(&self, bridge: &Bridge) -> Vec<i32> {
        bridge
            .ctx
            .modes
            .locked()
            .iter()
            .filter(|(p, _)| *p == self.ptr as usize)
            .map(|(_, m)| *m)
            .collect()
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        // A test that fails while its on_event is blocked must fail, not hang in the stop.
        self.ctx.block_event.store(false, Ordering::SeqCst);
        if !self.ptr.is_null() {
            unsafe { ws_phone_stop(self.ptr) };
        }
    }
}

/// C (600 Hz) and D (800 Hz) have called X1 and X2, bridged phones of one bridge (microphone 1000
/// Hz), and both are answered.
struct Scene {
    c: Phone,
    d: Phone,
    x1: Phone,
    x2: Phone,
    bridge: Bridge,
    proxy: TestProxy,
}

impl Scene {
    fn two_calls() -> Scene {
        let proxy = TestProxy::start(0).unwrap();
        let port = proxy.addr().port();
        let bridge = Bridge::start(1000);
        let c = Phone::plain("2001", port, 600);
        let d = Phone::plain("2002", port, 800);
        let x1 = Phone::start("1001", port, bridge.ptr, 0);
        let x2 = Phone::start("1002", port, bridge.ptr, 0);
        c.dial("1001");
        x1.answer_incoming();
        d.dial("1002");
        x2.answer_incoming();
        Scene {
            c,
            d,
            x1,
            x2,
            bridge,
            proxy,
        }
    }

    fn merge(&self) -> WsStatus {
        let phones = [self.x1.ptr, self.x2.ptr];
        unsafe { ws_bridge_merge(self.bridge.ptr, phones.as_ptr(), 2) }
    }
}

#[test]
fn merging_two_bridged_phones_lets_each_plain_phone_hear_the_other_and_the_microphone() {
    let scene = Scene::two_calls();
    wait_until("X1 PRIVATE then HELD", WAIT, || {
        scene.x1.modes(&scene.bridge) == [WS_LEG_PRIVATE, WS_LEG_HELD]
    });
    assert_eq!(scene.merge(), WS_OK);
    wait_until("C hears 800 and 1000, not 600", SETTLE, || {
        scene.c.ctx.present(800) && scene.c.ctx.present(1000) && scene.c.ctx.absent(600)
    });
    wait_until("D hears 600 and 1000, not 800", SETTLE, || {
        scene.d.ctx.present(600) && scene.d.ctx.present(1000) && scene.d.ctx.absent(800)
    });
    wait_until("the bridge's on_audio holds 600 and 800", SETTLE, || {
        scene.bridge.ctx.present(600) && scene.bridge.ctx.present(800)
    });
    println!(
        "MEASURED C 600/800/1000 = {:.0}/{:.0}/{:.0}; D = {:.0}/{:.0}/{:.0}; bridge 600/800 = {:.0}/{:.0}",
        scene.c.ctx.power(600),
        scene.c.ctx.power(800),
        scene.c.ctx.power(1000),
        scene.d.ctx.power(600),
        scene.d.ctx.power(800),
        scene.d.ctx.power(1000),
        scene.bridge.ctx.power(600),
        scene.bridge.ctx.power(800),
    );
}

#[test]
fn muting_a_bridged_phone_mutes_only_the_microphone_for_its_far_end() {
    let scene = Scene::two_calls();
    wait_until("the first hold", WAIT, || {
        scene.x1.modes(&scene.bridge).contains(&WS_LEG_HELD)
    });
    assert_eq!(scene.merge(), WS_OK);
    wait_until("merged audio", SETTLE, || {
        scene.c.ctx.present(800) && scene.c.ctx.present(1000) && scene.d.ctx.present(1000)
    });
    assert_eq!(unsafe { ws_phone_set_muted(scene.x1.ptr, true) }, WS_OK);
    wait_until("C hears 800 and not 1000", SETTLE, || {
        scene.c.ctx.present(800) && scene.c.ctx.absent(1000)
    });
    wait_until("D still hears 600 and 1000", SETTLE, || {
        scene.d.ctx.present(600) && scene.d.ctx.present(1000)
    });
    assert_eq!(unsafe { ws_phone_set_muted(scene.x1.ptr, false) }, WS_OK);
    wait_until("C hears 1000 again", SETTLE, || scene.c.ctx.present(1000));
}

#[test]
fn a_split_leaves_the_second_plain_phone_with_the_microphone_and_the_first_with_neither() {
    let scene = Scene::two_calls();
    wait_until("the first hold", WAIT, || {
        scene.x1.modes(&scene.bridge).contains(&WS_LEG_HELD)
    });
    assert_eq!(scene.merge(), WS_OK);
    wait_until("merged audio", SETTLE, || {
        scene.c.ctx.present(800) && scene.d.ctx.present(600)
    });
    assert_eq!(
        unsafe { ws_bridge_split(scene.bridge.ptr, scene.x2.ptr) },
        WS_OK
    );
    wait_until("D hears 1000 and not 600", SETTLE, || {
        scene.d.ctx.present(1000) && scene.d.ctx.absent(600)
    });
    wait_until("C hears neither 800 nor 1000", SETTLE, || {
        scene.c.ctx.absent(800) && scene.c.ctx.absent(1000)
    });
    assert_eq!(scene.x2.modes(&scene.bridge).last(), Some(&WS_LEG_PRIVATE));
    assert_eq!(scene.x1.modes(&scene.bridge).last(), Some(&WS_LEG_HELD));
}

#[test]
fn wrong_uses_of_the_bridge_functions_give_the_statuses_of_the_header() {
    let scene = Scene::two_calls();
    let (bridge, x1, x2) = (scene.bridge.ptr, scene.x1.ptr, scene.x2.ptr);
    wait_until("the first hold", WAIT, || {
        scene.x1.modes(&scene.bridge).contains(&WS_LEG_HELD)
    });
    let other = Bridge::start(0);
    let idle = Phone::start("1003", scene.proxy.addr().port(), bridge, 0);
    let samples = [0i16; 160];
    let pushed =
        |phone: *mut WsPhone| unsafe { ws_phone_push_audio(phone, samples.as_ptr(), 160, 8000, 1) };

    assert_eq!(scene.merge(), WS_OK);
    let rows: Vec<(&str, WsStatus, WsStatus)> = vec![
        (
            "hold of a merged phone",
            unsafe { ws_bridge_hold(bridge, x1) },
            WS_ERR_MERGED,
        ),
        (
            "split of a phone with no call",
            unsafe { ws_bridge_split(bridge, idle.ptr) },
            WS_ERR_WRONG_STATE,
        ),
        (
            "hold of a phone with no call",
            unsafe { ws_bridge_hold(bridge, idle.ptr) },
            WS_ERR_WRONG_STATE,
        ),
        (
            "focus of a phone with no call",
            unsafe { ws_bridge_focus(bridge, idle.ptr) },
            WS_ERR_WRONG_STATE,
        ),
        (
            "a phone of no bridge",
            unsafe { ws_bridge_hold(bridge, scene.c.ptr) },
            WS_ERR_INVALID_ARGUMENT,
        ),
        (
            "a phone of another bridge",
            unsafe { ws_bridge_hold(other.ptr, x1) },
            WS_ERR_INVALID_ARGUMENT,
        ),
        (
            "a NULL phone",
            unsafe { ws_bridge_hold(bridge, ptr::null_mut()) },
            WS_ERR_INVALID_ARGUMENT,
        ),
        (
            "a NULL bridge",
            unsafe { ws_bridge_hold(ptr::null_mut(), x1) },
            WS_ERR_INVALID_ARGUMENT,
        ),
        (
            "push audio on a bridged phone",
            pushed(x1),
            WS_ERR_WRONG_STATE,
        ),
        (
            "bridge push audio with a bad channel count",
            unsafe { ws_bridge_push_audio(bridge, samples.as_ptr(), 160, 8000, 3) },
            WS_ERR_UNSUPPORTED,
        ),
        (
            "ws_bridge_stop while phones name it",
            unsafe { ws_bridge_stop(bridge) },
            WS_ERR_WRONG_STATE,
        ),
    ];
    for (what, got, want) in rows {
        assert_eq!(got, want, "{what}");
    }

    assert_eq!(unsafe { ws_bridge_split(bridge, x2) }, WS_OK);
    let phones = [x2];
    let rows: Vec<(&str, WsStatus, WsStatus)> = vec![
        (
            "split of a private phone",
            unsafe { ws_bridge_split(bridge, x2) },
            WS_ERR_NOT_MERGED,
        ),
        (
            "merge of one phone",
            unsafe { ws_bridge_merge(bridge, phones.as_ptr(), 1) },
            WS_ERR_NOT_MERGED,
        ),
        (
            "merge of a phone with no call and another",
            unsafe {
                let two = [x2, idle.ptr];
                ws_bridge_merge(bridge, two.as_ptr(), 2)
            },
            WS_ERR_WRONG_STATE,
        ),
    ];
    for (what, got, want) in rows {
        assert_eq!(got, want, "{what}");
    }

    // ws_bridge_stop inside on_mode: the next change of mode runs it.
    scene
        .bridge
        .ctx
        .stop_in_mode
        .store(bridge, Ordering::SeqCst);
    assert_eq!(unsafe { ws_bridge_focus(bridge, x1) }, WS_OK);
    wait_until("on_mode ran the stop", WAIT, || {
        scene
            .bridge
            .ctx
            .stop_in_mode
            .load(Ordering::SeqCst)
            .is_null()
    });
    // The callback clears `stop_in_mode` before it stores the answer: wait for the answer.
    wait_until("on_mode stored the answer of the stop", WAIT, || {
        scene.bridge.ctx.stop_answer.load(Ordering::SeqCst) != 0
    });
    assert_eq!(
        scene.bridge.ctx.stop_answer.load(Ordering::SeqCst),
        WS_ERR_IN_CALLBACK
    );
    let _ = scene.proxy.addr();
}

#[test]
fn a_stopped_phone_leaves_the_bridge_and_the_bridge_then_stops() {
    let scene = Scene::two_calls();
    let Scene {
        c,
        d,
        x1,
        mut x2,
        mut bridge,
        proxy,
    } = scene;
    let _unblock = Unblock(bridge.ctx.clone());
    wait_until("the first hold", WAIT, || {
        x1.modes(&bridge).contains(&WS_LEG_HELD)
    });
    let gone = x2.ptr as usize;
    assert_eq!(unsafe { ws_phone_stop(x2.ptr) }, WS_OK);
    x2.ptr = ptr::null_mut();
    let after = bridge.ctx.modes.locked().len();
    thread::sleep(Duration::from_millis(500));
    assert!(
        bridge.ctx.modes.locked()[after..]
            .iter()
            .all(|(p, _)| *p != gone),
        "an on_mode named a phone after ws_phone_stop returned"
    );
    assert_eq!(unsafe { ws_bridge_stop(bridge.ptr) }, WS_ERR_WRONG_STATE);
    drop(x1);
    assert_eq!(unsafe { ws_bridge_stop(bridge.ptr) }, WS_OK);
    bridge.ptr = ptr::null_mut();
    drop((c, d, proxy));
}

#[test]
fn a_phone_config_that_ends_before_the_bridge_starts_a_plain_phone_with_440_hz() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let old = Phone::start_sized(
        "2001",
        port,
        ptr::null_mut(),
        0,
        offset_of!(WsPhoneConfig, bridge),
    );
    assert_eq!(unsafe { ws_phone_set_inputs(old.ptr, 1, 0) }, WS_OK);
    let b = Phone::start("2002", port, ptr::null_mut(), 0);
    old.dial("2002");
    b.answer_incoming();
    wait_until("B hears 440 Hz", SETTLE, || b.ctx.present(440));
}

/// A user name that no other phone has, in this process or another: a phone that stops when its
/// test is over unregisters, and the port of its proxy may be that of the next test's proxy.
fn unique(user: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    // It ends in a letter, so that none is the beginning of another.
    format!("{user}p{}n{n}x", std::process::id())
}

/// An old caller's struct ends before `bridge`. What its memory holds after that is not its own:
/// here a live Bridge (microphone 1000 Hz) and a tone of 1500 Hz. The phone is a plain one whose
/// audio input 1 is the default 440 Hz tone, and no byte past struct_size is read.
#[test]
fn an_old_callers_smaller_struct_size_with_rubbish_after_it_starts_a_plain_phone_at_440_hz() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let bridge = Bridge::start(1000);
    let (old_user, b_user) = (unique("2001"), unique("2002"));
    let mut old = Phone::start_sized(
        &old_user,
        port,
        bridge.ptr,
        1500,
        offset_of!(WsPhoneConfig, bridge),
    );
    assert_eq!(unsafe { ws_phone_set_inputs(old.ptr, 1, 0) }, WS_OK);
    let b = Phone::start(&b_user, port, ptr::null_mut(), 0);
    old.dial(&b_user);
    b.answer_incoming();
    wait_until(
        "B hears 440 Hz and neither 1500 Hz nor 1000 Hz",
        SETTLE,
        || b.ctx.present(440) && b.ctx.absent(1500) && b.ctx.absent(1000),
    );
    // The phone is not on the Bridge: its leg was never made, and no mode names it.
    assert!(old.modes(&bridge).is_empty());
    assert_eq!(unsafe { ws_phone_stop(old.ptr) }, WS_OK);
    old.ptr = ptr::null_mut();
    // The Bridge never had the phone: it stops with no phone left to stop first.
    let mut bridge = bridge;
    assert_eq!(unsafe { ws_bridge_stop(bridge.ptr) }, WS_OK);
    bridge.ptr = ptr::null_mut();
}

#[test]
fn ws_phone_stop_waits_for_a_running_on_mode_and_no_later_on_mode_names_the_phone() {
    let scene = Scene::two_calls();
    let Scene {
        c,
        d,
        mut x1,
        mut x2,
        mut bridge,
        proxy,
    } = scene;
    wait_until("the first hold", WAIT, || {
        x1.modes(&bridge).contains(&WS_LEG_HELD)
    });
    bridge.ctx.block_mode.store(true, Ordering::SeqCst);
    assert_eq!(unsafe { ws_bridge_focus(bridge.ptr, x1.ptr) }, WS_OK);
    wait_until("an on_mode is blocked", WAIT, || {
        bridge.ctx.blocked_on.load(Ordering::SeqCst) != 0
    });
    let named = bridge.ctx.blocked_on.load(Ordering::SeqCst);
    let phone = named;
    if named == x1.ptr as usize {
        x1.ptr = ptr::null_mut();
    } else {
        assert_eq!(named, x2.ptr as usize, "on_mode named an unknown phone");
        x2.ptr = ptr::null_mut();
    }
    let returned = Arc::new(AtomicBool::new(false));
    let stopper = {
        let returned = returned.clone();
        thread::spawn(move || {
            let status = unsafe { ws_phone_stop(phone as *mut WsPhone) };
            returned.store(true, Ordering::SeqCst);
            status
        })
    };
    thread::sleep(Duration::from_millis(600));
    assert!(
        !returned.load(Ordering::SeqCst),
        "ws_phone_stop returned while an on_mode naming the phone was running"
    );
    bridge.ctx.block_mode.store(false, Ordering::SeqCst);
    assert_eq!(stopper.join().unwrap(), WS_OK);
    let after = bridge.ctx.modes.locked().len();
    thread::sleep(Duration::from_millis(500));
    assert!(
        bridge.ctx.modes.locked()[after..]
            .iter()
            .all(|(p, _)| *p != phone),
        "an on_mode named the phone after ws_phone_stop returned"
    );
    drop((x1, x2));
    assert_eq!(unsafe { ws_bridge_stop(bridge.ptr) }, WS_OK);
    bridge.ptr = ptr::null_mut();
    drop((c, d, proxy));
}

#[test]
fn a_phone_of_another_bridge_is_refused_and_its_leg_keeps_its_mode() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let (a, b) = (Bridge::start(1000), Bridge::start(1000));
    let c = Phone::plain("2001", port, 600);
    let d = Phone::plain("2002", port, 800);
    let xa = Phone::start("1001", port, a.ptr, 0);
    let xb = Phone::start("1002", port, b.ptr, 0);
    c.dial("1001");
    xa.answer_incoming();
    d.dial("1002");
    xb.answer_incoming();
    wait_until("each leg is private", WAIT, || {
        xa.modes(&a).last() == Some(&WS_LEG_PRIVATE) && xb.modes(&b).last() == Some(&WS_LEG_PRIVATE)
    });
    let (before_a, before_b) = (xa.modes(&a), xb.modes(&b));
    assert_eq!(
        unsafe { ws_bridge_hold(b.ptr, xa.ptr) },
        WS_ERR_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { ws_bridge_hold(a.ptr, xb.ptr) },
        WS_ERR_INVALID_ARGUMENT
    );
    thread::sleep(Duration::from_millis(300));
    assert_eq!(xb.modes(&b), before_b, "B's leg changed mode");
    assert_eq!(xa.modes(&a), before_a, "A's leg changed mode");
    drop((xa, xb, c, d));
}

#[test]
fn the_first_on_mode_of_a_phone_answered_at_once_names_the_pointer_ws_phone_start_returned() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let bridge = Bridge::start(1000);
    let c = Phone::plain("2001", port, 600);
    let x = Phone::start("1001", port, bridge.ptr, 0);
    c.dial("1001");
    x.answer_incoming();
    wait_until("a mode of the phone", WAIT, || !x.modes(&bridge).is_empty());
    let all = bridge.ctx.modes.locked().clone();
    assert_eq!(
        all[0].0, x.ptr as usize,
        "the first on_mode named {:?}",
        all[0]
    );
    assert!(all.iter().all(|(p, _)| *p == x.ptr as usize));
}

/// The microphone needs this long to leave the pipeline after a hold: the frames on their way.
const IN_FLIGHT: Duration = Duration::from_millis(500);

#[test]
fn a_private_call_held_through_ws_call_hold_stays_held_and_its_far_end_hears_no_microphone() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let bridge = Bridge::start(1000);
    let c = Phone::plain("2001", port, 600);
    let x = Phone::start("1001", port, bridge.ptr, 0);
    c.dial("1001");
    x.answer_incoming();
    let call = x.ctx.incoming().unwrap();
    wait_until("C hears the microphone", WAIT, || c.ctx.present(1000));

    assert_eq!(unsafe { ws_call_hold(x.ptr, call) }, WS_OK);
    let accepted = Instant::now();
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(
        x.ctx.hold_changes(call),
        [WS_CHANGE_HELD],
        "the hold did not last"
    );
    let power = c.ctx.power_since(1000, accepted + IN_FLIGHT);
    assert!(power < TONE_ABSENT, "C hears the microphone: {power:.0}");
    assert_eq!(x.modes(&bridge), [WS_LEG_PRIVATE, WS_LEG_HELD]);
    assert!(c.ctx.has_change(WS_CHANGE_REMOTE_HELD));

    // The resume is the focus: the microphone is back.
    assert_eq!(unsafe { ws_call_resume(x.ptr, call) }, WS_OK);
    wait_until("C hears the microphone again", WAIT, || c.ctx.present(1000));
    wait_until("the call is resumed", WAIT, || {
        x.ctx.hold_changes(call) == [WS_CHANGE_HELD, WS_CHANGE_RESUMED]
    });
    wait_until("the leg is private again", WAIT, || {
        x.modes(&bridge) == [WS_LEG_PRIVATE, WS_LEG_HELD, WS_LEG_PRIVATE]
    });
}

impl Ctx {
    /// The newest call, 0 when there was none.
    fn last_call(&self) -> u64 {
        let events = self.events.locked();
        events.iter().map(|e| e.2).max().unwrap_or(0)
    }

    fn call_has(&self, call: u64, change: i32) -> bool {
        self.events
            .locked()
            .contains(&(WS_EVENT_CALL, change, call))
    }

    /// Whether the far end holds the call, as its events tell it.
    fn remote_held(&self, call: u64) -> bool {
        let events = self.events.locked();
        events
            .iter()
            .filter(|e| e.0 == WS_EVENT_CALL && e.2 == call)
            .rfind(|e| [WS_CHANGE_REMOTE_HELD, WS_CHANGE_REMOTE_RESUMED].contains(&e.1))
            .is_some_and(|e| e.1 == WS_CHANGE_REMOTE_HELD)
    }
}

impl Phone {
    fn hold(&self, call: u64) -> WsStatus {
        unsafe { ws_call_hold(self.ptr, call) }
    }

    fn resume(&self, call: u64) -> WsStatus {
        unsafe { ws_call_resume(self.ptr, call) }
    }

    /// Answer the call that comes after the call `last`, and give its id.
    fn answer_after(&self, last: u64) -> u64 {
        wait_until("the next call", WAIT, || self.ctx.last_call() > last);
        let call = self.ctx.last_call();
        assert_eq!(unsafe { ws_call_answer(self.ptr, call, false) }, WS_OK);
        wait_until("its answer", WAIT, || {
            self.ctx.call_has(call, WS_CHANGE_ANSWERED)
        });
        call
    }
}

// The pointers are the phones and the bridge of the C ABI, which any thread may use.
unsafe impl Sync for Phone {}
unsafe impl Sync for Bridge {}

/// Wait until nothing has happened for 150 ms and each leg's last mode, the SIP hold of its call
/// and what the far end was told agree.
fn wait_agreement(bridge: &Bridge, pairs: &[(&Phone, &Phone)]) {
    let happened = || {
        let events = |p: &Phone| p.ctx.events.locked().len();
        let calls: usize = pairs.iter().map(|(x, far)| events(x) + events(far)).sum();
        calls + bridge.ctx.modes.locked().len()
    };
    let describe = || {
        let one = |(x, far): &(&Phone, &Phone)| {
            let (call, far_call) = (x.ctx.last_call(), far.ctx.last_call());
            let mode = x.modes(bridge).last().copied();
            let (held, remote) = (x.ctx.held(call), far.ctx.remote_held(far_call));
            (mode, held, remote)
        };
        pairs.iter().map(one).collect::<Vec<_>>()
    };
    let deadline = Instant::now() + WAIT;
    loop {
        let before = happened();
        thread::sleep(Duration::from_millis(150));
        let now = describe();
        let agree = now.iter().all(|(mode, held, remote)| {
            let routed = *mode == Some(WS_LEG_HELD);
            *held == routed && *remote == routed
        });
        if agree && happened() == before {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "(mode, held, remote-held) never agreed: {now:?}"
        );
    }
}

#[test]
fn ws_call_hold_and_resume_of_a_bridged_phone_answer_by_the_mode_of_its_call() {
    let scene = Scene::two_calls();
    let port = scene.proxy.addr().port();
    let (x1, x2) = (&scene.x1, &scene.x2);
    let (one, two) = (x1.ctx.last_call(), x2.ctx.last_call());
    let idle = Phone::start("1003", port, scene.bridge.ptr, 0);
    let ringing = Phone::start("1004", port, scene.bridge.ptr, 0);
    let caller = Phone::plain("2003", port, 1200);
    caller.dial("1004");
    wait_until("a call that rings", WAIT, || ringing.ctx.last_call() != 0);
    let rings = ringing.ctx.last_call();
    let pairs = [(x1, &scene.c), (x2, &scene.d)];
    wait_agreement(&scene.bridge, &pairs);
    let check = |rows: &[(&str, WsStatus, WsStatus)]| {
        for (what, got, want) in rows {
            assert_eq!(got, want, "{what}");
        }
    };

    // X1 is held (by the second call) and X2 is private. What is refused changes nothing.
    let before = scene.bridge.ctx.modes.locked().clone();
    check(&[
        ("hold, held", x1.hold(one), WS_ERR_WRONG_STATE),
        ("resume, private", x2.resume(two), WS_ERR_WRONG_STATE),
        ("hold, no such call", x2.hold(two + 50), WS_ERR_NO_SUCH_CALL),
        ("resume, no such call", x1.resume(99), WS_ERR_NO_SUCH_CALL),
        ("hold, no call", idle.hold(1), WS_ERR_NO_SUCH_CALL),
        ("resume, no call", idle.resume(1), WS_ERR_NO_SUCH_CALL),
        ("hold, rings", ringing.hold(rings), WS_ERR_WRONG_STATE),
        ("resume, rings", ringing.resume(rings), WS_ERR_WRONG_STATE),
        (
            "hold, NULL",
            unsafe { ws_call_hold(ptr::null_mut(), 1) },
            WS_ERR_INVALID_ARGUMENT,
        ),
    ]);
    thread::sleep(Duration::from_millis(300));
    assert_eq!(*scene.bridge.ctx.modes.locked(), before);

    // Resume of the held call is the focus: the private one is held.
    check(&[("resume, held", x1.resume(one), WS_OK)]);
    wait_agreement(&scene.bridge, &pairs);
    assert_eq!(x1.modes(&scene.bridge).last(), Some(&WS_LEG_PRIVATE));
    assert_eq!(x2.modes(&scene.bridge).last(), Some(&WS_LEG_HELD));

    // Hold of the private call holds it alone: none is focused then.
    check(&[
        ("hold, private", x1.hold(one), WS_OK),
        ("hold again", x1.hold(one), WS_ERR_WRONG_STATE),
    ]);
    wait_agreement(&scene.bridge, &pairs);
    assert_eq!(x1.modes(&scene.bridge).last(), Some(&WS_LEG_HELD));
    assert_eq!(x2.modes(&scene.bridge).last(), Some(&WS_LEG_HELD));

    assert_eq!(scene.merge(), WS_OK);
    check(&[
        ("hold, merged", x1.hold(one), WS_ERR_MERGED),
        ("resume, merged", x1.resume(one), WS_ERR_WRONG_STATE),
    ]);
    wait_agreement(&scene.bridge, &pairs);
    assert_eq!(x1.modes(&scene.bridge).last(), Some(&WS_LEG_MERGED));

    // A call that has ended, with its phone idle.
    assert_eq!(unsafe { ws_call_hang_up(x2.ptr, two) }, WS_OK);
    wait_until("X2's call ended", WAIT, || {
        x2.ctx.call_has(two, WS_CHANGE_ENDED)
    });
    check(&[
        ("hold, ended", x2.hold(two), WS_ERR_NO_SUCH_CALL),
        ("resume, ended", x2.resume(two), WS_ERR_NO_SUCH_CALL),
    ]);
}

#[test]
fn holds_racing_merges_and_focuses_settle_with_sip_the_modes_and_the_audio_agreeing() {
    let scene = Scene::two_calls();
    let (x1, x2) = (&scene.x1, &scene.x2);
    let (one, two) = (x1.ctx.last_call(), x2.ctx.last_call());
    let pairs = [(x1, &scene.c), (x2, &scene.d)];
    let bridge = &scene.bridge;
    for round in 0..30u64 {
        type Op<'a> = Box<dyn Fn() -> WsStatus + Send + Sync + 'a>;
        let ops: Vec<Op> = vec![
            Box::new(|| x1.hold(one)),
            Box::new(|| x2.hold(two)),
            Box::new(|| x1.resume(one)),
            Box::new(|| unsafe { ws_bridge_focus(bridge.ptr, x2.ptr) }),
            Box::new(|| scene.merge()),
        ];
        thread::scope(|scope| {
            for (i, op) in ops.iter().enumerate() {
                scope.spawn(move || {
                    for step in 0..4u64 {
                        let wait = (round * 7 + i as u64 * 3 + step * 5) % 11;
                        thread::sleep(Duration::from_micros(wait * 150));
                        let status = op();
                        let expected = [WS_OK, WS_ERR_MERGED, WS_ERR_WRONG_STATE];
                        assert!(expected.contains(&status), "operation {i}: {status}");
                    }
                });
            }
        });
        wait_agreement(bridge, &pairs);
        if round % 5 == 0 {
            for (x, far) in pairs {
                let held = x.modes(bridge).last() == Some(&WS_LEG_HELD);
                wait_until("the microphone follows the mode", SETTLE, || {
                    if held {
                        far.ctx.absent(1000)
                    } else {
                        far.ctx.present(1000)
                    }
                });
            }
        }
    }
}

#[test]
fn an_accepted_hold_stays_silent_while_the_other_call_is_routed_and_ends() {
    let scene = Scene::two_calls();
    let (x1, x2, c) = (&scene.x1, &scene.x2, &scene.c);
    let (one, two) = (x1.ctx.last_call(), x2.ctx.last_call());
    let bridge = &scene.bridge;
    let silent_since = |accepted: Instant| {
        let power = c.ctx.power_since(1000, accepted + IN_FLIGHT);
        assert!(power < TONE_ABSENT, "C hears the microphone: {power:.0}");
    };
    for _ in 0..2 {
        wait_agreement(bridge, &[(x1, c)]);
        assert_eq!(x1.resume(one), WS_OK);
        wait_until("C hears the microphone", WAIT, || c.ctx.present(1000));
        assert_eq!(x1.hold(one), WS_OK);
        let accepted = Instant::now();
        thread::scope(|scope| {
            for thread in 0..3 {
                scope.spawn(move || {
                    while accepted.elapsed() < Duration::from_millis(1300) {
                        match thread {
                            0 => x2.resume(two),
                            1 => x2.hold(two),
                            _ => unsafe { ws_bridge_focus(bridge.ptr, x2.ptr) },
                        };
                        thread::sleep(Duration::from_millis(1));
                    }
                });
            }
        });
        silent_since(accepted);
    }

    // The other merged call ends while the hold is tried: it is accepted once X1 is alone.
    wait_agreement(bridge, &[(x1, c)]);
    assert_eq!(scene.merge(), WS_OK);
    wait_until("C hears the microphone", WAIT, || c.ctx.present(1000));
    let accepted = thread::scope(|scope| {
        let holding = scope.spawn(move || {
            let deadline = Instant::now() + WAIT;
            loop {
                match x1.hold(one) {
                    WS_OK => return Instant::now(),
                    status => assert_eq!(status, WS_ERR_MERGED),
                }
                assert!(Instant::now() < deadline, "the hold was never accepted");
                thread::yield_now();
            }
        });
        let call = scene.d.ctx.last_call();
        assert_eq!(unsafe { ws_call_hang_up(scene.d.ptr, call) }, WS_OK);
        holding.join().unwrap()
    });
    thread::sleep(Duration::from_millis(1300));
    silent_since(accepted);
    wait_agreement(bridge, &[(x1, c)]);
    assert_eq!(x1.modes(bridge).last(), Some(&WS_LEG_HELD));
    assert_eq!(x2.modes(bridge).last(), Some(&WS_LEG_IDLE));
}

#[test]
fn a_hold_racing_the_end_of_its_call_never_holds_the_next_one() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let bridge = Bridge::start(1000);
    let c = Phone::plain("2001", port, 600);
    let x = Phone::start("1001", port, bridge.ptr, 0);
    let mut last = 0;
    for round in 0..16u64 {
        c.dial("1001");
        let call = x.answer_after(last);
        let far_call = c.ctx.last_call();
        wait_until("C's answer", WAIT, || {
            c.ctx.call_has(far_call, WS_CHANGE_ANSWERED)
        });
        wait_agreement(&bridge, &[(&x, &c)]);
        assert_eq!(
            x.modes(&bridge).last(),
            Some(&WS_LEG_PRIVATE),
            "round {round}"
        );
        assert_eq!(x.ctx.hold_changes(call), Vec::<i32>::new(), "round {round}");
        let (x, c) = (&x, &c);
        thread::scope(|scope| {
            scope.spawn(move || {
                thread::sleep(Duration::from_micros(round % 4 * 300));
                let status = x.hold(call);
                assert!([WS_OK, WS_ERR_NO_SUCH_CALL].contains(&status), "{status}");
                // Of the last call: it never acts on this one.
                assert_eq!(x.hold(last), WS_ERR_NO_SUCH_CALL);
            });
            let status = if round % 2 == 0 {
                unsafe { ws_call_hang_up(c.ptr, far_call) }
            } else {
                unsafe { ws_call_hang_up(x.ptr, call) }
            };
            assert_eq!(status, WS_OK);
        });
        wait_until("both ends", WAIT, || {
            x.ctx.call_has(call, WS_CHANGE_ENDED) && c.ctx.call_has(far_call, WS_CHANGE_ENDED)
        });
        assert_eq!(x.hold(call), WS_ERR_NO_SUCH_CALL);
        assert_eq!(x.resume(call), WS_ERR_NO_SUCH_CALL);
        wait_until("the leg is idle", WAIT, || {
            x.modes(&bridge).last() == Some(&WS_LEG_IDLE)
        });
        last = call;
    }
    c.dial("1001");
    let call = x.answer_after(last);
    wait_until("C hears the microphone", WAIT, || c.ctx.present(1000));
    assert_eq!(x.hold(call), WS_OK);
    wait_agreement(&bridge, &[(&x, &c)]);
    assert_eq!(x.modes(&bridge).last(), Some(&WS_LEG_HELD));
}

#[test]
fn a_calls_mode_never_comes_before_the_earlier_events_of_its_phone_however_slow_on_event_is() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let mut wrong = Vec::new();
    for (n, delay) in [1u64, 5, 20, 100].into_iter().enumerate() {
        let bridge = Bridge::start(1000);
        let far = Phone::plain(&format!("20{n:02}"), port, 600);
        let x = Phone::start(&format!("10{n:02}"), port, bridge.ptr, 0);
        let story: Arc<Mutex<Vec<Told>>> = Arc::default();
        *x.ctx.story.locked() = Some(story.clone());
        *bridge.ctx.story.locked() = Some(story.clone());
        x.ctx.event_delay.store(delay, Ordering::SeqCst);
        let target = CString::new(format!("20{n:02}")).unwrap();
        let calls = 10;
        let private = Told::Mode(x.ptr as usize, WS_LEG_PRIVATE);
        let mut far_call = 0;
        let mut dialled = Vec::new();
        for _ in 0..calls {
            // The redial goes out the moment the phone takes it, which is before the end of the
            // last call has been told.
            let deadline = Instant::now() + WAIT;
            let mut call = 0;
            loop {
                match unsafe { ws_phone_dial(x.ptr, target.as_ptr(), false, &mut call) } {
                    WS_OK => break,
                    status => assert_eq!(status, WS_ERR_BUSY),
                }
                assert!(
                    Instant::now() < deadline,
                    "{delay} ms: the redial was never taken; (kind, change, call) here {:?}, there {:?}",
                    x.ctx.events.locked(),
                    far.ctx.events.locked()
                );
                thread::yield_now();
            }
            dialled.push(call);
            far_call = far.answer_after(far_call);
            // Until the call is up here too, whatever on_event has been told of it. The end of a
            // call that the far end hangs up at once can still be missed here, rarely, and with
            // plain phones as well (M13.10): then the redial below is never taken.
            wait_until("the answer here", WAIT, || {
                let mut stats: WsStats = unsafe { std::mem::zeroed() };
                stats.struct_size = size_of::<WsStats>() as u32;
                unsafe { ws_call_stats(x.ptr, call, &mut stats) == WS_OK }
            });
            if dialled.len() == calls {
                let answered = Told::Event(WS_CHANGE_ANSWERED, call);
                wait_until("the last call's private", WAIT, || {
                    let story = story.locked();
                    let at = story.iter().position(|t| *t == answered);
                    at.is_some_and(|at| story[at..].contains(&private))
                });
            }
            assert_eq!(unsafe { ws_call_hang_up(far.ptr, far_call) }, WS_OK);
        }
        let is_mode = |told: &Told, mode| *told == Told::Mode(x.ptr as usize, mode);
        wait_until("every end and every idle", WAIT, || {
            let story = story.locked();
            let idles = story.iter().filter(|t| is_mode(t, WS_LEG_IDLE)).count();
            idles == calls && story.contains(&Told::Event(WS_CHANGE_ENDED, dialled[calls - 1]))
        });
        let story = story.locked().clone();
        let at = |change, call| {
            let told = Told::Event(change, call);
            story.iter().position(|t| *t == told).expect("an event")
        };
        let told = |mode| -> Vec<usize> {
            let all = 0..story.len();
            all.filter(|i| is_mode(&story[*i], mode)).collect()
        };
        // Each call has its idle, after its end and so after the end of the last call.
        let idles = told(WS_LEG_IDLE);
        assert_eq!(idles.len(), calls, "{delay} ms: idles");
        for (call, idle) in dialled.iter().zip(&idles) {
            if *idle < at(WS_CHANGE_ENDED, *call) {
                wrong.push(format!(
                    "{delay} ms: the idle of call {call} before its end"
                ));
            }
        }
        // A private is told during its call, or, when its end is told first, not at all.
        let privates = told(WS_LEG_PRIVATE);
        assert!(!privates.is_empty(), "{delay} ms: no private");
        for private in privates {
            let during = |call: &u64| {
                at(WS_CHANGE_ANSWERED, *call) < private && private < at(WS_CHANGE_ENDED, *call)
            };
            if !dialled.iter().any(during) {
                wrong.push(format!(
                    "{delay} ms: a private at {private}, outside every call"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_blocked_on_event_keeps_back_the_modes_of_its_own_phone_only() {
    let scene = Scene::two_calls();
    let (x1, x2, bridge) = (&scene.x1, &scene.x2, &scene.bridge);
    let (one, two) = (x1.ctx.last_call(), x2.ctx.last_call());
    wait_agreement(bridge, &[(x1, &scene.c), (x2, &scene.d)]);
    // X1's on_event blocks on the RESUMED of this resume.
    x1.ctx.block_event.store(true, Ordering::SeqCst);
    assert_eq!(x1.resume(one), WS_OK);
    wait_until("X1's on_event is blocked", WAIT, || {
        x1.ctx.event_blocked.load(Ordering::SeqCst)
    });
    wait_until("X1 private, X2 held", WAIT, || {
        x1.modes(bridge).last() == Some(&WS_LEG_PRIVATE)
            && x2.modes(bridge).last() == Some(&WS_LEG_HELD)
    });

    let asked = Instant::now();
    assert_eq!(x2.resume(two), WS_OK);
    wait_until("X2 private", WAIT, || {
        x2.modes(bridge).last() == Some(&WS_LEG_PRIVATE)
    });
    println!("MEASURED X2's mode after {:?}", asked.elapsed());
    thread::sleep(Duration::from_millis(300));
    let kept_back = x1.modes(bridge).last() == Some(&WS_LEG_PRIVATE);
    x1.ctx.block_event.store(false, Ordering::SeqCst);
    assert!(kept_back, "X1's mode came before its RESUMED was delivered");
    wait_until("X1 held", WAIT, || {
        x1.modes(bridge).last() == Some(&WS_LEG_HELD)
    });
}

#[test]
fn a_running_on_mode_does_not_keep_another_phone_from_stopping() {
    let scene = Scene::two_calls();
    // Dropped in the reverse order: the phones before their bridge.
    let Scene {
        proxy: _proxy,
        bridge,
        c,
        d,
        x1,
        mut x2,
    } = scene;
    let _unblock = Unblock(bridge.ctx.clone());
    wait_agreement(&bridge, &[(&x1, &c), (&x2, &d)]);
    // Hold of the private X2 changes X2's mode alone, the resume after it X1's: the on_mode
    // that blocks names X1.
    assert_eq!(x2.hold(x2.ctx.last_call()), WS_OK);
    wait_until("X2 held", WAIT, || {
        x2.modes(&bridge).last() == Some(&WS_LEG_HELD)
    });
    // Every on_mode told so far is through its check of block_mode: one that has only recorded
    // its mode (X2's hold) would block on it, and X1's, behind it, would never run.
    wait_until("the modes told so far are through", WAIT, || {
        let told = bridge.ctx.modes.locked().len();
        bridge.ctx.modes_checked.load(Ordering::SeqCst) == told
    });
    bridge.ctx.block_mode.store(true, Ordering::SeqCst);
    assert_eq!(x1.resume(x1.ctx.last_call()), WS_OK);
    wait_until("an on_mode is blocked", WAIT, || {
        bridge.ctx.blocked_on.load(Ordering::SeqCst) == x1.ptr as usize
    });
    let phone = std::mem::replace(&mut x2.ptr, ptr::null_mut()) as usize;
    let returned = Arc::new(AtomicBool::new(false));
    let stopper = {
        let returned = returned.clone();
        thread::spawn(move || {
            let status = unsafe { ws_phone_stop(phone as *mut WsPhone) };
            returned.store(true, Ordering::SeqCst);
            status
        })
    };
    let deadline = Instant::now() + Duration::from_secs(8);
    while !returned.load(Ordering::SeqCst) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    let while_blocked = returned.load(Ordering::SeqCst);
    bridge.ctx.block_mode.store(false, Ordering::SeqCst);
    assert_eq!(stopper.join().unwrap(), WS_OK);
    assert!(
        while_blocked,
        "ws_phone_stop waited for another phone's on_mode"
    );
}

#[test]
fn phones_and_bridges_stop_with_modes_kept_back_two_hundred_times() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let far = Phone::plain("2001", port, 600);
    let target = CString::new("2001").unwrap();
    let mut far_call = 0;
    let mut slowest = Duration::ZERO;
    for round in 0..200u64 {
        let mut bridge = Bridge::start(0);
        let mut x = Phone::start("1001", port, bridge.ptr, 0);
        // From the CREATED on nothing is delivered: the mode of the answer is kept back.
        x.ctx.block_event.store(true, Ordering::SeqCst);
        let mut call = 0;
        assert_eq!(
            unsafe { ws_phone_dial(x.ptr, target.as_ptr(), false, &mut call) },
            WS_OK
        );
        far_call = far.answer_after(far_call);
        wait_until("the answer here", WAIT, || {
            let mut stats: WsStats = unsafe { std::mem::zeroed() };
            stats.struct_size = size_of::<WsStats>() as u32;
            unsafe { ws_call_stats(x.ptr, call, &mut stats) == WS_OK }
        });
        thread::sleep(Duration::from_millis(20));
        let told = x.modes(&bridge);
        let phone = std::mem::replace(&mut x.ptr, ptr::null_mut()) as usize;
        let bridge_stop = unsafe { ws_bridge_stop(bridge.ptr) };
        let began = Instant::now();
        let stopper = thread::spawn(move || unsafe { ws_phone_stop(phone as *mut WsPhone) });
        thread::sleep(Duration::from_micros(round % 8 * 400));
        x.ctx.block_event.store(false, Ordering::SeqCst);
        assert_eq!(stopper.join().unwrap(), WS_OK);
        let after = bridge.ctx.modes.locked().len();
        assert_eq!(
            told,
            Vec::<i32>::new(),
            "round {round}: told before its answer was delivered"
        );
        assert_eq!(bridge_stop, WS_ERR_WRONG_STATE, "round {round}");
        assert_eq!(unsafe { ws_bridge_stop(bridge.ptr) }, WS_OK);
        bridge.ptr = ptr::null_mut();
        slowest = slowest.max(began.elapsed());
        assert_eq!(
            bridge.ctx.modes.locked().len(),
            after,
            "round {round}: an on_mode after ws_phone_stop"
        );
        wait_until("the far end's end", WAIT, || {
            far.ctx.call_has(far_call, WS_CHANGE_ENDED)
        });
    }
    println!("MEASURED slowest stop of a phone and its bridge = {slowest:?}");
    assert!(slowest < Duration::from_secs(6), "a stop took {slowest:?}");
}

/// With one callback blocked, every command is run on a thread of its own and must return. Only
/// ws_phone_stop, ws_bridge_stop and ws_call_stats may wait for a callback: the SDKs hold locks
/// of their own around the commands.
fn every_command_returns_while_blocked(name: &str, gate: i32, of: &str) {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let bridge = Bridge::start(1000);
    let c = Phone::plain("2001", port, 600);
    assert_eq!(unsafe { ws_phone_set_inputs(c.ptr, 1, 1) }, WS_OK);
    let d = Phone::plain("2002", port, 800);
    let (e, f) = (
        Phone::plain("2003", port, 900),
        Phone::plain("2004", port, 1100),
    );
    let x: Vec<Phone> = ["1001", "1002", "1003", "1004", "1005"]
        .iter()
        .map(|user| Phone::start(user, port, bridge.ptr, 0))
        .collect();
    let target = CString::new("1001").unwrap();
    let mut far = 0;
    assert_eq!(
        unsafe { ws_phone_dial(c.ptr, target.as_ptr(), true, &mut far) },
        WS_OK
    );
    wait_until("a video call", WAIT, || x[0].ctx.last_call() != 0);
    let one = x[0].ctx.last_call();
    assert_eq!(unsafe { ws_call_answer(x[0].ptr, one, true) }, WS_OK);
    wait_until("its answer", WAIT, || {
        x[0].ctx.call_has(one, WS_CHANGE_ANSWERED) && c.ctx.call_has(far, WS_CHANGE_ANSWERED)
    });
    d.dial("1002");
    let two = x[1].answer_after(0);
    e.dial("1003");
    f.dial("1004");
    wait_until("two calls that ring", WAIT, || {
        x[2].ctx.last_call() != 0 && x[3].ctx.last_call() != 0
    });
    let (rings, declined) = (x[2].ctx.last_call(), x[3].ctx.last_call());
    wait_agreement(&bridge, &[(&x[0], &c), (&x[1], &d)]);

    let ctx = match of {
        "bridge" => &bridge.ctx,
        "c" => &c.ctx,
        _ => &x[0].ctx,
    };
    let _gate = Gate(ctx);
    ctx.gate.store(gate, Ordering::SeqCst);
    // X1 gets a mode, its RESUMED, and C's pictures again.
    assert_eq!(unsafe { ws_bridge_focus(bridge.ptr, x[0].ptr) }, WS_OK);
    wait_until(name, WAIT, || ctx.inside.load(Ordering::SeqCst));

    let (b, p1, p2) = (bridge.ptr as usize, x[0].ptr as usize, x[1].ptr as usize);
    let (p3, p4, p5) = (x[2].ptr as usize, x[3].ptr as usize, x[4].ptr as usize);
    let pc = c.ptr as usize;
    type Command = Box<dyn FnOnce() -> WsStatus + Send>;
    let digits = || CString::new("1").unwrap();
    // The status is given where the command must take effect whatever SIP does meanwhile.
    let ok = Some(WS_OK);
    let commands: Vec<(&str, Option<WsStatus>, Command)> = unsafe {
        vec![
            (
                "ws_bridge_focus",
                ok,
                Box::new(move || ws_bridge_focus(b as _, p2 as _)),
            ),
            (
                "ws_bridge_merge",
                ok,
                Box::new(move || {
                    let phones = [p1 as *mut WsPhone, p2 as *mut WsPhone];
                    ws_bridge_merge(b as _, phones.as_ptr(), 2)
                }),
            ),
            (
                "ws_bridge_split",
                ok,
                Box::new(move || ws_bridge_split(b as _, p1 as _)),
            ),
            (
                "ws_bridge_hold",
                ok,
                Box::new(move || ws_bridge_hold(b as _, p1 as _)),
            ),
            (
                "ws_call_resume",
                ok,
                Box::new(move || ws_call_resume(p1 as _, one)),
            ),
            (
                "ws_call_hold",
                ok,
                Box::new(move || ws_call_hold(p1 as _, one)),
            ),
            (
                "ws_call_resume of X2",
                ok,
                Box::new(move || ws_call_resume(p2 as _, two)),
            ),
            (
                "ws_call_hold of X2",
                ok,
                Box::new(move || ws_call_hold(p2 as _, two)),
            ),
            (
                "ws_bridge_focus_call",
                ok,
                Box::new(move || ws_bridge_focus_call(b as _, p1 as _, one)),
            ),
            (
                "ws_bridge_merge_calls",
                ok,
                Box::new(move || {
                    let phones = [p1 as *mut WsPhone, p2 as *mut WsPhone];
                    ws_bridge_merge_calls(b as _, phones.as_ptr(), [one, two].as_ptr(), 2)
                }),
            ),
            (
                "ws_bridge_split_call",
                ok,
                Box::new(move || ws_bridge_split_call(b as _, p1 as _, one)),
            ),
            (
                "ws_bridge_hold_call",
                ok,
                Box::new(move || ws_bridge_hold_call(b as _, p1 as _, one)),
            ),
            (
                "ws_call_hold, plain",
                None,
                Box::new(move || ws_call_hold(pc as _, far)),
            ),
            (
                "ws_call_resume, plain",
                None,
                Box::new(move || ws_call_resume(pc as _, far)),
            ),
            (
                "ws_call_send_dtmf",
                ok,
                Box::new(move || ws_call_send_dtmf(p1 as _, one, digits().as_ptr())),
            ),
            (
                "ws_call_send_dtmf, plain",
                ok,
                Box::new(move || ws_call_send_dtmf(pc as _, far, digits().as_ptr())),
            ),
            (
                "ws_call_answer",
                ok,
                Box::new(move || ws_call_answer(p3 as _, rings, false)),
            ),
            (
                "ws_call_decline",
                ok,
                Box::new(move || ws_call_decline(p4 as _, declined)),
            ),
            (
                "ws_phone_dial",
                ok,
                Box::new(move || {
                    let mut call = 0;
                    ws_phone_dial(p5 as _, c"7777".as_ptr(), false, &mut call)
                }),
            ),
            (
                "ws_phone_set_muted",
                ok,
                Box::new(move || ws_phone_set_muted(p1 as _, false)),
            ),
            (
                "ws_phone_set_muted, plain",
                ok,
                Box::new(move || ws_phone_set_muted(pc as _, false)),
            ),
            (
                "ws_phone_set_camera_enabled",
                ok,
                Box::new(move || ws_phone_set_camera_enabled(p1 as _, true)),
            ),
            (
                "ws_phone_set_camera_enabled, plain",
                ok,
                Box::new(move || ws_phone_set_camera_enabled(pc as _, true)),
            ),
            (
                "ws_phone_set_inputs",
                ok,
                Box::new(move || ws_phone_set_inputs(p1 as _, 0, 0)),
            ),
            (
                "ws_phone_set_inputs, plain",
                ok,
                Box::new(move || ws_phone_set_inputs(pc as _, 1, 1)),
            ),
            (
                "ws_phone_push_audio",
                Some(WS_ERR_WRONG_STATE),
                Box::new(move || ws_phone_push_audio(p1 as _, [0i16; 160].as_ptr(), 160, 8000, 1)),
            ),
            (
                "ws_phone_push_audio, plain",
                ok,
                Box::new(move || ws_phone_push_audio(pc as _, [0i16; 160].as_ptr(), 160, 8000, 1)),
            ),
            (
                "ws_phone_push_video",
                ok,
                Box::new(move || {
                    let pixels = vec![0u8; 4 * 640 * 480];
                    let picture = WsPicture {
                        struct_size: size_of::<WsPicture>() as u32,
                        format: WS_PIXEL_BGRA,
                        width: 640,
                        height: 480,
                        rotation: 0,
                        reserved: 0,
                        planes: [pixels.as_ptr(), ptr::null(), ptr::null()],
                        strides: [4 * 640, 0, 0],
                    };
                    ws_phone_push_video(p1 as _, &picture)
                }),
            ),
            (
                "ws_bridge_push_audio",
                ok,
                Box::new(move || ws_bridge_push_audio(b as _, [0i16; 160].as_ptr(), 160, 8000, 1)),
            ),
            (
                "ws_bridge_stop, refused",
                Some(WS_ERR_WRONG_STATE),
                Box::new(move || ws_bridge_stop(b as _)),
            ),
            (
                "ws_call_hang_up",
                ok,
                Box::new(move || ws_call_hang_up(p1 as _, one)),
            ),
            (
                "ws_call_hang_up of X2",
                ok,
                Box::new(move || ws_call_hang_up(p2 as _, two)),
            ),
        ]
    };
    let mut wrong = Vec::new();
    let mut threads = Vec::new();
    for (what, expected, command) in commands {
        let (tx, rx) = std::sync::mpsc::channel();
        threads.push(thread::spawn(move || {
            let _ = tx.send(command());
        }));
        match rx.recv_timeout(Duration::from_secs(2)) {
            Err(_) => wrong.push(format!("{what} waits")),
            Ok(status) if expected.is_some_and(|e| e != status) => {
                wrong.push(format!("{what} answers {status}"));
            }
            Ok(_) => {}
        }
    }
    let still_blocked = ctx.gate.load(Ordering::SeqCst) == gate;
    drop(_gate);
    for thread in threads {
        thread.join().unwrap();
    }
    assert!(still_blocked);
    assert!(wrong.is_empty(), "while {name} is blocked: {wrong:#?}");
}

#[test]
fn no_command_waits_for_a_blocked_on_mode() {
    every_command_returns_while_blocked("on_mode", GATE_MODE, "bridge");
}

#[test]
fn no_command_waits_for_a_blocked_on_audio_of_the_bridge() {
    every_command_returns_while_blocked("the bridge's on_audio", GATE_AUDIO, "bridge");
}

#[test]
fn no_command_waits_for_a_blocked_on_event() {
    every_command_returns_while_blocked("on_event of X1", GATE_EVENT, "x1");
}

#[test]
fn no_command_waits_for_a_blocked_on_audio_of_a_phone() {
    every_command_returns_while_blocked("on_audio of C", GATE_AUDIO, "c");
}

#[test]
fn no_command_waits_for_a_blocked_on_video() {
    every_command_returns_while_blocked("on_video of X1", GATE_VIDEO, "x1");
}

/// Between one phone and the proxy: it answers the phone's re-INVITEs itself with `refuse` while
/// that is not 0, and hands everything else on both ways.
struct Relay {
    port: u16,
    refuse: Arc<AtomicI32>,
    /// The CSeqs of the re-INVITEs it has refused.
    refused: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    /// The two sockets, which the threads wait on without a limit: a datagram wakes them to stop.
    wake: [std::net::SocketAddr; 2],
    threads: Vec<thread::JoinHandle<()>>,
}

impl Relay {
    fn start(proxy: &TestProxy) -> Relay {
        use std::net::{SocketAddr, UdpSocket};
        let to = proxy.addr();
        let bind = || {
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            Arc::new(socket)
        };
        let (near, far) = (bind(), bind());
        let port = near.local_addr().unwrap().port();
        let wake = [near.local_addr().unwrap(), far.local_addr().unwrap()];
        let (refuse, stop): (Arc<AtomicI32>, Arc<AtomicBool>) = Default::default();
        let refused: Arc<Mutex<Vec<String>>> = Arc::default();
        let client: Arc<Mutex<Option<SocketAddr>>> = Arc::default();
        let from_phone = {
            let (near, far, client) = (near.clone(), far.clone(), client.clone());
            let (refuse, stop) = (refuse.clone(), stop.clone());
            let refused = refused.clone();
            thread::spawn(move || {
                let mut buf = vec![0u8; 65535];
                while !stop.load(Ordering::SeqCst) {
                    let Ok((n, from)) = near.recv_from(&mut buf) else {
                        continue;
                    };
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    *client.locked() = Some(from);
                    let text = String::from_utf8_lossy(&buf[..n]);
                    let named = |name: &str| {
                        let line = text
                            .lines()
                            .find(|l| l.split(':').next().unwrap().eq_ignore_ascii_case(name));
                        line.unwrap_or_default().to_string()
                    };
                    let code = refuse.load(Ordering::SeqCst);
                    let again = text.starts_with("INVITE ") && named("To").contains("tag=");
                    if code != 0 && again {
                        let mut refused = refused.locked();
                        if !refused.contains(&named("CSeq")) {
                            refused.push(named("CSeq"));
                        }
                        drop(refused);
                        let mut no = format!("SIP/2.0 {code} Refused by the test\r\n");
                        for name in ["Via", "From", "To", "Call-ID", "CSeq"] {
                            no += &format!("{}\r\n", named(name));
                        }
                        no += "Content-Length: 0\r\n\r\n";
                        let _ = near.send_to(no.as_bytes(), from);
                    } else {
                        let _ = far.send_to(&buf[..n], to);
                    }
                }
            })
        };
        let to_phone = {
            let stop = stop.clone();
            thread::spawn(move || {
                let mut buf = vec![0u8; 65535];
                while !stop.load(Ordering::SeqCst) {
                    if let Ok((n, _)) = far.recv_from(&mut buf)
                        && !stop.load(Ordering::SeqCst)
                        && let Some(client) = *client.locked()
                    {
                        let _ = near.send_to(&buf[..n], client);
                    }
                }
            })
        };
        Relay {
            port,
            refuse,
            refused,
            stop,
            wake,
            threads: vec![from_phone, to_phone],
        }
    }

    /// How many re-INVITEs it has refused, once there have been no more for 400 ms.
    fn refused(&self) -> usize {
        let count = || self.refused.locked().len();
        let deadline = Instant::now() + WAIT;
        loop {
            let before = count();
            thread::sleep(Duration::from_millis(400));
            if count() == before || Instant::now() > deadline {
                return count();
            }
        }
    }

    fn refuse(&self, code: i32) {
        self.refuse.store(code, Ordering::SeqCst);
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let waker = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        for addr in self.wake {
            let _ = waker.send_to(&[0], addr);
        }
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl Ctx {
    fn pictures_since(&self, from: Instant) -> usize {
        let pictures = self.pictures.locked();
        pictures.iter().filter(|at| **at >= from).count()
    }

    fn sees_pictures(&self) -> bool {
        self.pictures_since(Instant::now() - Duration::from_secs(1)) > 5
    }

    fn failures(&self, call: u64) -> usize {
        let failed = |c: &i32| *c == WS_CHANGE_HOLD_FAILED;
        self.hold_changes(call).iter().filter(|c| failed(c)).count()
    }
}

/// C has a video call with X, behind a relay; X sends the synthetic pictures and, on a bridge,
/// its microphone (1000 Hz). C hears and sees X. The fields are dropped in this order: the phones
/// before the bridge and what carries their signalling.
struct Video {
    x: Phone,
    c: Phone,
    bridge: Bridge,
    relay: Relay,
    _proxy: TestProxy,
    call: u64,
}

impl Video {
    fn start(bridged: bool) -> Video {
        let proxy = TestProxy::start(0).unwrap();
        let relay = Relay::start(&proxy);
        let bridge = Bridge::start(1000);
        let c = Phone::plain("2001", proxy.addr().port(), 600);
        let on = if bridged { bridge.ptr } else { ptr::null_mut() };
        let x = Phone::start("1001", relay.port, on, 1000);
        assert_eq!(unsafe { ws_phone_set_inputs(x.ptr, 1, 1) }, WS_OK);
        let mut id = 0;
        assert_eq!(
            unsafe { ws_phone_dial(c.ptr, c"1001".as_ptr(), true, &mut id) },
            WS_OK
        );
        wait_until("a video call", WAIT, || x.ctx.last_call() != 0);
        let call = x.ctx.last_call();
        assert_eq!(unsafe { ws_call_answer(x.ptr, call, true) }, WS_OK);
        let video = Video {
            _proxy: proxy,
            relay,
            bridge,
            c,
            x,
            call,
        };
        video.wait_open("at first");
        video
    }

    fn wait_open(&self, when: &str) {
        wait_until(&format!("C hears and sees X {when}"), WAIT, || {
            self.c.ctx.present(1000) && self.c.ctx.sees_pictures()
        });
    }

    /// Nothing of the microphone or the camera arrived from 500 ms after that moment until now.
    fn assert_closed_since(&self, accepted: Instant, when: &str) {
        let from = accepted + IN_FLIGHT;
        assert_eq!(self.c.ctx.pictures_since(from), 0, "pictures {when}");
        let power = self.c.ctx.power_since(1000, from);
        assert!(power < TONE_ABSENT, "the microphone {when}: {power:.0}");
    }

    fn modes(&self) -> Vec<i32> {
        self.x.modes(&self.bridge)
    }
}

fn a_refused_hold_closes_the_microphone_and_the_camera(code: i32) {
    let video = Video::start(true);
    let (x, call) = (&video.x, video.call);
    video.relay.refuse(code);
    assert_eq!(x.hold(call), WS_OK);
    let accepted = Instant::now();
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(unsafe { ws_phone_set_muted(x.ptr, true) }, WS_OK);
    assert_eq!(unsafe { ws_phone_set_muted(x.ptr, false) }, WS_OK);
    assert_eq!(unsafe { ws_phone_set_camera_enabled(x.ptr, false) }, WS_OK);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(unsafe { ws_phone_set_camera_enabled(x.ptr, true) }, WS_OK);
    thread::sleep(Duration::from_millis(1000));
    assert!(!x.ctx.held(call), "{code}: the far end took the hold");
    let heard = video.c.ctx.heard.locked().len();
    assert!(heard > 0, "{code}: no audio at all");
    video.assert_closed_since(accepted, &format!("after a hold refused with {code}"));
    assert_eq!(video.modes(), [WS_LEG_PRIVATE, WS_LEG_HELD]);

    video.relay.refuse(0);
    assert_eq!(x.resume(call), WS_OK);
    video.wait_open("after the resume");
}

#[test]
fn a_hold_refused_with_488_closes_the_microphone_and_the_camera_until_the_resume() {
    a_refused_hold_closes_the_microphone_and_the_camera(488);
}

#[test]
fn a_hold_refused_with_491_closes_the_microphone_and_the_camera_until_the_resume() {
    a_refused_hold_closes_the_microphone_and_the_camera(491);
}

#[test]
fn a_hold_refused_with_500_closes_the_microphone_and_the_camera_until_the_resume() {
    a_refused_hold_closes_the_microphone_and_the_camera(500);
}

#[test]
fn a_hold_refused_to_a_plain_phone_leaves_its_call_as_it_was() {
    let video = Video::start(false);
    let (x, call) = (&video.x, video.call);
    video.relay.refuse(488);
    assert_eq!(x.hold(call), WS_OK);
    wait_until("the refusal", WAIT, || x.ctx.failures(call) == 1);
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(x.ctx.hold_changes(call), [WS_CHANGE_HOLD_FAILED]);
    wait_until("C still sees and hears X", WAIT, || {
        video.c.ctx.sees_pictures() && video.c.ctx.present(1000)
    });
    video.relay.refuse(0);
    assert_eq!(x.hold(call), WS_OK);
    wait_until("the hold", WAIT, || x.ctx.held(call));
}

#[test]
fn the_camera_switch_and_the_mute_survive_a_hold_and_a_resume() {
    for code in [0, 488] {
        let video = Video::start(true);
        let (x, call) = (&video.x, video.call);
        assert_eq!(unsafe { ws_phone_set_muted(x.ptr, true) }, WS_OK);
        assert_eq!(unsafe { ws_phone_set_camera_enabled(x.ptr, false) }, WS_OK);
        let off = Instant::now();
        video.relay.refuse(code);
        assert_eq!(x.hold(call), WS_OK);
        wait_until("the answers to the hold", WAIT, || {
            x.ctx.held(call) || x.ctx.failures(call) == 3
        });
        thread::sleep(Duration::from_millis(300));
        video.relay.refuse(0);
        assert_eq!(x.resume(call), WS_OK);
        wait_until("not held", WAIT, || !x.ctx.held(call));
        thread::sleep(Duration::from_millis(1500));
        video.assert_closed_since(off, "though muted and switched off");
        assert_eq!(unsafe { ws_phone_set_muted(x.ptr, false) }, WS_OK);
        assert_eq!(unsafe { ws_phone_set_camera_enabled(x.ptr, true) }, WS_OK);
        video.wait_open("after both are on again");
    }
}

#[test]
fn a_failed_hold_and_a_failed_resume_can_be_given_again_and_open_nothing_on_the_way() {
    type Again = fn(&Video) -> WsStatus;
    let holds: [Again; 2] = [
        |v| v.x.hold(v.call),
        |v| unsafe { ws_bridge_hold(v.bridge.ptr, v.x.ptr) },
    ];
    let resumes: [Again; 2] = [
        |v| v.x.resume(v.call),
        |v| unsafe { ws_bridge_focus(v.bridge.ptr, v.x.ptr) },
    ];
    for (hold, resume) in holds.into_iter().zip(resumes) {
        let video = Video::start(true);
        let (x, call) = (&video.x, video.call);
        video.relay.refuse(488);
        assert_eq!(x.hold(call), WS_OK);
        let accepted = Instant::now();
        wait_until("three refusals", WAIT, || x.ctx.failures(call) == 3);
        thread::sleep(Duration::from_millis(300));
        // Each attempt that failed is told, and told once.
        assert_eq!(x.ctx.hold_changes(call), [WS_CHANGE_HOLD_FAILED; 3]);
        // Still refused: accepted, tried again, and the mode stays.
        assert_eq!(hold(&video), WS_OK, "the hold again");
        wait_until("three more refusals", WAIT, || x.ctx.failures(call) == 6);
        thread::sleep(Duration::from_millis(300));
        assert_eq!(x.ctx.hold_changes(call), [WS_CHANGE_HOLD_FAILED; 6]);
        video.relay.refuse(0);
        assert_eq!(hold(&video), WS_OK, "the hold once more");
        wait_until("held on SIP", WAIT, || x.ctx.held(call));
        assert_eq!(x.hold(call), WS_ERR_WRONG_STATE);
        thread::sleep(Duration::from_millis(700));
        video.assert_closed_since(accepted, "while the hold was tried again");
        assert_eq!(video.modes(), [WS_LEG_PRIVATE, WS_LEG_HELD]);

        video.relay.refuse(488);
        let failed = x.ctx.failures(call);
        assert_eq!(x.resume(call), WS_OK);
        wait_until("three refused resumes", WAIT, || {
            x.ctx.failures(call) == failed + 3
        });
        thread::sleep(Duration::from_millis(300));
        video.relay.refuse(0);
        assert_eq!(resume(&video), WS_OK, "the resume again");
        wait_until("resumed on SIP", WAIT, || !x.ctx.held(call));
        video.wait_open("after the second resume");
        assert_eq!(x.resume(call), WS_ERR_WRONG_STATE);
        assert_eq!(video.modes(), [WS_LEG_PRIVATE, WS_LEG_HELD, WS_LEG_PRIVATE]);
    }
}

/// X1 and X2, with C and D, as in [`Scene`], but X1 is behind a relay that can refuse its holds.
/// The fields are dropped in this order.
struct Refusing {
    x1: Phone,
    x2: Phone,
    c: Phone,
    d: Phone,
    bridge: Bridge,
    relay: Relay,
    _proxy: TestProxy,
    one: u64,
    two: u64,
}

impl Refusing {
    fn start() -> Refusing {
        let proxy = TestProxy::start(0).unwrap();
        let port = proxy.addr().port();
        let relay = Relay::start(&proxy);
        let bridge = Bridge::start(1000);
        let c = Phone::plain("2001", port, 600);
        let d = Phone::plain("2002", port, 800);
        let x1 = Phone::start("1001", relay.port, bridge.ptr, 0);
        let x2 = Phone::start("1002", port, bridge.ptr, 0);
        c.dial("1001");
        let one = x1.answer_after(0);
        d.dial("1002");
        let two = x2.answer_after(0);
        wait_agreement(&bridge, &[(&x1, &c), (&x2, &d)]);
        Refusing {
            x1,
            x2,
            c,
            d,
            bridge,
            relay,
            _proxy: proxy,
            one,
            two,
        }
    }

    fn merge(&self) -> WsStatus {
        let phones = [self.x1.ptr, self.x2.ptr];
        unsafe { ws_bridge_merge(self.bridge.ptr, phones.as_ptr(), 2) }
    }

    fn split(&self, phone: &Phone) -> WsStatus {
        unsafe { ws_bridge_split(self.bridge.ptr, phone.ptr) }
    }

    /// Wait for the three refusals of a command and check that nothing more is told.
    fn wait_refused(&self, before: usize) {
        let failures = || self.x1.ctx.failures(self.one);
        wait_until("three refusals", WAIT, || failures() == before + 3);
        thread::sleep(Duration::from_millis(300));
        assert_eq!(failures(), before + 3);
    }

    fn agree(&self) {
        wait_agreement(&self.bridge, &[(&self.x1, &self.c), (&self.x2, &self.d)]);
    }
}

#[test]
fn a_hold_refused_after_a_split_is_tried_again_by_a_focus_or_a_hold_and_not_by_the_split() {
    type Again = fn(&Refusing) -> WsStatus;
    let again: [Again; 3] = [
        |s| unsafe { ws_bridge_focus(s.bridge.ptr, s.x2.ptr) },
        |s| s.x1.hold(s.one),
        |s| unsafe { ws_bridge_hold(s.bridge.ptr, s.x1.ptr) },
    ];
    for again in again {
        let scene = Refusing::start();
        let (x1, x2, c) = (&scene.x1, &scene.x2, &scene.c);
        assert_eq!(scene.merge(), WS_OK);
        scene.agree();
        wait_until("C hears the microphone", WAIT, || c.ctx.present(1000));
        let before = x1.ctx.failures(scene.one);
        scene.relay.refuse(488);
        assert_eq!(scene.split(x2), WS_OK);
        let accepted = Instant::now();
        scene.wait_refused(before);
        scene.relay.refuse(0);
        assert_eq!(scene.split(x2), WS_ERR_NOT_MERGED);
        thread::sleep(Duration::from_millis(300));
        assert!(!x1.ctx.held(scene.one), "the refused split tried again");
        let modes = scene.bridge.ctx.modes.locked().clone();

        assert_eq!(again(&scene), WS_OK);
        scene.agree();
        assert!(x1.ctx.held(scene.one));
        thread::sleep(Duration::from_millis(600));
        let power = c.ctx.power_since(1000, accepted + IN_FLIGHT);
        assert!(power < TONE_ABSENT, "C hears the microphone: {power:.0}");
        assert_eq!(*scene.bridge.ctx.modes.locked(), modes);
        assert_eq!(x2.hold(scene.two), WS_OK, "X2 is private");
    }
}

#[test]
fn a_resume_refused_after_a_merge_is_tried_again_by_the_same_merge() {
    let scene = Refusing::start();
    let (x1, c) = (&scene.x1, &scene.c);
    assert!(x1.ctx.held(scene.one), "held by the second call");
    let before = x1.ctx.failures(scene.one);
    scene.relay.refuse(488);
    assert_eq!(scene.merge(), WS_OK);
    scene.wait_refused(before);
    wait_until("merged", WAIT, || {
        x1.modes(&scene.bridge).last() == Some(&WS_LEG_MERGED)
    });
    assert_eq!(scene.merge(), WS_OK, "still refused");
    scene.wait_refused(before + 3);
    assert!(x1.ctx.held(scene.one));
    let modes = scene.bridge.ctx.modes.locked().clone();

    scene.relay.refuse(0);
    assert_eq!(scene.merge(), WS_OK);
    scene.agree();
    assert!(!x1.ctx.held(scene.one));
    wait_until("C hears D and the microphone", WAIT, || {
        c.ctx.present(800) && c.ctx.present(1000)
    });
    assert_eq!(*scene.bridge.ctx.modes.locked(), modes);
}

#[test]
fn no_mode_of_a_call_but_its_idle_comes_once_the_calls_end_has_been_told() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let bridge = Bridge::start(1000);
    let far = Phone::plain("2001", port, 600);
    let x = Phone::start("1001", port, bridge.ptr, 0);
    let story: Arc<Mutex<Vec<Told>>> = Arc::default();
    *x.ctx.story.locked() = Some(story.clone());
    *bridge.ctx.story.locked() = Some(story.clone());
    let mut far_call = 0;
    for round in 0..10 {
        story.locked().clear();
        // Nothing is told of two calls, the first of them held; then it all is, with an on_mode
        // that is slower than on_event.
        x.ctx.block_event.store(true, Ordering::SeqCst);
        bridge.ctx.mode_delay.store(20, Ordering::SeqCst);
        let mut calls = [0u64; 2];
        for (n, call) in calls.iter_mut().enumerate() {
            wait_until("the dial", WAIT, || {
                let mut id = 0;
                let status = unsafe { ws_phone_dial(x.ptr, c"2001".as_ptr(), false, &mut id) };
                status == WS_OK
            });
            far_call = far.answer_after(far_call);
            // The ids of a phone grow by one with each call.
            *call = 2 * round + n as u64 + 1;
            let id = *call;
            wait_until("the answer here", WAIT, || {
                let mut stats: WsStats = unsafe { std::mem::zeroed() };
                stats.struct_size = size_of::<WsStats>() as u32;
                unsafe { ws_call_stats(x.ptr, id, &mut stats) == WS_OK }
            });
            thread::sleep(Duration::from_millis(50));
            if n == 0 {
                assert_eq!(x.hold(id), WS_OK);
                thread::sleep(Duration::from_millis(50));
                assert_eq!(unsafe { ws_call_hang_up(x.ptr, id) }, WS_OK);
            }
        }
        x.ctx.block_event.store(false, Ordering::SeqCst);
        let mode = |mode| Told::Mode(x.ptr as usize, mode);
        wait_until("the second call's mode", WAIT, || {
            let story = story.locked();
            let answered = Told::Event(WS_CHANGE_ANSWERED, calls[1]);
            let at = story.iter().position(|t| *t == answered);
            at.is_some_and(|at| story[at..].contains(&mode(WS_LEG_PRIVATE)))
        });
        thread::sleep(Duration::from_millis(100));
        let told = story.locked().clone();
        let ended = Told::Event(WS_CHANGE_ENDED, calls[0]);
        let ended = told.iter().position(|t| *t == ended).unwrap();
        let after: Vec<i32> = told[ended..]
            .iter()
            .filter_map(|t| match t {
                Told::Mode(_, mode) => Some(*mode),
                Told::Event(..) => None,
            })
            .collect();
        assert_eq!(
            after,
            [WS_LEG_IDLE, WS_LEG_PRIVATE],
            "round {round}: {told:?}"
        );
        assert_eq!(unsafe { ws_call_hang_up(x.ptr, calls[1]) }, WS_OK);
        wait_until("the second end and its idle", WAIT, || {
            let idle = x.modes(&bridge).last() == Some(&WS_LEG_IDLE);
            idle && x.ctx.call_has(calls[1], WS_CHANGE_ENDED)
                && far.ctx.call_has(far_call, WS_CHANGE_ENDED)
        });
    }
}

/// X1's first call has ended and its second is up, and the ENDED of the first is held back in
/// on_event. X1's far end is C, with video; X2 has a call from D (800 Hz). The fields are dropped
/// in this order.
struct Stale {
    x1: Phone,
    x2: Phone,
    c: Phone,
    d: Phone,
    bridge: Bridge,
    _proxy: TestProxy,
    /// X1's call that has ended, and the one that is up; and that one at C.
    old: u64,
    now: u64,
    far: u64,
    /// X2's call.
    two: u64,
}

/// How C has X1: hears the microphone, hears D, sees pictures, is held.
type AtC = (bool, bool, bool, bool);
const PRIVATE: AtC = (true, false, true, false);
const HELD: AtC = (false, false, false, true);
const MERGED: AtC = (true, true, true, false);

impl Phone {
    fn call_up(&self, call: u64) -> bool {
        let mut stats: WsStats = unsafe { std::mem::zeroed() };
        stats.struct_size = size_of::<WsStats>() as u32;
        unsafe { ws_call_stats(self.ptr, call, &mut stats) == WS_OK }
    }

    /// Dial as soon as the phone takes it.
    fn redial(&self, target: &std::ffi::CStr, video: bool) -> u64 {
        let deadline = Instant::now() + WAIT;
        let mut call = 0;
        while unsafe { ws_phone_dial(self.ptr, target.as_ptr(), video, &mut call) } != WS_OK {
            assert!(Instant::now() < deadline, "the dial was never taken");
            thread::sleep(Duration::from_millis(1));
        }
        call
    }

    /// X dials C with video and C answers: X's call and C's.
    fn video_call(&self, c: &Phone) -> (u64, u64) {
        let last = c.ctx.last_call();
        let call = self.redial(c"2001", true);
        wait_until("a video call", WAIT, || c.ctx.last_call() > last);
        let far = c.ctx.last_call();
        assert_eq!(unsafe { ws_call_answer(c.ptr, far, true) }, WS_OK);
        wait_until("it is up", WAIT, || self.call_up(call));
        (call, far)
    }
}

impl Stale {
    fn start() -> Stale {
        let proxy = TestProxy::start(0).unwrap();
        let port = proxy.addr().port();
        let bridge = Bridge::start(1000);
        let c = Phone::plain("2001", port, 600);
        let d = Phone::plain("2002", port, 800);
        let x1 = Phone::start("1001", port, bridge.ptr, 0);
        let x2 = Phone::start("1002", port, bridge.ptr, 0);
        assert_eq!(unsafe { ws_phone_set_inputs(x1.ptr, 0, 1) }, WS_OK);
        d.dial("1002");
        let two = x2.answer_after(0);
        let (old, first) = x1.video_call(&c);
        wait_until("its answer is told", WAIT, || {
            x1.ctx.call_has(old, WS_CHANGE_ANSWERED) && x1.modes(&bridge) == [WS_LEG_PRIVATE]
        });
        x1.ctx.block_event.store(true, Ordering::SeqCst);
        assert_eq!(unsafe { ws_call_hang_up(x1.ptr, old) }, WS_OK);
        wait_until("the end is held back", WAIT, || {
            x1.ctx.event_blocked.load(Ordering::SeqCst)
                && c.ctx.call_has(first, WS_CHANGE_ENDED)
                && x1.ctx.call_has(old, WS_CHANGE_ENDED)
        });
        let (now, far) = x1.video_call(&c);
        assert_ne!(now, old);
        let stale = Stale {
            x1,
            x2,
            c,
            d,
            bridge,
            _proxy: proxy,
            old,
            now,
            far,
            two,
        };
        stale.wait_at_c(PRIVATE, "at first");
        stale
    }

    fn at_c(&self) -> AtC {
        let seen = Instant::now() - Duration::from_millis(500);
        (
            self.c.ctx.present(1000),
            self.c.ctx.present(800),
            self.c.ctx.pictures_since(seen) > 0,
            self.c.ctx.remote_held(self.far),
        )
    }

    /// True once C has X1 as `state` for `steady` without a break, within WAIT. A reading that is
    /// off for a moment (a window of audio or pictures that load thins out) starts the count again;
    /// a state that never holds for `steady` is false.
    fn holds_at_c(&self, state: AtC, steady: Duration) -> bool {
        let deadline = Instant::now() + WAIT;
        let mut since = None;
        while Instant::now() < deadline {
            if self.at_c() == state {
                let from = *since.get_or_insert_with(Instant::now);
                if from.elapsed() >= steady {
                    return true;
                }
            } else {
                since = None;
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    }

    /// C has X1 as `state`, and whatever was on its way has arrived: it stays so for 700 ms.
    fn wait_at_c(&self, state: AtC, when: &str) {
        assert!(
            self.holds_at_c(state, Duration::from_millis(700)),
            "C has X1 as {state:?} {when}; it has {:?}",
            self.at_c()
        );
    }

    /// What can be told of the calls meanwhile: everyone's events, and X2's modes. X1's are held
    /// back.
    fn told(&self) -> (Vec<usize>, Vec<i32>) {
        let phones = [&self.x1, &self.x2, &self.c, &self.d];
        let events = |p: &&Phone| p.ctx.events.locked().len();
        (
            phones.iter().map(events).collect(),
            self.x2.modes(&self.bridge),
        )
    }

    fn focus_x2(&self) {
        assert_eq!(
            unsafe { ws_bridge_focus(self.bridge.ptr, self.x2.ptr) },
            WS_OK
        );
    }

    fn merge(&self) -> WsStatus {
        let phones = [self.x1.ptr, self.x2.ptr];
        unsafe { ws_bridge_merge(self.bridge.ptr, phones.as_ptr(), 2) }
    }

    fn merge_calls(&self, pairs: &[(&Phone, u64)]) -> WsStatus {
        merge_calls(&self.bridge, pairs)
    }
}

fn merge_calls(bridge: &Bridge, pairs: &[(&Phone, u64)]) -> WsStatus {
    let phones: Vec<*mut WsPhone> = pairs.iter().map(|(p, _)| p.ptr).collect();
    let calls: Vec<u64> = pairs.iter().map(|(_, c)| *c).collect();
    unsafe { ws_bridge_merge_calls(bridge.ptr, phones.as_ptr(), calls.as_ptr(), pairs.len()) }
}

#[test]
fn a_command_that_names_an_ended_call_changes_nothing_of_the_next_where_the_old_one_acts_on_it() {
    struct Case {
        name: &'static str,
        /// Brings X1's second call to `before`; the command then brings it to `after`.
        prepare: fn(&Stale),
        before: AtC,
        after: AtC,
        unnamed: fn(&Stale) -> WsStatus,
        named: fn(&Stale, u64) -> WsStatus,
    }
    let cases = [
        Case {
            name: "hold",
            prepare: |s| {
                assert_eq!(unsafe { ws_bridge_focus(s.bridge.ptr, s.x1.ptr) }, WS_OK);
            },
            before: PRIVATE,
            after: HELD,
            unnamed: |s| unsafe { ws_bridge_hold(s.bridge.ptr, s.x1.ptr) },
            named: |s, call| unsafe { ws_bridge_hold_call(s.bridge.ptr, s.x1.ptr, call) },
        },
        Case {
            name: "focus",
            prepare: Stale::focus_x2,
            before: HELD,
            after: PRIVATE,
            unnamed: |s| unsafe { ws_bridge_focus(s.bridge.ptr, s.x1.ptr) },
            named: |s, call| unsafe { ws_bridge_focus_call(s.bridge.ptr, s.x1.ptr, call) },
        },
        Case {
            name: "merge",
            prepare: Stale::focus_x2,
            before: HELD,
            after: MERGED,
            unnamed: Stale::merge,
            named: |s, call| s.merge_calls(&[(&s.x2, s.two), (&s.x1, call)]),
        },
        Case {
            name: "split",
            prepare: |s| assert_eq!(s.merge(), WS_OK),
            before: MERGED,
            after: PRIVATE,
            unnamed: |s| unsafe { ws_bridge_split(s.bridge.ptr, s.x1.ptr) },
            named: |s, call| unsafe { ws_bridge_split_call(s.bridge.ptr, s.x1.ptr, call) },
        },
    ];
    let mut wrong = Vec::new();
    for case in cases {
        let (s, name) = (Stale::start(), case.name);
        (case.prepare)(&s);
        s.wait_at_c(case.before, &format!("before the {name}"));
        let before = s.told();
        // The call that has ended, one that never was, and no call.
        for call in [s.old, s.now + 50, 0] {
            let status = (case.named)(&s, call);
            // Nothing changed at C for a whole second (a change that comes is not undone by it).
            let unchanged = s.holds_at_c(case.before, Duration::from_millis(1000));
            let (state, told) = (s.at_c(), s.told());
            if status != WS_ERR_NO_SUCH_CALL || !unchanged || told != before {
                wrong.push(format!(
                    "{name} of call {call}: {status}, C has {state:?}, told {before:?} {told:?}"
                ));
                break;
            }
        }
        // Its own id does what the old function does.
        (case.prepare)(&s);
        s.wait_at_c(case.before, &format!("before the named {name}"));
        assert_eq!((case.named)(&s, s.now), WS_OK, "{name}");
        s.wait_at_c(case.after, &format!("after the named {name}"));
        // The old function acts on the call of the moment, whichever its caller means.
        (case.prepare)(&s);
        s.wait_at_c(case.before, &format!("before the old {name}"));
        assert_eq!((case.unnamed)(&s), WS_OK, "{name}");
        s.wait_at_c(case.after, &format!("after the old {name}"));
        assert!(s.x1.ctx.block_event.load(Ordering::SeqCst));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_commands_that_name_a_call_answer_by_the_call_and_check_every_pair_first() {
    let s = Stale::start();
    let port = s._proxy.addr().port();
    let b = s.bridge.ptr;
    let (x1, x2) = (&s.x1, &s.x2);
    let other = Bridge::start(0);
    let idle = Phone::start("1003", port, b, 0);
    let ringing = Phone::start("1004", port, b, 0);
    let caller = Phone::plain("2004", port, 1200);
    caller.dial("1004");
    wait_until("a call that rings", WAIT, || ringing.ctx.last_call() != 0);
    let rings = ringing.ctx.last_call();
    let focus = |p: &Phone, c| unsafe { ws_bridge_focus_call(b, p.ptr, c) };
    let split = |p: &Phone, c| unsafe { ws_bridge_split_call(b, p.ptr, c) };
    let hold = |p: &Phone, c| unsafe { ws_bridge_hold_call(b, p.ptr, c) };
    let null = ptr::null_mut();
    let (two, now, old) = (s.two, s.now, s.old);
    let check = |rows: &[(&str, WsStatus, WsStatus)]| {
        let bad = |r: &&(&str, WsStatus, WsStatus)| r.1 != r.2;
        let wrong: Vec<_> = rows.iter().filter(bad).collect();
        assert!(wrong.is_empty(), "(what, got, want): {wrong:#?}");
    };
    let before = s.told();
    check(&[
        ("focus, rings", focus(&ringing, rings), WS_ERR_WRONG_STATE),
        ("split, rings", split(&ringing, rings), WS_ERR_WRONG_STATE),
        ("hold, rings", hold(&ringing, rings), WS_ERR_WRONG_STATE),
        (
            "merge, rings",
            s.merge_calls(&[(x1, now), (&ringing, rings)]),
            WS_ERR_WRONG_STATE,
        ),
        ("focus, no call", focus(&idle, 1), WS_ERR_NO_SUCH_CALL),
        ("split, no call", split(&idle, 1), WS_ERR_NO_SUCH_CALL),
        ("hold, no call", hold(&idle, 1), WS_ERR_NO_SUCH_CALL),
        (
            "merge, one stale among good ones",
            s.merge_calls(&[(x2, two), (x1, old)]),
            WS_ERR_NO_SUCH_CALL,
        ),
        (
            "merge, the stale one first",
            s.merge_calls(&[(x1, old), (x2, two)]),
            WS_ERR_NO_SUCH_CALL,
        ),
        (
            "merge, one that rings before a stale one",
            s.merge_calls(&[(&ringing, rings), (x2, two), (x1, old)]),
            WS_ERR_NO_SUCH_CALL,
        ),
        (
            "merge, one phone with two ids",
            s.merge_calls(&[(x2, two), (x1, now), (x1, old)]),
            WS_ERR_NO_SUCH_CALL,
        ),
        (
            "merge, the same pair twice",
            s.merge_calls(&[(x1, now), (x1, now)]),
            WS_ERR_NOT_MERGED,
        ),
        (
            "merge, one pair",
            s.merge_calls(&[(x1, now)]),
            WS_ERR_NOT_MERGED,
        ),
        (
            "merge, none",
            unsafe { ws_bridge_merge_calls(b, ptr::null(), ptr::null(), 0) },
            WS_ERR_NOT_MERGED,
        ),
        (
            "merge, NULL ids",
            unsafe { ws_bridge_merge_calls(b, [x1.ptr].as_ptr(), ptr::null(), 1) },
            WS_ERR_INVALID_ARGUMENT,
        ),
        (
            "merge, NULL phones",
            unsafe { ws_bridge_merge_calls(b, ptr::null(), [now].as_ptr(), 1) },
            WS_ERR_INVALID_ARGUMENT,
        ),
        (
            "a NULL phone before a stale call",
            unsafe { ws_bridge_merge_calls(b, [x1.ptr, null].as_ptr(), [old, 1].as_ptr(), 2) },
            WS_ERR_INVALID_ARGUMENT,
        ),
        ("a plain phone", focus(&s.c, s.far), WS_ERR_INVALID_ARGUMENT),
        (
            "a NULL bridge",
            unsafe { ws_bridge_hold_call(null.cast(), x1.ptr, now) },
            WS_ERR_INVALID_ARGUMENT,
        ),
        (
            "another bridge",
            unsafe { ws_bridge_split_call(other.ptr, x1.ptr, now) },
            WS_ERR_INVALID_ARGUMENT,
        ),
        ("split, private", split(x1, now), WS_ERR_NOT_MERGED),
        ("hold, held", hold(x2, two), WS_OK),
    ]);
    s.wait_at_c(PRIVATE, "after the refused commands");
    assert_eq!(s.told(), before, "something changed");

    check(&[
        (
            "merge, a pair twice and another",
            s.merge_calls(&[(x1, now), (x2, two), (x1, now)]),
            WS_OK,
        ),
        ("hold, merged", hold(x1, now), WS_ERR_MERGED),
    ]);
    s.wait_at_c(MERGED, "after the merge");
}

#[test]
fn commands_for_a_call_that_race_its_end_never_act_on_the_next_one() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let bridge = Bridge::start(1000);
    let c = Phone::plain("2001", port, 600);
    let d = Phone::plain("2002", port, 800);
    let x1 = Phone::start("1001", port, bridge.ptr, 0);
    let x2 = Phone::start("1002", port, bridge.ptr, 0);
    d.dial("1002");
    let two = x2.answer_after(0);
    let (mut call, _) = x1.video_call(&c);
    let mut accepted = 0;
    for round in 0..12u64 {
        let done = AtomicBool::new(false);
        let next = AtomicU64::new(0);
        let taken = AtomicUsize::new(0);
        let (x1, x2, bridge, c) = (&x1, &x2, &bridge, &c);
        thread::scope(|scope| {
            for command in 0..4 {
                let (done, next, taken) = (&done, &next, &taken);
                scope.spawn(move || {
                    while !done.load(Ordering::SeqCst) {
                        // Read before the command: the next call was up already.
                        let up = next.load(Ordering::SeqCst) != 0;
                        let status = unsafe {
                            match command {
                                0 => ws_bridge_hold_call(bridge.ptr, x1.ptr, call),
                                1 => ws_bridge_focus_call(bridge.ptr, x1.ptr, call),
                                2 => ws_bridge_split_call(bridge.ptr, x1.ptr, call),
                                _ => merge_calls(bridge, &[(x1, call), (x2, two)]),
                            }
                        };
                        assert!(!up || status == WS_ERR_NO_SUCH_CALL, "{command}: {status}");
                        taken.fetch_add((status == WS_OK) as usize, Ordering::SeqCst);
                        thread::sleep(Duration::from_micros(200));
                    }
                });
            }
            thread::sleep(Duration::from_millis(20 + round * 3));
            assert_eq!(unsafe { ws_call_hang_up(x1.ptr, call) }, WS_OK);
            let (id, _) = x1.video_call(c);
            next.store(id, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(300));
            done.store(true, Ordering::SeqCst);
        });
        accepted += taken.load(Ordering::SeqCst);
        call = next.load(Ordering::SeqCst);
        assert_eq!(
            x1.ctx.hold_changes(call),
            Vec::<i32>::new(),
            "round {round}"
        );
        wait_until("the next call is private", WAIT, || {
            let modes = x1.modes(bridge);
            modes.ends_with(&[WS_LEG_IDLE, WS_LEG_PRIVATE])
        });
    }
    assert!(accepted > 0, "no command was accepted before an end");
}

/// X1 is behind a relay that refuses its re-INVITEs; X2 and X3 have calls too. The fields are
/// dropped in this order.
struct Three {
    x: [Phone; 3],
    _far: [Phone; 3],
    bridge: Bridge,
    relay: Relay,
    _proxy: TestProxy,
    calls: [u64; 3],
}

impl Three {
    /// With `hold` X1 is held by itself before the other calls; else they come first, and X1
    /// has the focus.
    fn start(hold: bool) -> Three {
        let proxy = TestProxy::start(0).unwrap();
        let port = proxy.addr().port();
        let relay = Relay::start(&proxy);
        let bridge = Bridge::start(1000);
        let far = [("2001", 600), ("2002", 800), ("2003", 1200)]
            .map(|(user, tone)| Phone::plain(user, port, tone));
        let x = [("1001", relay.port), ("1002", port), ("1003", port)]
            .map(|(user, port)| Phone::start(user, port, bridge.ptr, 0));
        let mut calls = [0; 3];
        let order = if hold { [0, 1, 2] } else { [1, 2, 0] };
        for n in order {
            far[n].dial(["1001", "1002", "1003"][n]);
            calls[n] = x[n].answer_after(0);
            if hold && n == 0 {
                relay.refuse(488);
                assert_eq!(x[0].hold(calls[0]), WS_OK);
            }
        }
        let three = Three {
            x,
            _far: far,
            bridge,
            relay,
            _proxy: proxy,
            calls,
        };
        let expected = if hold { 3 } else { 0 };
        assert_eq!(three.relay.refused(), expected, "at first");
        three.relay.refuse(488);
        three
    }

    fn focus(&self, n: usize) {
        let status = unsafe { ws_bridge_focus(self.bridge.ptr, self.x[n].ptr) };
        assert_eq!(status, WS_OK);
    }

    fn merge(&self, legs: [usize; 2]) {
        let phones = legs.map(|n| self.x[n].ptr);
        let status = unsafe { ws_bridge_merge(self.bridge.ptr, phones.as_ptr(), 2) };
        assert_eq!(status, WS_OK);
    }
}

#[test]
fn commands_for_other_calls_never_retry_a_refused_hold_and_its_own_retries_it_three_times() {
    let three = Three::start(true);
    let (x, calls, relay) = (&three.x, three.calls, &three.relay);
    let (b, x1) = (three.bridge.ptr, &x[0]);
    for i in 0..10 {
        three.focus(1 + i % 2);
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(relay.refused(), 3, "after the focus of X2 and X3 by turns");
    for _ in 0..5 {
        assert_eq!(x[2].hold(calls[2]), WS_OK);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(x[2].resume(calls[2]), WS_OK);
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(relay.refused(), 3, "after the holds and resumes of X3");
    for _ in 0..500 {
        assert_eq!(unsafe { ws_bridge_hold(b, x[1].ptr) }, WS_OK);
        assert_eq!(unsafe { ws_bridge_focus(b, x[2].ptr) }, WS_OK);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(relay.refused(), 3, "after commands that change nothing");
    three.merge([1, 2]);
    three.merge([1, 2]);
    assert_eq!(unsafe { ws_bridge_split(b, x[1].ptr) }, WS_OK);
    assert_eq!(relay.refused(), 3, "after a merge and a split of X2 and X3");
    assert_eq!(x1.ctx.failures(calls[0]), 3);

    assert_eq!(x1.hold(calls[0]), WS_OK);
    assert_eq!(relay.refused(), 6, "after its own hold");
    assert_eq!(unsafe { ws_bridge_hold(b, x1.ptr) }, WS_OK);
    assert_eq!(relay.refused(), 9, "after its own ws_bridge_hold");
    let named = unsafe { ws_bridge_hold_call(b, x1.ptr, calls[0]) };
    assert_eq!(named, WS_OK);
    assert_eq!(relay.refused(), 12, "after its own ws_bridge_hold_call");
    assert_eq!(x1.ctx.failures(calls[0]), 12);
}

#[test]
fn the_focus_or_merge_that_held_a_call_retries_its_refused_hold_and_no_other_does() {
    // X1 is held by the focus of X2.
    let three = Three::start(false);
    three.focus(1);
    assert_eq!(three.relay.refused(), 3, "the focus of X2");
    three.focus(1);
    assert_eq!(three.relay.refused(), 6, "the same focus again");
    three.focus(2);
    three.focus(2);
    assert_eq!(three.relay.refused(), 6, "the focus of X3, twice");
    three.focus(1);
    assert_eq!(three.relay.refused(), 6, "the focus of X2 that holds X3");
    drop(three);

    // X1 is held by the merge of X2 and X3.
    let three = Three::start(false);
    three.merge([1, 2]);
    assert_eq!(three.relay.refused(), 3, "the merge of X2 and X3");
    three.merge([2, 1]);
    assert_eq!(three.relay.refused(), 6, "the same merge again");
    three.focus(1);
    three.focus(1);
    assert_eq!(three.relay.refused(), 6, "the focus of X2, twice");
}

/// What an attempt that is not held back takes at most: less than the retry distance of 500 ms.
const NOT_DELAYED: Duration = Duration::from_millis(450);

#[test]
fn an_app_that_holds_again_at_each_hold_failed_sends_few_re_invites_and_delays_no_first_one() {
    let three = Three::start(false);
    let (x1, call, relay) = (&three.x[0], three.calls[0], &three.relay);
    let count = || relay.refused.locked().len();
    x1.ctx.hold_again.store(x1.ptr, Ordering::SeqCst);
    let began = Instant::now();
    assert_eq!(x1.hold(call), WS_OK);
    // The first attempts are not held back by the retry distance (500 ms).
    wait_until("the first attempts", NOT_DELAYED, || count() >= 3);
    // Wait for the condition, not for a time: three more, then one accepted hold.
    wait_until("three more attempts", WAIT, || count() >= 6);
    wait_until("an accepted hold", WAIT, || {
        x1.ctx.held_again.load(Ordering::SeqCst) >= 1
    });
    x1.ctx.hold_again.store(ptr::null_mut(), Ordering::SeqCst);
    let elapsed = began.elapsed();
    let (sent, accepted) = (relay.refused(), x1.ctx.held_again.load(Ordering::SeqCst));
    println!("MEASURED {sent} re-INVITEs, {accepted} holds accepted in {elapsed:?}");
    // Three at once and three more at least 500 ms after the last of them, so at most one batch
    // for each 500 ms that went by (and one more under way when the app stopped).
    let batches = elapsed.as_millis() as usize / 500 + 2;
    assert!(sent <= 3 * batches, "{sent} re-INVITEs in {elapsed:?}");
    assert!(accepted <= batches, "{accepted} accepted in {elapsed:?}");
    assert_eq!(x1.ctx.failures(call), sent);

    // A retry some time after the failure is not delayed, and neither is the first attempt of
    // a new hold just after one.
    thread::sleep(Duration::from_millis(500));
    for change in ["a retry", "a new hold"] {
        let before = count();
        // The relay counts a refusal before the phone has it. Until then that attempt is in
        // flight, and it would be the first of the three of the hold that comes next.
        wait_until("the refusals told", WAIT, || {
            x1.ctx.failures(call) == before
        });
        if change == "a new hold" {
            assert_eq!(x1.resume(call), WS_OK);
        }
        assert_eq!(x1.hold(call), WS_OK);
        wait_until(change, NOT_DELAYED, || count() >= before + 3);
    }
}

#[test]
fn the_end_of_a_call_waits_for_an_idle_of_the_call_before_that_is_running() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let bridge = Bridge::start(1000);
    let c = Phone::plain("2001", port, 600);
    let x = Phone::start("1001", port, bridge.ptr, 0);
    let (first, _) = x.video_call(&c);
    wait_until("the first private", WAIT, || {
        x.modes(&bridge) == [WS_LEG_PRIVATE]
    });
    let _gate = Gate(&bridge.ctx);
    let idle = GATE_MODE_OF + WS_LEG_IDLE;
    bridge.ctx.gate.store(idle, Ordering::SeqCst);
    assert_eq!(unsafe { ws_call_hang_up(x.ptr, first) }, WS_OK);
    wait_until("the idle of the first call runs", WAIT, || {
        bridge.ctx.inside.load(Ordering::SeqCst)
    });
    let (second, far) = x.video_call(&c);
    wait_until("the second answer is told", WAIT, || {
        x.ctx.call_has(second, WS_CHANGE_ANSWERED)
    });
    assert_eq!(unsafe { ws_call_hang_up(x.ptr, second) }, WS_OK);
    wait_until("the second call is over", WAIT, || {
        c.ctx.call_has(far, WS_CHANGE_ENDED)
    });
    thread::sleep(Duration::from_millis(700));
    let early = x.ctx.call_has(second, WS_CHANGE_ENDED);
    drop(_gate);
    assert!(
        !early,
        "the ENDED began while an idle of the phone was running"
    );
    wait_until("the second end is told", WAIT, || {
        x.ctx.call_has(second, WS_CHANGE_ENDED)
    });
}

#[test]
fn the_end_of_a_call_waits_for_a_held_of_that_call_that_is_running() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let bridge = Bridge::start(1000);
    let c = Phone::plain("2001", port, 600);
    let x = Phone::start("1001", port, bridge.ptr, 0);
    let (call, far) = x.video_call(&c);
    wait_until("the private", WAIT, || x.modes(&bridge) == [WS_LEG_PRIVATE]);
    let _gate = Gate(&bridge.ctx);
    let held = GATE_MODE_OF + WS_LEG_HELD;
    bridge.ctx.gate.store(held, Ordering::SeqCst);
    assert_eq!(x.hold(call), WS_OK);
    wait_until("its held runs", WAIT, || {
        bridge.ctx.inside.load(Ordering::SeqCst)
    });
    assert_eq!(unsafe { ws_call_hang_up(x.ptr, call) }, WS_OK);
    wait_until("the call is over", WAIT, || {
        c.ctx.call_has(far, WS_CHANGE_ENDED)
    });
    thread::sleep(Duration::from_millis(700));
    let early = x.ctx.call_has(call, WS_CHANGE_ENDED);
    drop(_gate);
    assert!(
        !early,
        "the ENDED began while a mode of its call was running"
    );
    wait_until("the end is told", WAIT, || {
        x.ctx.call_has(call, WS_CHANGE_ENDED)
    });
}

/// In each callback, while a stop waits for that callback, audio can be pushed into the bridge.
#[test]
fn audio_is_pushed_into_the_bridge_in_every_callback_while_a_stop_waits_for_it() {
    /// Runs `stop` while the callback pushes; the callback returns only after that was seen.
    fn pushes_during(name: &str, ctx: &Ctx, stop: impl FnOnce() -> WsStatus + Send) {
        wait_until(name, WAIT, || ctx.inside.load(Ordering::SeqCst));
        let stopped = AtomicBool::new(false);
        thread::scope(|scope| {
            let gate = Gate(ctx);
            let stopping = scope.spawn(|| {
                let status = stop();
                stopped.store(true, Ordering::SeqCst);
                status
            });
            thread::sleep(Duration::from_millis(300));
            let before = ctx.pushed.load(Ordering::SeqCst);
            let deadline = Instant::now() + Duration::from_secs(5);
            while ctx.pushed.load(Ordering::SeqCst) < before + 20 && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            let pushed = ctx.pushed.load(Ordering::SeqCst) - before;
            let refused = ctx.push_refused.load(Ordering::SeqCst);
            let early = stopped.load(Ordering::SeqCst);
            drop(gate);
            assert_eq!(stopping.join().unwrap(), WS_OK, "{name}: the stop");
            assert!(!early, "{name}: the stop did not wait for the callback");
            assert!(pushed >= 20, "{name}: {pushed} pushes during the stop");
            assert_eq!(refused, 0, "{name}: pushes refused");
        });
    }

    for (name, gate) in [
        ("on_event", GATE_EVENT),
        ("on_audio", GATE_AUDIO),
        ("on_video", GATE_VIDEO),
        ("on_mode", GATE_MODE),
        ("the bridge's on_audio", GATE_AUDIO),
    ] {
        let proxy = TestProxy::start(0).unwrap();
        let port = proxy.addr().port();
        // No tone: what is pushed goes the whole way to the microphone.
        let mut bridge = Bridge::start(0);
        let mut c = Phone::plain("2001", port, 600);
        assert_eq!(unsafe { ws_phone_set_inputs(c.ptr, 1, 1) }, WS_OK);
        let mut x = Phone::start("1001", port, bridge.ptr, 0);
        let (call, _) = x.video_call(&c);
        wait_until("the private", WAIT, || x.modes(&bridge) == [WS_LEG_PRIVATE]);
        let stop_phone = |phone: &mut Phone| {
            let phone = std::mem::replace(&mut phone.ptr, ptr::null_mut()) as usize;
            move || unsafe { ws_phone_stop(phone as *mut WsPhone) }
        };
        let of_bridge = name == "the bridge's on_audio";
        let ctx = match name {
            "on_audio" => c.ctx.clone(),
            "on_event" | "on_video" => x.ctx.clone(),
            _ => bridge.ctx.clone(),
        };
        if of_bridge {
            assert_eq!(stop_phone(&mut x)(), WS_OK);
            assert_eq!(stop_phone(&mut c)(), WS_OK);
        }
        ctx.push_to.store(bridge.ptr, Ordering::SeqCst);
        ctx.gate.store(gate, Ordering::SeqCst);
        if matches!(gate, GATE_EVENT | GATE_MODE) {
            assert_eq!(x.hold(call), WS_OK);
        }
        if of_bridge {
            let stopping = std::mem::replace(&mut bridge.ptr, ptr::null_mut()) as usize;
            pushes_during(name, &ctx, move || unsafe {
                ws_bridge_stop(stopping as *mut WsBridge)
            });
        } else if name == "on_audio" {
            pushes_during(name, &ctx, stop_phone(&mut c));
        } else {
            pushes_during(name, &ctx, stop_phone(&mut x));
        }
        ctx.push_to.store(ptr::null_mut(), Ordering::SeqCst);
        // The phones before their bridge.
        drop((x, c));
        drop(bridge);
    }
}
