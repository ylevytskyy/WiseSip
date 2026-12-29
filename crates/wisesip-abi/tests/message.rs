//! Messages through the exported C functions only, on a `TestProxy`: two phones, one sends.
//! The harness here keeps its own copy of the message part of each event (the pointers are valid
//! for the callback only).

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

const WAIT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq)]
enum Heard {
    Registered,
    Sent {
        id: u64,
        status: i32,
    },
    Failed {
        id: u64,
        status: i32,
        reason: String,
    },
    Received {
        from: String,
        display_name: Option<String>,
        content_type: String,
        body: Vec<u8>,
        date: Option<String>,
    },
}

#[derive(Default)]
struct Seen {
    heard: Mutex<Vec<Heard>>,
    /// The kinds of all events, in order.
    kinds: Mutex<Vec<i32>>,
}

unsafe fn opt(pointer: *const c_char) -> Option<String> {
    (!pointer.is_null()).then(|| {
        unsafe { CStr::from_ptr(pointer) }
            .to_str()
            .unwrap()
            .to_string()
    })
}

unsafe extern "C" fn on_event(context: *mut c_void, event: *const WsEvent) {
    let seen = unsafe { &*(context as *const Seen) };
    let event = unsafe { &*event };
    seen.kinds.lock().unwrap().push(event.kind);
    let heard = match event.kind {
        WS_EVENT_REGISTRATION if unsafe { (*event.registration).state } == WS_REG_REGISTERED => {
            Heard::Registered
        }
        WS_EVENT_MESSAGE_SENT => Heard::Sent {
            id: event.message_id,
            status: event.message_status,
        },
        WS_EVENT_MESSAGE_FAILED => Heard::Failed {
            id: event.message_id,
            status: event.message_status,
            reason: unsafe { opt(event.message_reason) }.unwrap(),
        },
        WS_EVENT_MESSAGE_RECEIVED => Heard::Received {
            from: unsafe { opt(event.from) }.unwrap(),
            display_name: unsafe { opt(event.display_name) },
            content_type: unsafe { opt(event.content_type) }.unwrap(),
            body: unsafe { std::slice::from_raw_parts(event.body, event.body_len) }.to_vec(),
            date: unsafe { opt(event.date) },
        },
        _ => return,
    };
    seen.heard.lock().unwrap().push(heard);
}

struct Side {
    phone: *mut WsPhone,
    seen: Arc<Seen>,
}

unsafe impl Send for Side {}

impl Side {
    /// A phone on the proxy whose config is `config_size` bytes long and, when its struct reaches
    /// that far, accepts `types`.
    fn start(user: &str, port: u16, config_size: usize, types: Option<&str>) -> Side {
        let seen: Arc<Seen> = Arc::default();
        let (user, password, domain) = (
            CString::new(user).unwrap(),
            CString::new("secret").unwrap(),
            CString::new("127.0.0.1").unwrap(),
        );
        let types = types.map(|t| CString::new(t).unwrap());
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
            message_types: types.as_ref().map_or(ptr::null(), |t| t.as_ptr()),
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
        side.wait_for("the registration", |h| h.contains(&Heard::Registered));
        side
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

    fn send(&self, target: &str, content_type: &str, body: &[u8]) -> (WsStatus, u64) {
        let (target, content_type) = (
            CString::new(target).unwrap(),
            CString::new(content_type).unwrap(),
        );
        let mut id = 77;
        let status = unsafe {
            ws_phone_send_message(
                self.phone,
                target.as_ptr(),
                content_type.as_ptr(),
                body.as_ptr(),
                body.len(),
                &mut id,
            )
        };
        (status, id)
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

const FULL: usize = size_of::<WsPhoneConfig>();

#[test]
fn a_message_with_cyrillic_and_an_emoji_reaches_the_other_phone_byte_for_byte() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let (a, b) = (
        Side::start("1001", port, FULL, None),
        Side::start("1003", port, FULL, None),
    );
    let body = "привіт 👋".as_bytes();

    let (status, id) = a.send("1003", "text/plain; charset=UTF-8", body);

    assert_eq!(status, WS_OK);
    a.wait_for("the outcome", |h| {
        h.contains(&Heard::Sent { id, status: 200 })
    });
    b.wait_for("the message", |h| {
        h.iter().any(|e| matches!(e, Heard::Received { .. }))
    });
    let received: Vec<_> = b
        .heard()
        .into_iter()
        .filter_map(|e| match e {
            Heard::Received {
                content_type, body, ..
            } => Some((content_type, body)),
            _ => None,
        })
        .collect();
    assert_eq!(
        received,
        [("text/plain; charset=UTF-8".to_string(), body.to_vec())]
    );
}

fn message_kinds(side: &Side) -> Vec<i32> {
    let kinds = side.seen.kinds.lock().unwrap();
    kinds
        .iter()
        .copied()
        .filter(|k| {
            [
                WS_EVENT_MESSAGE_SENT,
                WS_EVENT_MESSAGE_FAILED,
                WS_EVENT_MESSAGE_RECEIVED,
            ]
            .contains(k)
        })
        .collect()
}

#[test]
fn a_null_target_or_an_empty_body_is_refused_and_nothing_is_sent_or_told() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let a = Side::start("1001", port, FULL, None);
    let content_type = c"text/plain";
    let body = b"hi";
    let mut id = 77;

    let null_target = unsafe {
        ws_phone_send_message(
            a.phone,
            ptr::null(),
            content_type.as_ptr(),
            body.as_ptr(),
            body.len(),
            &mut id,
        )
    };
    let (empty_body, _) = a.send("1003", "text/plain", b"");

    assert_eq!(null_target, WS_ERR_INVALID_ARGUMENT);
    assert_eq!(empty_body, WS_ERR_INVALID_ARGUMENT);
    thread::sleep(Duration::from_millis(300));
    assert_eq!(message_kinds(&a), Vec::<i32>::new());
    assert!(
        !proxy.received().iter().any(|r| r.starts_with("MESSAGE ")),
        "a MESSAGE reached the proxy: {:?}",
        proxy.received()
    );
}

/// The refusals A was told of, in order.
fn refusals(side: &Side) -> Vec<i32> {
    side.heard()
        .iter()
        .filter_map(|e| match e {
            Heard::Failed { status, .. } => Some(*status),
            _ => None,
        })
        .collect()
}

#[test]
fn a_phone_of_an_old_caller_takes_no_message_and_a_new_one_takes_what_it_lists() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let a = Side::start("1001", port, FULL, None);
    // B's struct ends before message_types, which is set in the memory behind it all the same.
    let old = Side::start(
        "1003",
        port,
        offset_of!(WsPhoneConfig, message_types),
        Some("application/json"),
    );
    let listed = Side::start("1004", port, FULL, Some("application/json, Text/Plain;q=1"));

    a.send("1003", "application/json", b"{}");
    a.send("1003", "text/plain", b"plain");
    a.send("1004", "application/json", b"{}");
    a.wait_for("three outcomes", |h| {
        h.iter()
            .filter(|e| matches!(e, Heard::Sent { .. } | Heard::Failed { .. }))
            .count()
            == 3
    });

    // The old caller's phone refuses both of its messages; the listed one takes its JSON.
    assert_eq!(refusals(&a), [415, 415]);
    let types_of = |side: &Side| -> Vec<String> {
        side.heard()
            .into_iter()
            .filter_map(|e| match e {
                Heard::Received { content_type, .. } => Some(content_type),
                _ => None,
            })
            .collect()
    };
    assert_eq!(types_of(&old), Vec::<String>::new());
    assert_eq!(types_of(&listed), ["application/json"]);
}

/// The numbers the C compiler gives the appended fields of wisesip.h (checked with `cc`, since
/// tests/layout.c lists only the fields of the first release of the header).
#[test]
fn the_appended_fields_sit_where_the_header_puts_them() {
    let rust = [
        offset_of!(WsEvent, message_id),
        offset_of!(WsEvent, from),
        offset_of!(WsEvent, display_name),
        offset_of!(WsEvent, content_type),
        offset_of!(WsEvent, body),
        offset_of!(WsEvent, body_len),
        offset_of!(WsEvent, date),
        offset_of!(WsEvent, message_status),
        offset_of!(WsEvent, message_reserved),
        offset_of!(WsEvent, message_reason),
        // Where the event of that header ended, and below, the configuration.
        offset_of!(WsEvent, ice_stream),
        offset_of!(WsPhoneConfig, message_types),
        offset_of!(WsPhoneConfig, media_encryption),
        offset_of!(WsPhoneConfig, key_exchange),
        offset_of!(WsPhoneConfig, ice),
    ];
    assert_eq!(
        rust,
        [
            32, 40, 48, 56, 64, 72, 80, 88, 92, 96, 112, 72, 104, 108, 112
        ]
    );
    assert_eq!(
        [
            WS_EVENT_MESSAGE_SENT,
            WS_EVENT_MESSAGE_FAILED,
            WS_EVENT_MESSAGE_RECEIVED
        ],
        [4, 5, 6]
    );
}
