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

/// What the CLI says to a call with these options, which it must not make.
fn refused_call(options: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_wisesip"))
        .args(["call", "1", "--duration", "1"])
        .args(["--user", "1", "--password", "1", "--domain", "127.0.0.1"])
        .args(options)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{options:?}");
    String::from_utf8(out.stderr).unwrap()
}

#[test]
fn a_stun_server_for_calls_needs_ice() {
    for ice in ["off", "relay"] {
        let said = refused_call(&["--stun", "127.0.0.1", "--ice", ice]);
        assert!(said.contains("--stun needs --ice on"), "{said}");
    }
}

#[test]
fn a_turn_server_needs_ice_and_an_account() {
    let account = ["--turn-user", "anna", "--turn-password", "secret-word"];
    let all = [&["--turn", "127.0.0.1"][..], &account].concat();
    let said = refused_call(&all);
    assert!(said.contains("--turn needs --ice on or --ice relay"));
    assert!(!said.contains("secret-word"), "{said}");
    let said = refused_call(&["--ice", "relay"]);
    assert!(said.contains("--ice relay needs --turn"), "{said}");
    let said = refused_call(&["--ice", "on", "--turn", "127.0.0.1"]);
    assert!(said.contains("--turn-user"), "{said}");
    let said = refused_call(&[&["--ice", "on"][..], &account].concat());
    assert!(!said.contains("secret-word"), "{said}");
}

/// Over TCP and TLS the same holds, and a TLS server is only asked when there is something to trust.
#[test]
fn a_turn_server_over_a_connection_has_the_same_rules() {
    let account = ["--turn-user", "anna", "--turn-password", "secret-word"];
    for option in ["--turn-tcp", "--turn-tls"] {
        let said = refused_call(&[&[option, "127.0.0.1"][..], &account].concat());
        let wanted = format!("{option} needs --ice on or --ice relay");
        assert!(said.contains(&wanted), "{said}");
        let said = refused_call(&["--ice", "on", option, "127.0.0.1"]);
        assert!(said.contains("--turn-user"), "{said}");
        let said = refused_call(&[&["--ice", "on", option, "host:0"][..], &account].concat());
        assert!(said.contains("not host or host:port"), "{said}");
    }
    let tls = [
        "--ice",
        "on",
        "--turn-tls",
        "127.0.0.1",
        "--ca-file",
        "/nowhere.pem",
    ];
    let said = refused_call(&[&tls[..], &account].concat());
    assert!(said.contains("the CA file cannot be used"), "{said}");
    assert!(!said.contains("secret-word"), "{said}");
}
