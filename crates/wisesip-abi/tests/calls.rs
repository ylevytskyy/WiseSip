//! Phones driven through the exported functions only, on a `TestProxy`: what the events say and
//! what the commands answer.

mod common;

use common::*;
use wisesip::types::*;
use wisesip::*;
use wisesip_testproxy::TestProxy;

fn proxy() -> TestProxy {
    TestProxy::start(0).expect("the test proxy starts")
}

#[test]
fn a_video_call_tells_each_change_with_the_call_as_it_is() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let (mut a, mut b) = (Side::start("1001", port), Side::start("1003", port));
    a.wait_registered();
    b.wait_registered();
    for side in [&a, &b] {
        // The tone and the synthetic camera.
        assert_eq!(unsafe { ws_phone_set_inputs(side.phone, 1, 1) }, WS_OK);
    }

    let (status, a_id) = a.dial("1003", true);
    assert_eq!(status, WS_OK);
    assert_eq!(a_id, 1);
    let created = b.wait_change(WS_CHANGE_CREATED);
    let b_id = created.call.as_ref().unwrap().id;
    assert_eq!(b_id, 1);
    assert_eq!(unsafe { ws_call_answer(b.phone, b_id, true) }, WS_OK);
    a.wait_change(WS_CHANGE_ANSWERED);
    b.wait_change(WS_CHANGE_ANSWERED);

    assert_eq!(unsafe { ws_call_hold(a.phone, a_id) }, WS_OK);
    a.wait_change(WS_CHANGE_HELD);
    b.wait_change(WS_CHANGE_REMOTE_HELD);
    assert_eq!(unsafe { ws_call_resume(a.phone, a_id) }, WS_OK);
    a.wait_change(WS_CHANGE_RESUMED);
    b.wait_change(WS_CHANGE_REMOTE_RESUMED);
    assert_eq!(a.dtmf(a_id, "12#"), WS_OK);
    assert_eq!(unsafe { ws_call_hang_up(a.phone, a_id) }, WS_OK);
    a.wait_change(WS_CHANGE_ENDED);
    b.wait_change(WS_CHANGE_ENDED);

    // RINGING may be skipped; when it comes it is the second.
    let mut a_changes = a.changes();
    if a_changes.get(1) == Some(&WS_CHANGE_RINGING) {
        a_changes.remove(1);
    }
    assert_eq!(
        a_changes,
        [
            WS_CHANGE_CREATED,
            WS_CHANGE_ANSWERED,
            WS_CHANGE_HELD,
            WS_CHANGE_RESUMED,
            WS_CHANGE_ENDED
        ]
    );
    assert_eq!(
        b.changes(),
        [
            WS_CHANGE_CREATED,
            WS_CHANGE_ANSWERED,
            WS_CHANGE_REMOTE_HELD,
            WS_CHANGE_REMOTE_RESUMED,
            WS_CHANGE_ENDED
        ]
    );

    // The call as each event of A and B says it: (change, state, held, remote_held, answered, end).
    let snapshot = |events: &[Logged], change: i32| {
        let call = events
            .iter()
            .find(|e| e.change == change)
            .and_then(|e| e.call.clone())
            .unwrap();
        (
            call.state,
            call.held,
            call.remote_held,
            call.answered,
            call.end,
        )
    };
    let (a_events, b_events) = (a.call_events(), b.call_events());
    assert_eq!(
        snapshot(&a_events, WS_CHANGE_CREATED),
        (WS_CALL_CALLING, 0, 0, 0, 0)
    );
    assert_eq!(
        snapshot(&a_events, WS_CHANGE_ANSWERED),
        (WS_CALL_ACTIVE, 0, 0, 1, 0)
    );
    assert_eq!(
        snapshot(&a_events, WS_CHANGE_HELD),
        (WS_CALL_ACTIVE, 1, 0, 1, 0)
    );
    assert_eq!(
        snapshot(&a_events, WS_CHANGE_RESUMED),
        (WS_CALL_ACTIVE, 0, 0, 1, 0)
    );
    assert_eq!(
        snapshot(&a_events, WS_CHANGE_ENDED),
        (WS_CALL_ENDED, 0, 0, 1, WS_END_LOCAL_HANGUP)
    );
    assert_eq!(
        snapshot(&b_events, WS_CHANGE_CREATED),
        (WS_CALL_INCOMING, 0, 0, 0, 0)
    );
    assert_eq!(
        snapshot(&b_events, WS_CHANGE_ANSWERED),
        (WS_CALL_ACTIVE, 0, 0, 1, 0)
    );
    assert_eq!(
        snapshot(&b_events, WS_CHANGE_REMOTE_HELD),
        (WS_CALL_ACTIVE, 0, 1, 1, 0)
    );
    assert_eq!(
        snapshot(&b_events, WS_CHANGE_REMOTE_RESUMED),
        (WS_CALL_ACTIVE, 0, 0, 1, 0)
    );
    assert_eq!(
        snapshot(&b_events, WS_CHANGE_ENDED),
        (WS_CALL_ENDED, 0, 0, 1, WS_END_REMOTE_HANGUP)
    );

    // The rest of the snapshots: ids, directions, video, the far end, the Call-ID, the words.
    let a_created = a_events[0].call.clone().unwrap();
    let b_created = created.call.clone().unwrap();
    assert_eq!((a_created.id, a_created.direction), (a_id, WS_OUTGOING));
    assert_eq!((b_created.id, b_created.direction), (b_id, WS_INCOMING));
    assert_eq!(a_created.video, 1);
    assert_eq!(b_created.video, 1);
    assert_eq!(a_created.remote, "1003");
    assert!(b_created.remote.contains("1001"), "{}", b_created.remote);
    assert!(!a_created.sip_call_id.is_empty());
    assert_eq!(a_created.sip_call_id, b_created.sip_call_id);
    for event in a_events.iter().chain(&b_events) {
        let call = event.call.as_ref().unwrap();
        assert_eq!(event.struct_size as usize, size_of::<WsEvent>());
        if event.change == WS_CHANGE_ENDED {
            assert!(!call.reason.is_empty());
            assert!(call.report.starts_with("ENDED "), "{}", call.report);
            assert_eq!(call.video, 1);
        } else {
            assert_eq!((call.reason.as_str(), call.report.as_str()), ("", ""));
        }
    }

    // Every event says the registration is up, and only a call event has a call.
    for event in a.log().iter().chain(&b.log()) {
        assert_eq!(event.registration.state, WS_REG_REGISTERED, "{event:?}");
        assert_eq!(
            event.call.is_some(),
            event.kind == WS_EVENT_CALL,
            "{event:?}"
        );
    }
    assert_eq!(a.stop(), WS_OK);
    assert_eq!(b.stop(), WS_OK);
}

/// The answers of a test, each with what it was asked, so that one run shows every wrong row.
#[derive(Default)]
struct Rows(Vec<String>);

impl Rows {
    fn row(&mut self, what: &str, got: WsStatus, want: WsStatus) {
        if got != want {
            self.0.push(format!("{what}: got {got}, want {want}"));
        }
    }

    /// Every command on a call of `side`, as `(name, answer)`.
    fn commands(&mut self, state: &str, side: &Side, call: WsCallId, want: [(&str, WsStatus); 6]) {
        let p = side.phone;
        let answers = [
            ("answer", unsafe { ws_call_answer(p, call, true) }),
            ("decline", unsafe { ws_call_decline(p, call) }),
            ("hold", unsafe { ws_call_hold(p, call) }),
            ("resume", unsafe { ws_call_resume(p, call) }),
            ("dtmf 5", side.dtmf(call, "5")),
            ("dtmf 1x", side.dtmf(call, "1x")),
        ];
        for ((name, got), (want_name, want)) in answers.into_iter().zip(want) {
            assert_eq!(name, want_name);
            self.row(&format!("{name} in {state}"), got, want);
        }
    }

    fn finish(self) {
        assert!(self.0.is_empty(), "wrong answers:\n{}", self.0.join("\n"));
    }
}

#[test]
fn every_command_answers_the_row_of_its_table_in_the_order_written() {
    let proxy = proxy();
    let port = proxy.addr().port();
    let mut rows = Rows::default();

    // While registering (a proxy that hears nothing): not registered, even for an empty target;
    // no call exists.
    proxy.set_deaf(true);
    let mut registering = Side::start("1005", port);
    rows.row(
        "dial while registering",
        registering.dial("1003", true).0,
        WS_ERR_NOT_REGISTERED,
    );
    rows.row(
        "dial empty while registering",
        registering.dial("", true).0,
        WS_ERR_NOT_REGISTERED,
    );
    rows.commands(
        "registering",
        &registering,
        1,
        [
            ("answer", WS_ERR_NO_SUCH_CALL),
            ("decline", WS_ERR_NO_SUCH_CALL),
            ("hold", WS_ERR_NO_SUCH_CALL),
            ("resume", WS_ERR_NO_SUCH_CALL),
            ("dtmf 5", WS_ERR_NO_SUCH_CALL),
            ("dtmf 1x", WS_ERR_NO_SUCH_CALL),
        ],
    );
    rows.row(
        "hang up while registering",
        unsafe { ws_call_hang_up(registering.phone, 1) },
        WS_ERR_NO_SUCH_CALL,
    );
    assert_eq!(registering.stop(), WS_OK);
    proxy.set_deaf(false);

    // A refused registration: the phone has stopped.
    let mut failed = Side::start("9001", port);
    failed.wait_stopped();
    rows.row(
        "dial when failed",
        failed.dial("1003", true).0,
        WS_ERR_STOPPED,
    );
    rows.row(
        "dial empty when failed",
        failed.dial("", true).0,
        WS_ERR_STOPPED,
    );
    rows.row(
        "hang up when failed",
        unsafe { ws_call_hang_up(failed.phone, 1) },
        WS_ERR_NO_SUCH_CALL,
    );
    assert_eq!(failed.stop(), WS_OK);

    let (mut a, mut b) = (Side::start("1001", port), Side::start("1003", port));
    a.wait_registered();
    b.wait_registered();
    for side in [&a, &b] {
        assert_eq!(unsafe { ws_phone_set_inputs(side.phone, 1, 1) }, WS_OK);
    }

    // Registered, no call.
    rows.row("dial empty", a.dial("", true).0, WS_ERR_INVALID_ARGUMENT);
    rows.row(
        "dial with a control character",
        a.dial("10\n03", true).0,
        WS_ERR_INVALID_ARGUMENT,
    );
    rows.commands(
        "no call",
        &a,
        1,
        [
            ("answer", WS_ERR_NO_SUCH_CALL),
            ("decline", WS_ERR_NO_SUCH_CALL),
            ("hold", WS_ERR_NO_SUCH_CALL),
            ("resume", WS_ERR_NO_SUCH_CALL),
            ("dtmf 5", WS_ERR_NO_SUCH_CALL),
            ("dtmf 1x", WS_ERR_NO_SUCH_CALL),
        ],
    );
    rows.row(
        "hang up with no call",
        unsafe { ws_call_hang_up(a.phone, 1) },
        WS_ERR_NO_SUCH_CALL,
    );

    // A rings out at B, which has it ringing: the same answers in each, and a dial is busy
    // whatever its target.
    let (status, a_id) = a.dial("1003", true);
    assert_eq!(status, WS_OK);
    let b_id = b.wait_change(WS_CHANGE_CREATED).call.unwrap().id;
    let wrong = [
        ("answer", WS_ERR_WRONG_STATE),
        ("decline", WS_ERR_WRONG_STATE),
        ("hold", WS_ERR_WRONG_STATE),
        ("resume", WS_ERR_WRONG_STATE),
        ("dtmf 5", WS_ERR_WRONG_STATE),
        ("dtmf 1x", WS_ERR_WRONG_STATE),
    ];
    rows.commands("outgoing, not answered", &a, a_id, wrong);
    rows.row("dial while calling", a.dial("1003", true).0, WS_ERR_BUSY);
    rows.row("dial empty while calling", a.dial("", true).0, WS_ERR_BUSY);
    rows.row(
        "an unknown id while calling",
        unsafe { ws_call_hold(a.phone, a_id + 50) },
        WS_ERR_NO_SUCH_CALL,
    );
    // Everything but answer and decline is wrong at B while its call rings.
    rows.row("dial empty while ringing", b.dial("", true).0, WS_ERR_BUSY);
    for (name, got) in [
        ("hold", unsafe { ws_call_hold(b.phone, b_id) }),
        ("resume", unsafe { ws_call_resume(b.phone, b_id) }),
        ("dtmf 5", b.dtmf(b_id, "5")),
        ("dtmf 1x", b.dtmf(b_id, "1x")),
    ] {
        rows.row(
            &format!("{name} while ringing here"),
            got,
            WS_ERR_WRONG_STATE,
        );
    }

    // Answered.
    rows.row(
        "answer ringing",
        unsafe { ws_call_answer(b.phone, b_id, true) },
        WS_OK,
    );
    a.wait_change(WS_CHANGE_ANSWERED);
    b.wait_change(WS_CHANGE_ANSWERED);
    // The commands at A, whose hold goes out and is let be accepted before the next one is asked.
    rows.commands(
        "active at A",
        &a,
        a_id,
        [
            ("answer", WS_ERR_WRONG_STATE),
            ("decline", WS_ERR_WRONG_STATE),
            ("hold", WS_OK),
            ("resume", WS_ERR_WRONG_STATE),
            ("dtmf 5", WS_OK),
            ("dtmf 1x", WS_ERR_INVALID_ARGUMENT),
        ],
    );
    a.wait_change(WS_CHANGE_HELD);
    rows.row(
        "hold twice",
        unsafe { ws_call_hold(a.phone, a_id) },
        WS_ERR_WRONG_STATE,
    );
    rows.row("dtmf empty", a.dtmf(a_id, ""), WS_ERR_INVALID_ARGUMENT);
    rows.row("dtmf E", a.dtmf(a_id, "E"), WS_ERR_INVALID_ARGUMENT);
    rows.row(
        "dtmf every character while held by us",
        a.dtmf(a_id, "0123456789*#ABCD"),
        WS_OK,
    );
    rows.row("resume", unsafe { ws_call_resume(a.phone, a_id) }, WS_OK);
    a.wait_change(WS_CHANGE_RESUMED);
    rows.row("dial empty while active", b.dial("", true).0, WS_ERR_BUSY);
    rows.row("hang up", unsafe { ws_call_hang_up(a.phone, a_id) }, WS_OK);
    a.wait_change(WS_CHANGE_ENDED);
    b.wait_change(WS_CHANGE_ENDED);
    rows.row(
        "hang up an ended call",
        unsafe { ws_call_hang_up(a.phone, a_id) },
        WS_ERR_NO_SUCH_CALL,
    );

    // A second call, declined by B: the id is not reused, and the ends are those of the table.
    let (status, second) = a.dial("1003", false);
    rows.row("dial again", status, WS_OK);
    assert_eq!(second, a_id + 1);
    b.wait_for("a second call to ring", |log| {
        log.iter().filter(|e| e.change == WS_CHANGE_CREATED).count() == 2
    });
    rows.row(
        "decline",
        unsafe { ws_call_decline(b.phone, b_id + 1) },
        WS_OK,
    );
    a.wait_for("the second call to end", |log| {
        log.iter().filter(|e| e.change == WS_CHANGE_ENDED).count() == 2
    });
    b.wait_for("the second call to end", |log| {
        log.iter().filter(|e| e.change == WS_CHANGE_ENDED).count() == 2
    });
    let ends = |side: &Side| side.call_events().last().unwrap().call.clone().unwrap().end;
    rows.row(
        "the end of the declined call at A",
        ends(&a),
        WS_END_DECLINED,
    );
    rows.row(
        "the end of the declined call at B",
        ends(&b),
        WS_END_LOCAL_DECLINED,
    );
    assert_eq!(a.stop(), WS_OK);
    assert_eq!(b.stop(), WS_OK);
    rows.finish();
}

unsafe extern "C" fn ignore(_: *mut std::ffi::c_void, _: *const WsEvent) {}

#[test]
fn a_start_or_a_dial_with_a_bad_argument_is_refused_and_leaves_its_output_empty() {
    use std::{
        ffi::{CString, c_char},
        ptr,
    };
    let proxy = proxy();
    let (user, password, domain) = (
        CString::new("1001").unwrap(),
        CString::new("secret").unwrap(),
        CString::new("127.0.0.1").unwrap(),
    );
    let not_utf8 = CString::new(vec![0xFFu8, b'x']).unwrap();
    let good_config = WsPhoneConfig {
        struct_size: size_of::<WsPhoneConfig>() as u32,
        transport: WS_TRANSPORT_UDP,
        user: user.as_ptr(),
        password: password.as_ptr(),
        domain: domain.as_ptr(),
        port: proxy.addr().port(),
        reserved: 0,
        playback_rate: 0,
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
    let good_callbacks = WsCallbacks {
        struct_size: size_of::<WsCallbacks>() as u32,
        reserved: 0,
        context: ptr::null_mut(),
        on_event: Some(ignore),
        on_audio: None,
        on_video: None,
    };
    let config = |change: &dyn Fn(&mut WsPhoneConfig)| {
        let mut config = WsPhoneConfig { ..good_config };
        change(&mut config);
        config
    };
    let short = config(&|c| c.struct_size = 4);
    let null_user = config(&|c| c.user = ptr::null());
    let bad_domain = config(&|c| c.domain = not_utf8.as_ptr());
    let bad_proxy = config(&|c| c.outbound_proxy = not_utf8.as_ptr());
    let odd_transport = config(&|c| c.transport = 7);
    let no_event = WsCallbacks {
        on_event: None,
        ..good_callbacks
    };
    let short_callbacks = WsCallbacks {
        struct_size: 4,
        ..good_callbacks
    };

    let mut rows = Rows::default();
    let mut start = |what: &str,
                     config: *const WsPhoneConfig,
                     callbacks: *const WsCallbacks,
                     want: WsStatus| {
        let mut out = ptr::dangling_mut::<WsPhone>();
        let got = unsafe { ws_phone_start(config, callbacks, &mut out) };
        rows.row(what, got, want);
        if !out.is_null() {
            rows.0.push(format!("{what}: *out is not NULL"));
            if got == WS_OK {
                unsafe { ws_phone_stop(out) };
            }
        }
    };
    start(
        "NULL config",
        ptr::null(),
        &good_callbacks,
        WS_ERR_INVALID_ARGUMENT,
    );
    start(
        "NULL callbacks",
        &good_config,
        ptr::null(),
        WS_ERR_INVALID_ARGUMENT,
    );
    start(
        "config of 4 bytes",
        &short,
        &good_callbacks,
        WS_ERR_INVALID_ARGUMENT,
    );
    start(
        "callbacks of 4 bytes",
        &good_config,
        &short_callbacks,
        WS_ERR_INVALID_ARGUMENT,
    );
    start(
        "NULL on_event",
        &good_config,
        &no_event,
        WS_ERR_INVALID_ARGUMENT,
    );
    start(
        "NULL user",
        &null_user,
        &good_callbacks,
        WS_ERR_INVALID_ARGUMENT,
    );
    start(
        "domain not UTF-8",
        &bad_domain,
        &good_callbacks,
        WS_ERR_INVALID_ARGUMENT,
    );
    start(
        "proxy not UTF-8",
        &bad_proxy,
        &good_callbacks,
        WS_ERR_INVALID_ARGUMENT,
    );
    start(
        "transport 7",
        &odd_transport,
        &good_callbacks,
        WS_ERR_UNSUPPORTED,
    );
    rows.row(
        "NULL out",
        unsafe { ws_phone_start(&good_config, &good_callbacks, ptr::null_mut()) },
        WS_ERR_INVALID_ARGUMENT,
    );

    let mut phone = Side::start("1001", proxy.addr().port());
    phone.wait_registered();
    let target = CString::new("1003").unwrap();
    let dial = |phone: *mut WsPhone, target: *const c_char, out: *mut WsCallId| unsafe {
        ws_phone_dial(phone, target, true, out)
    };
    let mut out: WsCallId = 77;
    rows.row(
        "dial NULL target",
        dial(phone.phone, ptr::null(), &mut out),
        WS_ERR_INVALID_ARGUMENT,
    );
    rows.row("*out_call of a refused dial", out as i32, 0);
    out = 77;
    rows.row(
        "dial target not UTF-8",
        dial(phone.phone, not_utf8.as_ptr(), &mut out),
        WS_ERR_INVALID_ARGUMENT,
    );
    rows.row("*out_call of a refused dial", out as i32, 0);
    rows.row(
        "dial NULL out_call",
        dial(phone.phone, target.as_ptr(), ptr::null_mut()),
        WS_ERR_INVALID_ARGUMENT,
    );
    rows.row(
        "dial on a NULL phone",
        dial(ptr::null_mut(), target.as_ptr(), &mut out),
        WS_ERR_INVALID_ARGUMENT,
    );
    rows.row("no call was made", phone.call_events().len() as i32, 0);
    rows.row(
        "stop NULL",
        unsafe { ws_phone_stop(ptr::null_mut()) },
        WS_ERR_INVALID_ARGUMENT,
    );
    rows.row(
        "inputs: audio 7",
        unsafe { ws_phone_set_inputs(phone.phone, 7, 0) },
        WS_ERR_INVALID_ARGUMENT,
    );
    rows.row(
        "inputs: video 2",
        unsafe { ws_phone_set_inputs(phone.phone, 0, 2) },
        WS_ERR_INVALID_ARGUMENT,
    );
    rows.row(
        "mute",
        unsafe { ws_phone_set_muted(phone.phone, true) },
        WS_OK,
    );
    rows.row(
        "camera off",
        unsafe { ws_phone_set_camera_enabled(phone.phone, false) },
        WS_OK,
    );
    rows.row(
        "mute NULL",
        unsafe { ws_phone_set_muted(ptr::null_mut(), true) },
        WS_ERR_INVALID_ARGUMENT,
    );
    assert_eq!(phone.stop(), WS_OK);
    rows.finish();
}

#[test]
fn a_refused_registration_is_told_and_then_the_phone_stops() {
    let proxy = proxy();
    let mut phone = Side::start("9001", proxy.addr().port());
    phone.wait_stopped();

    let log = phone.log();
    assert_eq!(log.len(), 2, "{log:#?}");
    assert_eq!(log[0].kind, WS_EVENT_REGISTRATION);
    assert_eq!(log[0].registration.state, WS_REG_FAILED);
    assert_eq!(log[0].registration.sip_status, 403);
    assert!(!log[0].registration.reason.is_empty());
    assert_eq!((log[0].change, log[0].call.is_none()), (0, true));
    assert_eq!(log[1].kind, WS_EVENT_STOPPED);
    assert!(log[1].call.is_none());
    assert_eq!(phone.stop(), WS_OK);
}

#[test]
fn stop_inside_a_callback_is_refused_and_stop_outside_ends_the_call_and_silences_the_phone() {
    use std::{sync::atomic::Ordering, thread, time::Duration};
    let proxy = proxy();
    let port = proxy.addr().port();
    let (mut a, mut b) = (Side::start("1001", port), Side::start("1003", port));
    a.wait_registered();
    b.wait_registered();
    let (status, a_id) = a.dial("1003", true);
    assert_eq!(status, WS_OK);
    let b_id = b.wait_change(WS_CHANGE_CREATED).call.unwrap().id;
    assert_eq!(unsafe { ws_call_answer(b.phone, b_id, true) }, WS_OK);
    a.wait_change(WS_CHANGE_ANSWERED);

    // The next event of A makes its callback call `ws_phone_stop`: the hold's.
    a.seen.stop_answer.store(-1, Ordering::SeqCst);
    a.seen.stop_in_callback.store(true, Ordering::SeqCst);
    assert_eq!(unsafe { ws_call_hold(a.phone, a_id) }, WS_OK);
    a.wait_change(WS_CHANGE_HELD);
    a.wait_for("the callback's answer", |_| {
        a.seen.stop_answer.load(Ordering::SeqCst) != -1
    });
    assert_eq!(
        a.seen.stop_answer.load(Ordering::SeqCst),
        WS_ERR_IN_CALLBACK
    );
    // The phone still works.
    assert_eq!(unsafe { ws_call_resume(a.phone, a_id) }, WS_OK);
    a.wait_change(WS_CHANGE_RESUMED);

    assert_eq!(a.stop(), WS_OK);
    let log = a.log();
    let last = log.last().unwrap();
    assert_eq!(last.kind, WS_EVENT_STOPPED);
    let call_events = a.call_events();
    let ended = call_events.last().unwrap();
    assert_eq!(ended.change, WS_CHANGE_ENDED);
    assert_eq!(ended.call.as_ref().unwrap().end, WS_END_PHONE_STOPPED);
    let ends = call_events
        .iter()
        .filter(|e| e.change == WS_CHANGE_ENDED)
        .count();
    assert_eq!(ends, 1);
    let count = log.len();
    thread::sleep(Duration::from_millis(500));
    assert_eq!(a.log().len(), count, "an event arrived after the stop");
    assert_eq!(b.stop(), WS_OK);
}

#[test]
fn stop_called_from_a_thread_of_a_tokio_runtime_returns_and_does_not_abort() {
    let proxy = proxy();
    let mut phone = Side::start("1001", proxy.addr().port());
    phone.wait_registered();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a tokio runtime");
    let status = runtime.block_on(async { phone.stop() });
    assert_eq!(status, WS_OK);
}

/// Where a network has IPv6 only, a socket of IPv4 leads nowhere.
#[test]
fn over_udp_the_phone_gets_to_a_server_of_either_family() {
    let mut tried = 0;
    for bind in ["127.0.0.1:0", "[::1]:0"] {
        let Some(registrar) = udp_registrar(bind) else {
            eprintln!("no {bind} on this machine");
            continue;
        };
        tried += 1;
        let proxy = registrar.to_string();
        let mut phone = Side::start_with(&Config {
            user: "1001",
            domain: "pbx.invalid",
            port: 0,
            transport: WS_TRANSPORT_UDP,
            outbound_proxy: Some(&proxy),
            ca_file: None,
            media_encryption: WS_MEDIA_ENCRYPTION_OFF,
            key_exchange: WS_KEY_EXCHANGE_SDES,
        });
        phone.wait_registered();
        assert_eq!(phone.stop(), WS_OK);
    }
    assert!(tried >= 1, "no loopback address to listen on");
}

#[test]
fn over_tcp_the_phone_connects_to_the_outbound_proxy_and_names_the_domain() {
    // The domain does not resolve: only the outbound proxy can be where the phone connects.
    // `[::1]` is tried too, where the machine has it.
    let mut tried = 0;
    for bind in ["127.0.0.1:0", "[::1]:0"] {
        let Some(registrar) = TcpRegistrar::start(bind) else {
            eprintln!("no {bind} on this machine");
            continue;
        };
        tried += 1;
        let proxy = registrar.addr.to_string();
        let mut phone = Side::start_with(&Config {
            user: "1001",
            domain: "pbx.invalid",
            port: 0,
            transport: WS_TRANSPORT_TCP,
            outbound_proxy: Some(&proxy),
            ca_file: None,
            media_encryption: WS_MEDIA_ENCRYPTION_OFF,
            key_exchange: WS_KEY_EXCHANGE_SDES,
        });
        phone.wait_for(&format!("a registration over TCP at {proxy}"), |log| {
            log.iter()
                .any(|e| e.registration.state == WS_REG_REGISTERED)
        });
        let first = registrar.received.lock().unwrap()[0].clone();
        assert!(
            first.starts_with("REGISTER sip:pbx.invalid SIP/2.0"),
            "{first}"
        );
        assert!(first.contains("Via: SIP/2.0/TCP"), "{first}");
        let from = first.lines().find(|l| l.starts_with("From:")).unwrap();
        assert!(from.contains("1001@pbx.invalid"), "{from}");
        assert_eq!(phone.stop(), WS_OK);
    }
    assert!(tried >= 1, "no loopback address to listen on");
}
