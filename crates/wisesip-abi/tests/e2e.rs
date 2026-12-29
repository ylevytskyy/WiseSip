//! End-to-end text through the exported C functions only, on a `TestProxy`: two phones with a key,
//! texts both ways, the safety number, the state that goes out and comes back, and the callers of
//! older headers. The harness keeps its own copy of each event (the pointers are valid for the
//! callback only). Traffic is small: the pager's burst limit is not what these tests find out.

use std::{
    ffi::{CStr, CString, c_char, c_void},
    mem::{offset_of, size_of},
    ptr,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use wisesip::types::*;
use wisesip::*;
use wisesip_testproxy::TestProxy;

const WAIT: Duration = Duration::from_secs(20);
const FULL: usize = size_of::<WsPhoneConfig>();

#[derive(Debug, Clone, PartialEq)]
enum Heard {
    Registered,
    Plain {
        content_type: String,
        body: Vec<u8>,
    },
    Text {
        from: String,
        id: u64,
        text: String,
    },
    Sent {
        id: u64,
        status: i32,
    },
    Delivered {
        id: u64,
    },
    Failed {
        id: u64,
        reason: String,
    },
    Trusted {
        from: String,
        safety_number: String,
    },
    KeyChanged {
        from: String,
        safety_number: String,
    },
    Undecryptable {
        from: String,
    },
    StateChanged,
    /// A message event of the phone's own, from the E2E traffic it must hide.
    Leak(i32),
}

#[derive(Default)]
struct Seen {
    heard: Mutex<Vec<Heard>>,
    /// The phone this one listens for, set by the test once it knows it; when set, the first
    /// event makes `on_event` call the `ws_e2e_*` functions with bad arguments, and keeps what
    /// each answered.
    phone: std::sync::atomic::AtomicPtr<WsPhone>,
    in_callback: Mutex<Vec<(&'static str, WsStatus)>>,
}

/// Call every `ws_e2e_*` function with an argument that is wrong, from inside the callback.
fn probe_from_callback(seen: &Seen, phone: *mut WsPhone) {
    let mut id = 77;
    let mut out = [0 as c_char; 72];
    let mut len = 0usize;
    let answers = [
        ("send_text, NULL out_id", unsafe {
            ws_e2e_send_text(phone, c"1202".as_ptr(), c"hi".as_ptr(), ptr::null_mut())
        }),
        ("send_text, NULL to", unsafe {
            ws_e2e_send_text(phone, ptr::null(), c"hi".as_ptr(), &mut id)
        }),
        ("accept_identity, NULL peer", unsafe {
            ws_e2e_accept_identity(phone, ptr::null(), c"1".as_ptr())
        }),
        ("reject_identity, NULL number", unsafe {
            ws_e2e_reject_identity(phone, c"1202".as_ptr(), ptr::null())
        }),
        ("safety_number, NULL peer", unsafe {
            ws_e2e_safety_number(phone, ptr::null(), out.as_mut_ptr(), out.len())
        }),
        ("safety_number, NULL out", unsafe {
            ws_e2e_safety_number(phone, c"1202".as_ptr(), ptr::null_mut(), 72)
        }),
        ("export, NULL inout_len", unsafe {
            ws_e2e_export(phone, ptr::null_mut(), ptr::null_mut())
        }),
        ("export, a good call", unsafe {
            ws_e2e_export(phone, ptr::null_mut(), &mut len)
        }),
    ];
    seen.in_callback.lock().unwrap().extend(answers);
}

unsafe fn text_of(pointer: *const c_char) -> String {
    assert!(!pointer.is_null(), "a string the event kind needs is NULL");
    unsafe { CStr::from_ptr(pointer) }
        .to_str()
        .unwrap()
        .to_string()
}

unsafe extern "C" fn on_event(context: *mut c_void, event: *const WsEvent) {
    let seen = unsafe { &*(context as *const Seen) };
    let event = unsafe { &*event };
    let phone = seen
        .phone
        .swap(ptr::null_mut(), std::sync::atomic::Ordering::SeqCst);
    if !phone.is_null() {
        probe_from_callback(seen, phone);
    }
    let heard = match event.kind {
        WS_EVENT_REGISTRATION if unsafe { (*event.registration).state } == WS_REG_REGISTERED => {
            Heard::Registered
        }
        WS_EVENT_MESSAGE_RECEIVED => {
            let content_type = unsafe { text_of(event.content_type) };
            let body = unsafe { std::slice::from_raw_parts(event.body, event.body_len) }.to_vec();
            if content_type.starts_with("text/plain") {
                Heard::Plain { content_type, body }
            } else {
                Heard::Leak(event.kind)
            }
        }
        WS_EVENT_MESSAGE_SENT | WS_EVENT_MESSAGE_FAILED => Heard::Leak(event.kind),
        WS_EVENT_E2E_TEXT => Heard::Text {
            from: unsafe { text_of(event.from) },
            id: event.message_id,
            text: String::from_utf8(
                unsafe { std::slice::from_raw_parts(event.body, event.body_len) }.to_vec(),
            )
            .unwrap(),
        },
        WS_EVENT_E2E_SENT => Heard::Sent {
            id: event.message_id,
            status: event.message_status,
        },
        WS_EVENT_E2E_DELIVERED => Heard::Delivered {
            id: event.message_id,
        },
        WS_EVENT_E2E_FAILED => Heard::Failed {
            id: event.message_id,
            reason: unsafe { text_of(event.message_reason) },
        },
        WS_EVENT_E2E_TRUSTED => Heard::Trusted {
            from: unsafe { text_of(event.from) },
            safety_number: unsafe { text_of(event.safety_number) },
        },
        WS_EVENT_E2E_KEY_CHANGED => Heard::KeyChanged {
            from: unsafe { text_of(event.from) },
            safety_number: unsafe { text_of(event.safety_number) },
        },
        WS_EVENT_E2E_UNDECRYPTABLE => Heard::Undecryptable {
            from: unsafe { text_of(event.from) },
        },
        WS_EVENT_E2E_STATE_CHANGED => Heard::StateChanged,
        _ => return,
    };
    seen.heard.lock().unwrap().push(heard);
}

struct Side {
    phone: *mut WsPhone,
    seen: Arc<Seen>,
}

unsafe impl Send for Side {}

const KEY_A: [u8; 32] = [0xA1; 32];
const KEY_B: [u8; 32] = [0xB2; 32];

impl Side {
    /// A phone on the proxy; `config_size` is how far its config struct reaches.
    fn start_with(
        user: &str,
        port: u16,
        config_size: usize,
        key: Option<&[u8; 32]>,
        state: Option<&[u8]>,
    ) -> Result<Side, WsStatus> {
        let side = Side::launch(user, port, config_size, key, state)?;
        side.wait_for("the registration", |h| h.contains(&Heard::Registered));
        Ok(side)
    }

    /// Like `start_with`, but returns when the phone has started, not when it has registered.
    fn launch(
        user: &str,
        port: u16,
        config_size: usize,
        key: Option<&[u8; 32]>,
        state: Option<&[u8]>,
    ) -> Result<Side, WsStatus> {
        Side::launch_on(user, "127.0.0.1", port, config_size, key, state)
    }

    /// Like `launch`, with the domain the account spells its PBX by.
    fn launch_on(
        user: &str,
        domain: &str,
        port: u16,
        config_size: usize,
        key: Option<&[u8; 32]>,
        state: Option<&[u8]>,
    ) -> Result<Side, WsStatus> {
        let seen: Arc<Seen> = Arc::default();
        let (user, password, domain) = (
            CString::new(user).unwrap(),
            CString::new("secret").unwrap(),
            CString::new(domain).unwrap(),
        );
        let config = WsPhoneConfig {
            struct_size: config_size as u32,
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
            e2e_key: key.map_or(ptr::null(), |k| k.as_ptr()),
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
            context: Arc::as_ptr(&seen) as *mut c_void,
            on_event: Some(on_event),
            on_audio: None,
            on_video: None,
        };
        let mut phone = ptr::null_mut();
        let status = unsafe { ws_phone_start(&config, &callbacks, &mut phone) };
        if status != WS_OK {
            assert!(phone.is_null());
            return Err(status);
        }
        Ok(Side { phone, seen })
    }

    /// A registered phone whose account spells the PBX as `domain`.
    fn start_on(user: &str, domain: &str, port: u16, key: &[u8; 32]) -> Side {
        let side =
            Side::launch_on(user, domain, port, FULL, Some(key), None).expect("the phone starts");
        side.wait_for("the registration", |h| h.contains(&Heard::Registered));
        side
    }

    fn start(user: &str, port: u16, key: &[u8; 32], state: Option<&[u8]>) -> Side {
        Side::start_with(user, port, FULL, Some(key), state).expect("the phone starts")
    }

    fn heard(&self) -> Vec<Heard> {
        self.seen.heard.lock().unwrap().clone()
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

    fn send_text(&self, to: &str, text: &str) -> (WsStatus, u64) {
        let (to, text) = (CString::new(to).unwrap(), CString::new(text).unwrap());
        let mut id = 77;
        let status = unsafe { ws_e2e_send_text(self.phone, to.as_ptr(), text.as_ptr(), &mut id) };
        (status, id)
    }

    fn safety_number(&self, peer: &str) -> (WsStatus, String) {
        let peer = CString::new(peer).unwrap();
        let mut out = [0x7f as c_char; 72];
        let status =
            unsafe { ws_e2e_safety_number(self.phone, peer.as_ptr(), out.as_mut_ptr(), out.len()) };
        let number = if status == WS_OK {
            unsafe { CStr::from_ptr(out.as_ptr()) }
                .to_str()
                .unwrap()
                .to_string()
        } else {
            String::new()
        };
        (status, number)
    }

    fn export(&self) -> Vec<u8> {
        let mut len = 0;
        let status = unsafe { ws_e2e_export(self.phone, ptr::null_mut(), &mut len) };
        assert_eq!(
            status, WS_ERR_INVALID_ARGUMENT,
            "a NULL buffer is too small"
        );
        assert!(len > 0, "the needed size is written back");
        let mut blob = vec![0u8; len];
        let status = unsafe { ws_e2e_export(self.phone, blob.as_mut_ptr(), &mut len) };
        assert_eq!(status, WS_OK);
        blob.truncate(len);
        blob
    }

    fn texts(&self) -> Vec<String> {
        self.heard()
            .into_iter()
            .filter_map(|e| match e {
                Heard::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    fn delivered(&self) -> Vec<u64> {
        self.heard()
            .into_iter()
            .filter_map(|e| match e {
                Heard::Delivered { id } => Some(id),
                _ => None,
            })
            .collect()
    }

    fn trusted_numbers(&self) -> Vec<String> {
        self.heard()
            .into_iter()
            .filter_map(|e| match e {
                Heard::Trusted { safety_number, .. } => Some(safety_number),
                _ => None,
            })
            .collect()
    }
}

impl Drop for Side {
    fn drop(&mut self) {
        unsafe { ws_phone_stop(self.phone) };
    }
}

fn proxy() -> TestProxy {
    TestProxy::start(0).expect("the test proxy starts")
}

#[test]
fn two_phones_text_both_ways_trust_each_other_with_one_safety_number_and_deliver() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let a = Side::start("1201", port, &KEY_A, None);
    let b = Side::start("1202", port, &KEY_B, None);
    let from_a = ["привіт 👋", "second"];
    let from_b = ["відповідь ✓", "fourth"];

    // One text at a time, as the PBX took the one before: the order the far end tells is the order sent.
    let send_all = |side: &Side, to: &str, texts: &[&str]| -> Vec<u64> {
        texts
            .iter()
            .map(|t| {
                let (status, id) = side.send_text(to, t);
                assert_eq!(status, WS_OK);
                side.wait_for("the PBX to take the text", |h| {
                    h.iter()
                        .any(|e| matches!(e, Heard::Sent { id: sent, .. } if *sent == id))
                });
                id
            })
            .collect()
    };
    let ids_a = send_all(&a, "1202", &from_a);
    b.wait_for("A's texts", |h| {
        h.iter().filter(|e| matches!(e, Heard::Text { .. })).count() == 2
    });
    let ids_b = send_all(&b, "1201", &from_b);
    a.wait_for("B's texts and the receipts", |h| {
        h.iter().filter(|e| matches!(e, Heard::Text { .. })).count() == 2
            && h.iter()
                .filter(|e| matches!(e, Heard::Delivered { .. }))
                .count()
                == 2
    });
    b.wait_for("the receipts", |h| {
        h.iter()
            .filter(|e| matches!(e, Heard::Delivered { .. }))
            .count()
            == 2
    });

    assert_eq!(b.texts(), from_a);
    assert_eq!(a.texts(), from_b);
    // Receipts may overtake each other on the wire: the set is what is promised.
    let sorted = |mut ids: Vec<u64>| {
        ids.sort_unstable();
        ids
    };
    assert_eq!(sorted(a.delivered()), sorted(ids_a));
    assert_eq!(sorted(b.delivered()), sorted(ids_b));
    let (number_a, number_b) = (a.trusted_numbers(), b.trusted_numbers());
    assert_eq!((number_a.len(), number_b.len()), (1, 1));
    assert_eq!(number_a, number_b, "both sides show the same safety number");
    assert_eq!(number_a[0].len(), 71, "60 digits and 11 spaces");
    assert!(number_a[0].chars().all(|c| c.is_ascii_digit() || c == ' '));
    let from = a.heard().into_iter().find_map(|e| match e {
        Heard::Text { from, .. } => Some(from),
        _ => None,
    });
    assert_eq!(from.as_deref(), Some("1202@127.0.0.1"));
    assert_eq!(a.safety_number("1202"), (WS_OK, number_a[0].clone()));
    assert!(
        a.heard()
            .iter()
            .any(|e| matches!(e, Heard::Sent { status: 200, .. }))
    );
    assert!(a.heard().contains(&Heard::StateChanged));
    let leaks: Vec<_> = a
        .heard()
        .into_iter()
        .chain(b.heard())
        .filter(|e| matches!(e, Heard::Leak(_)))
        .collect();
    assert_eq!(leaks, [], "the E2E traffic is hidden as messages");
}

#[test]
fn an_exported_state_started_again_continues_the_conversation_without_new_keys() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let a = Side::start("1201", port, &KEY_A, None);
    let b = Side::start("1202", port, &KEY_B, None);
    assert_eq!(a.send_text("1202", "one").0, WS_OK);
    b.wait_for("the first text", |h| {
        h.iter().any(|e| matches!(e, Heard::Text { .. }))
    });
    a.wait_for("its receipt", |h| {
        h.iter().any(|e| matches!(e, Heard::Delivered { .. }))
    });
    b.wait_for("a saved state", |h| h.contains(&Heard::StateChanged));
    let blob = b.export();
    let number = b.trusted_numbers();
    drop(b);

    let b = Side::start("1202", port, &KEY_B, Some(&blob));
    assert_eq!(
        b.safety_number("1201").0,
        WS_OK,
        "the trusted identity came back"
    );
    assert_eq!(b.safety_number("1201").1, number[0]);
    assert_eq!(a.send_text("1202", "two").0, WS_OK);
    b.wait_for("the text after the restart", |h| {
        h.iter()
            .any(|e| matches!(e, Heard::Text { text, .. } if text == "two"))
    });
    let (status, id) = b.send_text("1201", "three");
    assert_eq!(status, WS_OK);
    a.wait_for("the answer and the receipt of two", |h| {
        h.iter()
            .any(|e| matches!(e, Heard::Text { text, .. } if text == "three"))
            && h.iter()
                .filter(|e| matches!(e, Heard::Delivered { .. }))
                .count()
                == 2
    });
    b.wait_for("the receipt of three", |h| {
        h.contains(&Heard::Delivered { id })
    });

    assert_eq!(b.texts(), ["two"]);
    assert!(
        b.trusted_numbers().is_empty(),
        "no new key exchange: B knew A already"
    );
    assert!(
        a.heard()
            .iter()
            .all(|e| !matches!(e, Heard::Undecryptable { .. } | Heard::KeyChanged { .. }))
    );
    assert!(
        b.heard()
            .iter()
            .all(|e| !matches!(e, Heard::Undecryptable { .. } | Heard::KeyChanged { .. }))
    );
}

#[test]
fn a_wrong_key_or_a_damaged_state_makes_start_refuse() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let a = Side::start("1201", port, &KEY_A, None);
    let blob = a.export();
    let mut damaged = blob.clone();
    damaged[blob.len() / 2] ^= 1;

    let wrong_key = Side::start_with("1202", port, FULL, Some(&KEY_B), Some(&blob));
    let damaged = Side::start_with("1202", port, FULL, Some(&KEY_A), Some(&damaged));
    let empty = Side::start_with("1202", port, FULL, Some(&KEY_A), Some(&[]));

    assert_eq!(wrong_key.err(), Some(WS_ERR_INVALID_ARGUMENT));
    assert_eq!(damaged.err(), Some(WS_ERR_INVALID_ARGUMENT));
    assert_eq!(empty.err(), Some(WS_ERR_INVALID_ARGUMENT));
}

#[test]
fn the_e2e_functions_refuse_what_the_header_says() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let a = Side::start("1201", port, &KEY_A, None);
    let plain = Side::start_with("1202", port, FULL, None, None).unwrap();
    let mut id = 77;
    let mut len = 0;
    let mut out = [0 as c_char; 72];

    // A phone without E2E.
    assert_eq!(plain.send_text("1201", "hi"), (WS_ERR_WRONG_STATE, 0));
    assert_eq!(plain.safety_number("1201").0, WS_ERR_WRONG_STATE);
    assert_eq!(
        unsafe { ws_e2e_export(plain.phone, ptr::null_mut(), &mut len) },
        WS_ERR_WRONG_STATE
    );
    for f in [ws_e2e_accept_identity, ws_e2e_reject_identity] {
        assert_eq!(
            unsafe { f(plain.phone, c"1201".as_ptr(), c"1".as_ptr()) },
            WS_ERR_WRONG_STATE
        );
    }
    // A phone with E2E.
    assert_eq!(a.send_text("1202", ""), (WS_ERR_INVALID_ARGUMENT, 0));
    assert_eq!(a.send_text("", "hi").0, WS_ERR_INVALID_ARGUMENT);
    assert_eq!(
        a.send_text("1202", &"x".repeat(5000)).0,
        WS_ERR_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { ws_e2e_send_text(a.phone, ptr::null(), c"hi".as_ptr(), &mut id) },
        WS_ERR_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { ws_e2e_send_text(a.phone, c"1202".as_ptr(), c"hi".as_ptr(), ptr::null_mut()) },
        WS_ERR_INVALID_ARGUMENT
    );
    assert_eq!(
        a.safety_number("1202").0,
        WS_ERR_INVALID_ARGUMENT,
        "no trusted identity yet"
    );
    assert_eq!(
        unsafe { ws_e2e_accept_identity(a.phone, c"1202".as_ptr(), c"11111".as_ptr()) },
        WS_ERR_INVALID_ARGUMENT,
        "no such identity awaits a decision"
    );
    assert_eq!(
        unsafe { ws_e2e_safety_number(a.phone, c"1202".as_ptr(), out.as_mut_ptr(), out.len()) },
        WS_ERR_INVALID_ARGUMENT
    );
    let mut needed = 1;
    let mut one = 0u8;
    assert_eq!(
        unsafe { ws_e2e_export(a.phone, &mut one, &mut needed) },
        WS_ERR_INVALID_ARGUMENT
    );
    assert_eq!(needed, a.export().len());
}

#[test]
fn a_bad_argument_to_an_e2e_function_inside_a_callback_answers_in_callback() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let a = Side::start("1201", port, &KEY_A, None);
    let b = Side::start("1202", port, &KEY_B, None);
    a.seen
        .phone
        .store(a.phone, std::sync::atomic::Ordering::SeqCst);

    assert_eq!(a.send_text("1202", "hello").0, WS_OK);
    a.wait_for("an event after the probe was armed", |h| {
        h.iter().any(|e| matches!(e, Heard::Sent { .. }))
    });
    let answers = a.seen.in_callback.lock().unwrap().clone();

    assert_eq!(answers.len(), 8, "the probe ran once: {answers:?}");
    for (what, status) in answers {
        assert_eq!(status, WS_ERR_IN_CALLBACK, "{what}");
    }
    drop(b);
}

#[test]
fn every_e2e_function_answers_not_registered_until_the_registration_has_succeeded() {
    let proxy = proxy();
    proxy.set_deaf(true);
    let port = proxy.addr().port();
    let a = Side::launch("1201", port, FULL, Some(&KEY_A), None).expect("the phone starts");
    // Long enough for the engine to be running: the phone is started, but not registered.
    thread::sleep(Duration::from_millis(500));
    assert!(!a.heard().contains(&Heard::Registered));
    let mut len = 0;
    let mut out = [0 as c_char; 72];
    assert_eq!(a.send_text("1202", "hi"), (WS_ERR_NOT_REGISTERED, 0));
    assert_eq!(a.safety_number("1202").0, WS_ERR_NOT_REGISTERED);
    assert_eq!(
        unsafe { ws_e2e_safety_number(a.phone, c"1202".as_ptr(), out.as_mut_ptr(), out.len()) },
        WS_ERR_NOT_REGISTERED
    );
    assert_eq!(
        unsafe { ws_e2e_export(a.phone, ptr::null_mut(), &mut len) },
        WS_ERR_NOT_REGISTERED
    );
    for f in [ws_e2e_accept_identity, ws_e2e_reject_identity] {
        assert_eq!(
            unsafe { f(a.phone, c"1202".as_ptr(), c"11111".as_ptr()) },
            WS_ERR_NOT_REGISTERED
        );
    }
}

#[test]
fn a_safety_number_buffer_under_72_bytes_is_refused_and_not_written() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let a = Side::start("1201", port, &KEY_A, None);
    let b = Side::start("1202", port, &KEY_B, None);
    assert_eq!(a.send_text("1202", "hi").0, WS_OK);
    b.wait_for("the text", |h| {
        h.iter().any(|e| matches!(e, Heard::Text { .. }))
    });
    a.wait_for("the trust", |h| {
        h.iter().any(|e| matches!(e, Heard::Trusted { .. }))
    });
    let mut out = [0x7f as c_char; 80];

    let short = unsafe { ws_e2e_safety_number(a.phone, c"1202".as_ptr(), out.as_mut_ptr(), 71) };
    let exact = unsafe { ws_e2e_safety_number(a.phone, c"1202".as_ptr(), out.as_mut_ptr(), 72) };

    assert_eq!(short, WS_ERR_INVALID_ARGUMENT);
    assert_eq!(exact, WS_OK);
    assert_eq!(out[71], 0, "NUL-terminated");
    assert_eq!(out[72], 0x7f, "nothing past out_len");
}

#[test]
fn a_caller_of_an_older_header_has_no_e2e_and_a_prefix_of_the_event_it_knows() {
    let proxy = proxy();
    let port = proxy.addr().port();
    // The config ends before e2e_key; the memory behind it holds a key all the same.
    let old = Side::start_with(
        "1201",
        port,
        offset_of!(WsPhoneConfig, e2e_key),
        Some(&KEY_A),
        None,
    )
    .unwrap();
    let other = Side::start("1202", port, &KEY_B, None);

    assert_eq!(old.send_text("1202", "hi"), (WS_ERR_WRONG_STATE, 0));
    assert_eq!(other.send_text("1201", "hi").0, WS_OK);
    other.wait_for("a failure or a sent", |h| {
        h.iter()
            .any(|e| matches!(e, Heard::Failed { .. } | Heard::Sent { .. }))
    });
    // The old phone has no E2E allowlist: its MESSAGE is refused, and it never saw an E2E event.
    assert!(
        other
            .heard()
            .iter()
            .any(|e| matches!(e, Heard::Failed { .. }))
    );
    assert!(old.heard().iter().all(|e| matches!(e, Heard::Registered)));
    // The fields an older WsEvent has are where they were.
    assert_eq!(
        [
            offset_of!(WsEvent, message_id),
            offset_of!(WsEvent, message_reason),
            offset_of!(WsEvent, safety_number),
            // Where the event of that header ended.
            offset_of!(WsEvent, ice_stream),
            offset_of!(WsPhoneConfig, message_types),
            offset_of!(WsPhoneConfig, e2e_key),
            offset_of!(WsPhoneConfig, e2e_state),
            offset_of!(WsPhoneConfig, e2e_state_len),
            offset_of!(WsPhoneConfig, media_encryption),
        ],
        [32, 96, 104, 112, 72, 80, 88, 96, 104]
    );
    assert_eq!(
        [
            WS_EVENT_E2E_TEXT,
            WS_EVENT_E2E_SENT,
            WS_EVENT_E2E_DELIVERED,
            WS_EVENT_E2E_FAILED,
            WS_EVENT_E2E_TRUSTED,
            WS_EVENT_E2E_KEY_CHANGED,
            WS_EVENT_E2E_UNDECRYPTABLE,
            WS_EVENT_E2E_STATE_CHANGED
        ],
        [7, 8, 9, 10, 11, 12, 13, 14]
    );
}

#[test]
fn a_plain_text_message_to_an_e2e_phone_is_still_a_message_event() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let a = Side::start("1201", port, &KEY_A, None);
    let plain = Side::start_with("1202", port, FULL, None, None).unwrap();
    let body = "plain".as_bytes();
    let mut id = 0;

    let status = unsafe {
        ws_phone_send_message(
            plain.phone,
            c"1201".as_ptr(),
            c"text/plain".as_ptr(),
            body.as_ptr(),
            body.len(),
            &mut id,
        )
    };

    assert_eq!(status, WS_OK);
    a.wait_for("the plain message", |h| {
        h.iter().any(|e| matches!(e, Heard::Plain { .. }))
    });
    assert_eq!(
        a.heard()
            .into_iter()
            .find(|e| matches!(e, Heard::Plain { .. })),
        Some(Heard::Plain {
            content_type: "text/plain".into(),
            body: body.to_vec()
        })
    );
}

#[test]
fn a_changed_identity_is_held_until_accepted_by_its_safety_number_and_then_its_text_is_told() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let a = Side::start("1201", port, &KEY_A, None);
    let b = Side::start("1202", port, &KEY_B, None);
    assert_eq!(a.send_text("1202", "first").0, WS_OK);
    b.wait_for("the first text", |h| {
        h.iter().any(|e| matches!(e, Heard::Text { .. }))
    });
    a.wait_for("its receipt", |h| {
        h.iter().any(|e| matches!(e, Heard::Delivered { .. }))
    });
    drop(b);

    // 1202 comes back with no state: a new identity, which texts first.
    let b = Side::start("1202", port, &KEY_B, None);
    assert_eq!(b.send_text("1201", "from the new identity").0, WS_OK);
    a.wait_for("the key change", |h| {
        h.iter().any(|e| matches!(e, Heard::KeyChanged { .. }))
    });
    let number = a
        .heard()
        .into_iter()
        .find_map(|e| match e {
            Heard::KeyChanged {
                safety_number,
                from,
            } => {
                assert_eq!(from, "1202@127.0.0.1");
                Some(safety_number)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(number.len(), 71);
    assert_ne!(
        Some(&number),
        a.trusted_numbers().first(),
        "another identity, another number"
    );
    assert!(a.texts().is_empty(), "no text of 1202 is told yet");
    assert_eq!(
        a.send_text("1202", "to the new identity").0,
        WS_ERR_WRONG_STATE
    );
    assert_eq!(
        unsafe { ws_e2e_accept_identity(a.phone, c"1202".as_ptr(), c"00000 00000".as_ptr()) },
        WS_ERR_INVALID_ARGUMENT
    );

    let spaced = CString::new(number.replace(' ', "  ")).unwrap();
    let status = unsafe { ws_e2e_accept_identity(a.phone, c"1202".as_ptr(), spaced.as_ptr()) };

    assert_eq!(status, WS_OK);
    a.wait_for("the held text", |h| {
        h.iter().any(|e| matches!(e, Heard::Text { .. }))
    });
    assert_eq!(a.texts(), ["from the new identity"]);
    assert_eq!(a.safety_number("1202"), (WS_OK, number));
    assert_eq!(a.send_text("1202", "to the new identity").0, WS_OK);
    b.wait_for("the answer", |h| {
        h.iter()
            .any(|e| matches!(e, Heard::Text { text, .. } if text == "to the new identity"))
    });
}

#[test]
fn a_key_change_from_an_account_that_spells_the_pbx_differently_is_accepted_by_the_bare_user() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let a = Side::start("1201", port, &KEY_A, None);
    let b = Side::start_on("1202", "localhost", port, &KEY_B);
    assert_eq!(a.send_text("1202", "first").0, WS_OK);
    b.wait_for("the first text", |h| {
        h.iter().any(|e| matches!(e, Heard::Text { .. }))
    });
    a.wait_for("its receipt", |h| {
        h.iter().any(|e| matches!(e, Heard::Delivered { .. }))
    });
    drop(b);

    let b = Side::start_on("1202", "localhost", port, &KEY_B);
    assert_eq!(b.send_text("1201", "from the new identity").0, WS_OK);
    a.wait_for("the key change", |h| {
        h.iter().any(|e| matches!(e, Heard::KeyChanged { .. }))
    });
    let number = a
        .heard()
        .into_iter()
        .find_map(|e| match e {
            Heard::KeyChanged {
                from,
                safety_number,
            } => {
                assert_eq!(from, "1202@127.0.0.1", "named at A's own domain");
                Some(safety_number)
            }
            _ => None,
        })
        .unwrap();
    let number = CString::new(number).unwrap();

    let status = unsafe { ws_e2e_accept_identity(a.phone, c"1202".as_ptr(), number.as_ptr()) };

    assert_eq!(status, WS_OK);
    a.wait_for("the held text", |h| {
        h.iter().any(|e| matches!(e, Heard::Text { .. }))
    });
}

#[test]
fn a_key_change_is_accepted_by_a_name_typed_with_another_host() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let a = Side::start("1201", port, &KEY_A, None);
    let b = Side::start_on("1202", "localhost", port, &KEY_B);
    assert_eq!(a.send_text("1202", "first").0, WS_OK);
    b.wait_for("the first text", |h| {
        h.iter().any(|e| matches!(e, Heard::Text { .. }))
    });
    a.wait_for("its receipt", |h| {
        h.iter().any(|e| matches!(e, Heard::Delivered { .. }))
    });
    drop(b);

    let b = Side::start_on("1202", "localhost", port, &KEY_B);
    assert_eq!(b.send_text("1201", "from the new identity").0, WS_OK);
    a.wait_for("the key change", |h| {
        h.iter().any(|e| matches!(e, Heard::KeyChanged { .. }))
    });
    let number = a
        .heard()
        .into_iter()
        .find_map(|e| match e {
            Heard::KeyChanged {
                from,
                safety_number,
            } => {
                assert_eq!(from, "1202@127.0.0.1", "named at A's own domain");
                Some(safety_number)
            }
            _ => None,
        })
        .unwrap();
    let number = CString::new(number).unwrap();

    let status = unsafe {
        ws_e2e_accept_identity(a.phone, c"1202@elsewhere.test".as_ptr(), number.as_ptr())
    };

    assert_eq!(status, WS_OK);
    a.wait_for("the held text", |h| {
        h.iter().any(|e| matches!(e, Heard::Text { .. }))
    });
}
