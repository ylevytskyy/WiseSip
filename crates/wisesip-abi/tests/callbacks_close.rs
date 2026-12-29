//! `ws_callbacks_close` through the exported functions only, on a TestProxy.
//!
//! The gate is process-wide and one-way, so this binary holds ONE test: its phases run in order
//! in a process of their own, and nothing else in it needs a callback after the close. Calls
//! with sound, pictures and a merged Bridge give every kind of callback and thread: on_event
//! (each phone's events thread), a phone's on_audio and on_video (its audio and video threads),
//! the Bridge's on_audio and on_mode (its events thread).

use std::{
    ffi::{CString, c_void},
    ptr,
    sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering::SeqCst},
    thread,
    time::{Duration, Instant},
};
use wisesip::types::*;
use wisesip::*;
use wisesip_testproxy::TestProxy;

const WAIT: Duration = Duration::from_secs(20);
/// How long a closer may be late beyond its limit on a loaded machine.
const SLACK: Duration = Duration::from_secs(3);

static EVENTS: AtomicU64 = AtomicU64::new(0);
static AUDIO: AtomicU64 = AtomicU64::new(0);
static VIDEO: AtomicU64 = AtomicU64::new(0);
static BRIDGE_AUDIO: AtomicU64 = AtomicU64::new(0);
static MODES: AtomicU64 = AtomicU64::new(0);

/// While set, the next callback of that kind calls `ws_callbacks_close(0)` and keeps the answer.
static CLOSE_IN_EVENT: AtomicBool = AtomicBool::new(false);
static CLOSE_IN_BRIDGE_AUDIO: AtomicBool = AtomicBool::new(false);
static EVENT_ANSWER: AtomicI32 = AtomicI32::new(-1);
static BRIDGE_AUDIO_ANSWER: AtomicI32 = AtomicI32::new(-1);

fn counts() -> [u64; 5] {
    [&EVENTS, &AUDIO, &VIDEO, &BRIDGE_AUDIO, &MODES].map(|n| n.load(SeqCst))
}

/// What one phone's callbacks share with the test.
#[derive(Default)]
struct Ctx {
    registered: AtomicBool,
    /// The id of the first call created on this phone.
    call: AtomicU64,
    answered: AtomicBool,
    /// While set, this phone's on_audio waits; `inside` says that it does.
    block_audio: AtomicBool,
    inside: AtomicBool,
    /// How many on_audio and on_video this phone has been given.
    audio: AtomicU64,
    video: AtomicU64,
}

unsafe extern "C" fn on_event(context: *mut c_void, event: *const WsEvent) {
    let ctx = unsafe { &*(context as *const Ctx) };
    let event = unsafe { &*event };
    EVENTS.fetch_add(1, SeqCst);
    if event.kind == WS_EVENT_REGISTRATION
        && unsafe { (*event.registration).state } == WS_REG_REGISTERED
    {
        ctx.registered.store(true, SeqCst);
    }
    if event.kind == WS_EVENT_CALL {
        let id = unsafe { (*event.call).id };
        if event.change == WS_CHANGE_CREATED {
            let _ = ctx.call.compare_exchange(0, id, SeqCst, SeqCst);
        }
        if event.change == WS_CHANGE_ANSWERED {
            ctx.answered.store(true, SeqCst);
        }
    }
    if CLOSE_IN_EVENT.swap(false, SeqCst) {
        EVENT_ANSWER.store(unsafe { ws_callbacks_close(0) }, SeqCst);
    }
}

unsafe extern "C" fn on_audio(context: *mut c_void, _: WsCallId, _: *const i16, _: usize, _: u32) {
    let ctx = unsafe { &*(context as *const Ctx) };
    AUDIO.fetch_add(1, SeqCst);
    ctx.audio.fetch_add(1, SeqCst);
    if ctx.block_audio.load(SeqCst) {
        ctx.inside.store(true, SeqCst);
        while ctx.block_audio.load(SeqCst) {
            thread::sleep(Duration::from_millis(1));
        }
        ctx.inside.store(false, SeqCst);
    }
}

unsafe extern "C" fn on_video(context: *mut c_void, _: WsCallId, _: *const WsFrame) {
    let ctx = unsafe { &*(context as *const Ctx) };
    VIDEO.fetch_add(1, SeqCst);
    ctx.video.fetch_add(1, SeqCst);
}

unsafe extern "C" fn on_bridge_audio(_: *mut c_void, _: *const i16, _: usize, _: u32) {
    BRIDGE_AUDIO.fetch_add(1, SeqCst);
    if CLOSE_IN_BRIDGE_AUDIO.swap(false, SeqCst) {
        BRIDGE_AUDIO_ANSWER.store(unsafe { ws_callbacks_close(0) }, SeqCst);
    }
}

unsafe extern "C" fn on_mode(_: *mut c_void, _: *mut WsPhone, _: i32) {
    MODES.fetch_add(1, SeqCst);
}

fn wait_until(what: &str, within: Duration, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + within;
    while !condition() {
        assert!(Instant::now() < deadline, "within {within:?}: {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// A phone pointer that may cross threads: the C ABI allows any thread.
#[derive(Clone, Copy)]
struct Phone(*mut WsPhone);
unsafe impl Send for Phone {}
unsafe impl Sync for Phone {}

struct Side {
    phone: Phone,
    ctx: &'static Ctx,
}

fn start(user: &str, port: u16, bridge: *mut WsBridge, with_media: bool) -> Side {
    let ctx: &'static Ctx = Box::leak(Box::default());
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
        playback_rate: 0,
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
        context: ptr::from_ref(ctx).cast_mut().cast(),
        on_event: Some(on_event),
        on_audio: with_media.then_some(on_audio as _),
        on_video: with_media.then_some(on_video as _),
    };
    let mut phone = ptr::null_mut();
    assert_eq!(
        unsafe { ws_phone_start(&config, &callbacks, &mut phone) },
        WS_OK
    );
    Side {
        phone: Phone(phone),
        ctx,
    }
}

impl Side {
    fn registered(self, within: Duration) -> Side {
        wait_until("a registration", within, || {
            self.ctx.registered.load(SeqCst)
        });
        self
    }

    fn dial(&self, target: &str, video: bool) -> u64 {
        let target = CString::new(target).unwrap();
        let mut id = 0;
        assert_eq!(
            unsafe { ws_phone_dial(self.phone.0, target.as_ptr(), video, &mut id) },
            WS_OK
        );
        id
    }

    fn answer(&self, video: bool) {
        wait_until("an incoming call", WAIT, || self.ctx.call.load(SeqCst) != 0);
        let id = self.ctx.call.load(SeqCst);
        assert_eq!(unsafe { ws_call_answer(self.phone.0, id, video) }, WS_OK);
        wait_until("the answer", WAIT, || self.ctx.answered.load(SeqCst));
    }
}

fn stats_of(phone: Phone, call: u64) -> (WsStatus, WsStats) {
    let mut stats: WsStats = unsafe { std::mem::zeroed() };
    stats.struct_size = size_of::<WsStats>() as u32;
    (unsafe { ws_call_stats(phone.0, call, &mut stats) }, stats)
}

/// Close with this limit on a thread of its own and wait for its answer for at most `SLACK` beyond
/// the limit. When it does not come, `block` is cleared first (the callback it waits for ends, so
/// nothing hangs) and then the test fails.
fn close_within(limit_ms: u32, block: &AtomicBool) -> (WsStatus, Duration) {
    let (sender, receiver) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let began = Instant::now();
        let status = unsafe { ws_callbacks_close(limit_ms) };
        let _ = sender.send((status, began.elapsed()));
    });
    match receiver.recv_timeout(Duration::from_millis(u64::from(limit_ms)) + SLACK) {
        Ok(answer) => answer,
        Err(_) => {
            block.store(false, SeqCst);
            panic!("a close with a limit of {limit_ms} ms did not give up at its limit");
        }
    }
}

/// Close from `count` threads at once with this limit; each answer and how long it took.
fn closers(count: usize, limit_ms: u32) -> Vec<thread::JoinHandle<(WsStatus, Duration)>> {
    (0..count)
        .map(|_| {
            thread::spawn(move || {
                let began = Instant::now();
                let status = unsafe { ws_callbacks_close(limit_ms) };
                (status, began.elapsed())
            })
        })
        .collect()
}

#[test]
fn the_gate_closes_for_good_waits_for_the_running_callbacks_and_stops_still_end() {
    let proxy = TestProxy::start(0).expect("the test proxy starts");
    let port = proxy.addr().port();

    // Scene: C and D (plain, with a tone) have called the two phones of a Bridge, which are
    // merged; A has called B with sound and pictures.
    let bridge_config = WsBridgeConfig {
        struct_size: size_of::<WsBridgeConfig>() as u32,
        playback_rate: 0,
        tone_hz: 1000,
    };
    let bridge_callbacks = WsBridgeCallbacks {
        struct_size: size_of::<WsBridgeCallbacks>() as u32,
        reserved: 0,
        context: ptr::null_mut(),
        on_audio: Some(on_bridge_audio),
        on_mode: Some(on_mode),
    };
    let mut bridge = ptr::null_mut();
    assert_eq!(
        unsafe { ws_bridge_start(&bridge_config, &bridge_callbacks, &mut bridge) },
        WS_OK
    );
    let c = start("2001", port, ptr::null_mut(), true).registered(WAIT);
    let d = start("2002", port, ptr::null_mut(), true).registered(WAIT);
    let x1 = start("1001", port, bridge, false).registered(WAIT);
    let x2 = start("1002", port, bridge, false).registered(WAIT);
    let a = start("3001", port, ptr::null_mut(), true).registered(WAIT);
    let b = start("3002", port, ptr::null_mut(), true).registered(WAIT);
    for side in [&c, &d, &a, &b] {
        assert_eq!(unsafe { ws_phone_set_inputs(side.phone.0, 1, 1) }, WS_OK);
    }
    c.dial("1001", false);
    x1.answer(false);
    d.dial("1002", false);
    x2.answer(false);
    let call_ab = a.dial("3002", true);
    b.answer(true);
    wait_until("both bridged calls are told as answered", WAIT, || {
        x1.ctx.answered.load(SeqCst) && x2.ctx.answered.load(SeqCst)
    });
    let phones = [x1.phone.0, x2.phone.0];
    wait_until("the bridge can merge", WAIT, || {
        let status = unsafe { ws_bridge_merge(bridge, phones.as_ptr(), 2) };
        status == WS_OK
    });

    // Open: every kind of callback is told.
    wait_until("every kind of callback is told", WAIT, || {
        counts().iter().all(|&n| n > 0)
    });

    // Inside a callback it answers IN_CALLBACK and does nothing: the gate stays open.
    CLOSE_IN_BRIDGE_AUDIO.store(true, SeqCst);
    wait_until("the Bridge's on_audio tried", WAIT, || {
        BRIDGE_AUDIO_ANSWER.load(SeqCst) != -1
    });
    assert_eq!(BRIDGE_AUDIO_ANSWER.load(SeqCst), WS_ERR_IN_CALLBACK);
    CLOSE_IN_EVENT.store(true, SeqCst);
    assert_eq!(unsafe { ws_call_hold(a.phone.0, call_ab) }, WS_OK);
    wait_until("an on_event tried", WAIT, || {
        EVENT_ANSWER.load(SeqCst) != -1
    });
    assert_eq!(EVENT_ANSWER.load(SeqCst), WS_ERR_IN_CALLBACK);
    // The call is held when the hold is through; resume answers WRONG_STATE until then.
    wait_until("the call resumes", WAIT, || {
        let status = unsafe { ws_call_resume(a.phone.0, call_ab) };
        status == WS_OK
    });
    let before = counts();
    wait_until("callbacks go on after a close inside one", WAIT, || {
        let now = counts();
        [1, 2, 3].iter().all(|&kind| now[kind] > before[kind])
    });

    // One callback blocks in the app. It holds up no other callback (they are on other
    // threads), no command and no push.
    a.ctx.block_audio.store(true, SeqCst);
    wait_until("A's on_audio is blocked", WAIT, || {
        a.ctx.inside.load(SeqCst)
    });
    let seen = |side: &Side| (side.ctx.audio.load(SeqCst), side.ctx.video.load(SeqCst));
    let before = ([&a, &b, &c, &d].map(&seen), BRIDGE_AUDIO.load(SeqCst));
    let began = Instant::now();
    assert_eq!(unsafe { ws_phone_set_muted(b.phone.0, false) }, WS_OK);
    assert_eq!(unsafe { ws_phone_set_muted(a.phone.0, false) }, WS_OK);
    let samples = [0i16; 160];
    assert_eq!(
        unsafe { ws_phone_push_audio(a.phone.0, samples.as_ptr().cast(), 160, 8000, 1) },
        WS_OK
    );
    assert!(began.elapsed() < SLACK, "a command waited for the callback");
    // The callbacks of the calls that A is not in go on, one by one (a sum would hide one that
    // waits): C's and D's sound, and the Bridge's. How long that takes depends on the build, so
    // each is waited for, with a bound. The pictures and sound of A's own call are not asked
    // for: B's pictures MAY stop while A's on_audio is blocked (they did in most trials). The
    // on_audio runs on one of the phone's two tokio workers, and the other one is not always
    // the one that polls the network, so what A sends and takes can wait for the callback.
    let now = || [&a, &b, &c, &d].map(&seen);
    wait_until("C's on_audio goes on", WAIT, || now()[2].0 > before.0[2].0);
    wait_until("D's on_audio goes on", WAIT, || now()[3].0 > before.0[3].0);
    wait_until("the Bridge's on_audio goes on", WAIT, || {
        BRIDGE_AUDIO.load(SeqCst) > before.1
    });

    // The close, with the callback still running: it answers WRONG_STATE at its limit, and no
    // callback of any kind begins from then on. Each runs on a thread of its own and is waited
    // for with a bound, so a close that does not give up fails here, with the callback released.
    let (status, took) = close_within(0, &a.ctx.block_audio);
    assert_eq!(status, WS_ERR_WRONG_STATE);
    assert!(took < SLACK, "a limit of 0 waited");
    thread::sleep(Duration::from_millis(300)); // what began before the close is done
    let closed = counts();
    let (status, took) = close_within(250, &a.ctx.block_audio);
    assert_eq!(status, WS_ERR_WRONG_STATE);
    assert!(
        took >= Duration::from_millis(250) && took < Duration::from_millis(250) + SLACK,
        "the limit held for {took:?}"
    );
    println!("MEASURED a close with a callback running, limit 250 ms: {took:?}");

    // Several closers wait; the callback ends; all of them are told so.
    let waiting = closers(3, 20_000);
    thread::sleep(Duration::from_millis(300));
    assert!(
        waiting.iter().all(|closer| !closer.is_finished()),
        "a closer returned while a callback ran"
    );
    let released = Instant::now();
    a.ctx.block_audio.store(false, SeqCst);
    for closer in waiting {
        let (status, _) = closer.join().unwrap();
        assert_eq!(status, WS_OK);
    }
    println!(
        "MEASURED three closers, released {:?} after the callback was",
        released.elapsed()
    );
    assert!(
        !a.ctx.inside.load(SeqCst),
        "a closer returned before the callback ended"
    );

    // Calls and media go on while no callback is told: pictures still arrive and are counted by
    // the Core.
    let (status, first) = stats_of(b.phone, 1);
    assert_eq!(status, WS_OK);
    wait_until("a picture is decoded after the close", WAIT, || {
        let (status, now) = stats_of(b.phone, 1);
        status == WS_OK && now.video_frames_decoded > first.video_frames_decoded
    });
    // The ends of the calls and the Bridge's modes are skipped too.
    assert_eq!(unsafe { ws_call_hang_up(a.phone.0, call_ab) }, WS_OK);
    wait_until("the call has ended", WAIT, || {
        stats_of(a.phone, call_ab).0 == WS_ERR_NO_SUCH_CALL
    });
    assert_eq!(unsafe { ws_bridge_split(bridge, x1.phone.0) }, WS_OK);
    thread::sleep(Duration::from_millis(500));
    assert_eq!(
        counts(),
        closed,
        "a callback began after the close (on_event, on_audio, on_video, bridge on_audio, on_mode)"
    );

    // The stops end, and tell nothing.
    let bridge_address = bridge as usize;
    let stopper = thread::spawn(move || {
        let mut answers = Vec::new();
        for side in [a, b, c, d, x1, x2] {
            answers.push(unsafe { ws_phone_stop(side.phone.0) });
        }
        answers.push(unsafe { ws_bridge_stop(bridge_address as *mut WsBridge) });
        answers
    });
    wait_until("the stops end", WAIT, || stopper.is_finished());
    assert!(
        stopper
            .join()
            .unwrap()
            .iter()
            .all(|&status| status == WS_OK)
    );
    assert_eq!(counts(), closed, "a stop was told after the close");

    // A phone and a Bridge started later tell nothing, and stop.
    let later = start("3003", port, ptr::null_mut(), true);
    let mut other = ptr::null_mut();
    assert_eq!(
        unsafe { ws_bridge_start(&bridge_config, &bridge_callbacks, &mut other) },
        WS_OK
    );
    thread::sleep(Duration::from_millis(800));
    assert_eq!(counts(), closed, "a phone started later was told something");
    assert_eq!(unsafe { ws_phone_stop(later.phone.0) }, WS_OK);
    assert_eq!(unsafe { ws_bridge_stop(other) }, WS_OK);
    assert_eq!(counts(), closed);

    // Closed for good: another close finds nothing to wait for.
    assert_eq!(unsafe { ws_callbacks_close(0) }, WS_OK);
    assert_eq!(unsafe { ws_callbacks_close(1000) }, WS_OK);
    drop(proxy);
}
