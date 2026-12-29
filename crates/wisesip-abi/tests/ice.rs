//! ICE through the C functions only: the setting, the servers and their replacement. What a phone was
//! told to do is seen in the offer that it sends, and in what a scripted TURN server was asked for.

mod common;
#[path = "common/ice.rs"]
mod ice;

#[cfg(feature = "tls")]
use common::registrar::Registrar;
use common::{Side, on_event};
use ice::*;
use std::{
    ffi::{CStr, CString, c_void},
    mem::offset_of,
    ptr,
    sync::atomic::{AtomicI32, AtomicPtr, Ordering},
};
use wisesip::types::*;
use wisesip::*;
use wisesip_core::Transport;
use wisesip_testproxy::TestProxy;

fn proxy() -> TestProxy {
    TestProxy::start(0).expect("the test proxy starts")
}

/// The INVITE of this number that came to `proxy`.
fn invite(proxy: &TestProxy, number: usize) -> String {
    let find = || {
        let mut invites = proxy.received().into_iter();
        let mut invites = invites.by_ref().filter(|m| m.starts_with("INVITE "));
        invites.nth(number)
    };
    wait_until("an INVITE", || find().is_some());
    find().unwrap()
}

/// The offer of a call that a phone started with `given` dials.
fn offer(proxy: &TestProxy, given: Given) -> String {
    let phone = given.registered();
    assert_eq!(phone.dial("1002", false).0, WS_OK);
    invite(proxy, 0)
}

/// The kinds of the candidates that an offer has.
fn candidates(offer: &str) -> Vec<&str> {
    let lines = offer.lines().filter(|l| l.starts_with("a=candidate:"));
    lines.map(|l| l.split(' ').nth(7).unwrap()).collect()
}

fn has_ice(offer: &str) -> bool {
    offer.contains("a=ice-ufrag:") || !candidates(offer).is_empty()
}

#[test]
fn a_phone_offers_ice_as_it_was_told() {
    let runtime = runtime();
    let relay = relay(&runtime, Transport::Udp);
    let access = access(&relay);
    let offer = |ice| {
        let proxy = proxy();
        offer(&proxy, Given::udp(proxy.addr().port(), ice, &[&access]))
    };
    let off = offer(WS_ICE_OFF);
    assert!(!has_ice(&off), "{off}");
    assert_eq!(relay.datagrams(), 0);
    let on = offer(WS_ICE_ON);
    assert!(has_ice(&on), "{on}");
    assert!(candidates(&on).contains(&"host"), "{on}");
    assert!(candidates(&on).contains(&"relay"), "{on}");
    let relay_only = offer(WS_ICE_RELAY_ONLY);
    assert_eq!(candidates(&relay_only), ["relay", "relay"], "{relay_only}");
}

#[test]
fn a_struct_that_ends_before_ice_is_a_phone_without_it_whatever_lies_behind() {
    let runtime = runtime();
    let relay = relay(&runtime, Transport::Udp);
    let access = access(&relay);
    let servers = [&raw const access];
    for ice in [WS_ICE_ON, WS_ICE_RELAY_ONLY, -1] {
        let proxy = proxy();
        let old = Given {
            struct_size: offset_of!(WsPhoneConfig, ice),
            ..Given::udp(proxy.addr().port(), ice, &servers)
        };
        let offer = offer(&proxy, old);
        assert!(!has_ice(&offer), "{offer}");
    }
    assert_eq!(relay.datagrams(), 0);
}

/// Each of the four new fields may be the first that a caller's struct does not have.
#[test]
fn a_struct_that_ends_among_the_fields_of_ice_has_those_before_its_end() {
    let runtime = runtime();
    let relay = relay(&runtime, Transport::Udp);
    let access = access(&relay);
    let servers = [&raw const access];
    for (struct_size, ice) in [
        (offset_of!(WsPhoneConfig, ice_reserved), true),
        (offset_of!(WsPhoneConfig, ice_servers), true),
        (offset_of!(WsPhoneConfig, ice_server_count), true),
        (offset_of!(WsPhoneConfig, ice) + 2, false),
    ] {
        let proxy = proxy();
        let short = Given {
            struct_size,
            ..Given::udp(proxy.addr().port(), WS_ICE_ON, &servers)
        };
        assert_eq!(has_ice(&offer(&proxy, short)), ice, "{struct_size}");
    }
    assert_eq!(relay.datagrams(), 0);
}

#[test]
fn a_turn_server_is_asked_by_its_way_with_its_user_and_password() {
    let runtime = runtime();
    for transport in [Transport::Udp, Transport::Tcp] {
        let (proxy, relay) = (proxy(), relay(&runtime, transport));
        let access = access(&relay);
        let servers = [&raw const access];
        let given = Given::udp(proxy.addr().port(), WS_ICE_RELAY_ONLY, &servers);
        // It gives a relay only to who knows the password.
        assert_eq!(candidates(&offer(&proxy, given)), ["relay", "relay"]);
        let connections = if transport == Transport::Udp { 0 } else { 2 };
        assert_eq!(relay.connections(), connections);
        wait_until("the relay back", || relay.allocations() == (2, 2));
    }
}

#[test]
fn a_stun_server_is_asked_for_the_address_alone() {
    let runtime = runtime();
    let (proxy, relay) = (proxy(), relay(&runtime, Transport::Udp));
    // What it has no use for is not looked at.
    let stun = WsIceServer {
        username: ptr::null(),
        password: ptr::null(),
        ..server(WS_ICE_SERVER_STUN, c"127.0.0.1", relay.port)
    };
    let offer = offer(&proxy, Given::udp(proxy.addr().port(), WS_ICE_ON, &[&stun]));
    assert!(!candidates(&offer).contains(&"relay"), "{offer}");
    assert!(relay.datagrams() > 0);
    assert_eq!(relay.allocations(), (0, 0));
}

/// Over TLS: the certificate is the server's, and signed by the CA of `ca_file`, which a phone that
/// does its SIP over UDP has for this alone.
#[cfg(feature = "tls")]
#[test]
fn a_turn_server_over_tls_is_trusted_by_the_ca_file() {
    let runtime = runtime();
    let relay = relay(&runtime, Transport::Tcp);
    let door = Registrar::start("turn");
    door.forwards_to(relay.port);
    let access = server(WS_ICE_SERVER_TURN_TLS, c"127.0.0.1", door.port);
    let ca_file = CString::new(door.ca_file()).unwrap();
    for (ca_file, kinds) in [(Some(&*ca_file), 2), (None, 0)] {
        let proxy = proxy();
        let port = proxy.addr().port();
        let phone = Given {
            ca_file,
            ..Given::udp(port, WS_ICE_RELAY_ONLY, &[&access])
        }
        .registered();
        assert_eq!(phone.dial("1002", false).0, WS_OK);
        if kinds == 0 {
            let ended = phone.wait_change(WS_CHANGE_ENDED).call.unwrap();
            assert_eq!((ended.end, ended.sip_status), (WS_END_MEDIA, 0));
        } else {
            assert_eq!(candidates(&invite(&proxy, 0)), ["relay"; 2]);
        }
    }
    wait_until("the relay back", || relay.allocations() == (2, 2));
}

/// A CA file that cannot be read stops a phone that needs it, and no other.
#[cfg(feature = "tls")]
#[test]
fn a_ca_file_that_cannot_be_read_fails_a_phone_with_a_turn_server_over_tls() {
    let over_tls = server(WS_ICE_SERVER_TURN_TLS, c"127.0.0.1", 9);
    let over_udp = server(WS_ICE_SERVER_TURN_UDP, c"127.0.0.1", 9);
    for (ice, access, fails) in [
        (WS_ICE_ON, &over_tls, true),
        (WS_ICE_ON, &over_udp, false),
        (WS_ICE_OFF, &over_tls, false),
    ] {
        let proxy = proxy();
        let servers = [&raw const *access];
        let given = Given {
            ca_file: Some(c"/nonexistent/ca.pem"),
            ..Given::udp(proxy.addr().port(), ice, &servers)
        };
        if !fails {
            given.registered();
            continue;
        }
        let phone = given.start().1.unwrap();
        phone.wait_stopped();
        let log = phone.log();
        assert_eq!(log[0].registration.state, WS_REG_FAILED);
        let reason = &log[0].registration.reason;
        assert!(reason.contains("TURN"), "{reason}");
        assert!(reason.contains("/nonexistent/ca.pem"), "{reason}");
        assert!(proxy.received().is_empty());
    }
}

/// The error for a list, by both ways to give it.
fn refusal(servers: &[*const WsIceServer]) -> WsStatus {
    let proxy = proxy();
    let port = proxy.addr().port();
    let phone = Given::udp(port, WS_ICE_ON, &[]).registered();
    let replaced =
        unsafe { ws_phone_set_ice_servers(phone.phone, servers.as_ptr(), servers.len()) };
    // With ICE off the list is looked at all the same.
    for ice in [WS_ICE_ON, WS_ICE_OFF] {
        let (started, side) = Given::udp(port, ice, servers).start();
        assert_eq!(started, replaced);
        assert_eq!(side.is_some(), started == WS_OK);
    }
    replaced
}

#[test]
fn a_server_that_cannot_be_is_refused() {
    use {WS_ERR_INVALID_ARGUMENT as INVALID, WS_ERR_UNSUPPORTED as UNSUPPORTED};
    const UDP: i32 = WS_ICE_SERVER_TURN_UDP;
    let turn = |host: &CStr| server(UDP, host, 3478);
    let long = CString::new(format!("{}.org", "a".repeat(250))).unwrap();
    for host in [
        c"",
        c" ",
        c"turn.example.org:3478",
        c"127.0.0.1:3478",
        c"[::1]",
        c"stun:example.org",
        c"turn.example.org ",
        c"example.org/x",
        c"\xff\xfe",
        c"caf\xc3\xa9.example",
        &long,
    ] {
        assert_eq!(refusal(&[&turn(host)]), INVALID, "{host:?}");
        let stun = server(WS_ICE_SERVER_STUN, host, 3478);
        assert_eq!(refusal(&[&stun]), INVALID, "{host:?}");
    }
    let good = turn(c"127.0.0.1");
    for host in [c"127.0.0.1", c"::1", c"turn-1.example_x.org", c"localhost"] {
        assert_eq!(refusal(&[&turn(host)]), WS_OK, "{host:?}");
    }
    assert_eq!(refusal(&[]), WS_OK);
    for kind in [0, 5, -1] {
        let unknown = WsIceServer {
            kind,
            ..turn(c"127.0.0.1")
        };
        assert_eq!(refusal(&[&good, &unknown]), UNSUPPORTED, "{kind}");
    }
    let over_tls = server(WS_ICE_SERVER_TURN_TLS, c"127.0.0.1", 9);
    let has_tls = if cfg!(feature = "tls") {
        WS_OK
    } else {
        UNSUPPORTED
    };
    assert_eq!(refusal(&[&over_tls]), has_tls);
    let stun = server(WS_ICE_SERVER_STUN, c"127.0.0.1", 9);
    assert_eq!(refusal(&[&stun, &good, &good]), WS_OK);
    assert_eq!(refusal(&[&stun, &good, &stun]), UNSUPPORTED);
    let no_host = WsIceServer {
        host: ptr::null(),
        ..turn(c"")
    };
    assert_eq!(refusal(&[&no_host]), INVALID);
    for text in [ptr::null(), c"".as_ptr(), c"\xff".as_ptr()] {
        let username = WsIceServer {
            username: text,
            ..turn(c"127.0.0.1")
        };
        assert_eq!(refusal(&[&username]), INVALID);
        let password = WsIceServer {
            password: text,
            ..turn(c"127.0.0.1")
        };
        assert_eq!(refusal(&[&password]), INVALID);
    }
    for struct_size in [0, 4, offset_of!(WsIceServer, password) as u32] {
        let short = WsIceServer {
            struct_size,
            ..turn(c"127.0.0.1")
        };
        assert_eq!(refusal(&[&short]), INVALID, "{struct_size}");
        let kind = WS_ICE_SERVER_STUN;
        let short = WsIceServer { kind, ..short };
        assert_eq!(refusal(&[&short]), INVALID, "{struct_size}");
    }
    assert_eq!(refusal(&[&good, ptr::null()]), INVALID);
}

#[test]
fn a_list_that_is_not_there_is_refused() {
    let proxy = proxy();
    let given = Given::udp(proxy.addr().port(), WS_ICE_ON, &[]);
    let set = |phone, list, count| unsafe { ws_phone_set_ice_servers(phone, list, count) };
    let phone = given.registered();
    assert_eq!(set(phone.phone, ptr::null(), 1), WS_ERR_INVALID_ARGUMENT);
    assert_eq!(set(phone.phone, ptr::null(), 0), WS_OK);
    assert_eq!(
        set(ptr::null_mut(), ptr::null(), 0),
        WS_ERR_INVALID_ARGUMENT
    );
    for (count, status) in [(1, WS_ERR_INVALID_ARGUMENT), (0, WS_OK)] {
        let config = WsPhoneConfig {
            ice_servers: ptr::null(),
            ice_server_count: count,
            network_changes: 0,
            network_reserved: 0,
            ..given.config()
        };
        let (started, side) = start(&config);
        assert_eq!((started, side.is_some()), (status, status == WS_OK));
    }
}

#[test]
fn an_unknown_setting_is_unsupported() {
    for ice in [3, -1, i32::MAX] {
        let (status, side) = Given::udp(9, ice, &[]).start();
        assert_eq!((status, side.is_none()), (WS_ERR_UNSUPPORTED, true));
    }
}

fn replace(phone: *mut WsPhone, servers: &[*const WsIceServer]) -> WsStatus {
    unsafe { ws_phone_set_ice_servers(phone, servers.as_ptr(), servers.len()) }
}

/// A call to `b`, which answers it, until both hear the tone of the other.
fn call(a: &Side, b: &Side, number: u64) -> u64 {
    let heard = [a, b].map(|side| side.seen.audio_frames.load(Ordering::SeqCst));
    let (status, call) = a.dial("1002", false);
    assert_eq!(status, WS_OK);
    b.wait_for("a call", |log| {
        let created = log.iter().filter(|e| e.change == WS_CHANGE_CREATED);
        created.count() as u64 == number
    });
    assert_eq!(unsafe { ws_call_answer(b.phone, number, false) }, WS_OK);
    for (side, heard) in [a, b].into_iter().zip(heard) {
        hears(side, heard);
    }
    call
}

/// It hears more than these frames with sound.
fn hears(side: &Side, heard: u64) {
    let frames = || side.seen.audio_frames.load(Ordering::SeqCst);
    wait_until("sound", || frames() > heard + 20);
}

#[test]
fn a_new_list_is_for_the_calls_that_begin_after_it_and_a_call_goes_on() {
    let runtime = runtime();
    let (proxy, old, new) = (
        proxy(),
        relay(&runtime, Transport::Udp),
        relay(&runtime, Transport::Udp),
    );
    let before = access(&old);
    let servers = [&raw const before];
    let caller = Given::udp(proxy.addr().port(), WS_ICE_RELAY_ONLY, &servers);
    let called = Given {
        user: c"1002",
        ..caller
    };
    let (a, b) = (caller.registered(), called.registered());
    let first = call(&a, &b, 1);
    // Two of them for RTCP, which has gone to the port of RTP since.
    assert_eq!((old.allocations(), new.datagrams()), ((4, 2), 0));

    for side in [&a, &b] {
        // It has been copied when the function returns.
        let mut given = access(&new);
        assert_eq!(replace(side.phone, &[&given]), WS_OK);
        given.host = c"gone".as_ptr();
    }
    for side in [&a, &b] {
        hears(side, side.seen.audio_frames.load(Ordering::SeqCst));
    }
    // Two of them for RTCP, which has gone to the port of RTP since.
    assert_eq!((old.allocations(), new.datagrams()), ((4, 2), 0));
    assert_eq!(unsafe { ws_call_hang_up(a.phone, first) }, WS_OK);
    b.wait_change(WS_CHANGE_ENDED);
    wait_until("the relay back", || old.allocations() == (4, 4));

    let second = call(&a, &b, 2);
    assert_eq!((old.allocations(), new.allocations()), ((4, 4), (4, 2)));
    // A list that is refused replaces nothing, and an empty one leaves no server.
    assert_eq!(unsafe { ws_call_hang_up(a.phone, second) }, WS_OK);
    wait_until("the relay back", || new.allocations() == (4, 4));
    let bad = server(WS_ICE_SERVER_TURN_UDP, c"", 0);
    let asked = old.datagrams();
    assert_eq!(replace(a.phone, &[&before, &bad]), WS_ERR_INVALID_ARGUMENT);
    wait_until("the end", || a.dial("1002", false).0 == WS_OK);
    wait_until("a relay", || new.allocations().0 > 4);
    assert_eq!(old.datagrams(), asked);
}

#[test]
fn an_empty_list_leaves_no_server() {
    let runtime = runtime();
    let (proxy, relay) = (proxy(), relay(&runtime, Transport::Udp));
    let access = access(&relay);
    let servers = [&raw const access];
    let given = Given::udp(proxy.addr().port(), WS_ICE_RELAY_ONLY, &servers);
    let phone = given.registered();
    assert_eq!(replace(phone.phone, &[]), WS_OK);
    assert_eq!(phone.dial("1002", false).0, WS_OK);
    let ended = phone.wait_change(WS_CHANGE_ENDED).call.unwrap();
    assert_eq!((ended.end, ended.sip_status), (WS_END_MEDIA, 0));
    assert!(ended.reason.contains("relay"), "{}", ended.reason);
    assert_eq!(relay.datagrams(), 0);
}

/// The connection to the server is made, but the server says nothing yet.
#[cfg(feature = "tls")]
#[test]
fn a_new_list_for_a_phone_that_still_connects_is_kept() {
    let runtime = runtime();
    let (old, new) = (
        relay(&runtime, Transport::Udp),
        relay(&runtime, Transport::Udp),
    );
    let registrar = Registrar::start("late");
    let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (open, opened) = std::sync::mpsc::channel::<()>();
    let (port, to) = (door.local_addr().unwrap().port(), registrar.port);
    std::thread::spawn(move || {
        let mut phone = door.accept().unwrap().0;
        opened.recv().unwrap();
        let mut server = std::net::TcpStream::connect(("127.0.0.1", to)).unwrap();
        let (mut from, mut back) = (server.try_clone().unwrap(), phone.try_clone().unwrap());
        std::thread::spawn(move || std::io::copy(&mut from, &mut back));
        let _ = std::io::copy(&mut phone, &mut server);
    });
    let ca_file = CString::new(registrar.ca_file()).unwrap();
    let access_of_old = access(&old);
    let (status, side) = Given {
        transport: WS_TRANSPORT_TLS,
        ca_file: Some(&ca_file),
        ..Given::udp(port, WS_ICE_RELAY_ONLY, &[&access_of_old])
    }
    .start();
    assert_eq!(status, WS_OK);
    let phone = side.unwrap();
    assert_eq!(replace(phone.phone, &[&access(&new)]), WS_OK);
    assert!(phone.log().is_empty());
    open.send(()).unwrap();
    phone.wait_registered();
    assert_eq!(phone.dial("1002", false).0, WS_OK);
    assert_eq!(candidates(&registrar.first_offer()), ["relay", "relay"]);
    assert_eq!((old.datagrams(), new.allocations().0), (0, 2));
}

/// Its context is this, and it replaces the list as soon as the phone has registered.
struct Replacing {
    seen: std::sync::Arc<common::Seen>,
    phone: AtomicPtr<WsPhone>,
    port: u16,
    answer: AtomicI32,
}

unsafe extern "C" fn replacing(context: *mut c_void, event: *const WsEvent) {
    let this = unsafe { &*(context as *const Replacing) };
    let registration = unsafe { &*(*event).registration };
    if registration.state == WS_REG_REGISTERED && this.answer.load(Ordering::SeqCst) < 0 {
        wait_until("the phone", || !this.phone.load(Ordering::SeqCst).is_null());
        let list = server(WS_ICE_SERVER_TURN_UDP, c"127.0.0.1", this.port);
        let answer = replace(this.phone.load(Ordering::SeqCst), &[&list]);
        this.answer.store(answer, Ordering::SeqCst);
    }
    unsafe { on_event(std::sync::Arc::as_ptr(&this.seen) as *mut c_void, event) };
}

#[test]
fn a_callback_may_replace_the_list() {
    let runtime = runtime();
    let (proxy, relay) = (proxy(), relay(&runtime, Transport::Udp));
    let this = Replacing {
        seen: Default::default(),
        phone: AtomicPtr::default(),
        port: relay.port,
        answer: AtomicI32::new(-1),
    };
    let callbacks = WsCallbacks {
        struct_size: size_of::<WsCallbacks>() as u32,
        reserved: 0,
        context: &raw const this as *mut c_void,
        on_event: Some(replacing),
        on_audio: None,
        on_video: None,
    };
    let config = Given::udp(proxy.addr().port(), WS_ICE_RELAY_ONLY, &[]).config();
    let mut phone = ptr::null_mut();
    assert_eq!(
        unsafe { ws_phone_start(&config, &callbacks, &mut phone) },
        WS_OK
    );
    this.phone.store(phone, Ordering::SeqCst);
    let side = Side {
        phone,
        seen: this.seen.clone(),
    };
    side.wait_registered();
    assert_eq!(this.answer.load(Ordering::SeqCst), WS_OK);
    assert_eq!(side.dial("1002", false).0, WS_OK);
    assert_eq!(candidates(&invite(&proxy, 0)), ["relay", "relay"]);
}

#[test]
fn a_phone_that_has_stopped_takes_no_list() {
    // Nobody is there: the connection is refused.
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let refused = Given {
        transport: WS_TRANSPORT_TCP,
        ..Given::udp(port, WS_ICE_ON, &[])
    };
    let phone = refused.start().1.unwrap();
    phone.wait_stopped();
    assert_eq!(replace(phone.phone, &[]), WS_ERR_STOPPED);
    // One that was up, and that its registrar refuses.
    let proxy = proxy();
    let forbidden = Given {
        user: c"9001",
        ..Given::udp(proxy.addr().port(), WS_ICE_ON, &[])
    };
    let phone = forbidden.start().1.unwrap();
    phone.wait_stopped();
    wait_until("the end", || replace(phone.phone, &[]) == WS_ERR_STOPPED);
}
