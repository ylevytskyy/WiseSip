//! "wisesip stun" against a server made on the spot.

use std::{net::UdpSocket, process::Command, thread, time::Duration};
use wisesip_ice::{Builder, Class, Message, stun::attr};

/// Answers one request with `address`, or with a refusal when there is none; gives its port.
fn server(address: Option<&'static str>) -> u16 {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let port = socket.local_addr().unwrap().port();
    thread::spawn(move || {
        let mut buf = [0; 1500];
        let (len, from) = socket.recv_from(&mut buf).unwrap();
        let id = Message::parse(&buf[..len]).unwrap().transaction();
        let answer = match address {
            Some(address) => Builder::new(Class::Success, 1, id)
                .xor_address(attr::XOR_MAPPED_ADDRESS, address.parse().unwrap()),
            None => Builder::new(Class::Error, 1, id)
                .attribute(attr::ERROR_CODE, b"\0\0\x04\x03Forbidden"),
        };
        socket
            .send_to(&answer.finish(None, true).unwrap(), from)
            .unwrap();
    });
    port
}

fn stun(server: &str) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_wisesip"))
        .args(["stun", server])
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

#[test]
fn it_prints_the_address_the_server_saw() {
    let port = server(Some("203.0.113.5:4242"));
    let (code, stdout, stderr) = stun(&format!("127.0.0.1:{port}"));
    assert_eq!(
        (code, stdout.as_str()),
        (Some(0), "public address 203.0.113.5:4242\n"),
        "{stderr}"
    );
}

#[test]
fn a_refusal_is_an_error() {
    let port = server(None);
    let (code, stdout, stderr) = stun(&format!("127.0.0.1:{port}"));
    assert_eq!((code, stdout.as_str()), (Some(1), ""));
    assert_eq!(stderr, "the STUN server refused with 403 \"Forbidden\"\n");
}

#[test]
fn a_server_that_is_no_address_is_a_usage_error() {
    for bad in [
        "",
        ":3478",
        "host:port",
        "host:0",
        "host:65536",
        "[::1",
        "[::1]3478",
    ] {
        let (code, _, stderr) = stun(bad);
        assert_eq!(code, Some(2), "{bad:?}: {stderr}");
    }
}

#[test]
fn a_stun_server_for_calls_needs_ice() {
    let out = Command::new(env!("CARGO_BIN_EXE_wisesip"))
        .args(["call", "1", "--duration", "1", "--stun", "127.0.0.1"])
        .args(["--user", "1", "--password", "1", "--domain", "127.0.0.1"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.contains("--stun needs --ice on"), "{said}");
}
