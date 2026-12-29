//! Two phones on a `TestProxy`, each app thread sending texts in a loop while its own phone
//! receives: no `ws_e2e_send_text` may wait for ever. The app's `on_event` for a state change is
//! slow, as an app that writes the blob to disk is. A hang fails the test within a minute (the
//! stuck threads are left behind: stopping a phone that is stuck would hang too).

use std::{
    ffi::{CString, c_void},
    mem::size_of,
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use wisesip::types::*;
use wisesip::*;
use wisesip_testproxy::TestProxy;

const FULL: usize = size_of::<WsPhoneConfig>();
const KEY_A: [u8; 32] = [0xA1; 32];
const KEY_B: [u8; 32] = [0xB2; 32];

/// Rounds of two phones, and the texts each app thread sends per round.
const ROUNDS: usize = 100;
const TEXTS: usize = 300;
/// What the app's callback for a state change takes: a write to disk.
const SAVE_TIME: Duration = Duration::from_micros(500);
/// How long a round's sends may take, and its two stops: far over what they take.
const SENDS_WITHIN: Duration = Duration::from_secs(25);
const STOPS_WITHIN: Duration = Duration::from_secs(20);

#[derive(Default)]
struct Seen {
    registered: AtomicUsize,
    texts: AtomicUsize,
    receipts: AtomicUsize,
    slow: Mutex<bool>,
}

unsafe extern "C" fn on_event(context: *mut c_void, event: *const WsEvent) {
    let seen = unsafe { &*(context as *const Seen) };
    let event = unsafe { &*event };
    match event.kind {
        WS_EVENT_REGISTRATION if unsafe { (*event.registration).state } == WS_REG_REGISTERED => {
            seen.registered.fetch_add(1, Ordering::SeqCst);
        }
        WS_EVENT_E2E_TEXT => {
            seen.texts.fetch_add(1, Ordering::SeqCst);
        }
        WS_EVENT_E2E_DELIVERED => {
            seen.receipts.fetch_add(1, Ordering::SeqCst);
        }
        WS_EVENT_E2E_STATE_CHANGED if *seen.slow.lock().unwrap() => thread::sleep(SAVE_TIME),
        _ => {}
    }
}

struct Side {
    phone: *mut WsPhone,
    seen: Arc<Seen>,
}

unsafe impl Send for Side {}

impl Side {
    fn start(user: &str, port: u16, key: &[u8; 32]) -> Side {
        let seen: Arc<Seen> = Arc::default();
        let (user, password, domain) = (
            CString::new(user).unwrap(),
            CString::new("secret").unwrap(),
            CString::new("127.0.0.1").unwrap(),
        );
        let config = WsPhoneConfig {
            struct_size: FULL as u32,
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
            context: Arc::as_ptr(&seen) as *mut c_void,
            on_event: Some(on_event),
            on_audio: None,
            on_video: None,
        };
        let mut phone = ptr::null_mut();
        assert_eq!(
            unsafe { ws_phone_start(&config, &callbacks, &mut phone) },
            WS_OK
        );
        let side = Side { phone, seen };
        side.wait_for("the registration", |s| {
            s.registered.load(Ordering::SeqCst) > 0
        });
        side
    }

    fn wait_for(&self, what: &str, condition: impl Fn(&Seen) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !condition(&self.seen) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn send_text(&self, to: &str, text: &str) -> WsStatus {
        let (to, text) = (CString::new(to).unwrap(), CString::new(text).unwrap());
        let mut id = 0;
        unsafe { ws_e2e_send_text(self.phone, to.as_ptr(), text.as_ptr(), &mut id) }
    }
}

impl Drop for Side {
    fn drop(&mut self) {
        unsafe { ws_phone_stop(self.phone) };
    }
}

struct SendPtr(*mut WsPhone);
unsafe impl Send for SendPtr {}

#[test]
fn texts_sent_in_a_loop_while_the_phone_receives_and_saves_all_return() {
    for round in 0..ROUNDS {
        let proxy = TestProxy::start(0).expect("the test proxy starts");
        let port = proxy.addr().port();
        let (a, b) = (
            Side::start("1201", port, &KEY_A),
            Side::start("1202", port, &KEY_B),
        );
        // The keys are exchanged and a first text is through before the loops start.
        assert_eq!(a.send_text("1202", "hello"), WS_OK);
        b.wait_for("the first text", |s| s.texts.load(Ordering::SeqCst) > 0);
        a.wait_for("its receipt", |s| s.receipts.load(Ordering::SeqCst) > 0);
        for side in [&a, &b] {
            *side.seen.slow.lock().unwrap() = true;
        }

        let (done_tx, done_rx) = mpsc::channel();
        let mut threads = vec![];
        for (who, side, to) in [("a", &a, "1202"), ("b", &b, "1201")] {
            let (phone, done_tx) = (SendPtr(side.phone), done_tx.clone());
            threads.push(thread::spawn(move || {
                let phone = phone;
                for i in 0..TEXTS {
                    let (to, text) = (
                        CString::new(to).unwrap(),
                        CString::new(format!("{who}{i}")).unwrap(),
                    );
                    let mut id = 0;
                    unsafe { ws_e2e_send_text(phone.0, to.as_ptr(), text.as_ptr(), &mut id) };
                }
                let _ = done_tx.send(());
            }));
        }
        let deadline = Instant::now() + SENDS_WITHIN;
        for _ in 0..2 {
            if done_rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .is_err()
            {
                // Dropping the phones would wait for ever on the stuck one.
                std::mem::forget((a, b, proxy));
                panic!("round {round}: ws_e2e_send_text did not return within {SENDS_WITHIN:?}");
            }
        }
        for t in threads {
            t.join().unwrap();
        }
        let (stopped_tx, stopped_rx) = mpsc::channel();
        thread::spawn(move || {
            drop((a, b));
            let _ = stopped_tx.send(());
        });
        assert!(
            stopped_rx.recv_timeout(STOPS_WITHIN).is_ok(),
            "round {round}: ws_phone_stop did not return within {STOPS_WITHIN:?}"
        );
        drop(proxy);
    }
}
