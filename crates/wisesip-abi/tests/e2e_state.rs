//! The state a phone with a key saves: every WS_EVENT_E2E_STATE_CHANGED carries the sealed state
//! in body/body_len, and the engine's next output leaves only after that on_event has returned
//! (spec swift-messenger-sample m2-e2e 2.6 and 2.8; user, 2026-12-09). Through the C functions only,
//! on a TestProxy. The proxy records no time of its own: each phone's on_event reads the number of
//! MESSAGEs the proxy has relayed to the peer when it begins and when it ends, into one shared log
//! with a sequence number; a MESSAGE that left meanwhile shows as a difference.

use std::{
    ffi::{CString, c_char, c_void},
    mem::size_of,
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicPtr, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use wisesip::types::*;
use wisesip::*;
use wisesip_testproxy::TestProxy;

const WAIT: Duration = Duration::from_secs(20);
const KEY_A: [u8; 32] = [0xA1; 32];
const KEY_B: [u8; 32] = [0xB2; 32];

#[derive(Debug, Clone, PartialEq)]
enum Heard {
    Registered,
    Text(String),
    Delivered,
    Undecryptable,
    KeyChanged(String),
}

#[derive(Debug, Clone, PartialEq)]
enum Step {
    Begin,
    End,
}

/// What one phone's on_event does and keeps.
struct Probe {
    /// The one sequence every entry of every probe takes its number from.
    sequence: Arc<AtomicU64>,
    /// How many MESSAGEs the proxy has relayed to the peer of this phone so far.
    relayed: Box<dyn Fn() -> usize + Send + Sync>,
    /// How long an on_event of STATE_CHANGED takes.
    delay: Duration,
    /// Call the E2E functions inside the on_event of STATE_CHANGED.
    call_inside: bool,
    phone: AtomicPtr<WsPhone>,
    /// (sequence number, begin or end, relayed to the peer then).
    log: Mutex<Vec<(u64, Step, usize)>>,
    heard: Mutex<Vec<Heard>>,
    /// Every blob of a STATE_CHANGED, in order.
    blobs: Mutex<Vec<Vec<u8>>>,
    /// What the E2E functions answered inside the callback.
    inside: Mutex<Vec<WsStatus>>,
}

impl Probe {
    fn new(
        sequence: &Arc<AtomicU64>,
        relayed: impl Fn() -> usize + Send + Sync + 'static,
    ) -> Probe {
        Probe {
            sequence: sequence.clone(),
            relayed: Box::new(relayed),
            delay: Duration::ZERO,
            call_inside: false,
            phone: AtomicPtr::new(ptr::null_mut()),
            log: Mutex::default(),
            heard: Mutex::default(),
            blobs: Mutex::default(),
            inside: Mutex::default(),
        }
    }

    fn stamp(&self, step: Step) {
        let at = self.sequence.fetch_add(1, Ordering::SeqCst);
        let relayed = (self.relayed)();
        self.log.lock().unwrap().push((at, step, relayed));
    }
}

unsafe extern "C" fn on_event(context: *mut c_void, event: *const WsEvent) {
    let probe = unsafe { &*(context as *const Probe) };
    let event = unsafe { &*event };
    let heard = match event.kind {
        WS_EVENT_REGISTRATION if unsafe { (*event.registration).state } == WS_REG_REGISTERED => {
            Heard::Registered
        }
        WS_EVENT_E2E_TEXT => Heard::Text(
            String::from_utf8(
                unsafe { std::slice::from_raw_parts(event.body, event.body_len) }.to_vec(),
            )
            .unwrap(),
        ),
        WS_EVENT_E2E_DELIVERED => Heard::Delivered,
        WS_EVENT_E2E_UNDECRYPTABLE => Heard::Undecryptable,
        WS_EVENT_E2E_KEY_CHANGED => Heard::KeyChanged(
            unsafe { std::ffi::CStr::from_ptr(event.safety_number) }
                .to_str()
                .unwrap()
                .to_owned(),
        ),
        WS_EVENT_E2E_STATE_CHANGED => {
            probe.stamp(Step::Begin);
            let blob = if event.body.is_null() {
                Vec::new()
            } else {
                unsafe { std::slice::from_raw_parts(event.body, event.body_len) }.to_vec()
            };
            probe.blobs.lock().unwrap().push(blob);
            if probe.call_inside {
                let phone = probe.phone.load(Ordering::SeqCst);
                let mut len = 0usize;
                let mut id = 0u64;
                let mut out = [0 as c_char; 72];
                let answers = unsafe {
                    [
                        ws_e2e_export(phone, ptr::null_mut(), &mut len),
                        ws_e2e_send_text(phone, c"1202".as_ptr(), c"inside".as_ptr(), &mut id),
                        ws_e2e_safety_number(phone, c"1202".as_ptr(), out.as_mut_ptr(), out.len()),
                        ws_e2e_accept_identity(phone, c"1202".as_ptr(), c"1".as_ptr()),
                        ws_e2e_reject_identity(phone, c"1202".as_ptr(), c"1".as_ptr()),
                    ]
                };
                probe.inside.lock().unwrap().extend(answers);
            }
            thread::sleep(probe.delay);
            probe.stamp(Step::End);
            return;
        }
        _ => return,
    };
    probe.heard.lock().unwrap().push(heard);
}

struct Side {
    phone: *mut WsPhone,
    probe: Arc<Probe>,
}

unsafe impl Send for Side {}

impl Side {
    fn start(user: &str, port: u16, key: &[u8; 32], state: Option<&[u8]>, probe: Probe) -> Side {
        let probe = Arc::new(probe);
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
            bridge: ptr::null_mut(),
            tone_hz: 0,
            message_types: ptr::null(),
            e2e_key: key.as_ptr(),
            e2e_state: state.map_or(ptr::null(), |s| s.as_ptr()),
            e2e_state_len: state.map_or(0, <[u8]>::len),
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
            context: Arc::as_ptr(&probe) as *mut c_void,
            on_event: Some(on_event),
            on_audio: None,
            on_video: None,
        };
        let mut phone = ptr::null_mut();
        assert_eq!(
            unsafe { ws_phone_start(&config, &callbacks, &mut phone) },
            WS_OK
        );
        probe.phone.store(phone, Ordering::SeqCst);
        let side = Side { phone, probe };
        side.wait_for("the registration", |h| h.contains(&Heard::Registered));
        side
    }

    fn heard(&self) -> Vec<Heard> {
        self.probe.heard.lock().unwrap().clone()
    }

    fn wait_for(&self, what: &str, condition: impl Fn(&[Heard]) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !condition(&self.heard()) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; heard: {:#?}",
                self.heard()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn send_text(&self, to: &str, text: &str) {
        let (to, text) = (CString::new(to).unwrap(), CString::new(text).unwrap());
        let mut id = 0;
        let status = unsafe { ws_e2e_send_text(self.phone, to.as_ptr(), text.as_ptr(), &mut id) };
        assert_eq!(status, WS_OK);
    }

    fn delivered(&self) -> usize {
        self.heard()
            .iter()
            .filter(|h| **h == Heard::Delivered)
            .count()
    }

    fn texts(&self) -> Vec<String> {
        self.heard()
            .into_iter()
            .filter_map(|h| match h {
                Heard::Text(text) => Some(text),
                _ => None,
            })
            .collect()
    }

    fn bad_news(&self) -> Vec<Heard> {
        self.heard()
            .into_iter()
            .filter(|h| matches!(h, Heard::Undecryptable | Heard::KeyChanged(_)))
            .collect()
    }

    fn stop(self) -> WsStatus {
        let status = unsafe { ws_phone_stop(self.phone) };
        std::mem::forget(self);
        status
    }
}

struct SendPhone(*mut WsPhone);

unsafe impl Send for SendPhone {}

impl Drop for Side {
    fn drop(&mut self) {
        unsafe { ws_phone_stop(self.phone) };
    }
}

fn relayed_to(
    proxy: &Arc<TestProxy>,
    user: &'static str,
) -> impl Fn() -> usize + Send + Sync + 'static {
    let proxy = proxy.clone();
    move || {
        proxy
            .relayed_messages()
            .iter()
            .filter(|m| m.to == user)
            .count()
    }
}

/// The proxy and a probe for each of 1201 and 1202 that watches what is relayed to the other.
fn pair(delay: Duration) -> (Arc<TestProxy>, u16, Probe, Probe) {
    let proxy = Arc::new(TestProxy::start(0).expect("the test proxy starts"));
    let port = proxy.addr().port();
    let sequence = Arc::new(AtomicU64::new(0));
    let mut a = Probe::new(&sequence, relayed_to(&proxy, "1202"));
    let mut b = Probe::new(&sequence, relayed_to(&proxy, "1201"));
    a.delay = delay;
    b.delay = delay;
    (proxy, port, a, b)
}

/// Every STATE_CHANGED on_event of this phone began and ended with the same number of MESSAGEs
/// relayed to the peer.
fn nothing_left_meanwhile(side: &Side) -> Vec<String> {
    let log = side.probe.log.lock().unwrap().clone();
    let mut left = Vec::new();
    for pair in log.chunks(2) {
        let [(begin, Step::Begin, before), (end, Step::End, after)] = pair else {
            panic!("on_event entries come in begin/end pairs: {log:?}");
        };
        if before != after {
            left.push(format!(
                "a MESSAGE left between #{begin} and #{end}: relayed {before} then {after}"
            ));
        }
    }
    left
}

#[test]
fn no_message_leaves_while_the_on_event_of_a_state_change_runs() {
    let (_proxy, port, a, b) = pair(Duration::from_millis(80));
    let a = Side::start("1201", port, &KEY_A, None, a);
    let b = Side::start("1202", port, &KEY_B, None, b);

    a.send_text("1202", "one");
    a.wait_for("the receipt of one", |h| h.contains(&Heard::Delivered));
    b.send_text("1201", "two");
    b.wait_for("the receipt of two", |h| h.contains(&Heard::Delivered));
    a.wait_for("two", |h| h.contains(&Heard::Text("two".into())));
    a.send_text("1202", "three");
    a.wait_for("the receipt of three", |_| a.delivered() == 2);
    b.wait_for("three", |h| h.contains(&Heard::Text("three".into())));

    for side in [&a, &b] {
        assert!(
            side.probe.log.lock().unwrap().len() >= 6,
            "at least three state changes: {:?}",
            side.probe.log.lock().unwrap()
        );
        assert_eq!(nothing_left_meanwhile(side), Vec::<String>::new());
        let blobs = side.probe.blobs.lock().unwrap();
        assert!(
            blobs.iter().all(|blob| !blob.is_empty()),
            "every STATE_CHANGED carries the state"
        );
    }
    // The sequence numbers of the two phones interleave on one line: no two entries share one.
    let mut all: Vec<u64> = [&a, &b]
        .iter()
        .flat_map(|s| {
            s.probe
                .log
                .lock()
                .unwrap()
                .iter()
                .map(|e| e.0)
                .collect::<Vec<_>>()
        })
        .collect();
    let count = all.len();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), count);
}

#[test]
fn a_phone_started_again_from_the_last_blob_after_a_receipt_continues_both_ways() {
    let (_proxy, port, a, b) = pair(Duration::ZERO);
    let a = Side::start("1201", port, &KEY_A, None, a);
    let b = Side::start("1202", port, &KEY_B, None, b);
    let sequence = Arc::new(AtomicU64::new(0));

    a.send_text("1202", "one");
    a.wait_for("the receipt of one", |h| h.contains(&Heard::Delivered));
    b.wait_for("one", |h| h.contains(&Heard::Text("one".into())));
    // The app kept only what the last STATE_CHANGED gave it; the phone then goes at once.
    let last = a
        .probe
        .blobs
        .lock()
        .unwrap()
        .last()
        .cloned()
        .expect("a state was told");
    assert!(!last.is_empty(), "the event carries the state");
    assert_eq!(a.stop(), WS_OK);

    let again = Probe::new(&sequence, || 0);
    let a = Side::start("1201", port, &KEY_A, Some(&last), again);
    b.send_text("1201", "two");
    a.wait_for("two", |h| h.contains(&Heard::Text("two".into())));
    a.send_text("1202", "three");
    b.wait_for("three", |h| h.contains(&Heard::Text("three".into())));
    a.wait_for("the receipt of three", |h| h.contains(&Heard::Delivered));
    b.wait_for("the receipt of two", |h| h.contains(&Heard::Delivered));

    assert_eq!(a.texts(), ["two"]);
    assert_eq!(b.texts(), ["one", "three"]);
    assert_eq!(a.bad_news(), []);
    assert_eq!(b.bad_news(), []);
}

#[test]
fn stop_while_a_state_change_on_event_is_slow_does_not_hang() {
    let (_proxy, port, mut a, b) = pair(Duration::ZERO);
    a.delay = Duration::from_millis(1500);
    let a = Side::start("1201", port, &KEY_A, None, a);
    let b = Side::start("1202", port, &KEY_B, None, b);
    // B texts first: A's engine changes state on what it receives, on the Core's own task.
    // On a thread of its own: B's own state change must not be what this test waits on.
    let b_phone = SendPhone(b.phone);
    thread::spawn(move || {
        let b_phone = b_phone;
        let mut id = 0;
        unsafe { ws_e2e_send_text(b_phone.0, c"1201".as_ptr(), c"hello".as_ptr(), &mut id) };
    });
    let deadline = Instant::now() + WAIT;
    while a.probe.log.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "A told no state change");
        thread::sleep(Duration::from_millis(5));
    }

    let (done, waited) = mpsc::channel();
    let started = Instant::now();
    thread::spawn(move || {
        let _ = done.send(a.stop());
    });
    let status = waited.recv_timeout(Duration::from_secs(15));
    if status.is_err() {
        // A phone that is stuck may not be stopped by the drop either.
        std::mem::forget(b);
    } else {
        drop(b);
    }

    assert_eq!(status.expect("ws_phone_stop returned"), WS_OK);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn the_e2e_functions_inside_a_callback_answer_in_callback_and_do_not_wait() {
    let (_proxy, port, mut a, b) = pair(Duration::ZERO);
    a.call_inside = true;
    let a = Side::start("1201", port, &KEY_A, None, a);
    let b = Side::start("1202", port, &KEY_B, None, b);

    a.send_text("1202", "one");
    a.wait_for("the receipt", |h| h.contains(&Heard::Delivered));

    let inside = a.probe.inside.lock().unwrap().clone();
    assert!(inside.len() >= 5, "the callback ran: {inside:?}");
    assert!(
        inside.iter().all(|s| *s == WS_ERR_IN_CALLBACK),
        "{inside:?}"
    );
    assert_eq!(b.texts(), ["one"], "no text of the callback went out");
}

/// The safety number of the first key change this side has heard.
fn key_change_heard(side: &Side) -> Option<String> {
    side.heard().into_iter().find_map(|h| match h {
        Heard::KeyChanged(number) => Some(number),
        _ => None,
    })
}

/// 1201 trusts 1202; 1202 comes back as a new identity and texts, so 1201 has a key change that
/// awaits the app; the app saves the state it was last given, and 1201 is started again from it.
/// Returns the restarted 1201, the new 1202, the safety number of the pending identity and the proxy.
fn restarted_with_a_pending_key_change() -> (Side, Side, String, Arc<TestProxy>) {
    let (proxy, port, a, b) = pair(Duration::ZERO);
    let sequence = Arc::new(AtomicU64::new(0));
    let a = Side::start("1201", port, &KEY_A, None, a);
    let b = Side::start("1202", port, &KEY_B, None, b);
    a.send_text("1202", "first");
    a.wait_for("the receipt of first", |h| h.contains(&Heard::Delivered));
    assert_eq!(b.stop(), WS_OK);

    // The same user with no state: a new identity.
    let b = Side::start(
        "1202",
        port,
        &KEY_B,
        None,
        Probe::new(&sequence, relayed_to(&proxy, "1201")),
    );
    b.send_text("1201", "from the new identity");
    a.wait_for("the key change", |h| {
        h.iter().any(|e| matches!(e, Heard::KeyChanged(_)))
    });
    let number = key_change_heard(&a).unwrap();
    // The state was saved before the key change was told: the last blob has it.
    let blob = a.probe.blobs.lock().unwrap().last().cloned().unwrap();
    assert_eq!(a.stop(), WS_OK);

    let a = Side::start(
        "1201",
        port,
        &KEY_A,
        Some(&blob),
        Probe::new(&sequence, || 0),
    );
    (a, b, number, proxy)
}

#[test]
fn a_key_change_that_awaited_the_app_when_the_state_was_saved_is_told_again_after_a_restart_and_can_be_accepted()
 {
    let (a, b, number, _proxy) = restarted_with_a_pending_key_change();
    a.wait_for("the key change again", |h| {
        h.contains(&Heard::KeyChanged(number.clone()))
    });

    // Until the app decides, texts to that peer wait for it.
    let (to, text) = (c"1202", c"before the decision");
    let mut id = 0;
    assert_eq!(
        unsafe { ws_e2e_send_text(a.phone, to.as_ptr(), text.as_ptr(), &mut id) },
        WS_ERR_WRONG_STATE
    );
    let digits = CString::new(number).unwrap();
    assert_eq!(
        unsafe { ws_e2e_accept_identity(a.phone, to.as_ptr(), digits.as_ptr()) },
        WS_OK
    );
    a.send_text("1202", "after the decision");
    b.wait_for("the text after the decision", |h| {
        h.contains(&Heard::Text("after the decision".into()))
    });
}

#[test]
fn a_key_change_that_awaited_the_app_when_the_state_was_saved_can_be_rejected_after_a_restart() {
    let (a, _b, number, _proxy) = restarted_with_a_pending_key_change();
    a.wait_for("the key change again", |h| {
        h.contains(&Heard::KeyChanged(number.clone()))
    });
    let digits = CString::new(number).unwrap();
    assert_eq!(
        unsafe { ws_e2e_reject_identity(a.phone, c"1202".as_ptr(), digits.as_ptr()) },
        WS_OK
    );
    // The identity trusted before stays: sending to the peer works again.
    a.send_text("1202", "after the rejection");
}
