//! Answering a challenge from HA1 gives the same header as answering from the password.

use bytes::Bytes;
use std::time::Instant;
use wisesip_sip::digest::{Credentials, authorize_ha1_raw, authorize_raw, parse_challenge};
use wisesip_sip::registration::{Registration, RegistrationConfig, RegistrationEvent};
use wisesip_sip::{Headers, Response};

const HA1_1001: &str = "412898282ea0345029780a1cf9cbdee3"; // md5("1001:asterisk:test1001")

#[test]
fn a_response_from_ha1_equals_the_response_from_the_password() {
    for qop in ["", ", qop=\"auth\""] {
        let ch = parse_challenge(&format!(
            "Digest realm=\"asterisk\", nonce=\"1234abcd\", algorithm=MD5{qop}"
        ))
        .unwrap();
        let creds = Credentials {
            username: "1001".into(),
            password: "test1001".into(),
        };
        let from_password =
            authorize_raw(&ch, &creds, "REGISTER", "sip:127.0.0.1:5070", "0a4f113b", 1).unwrap();
        let from_ha1 = authorize_ha1_raw(
            &ch,
            "1001",
            HA1_1001,
            "REGISTER",
            "sip:127.0.0.1:5070",
            "0a4f113b",
            1,
        )
        .unwrap();
        assert_eq!(from_ha1, from_password, "qop {qop:?}");
    }
}

#[test]
fn a_control_character_is_refused_in_the_ha1_form_too() {
    let ch = parse_challenge("Digest realm=\"asterisk\", nonce=\"1234abcd\"").unwrap();
    assert!(authorize_ha1_raw(&ch, "10\r\n01", HA1_1001, "REGISTER", "sip:x", "c", 1).is_err());
}

#[test]
fn a_registration_given_ha1_answers_a_401_without_a_password() {
    let mut reg = Registration::new(RegistrationConfig {
        user: "1001".into(),
        password: String::new(),
        domain: "pbx.test".into(),
        contact_host: "192.0.2.10:40000".into(),
        call_id: "call-1@192.0.2.10".into(),
        from_tag: "ftag1".into(),
        cnonce: "cn0nce".into(),
        expires: 3600,
    })
    .unwrap()
    .with_ha1(HA1_1001.into());
    let t0 = Instant::now();
    let _first = reg.register(t0);
    let mut h = Headers::new();
    h.push(
        "WWW-Authenticate",
        "Digest realm=\"asterisk\", nonce=\"abc123nonce\", algorithm=MD5",
    );
    let challenge = Response {
        status: 401,
        reason: "Unauthorized".into(),
        headers: h,
        body: Bytes::new(),
    };
    let RegistrationEvent::Send(second) = reg.handle_response(&challenge, t0) else {
        panic!("not a Send");
    };
    // Computed independently: md5(HA1:abc123nonce:md5("REGISTER:sip:pbx.test")), as in registration.rs.
    let auth = second.headers.get("Authorization").unwrap();
    assert!(
        auth.contains("response=\"c97ce2ab36be7a9ccba1794c07f9b27c\""),
        "{auth}"
    );
    assert!(!format!("{reg:?}").contains(HA1_1001));
}
