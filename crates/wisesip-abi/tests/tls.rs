//! SIP over TLS through the C functions only, against a TLS registrar made on the spot: a test
//! CA and server certificate from `openssl`, and a registrar that is a few lines of `python3`.

mod common;

use common::{registrar::Registrar, *};
use std::{
    ffi::{CString, c_void},
    mem::offset_of,
    ptr,
};
use wisesip::types::*;
use wisesip::*;

fn tls_config<'a>(port: u16, ca_file: Option<&'a str>) -> Config<'a> {
    Config {
        user: "1001",
        domain: "127.0.0.1",
        port,
        transport: WS_TRANSPORT_TLS,
        outbound_proxy: None,
        ca_file,
        ..Config::udp("1001", port)
    }
}

fn failure(side: &Side) -> String {
    side.wait_for("a failed registration", |log| {
        log.iter().any(|e| e.registration.state == WS_REG_FAILED)
    });
    side.log()
        .into_iter()
        .find(|e| e.registration.state == WS_REG_FAILED)
        .unwrap()
        .registration
        .reason
}

#[test]
fn a_phone_with_the_test_ca_registers_over_tls() {
    let registrar = Registrar::start("good");
    let ca = registrar.ca_file();
    let mut phone = Side::start_with(&tls_config(registrar.port, Some(&ca)));
    phone.wait_registered();
    assert_eq!(phone.stop(), WS_OK);
}

#[test]
fn a_ca_that_did_not_sign_the_certificate_fails_the_registration_naming_the_unknown_issuer() {
    let registrar = Registrar::start("server");
    let other = Registrar::start("other");
    let wrong = other.ca_file();
    let phone = Side::start_with(&tls_config(registrar.port, Some(&wrong)));
    let reason = failure(&phone);
    assert!(
        reason.starts_with("cannot reach the server: ") && reason.contains("unknown issuer"),
        "{reason}"
    );
}

#[test]
fn a_ca_file_that_is_empty_text_means_the_os_roots_which_do_not_know_the_test_ca() {
    let registrar = Registrar::start("empty");
    let phone = Side::start_with(&tls_config(registrar.port, Some("")));
    assert!(failure(&phone).contains("unknown issuer"));
}

#[test]
fn a_ca_file_that_cannot_be_read_fails_the_registration_naming_the_file() {
    let registrar = Registrar::start("missing");
    let phone = Side::start_with(&tls_config(registrar.port, Some("/nonexistent/ca.pem")));
    let reason = failure(&phone);
    assert!(reason.contains("/nonexistent/ca.pem"), "{reason}");
}

#[test]
fn a_struct_size_that_ends_before_ca_file_reads_it_as_null() {
    let registrar = Registrar::start("short");
    let ca = CString::new(registrar.ca_file()).unwrap();
    let (user, password, domain) = (
        CString::new("1001").unwrap(),
        CString::new("secret").unwrap(),
        CString::new("127.0.0.1").unwrap(),
    );
    // The CA is in the struct, but the caller's struct ends before it: it is not read, so only
    // the OS roots are trusted and the test CA is unknown.
    let config = WsPhoneConfig {
        struct_size: offset_of!(WsPhoneConfig, ca_file) as u32,
        transport: WS_TRANSPORT_TLS,
        user: user.as_ptr(),
        password: password.as_ptr(),
        domain: domain.as_ptr(),
        port: registrar.port,
        reserved: 0,
        playback_rate: 0,
        outbound_proxy: ptr::null(),
        ca_file: ca.as_ptr(),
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
    let seen: std::sync::Arc<Seen> = Default::default();
    let callbacks = WsCallbacks {
        struct_size: size_of::<WsCallbacks>() as u32,
        reserved: 0,
        context: std::sync::Arc::as_ptr(&seen) as *mut c_void,
        on_event: Some(on_event),
        on_audio: None,
        on_video: None,
    };
    let mut phone: *mut WsPhone = ptr::null_mut();
    assert_eq!(
        unsafe { ws_phone_start(&config, &callbacks, &mut phone) },
        WS_OK
    );
    let side = Side { phone, seen };
    assert!(failure(&side).contains("unknown issuer"));
}
