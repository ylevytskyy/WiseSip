//! A device that changes its network, through the C functions only: the setting, and the call that
//! tells of a new network.

mod common;
#[path = "common/ice.rs"]
mod ice;

use common::{Seen, Side};
use ice::*;
use std::{
    ffi::CString,
    io::{Read, Write},
    mem::offset_of,
    net::{TcpListener, TcpStream},
    ptr,
    time::Duration,
};
use wisesip::types::*;
use wisesip::*;
use wisesip_testproxy::TestProxy;

fn on(given: Given) -> Given {
    Given {
        network_changes: WS_NETWORK_CHANGES_ON,
        ..given
    }
}

fn changed(phone: *mut WsPhone) -> WsStatus {
    unsafe { ws_phone_network_changed(phone) }
}

fn registrations(seen: &Seen) -> usize {
    let log = seen.log.lock().unwrap();
    let registered = |state| state == WS_REG_REGISTERED;
    let events = log.iter().filter(|e| e.kind == WS_EVENT_REGISTRATION);
    events.filter(|e| registered(e.registration.state)).count()
}

fn has_stopped(side: &Side) -> bool {
    let log = side.seen.log.lock().unwrap();
    log.iter().any(|e| e.kind == WS_EVENT_STOPPED)
}

/// The addresses of the Contacts in the REGISTERs that a proxy was sent.
fn contacts(proxy: &TestProxy) -> Vec<String> {
    let messages = proxy.received().into_iter();
    let registers = messages.filter(|m| m.starts_with("REGISTER "));
    let contact = |m: String| {
        let mut lines = m.lines().filter(|l| l.starts_with("Contact:"));
        lines.next().map(str::to_string)
    };
    registers.filter_map(contact).collect()
}

#[test]
fn a_phone_that_is_told_of_another_network_registers_from_there() {
    let proxy = TestProxy::start(0).unwrap();
    let phone = on(Given::udp(proxy.addr().port(), WS_ICE_OFF, &[])).registered();
    let first = contacts(&proxy).pop().unwrap();
    assert_eq!(changed(phone.phone), WS_OK);
    wait_until("another registration", || registrations(&phone.seen) == 2);
    assert_ne!(contacts(&proxy).pop().unwrap(), first);
    assert!(!has_stopped(&phone));
}

#[test]
fn a_phone_without_the_setting_is_told_in_vain() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let off = Given::udp(port, WS_ICE_OFF, &[]);
    // A program of an older header, whatever lies behind its struct.
    let older = Given {
        struct_size: offset_of!(WsPhoneConfig, network_changes),
        ..on(off)
    };
    for given in [off, older] {
        let phone = given.registered();
        assert_eq!(changed(phone.phone), WS_ERR_WRONG_STATE);
    }
    let unknown = Given {
        network_changes: 2,
        ..off
    };
    let (status, phone) = unknown.start();
    assert_eq!(status, WS_ERR_UNSUPPORTED);
    assert!(phone.is_none());
    assert_eq!(changed(ptr::null_mut()), WS_ERR_INVALID_ARGUMENT);
}

/// Read one REGISTER and answer it with 200.
fn register(conn: &mut TcpStream) -> String {
    let mut request = String::new();
    let mut buf = [0u8; 4096];
    while !request.contains("\r\n\r\n") {
        let n = conn.read(&mut buf).unwrap();
        assert!(n > 0, "the connection ended");
        request.push_str(std::str::from_utf8(&buf[..n]).unwrap());
    }
    assert!(request.starts_with("REGISTER "), "{request}");
    let echoed = |l: &&str| {
        ["Via:", "From:", "To:", "Call-ID:", "CSeq:"]
            .iter()
            .any(|n| l.starts_with(n))
    };
    let lines: Vec<&str> = request.lines().filter(echoed).collect();
    let answer = format!(
        "SIP/2.0 200 OK\r\n{}\r\nExpires: 300\r\nContent-Length: 0\r\n\r\n",
        lines.join("\r\n")
    );
    conn.write_all(answer.as_bytes()).unwrap();
    request
}

fn tcp(port: u16) -> Given<'static> {
    Given {
        transport: WS_TRANSPORT_TCP,
        ..Given::udp(port, WS_ICE_OFF, &[])
    }
}

#[test]
fn a_lost_connection_stops_only_the_phone_without_the_setting() {
    for follows in [false, true] {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let given = tcp(server.local_addr().unwrap().port());
        let given = if follows { on(given) } else { given };
        let phone = given.start().1.unwrap();
        let (mut conn, _) = server.accept().unwrap();
        register(&mut conn);
        phone.wait_registered();
        drop(conn);
        if !follows {
            wait_until("the end", || has_stopped(&phone));
            assert_eq!(changed(phone.phone), WS_ERR_STOPPED);
            continue;
        }
        std::thread::sleep(Duration::from_millis(500));
        assert!(!has_stopped(&phone));
        assert_eq!(changed(phone.phone), WS_OK);
        register(&mut server.accept().unwrap().0);
        wait_until("another registration", || registrations(&phone.seen) == 2);
    }
}

#[test]
fn a_network_that_is_told_while_the_phone_connects_counts() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let phone = on(tcp(server.local_addr().unwrap().port()))
        .start()
        .1
        .unwrap();
    assert_eq!(changed(phone.phone), WS_OK);
    register(&mut server.accept().unwrap().0);
    server.set_nonblocking(true).unwrap();
    let second = std::cell::RefCell::new(None);
    wait_until("another connection", || {
        *second.borrow_mut() = server.accept().ok();
        second.borrow().is_some()
    });
    let mut second = second.into_inner().unwrap().0;
    second.set_nonblocking(false).unwrap();
    register(&mut second);
    wait_until("another registration", || registrations(&phone.seen) == 2);
}

#[cfg(feature = "tls")]
#[test]
fn over_tls_the_new_connection_trusts_the_phones_own_ca_too() {
    let registrar = common::registrar::Registrar::start("network");
    let ca = CString::new(registrar.ca_file()).unwrap();
    let phone = on(Given {
        transport: WS_TRANSPORT_TLS,
        ca_file: Some(&ca),
        ..Given::udp(registrar.port, WS_ICE_OFF, &[])
    })
    .registered();
    assert_eq!(changed(phone.phone), WS_OK);
    wait_until("another registration", || registrations(&phone.seen) == 2);
    assert!(!has_stopped(&phone));
}
