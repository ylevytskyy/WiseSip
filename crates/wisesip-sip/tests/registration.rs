//! Registration state machine, driven with a fake clock and hand-built responses.
//!
//! The expected digest response (c97ce2ab...) was computed independently with `md5`:
//! HA1 = md5("1001:asterisk:test1001"), HA2 = md5("REGISTER:sip:pbx.test"),
//! response = md5(HA1:abc123nonce:HA2) (RFC 2617, no qop).

use bytes::Bytes;
use std::time::{Duration, Instant};
use wisesip_sip::registration::{Registration, RegistrationConfig, RegistrationEvent};
use wisesip_sip::{Headers, Method, Request, Response};

const EXPECTED_RESPONSE: &str = "c97ce2ab36be7a9ccba1794c07f9b27c";

fn config() -> RegistrationConfig {
    RegistrationConfig {
        user: "1001".into(),
        password: "test1001".into(),
        domain: "pbx.test".into(),
        contact_host: "192.0.2.10:40000".into(),
        call_id: "call-1@192.0.2.10".into(),
        from_tag: "ftag1".into(),
        cnonce: "cn0nce".into(),
        expires: 3600,
    }
}

fn response(status: u16, reason: &str, extra: &[(&str, &str)]) -> Response {
    let mut h = Headers::new();
    for (n, v) in extra {
        h.push(*n, *v);
    }
    Response {
        status,
        reason: reason.into(),
        headers: h,
        body: Bytes::new(),
    }
}

fn challenge(status: u16, header: &str) -> Response {
    response(
        status,
        "Unauthorized",
        &[(
            header,
            "Digest realm=\"asterisk\", nonce=\"abc123nonce\", algorithm=MD5",
        )],
    )
}

fn ok(expires: u32) -> Response {
    response(
        200,
        "OK",
        &[(
            "Contact",
            &format!("<sip:1001@192.0.2.10:40000>;expires={expires}"),
        )],
    )
}

fn cseq(r: &Request) -> u32 {
    r.headers.cseq().unwrap().seq
}

fn send(ev: RegistrationEvent) -> Request {
    match ev {
        RegistrationEvent::Send(r) => r,
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn builds_a_register_with_identity_contact_and_expires() {
    let mut reg = Registration::new(config()).unwrap();
    let r = reg.register(Instant::now());
    assert_eq!(r.method, Method::Register);
    assert_eq!(r.uri.as_str(), "sip:pbx.test");
    assert_eq!(r.headers.get("From"), Some("<sip:1001@pbx.test>;tag=ftag1"));
    assert_eq!(r.headers.get("To"), Some("<sip:1001@pbx.test>"));
    assert_eq!(r.headers.call_id(), Some("call-1@192.0.2.10"));
    assert_eq!(cseq(&r), 1);
    assert_eq!(
        r.headers.get("Contact"),
        Some("<sip:1001@192.0.2.10:40000>")
    );
    assert_eq!(r.headers.get("Expires"), Some("3600"));
}

/// RFC 3261 section 25.1: an IPv6 address is in brackets in a URI.
#[test]
fn an_ipv6_domain_is_in_brackets() {
    for domain in ["2001:db8::1", "[2001:db8::1]"] {
        let config = RegistrationConfig {
            domain: domain.into(),
            ..config()
        };
        let register = Registration::new(config).unwrap().register(Instant::now());
        assert_eq!(register.uri.as_str(), "sip:[2001:db8::1]");
        let from = register.headers.get("From").unwrap();
        assert!(from.starts_with("<sip:1001@[2001:db8::1]>"), "{from}");
        assert_eq!(register.headers.get("To"), Some("<sip:1001@[2001:db8::1]>"));
    }
}

#[test]
fn answers_a_401_once_with_the_digest_and_the_next_cseq() {
    let mut reg = Registration::new(config()).unwrap();
    let t0 = Instant::now();
    let first = reg.register(t0);
    let second = send(reg.handle_response(&challenge(401, "WWW-Authenticate"), t0));
    assert_eq!(cseq(&second), 2);
    assert_eq!(second.headers.call_id(), first.headers.call_id());
    let auth = second.headers.get("Authorization").unwrap();
    assert!(auth.contains("username=\"1001\""), "{auth}");
    assert!(auth.contains("uri=\"sip:pbx.test\""), "{auth}");
    assert!(
        auth.contains(&format!("response=\"{EXPECTED_RESPONSE}\"")),
        "{auth}"
    );
}

#[test]
fn answers_a_407_with_proxy_authorization() {
    let mut reg = Registration::new(config()).unwrap();
    let t0 = Instant::now();
    reg.register(t0);
    let second = send(reg.handle_response(&challenge(407, "Proxy-Authenticate"), t0));
    assert!(second.headers.get("Proxy-Authorization").is_some());
    assert!(second.headers.get("Authorization").is_none());
}

#[test]
fn reports_registered_with_the_expires_the_server_granted() {
    let mut reg = Registration::new(config()).unwrap();
    let t0 = Instant::now();
    reg.register(t0);
    reg.handle_response(&challenge(401, "WWW-Authenticate"), t0);
    assert_eq!(
        reg.handle_response(&ok(60), t0),
        RegistrationEvent::Registered { expires: 60 }
    );
}

#[test]
fn falls_back_to_the_expires_header_then_the_requested_value() {
    let mut reg = Registration::new(config()).unwrap();
    let t0 = Instant::now();
    reg.register(t0);
    let r = response(200, "OK", &[("Expires", "120")]);
    assert_eq!(
        reg.handle_response(&r, t0),
        RegistrationEvent::Registered { expires: 120 }
    );
    let mut reg = Registration::new(config()).unwrap();
    reg.register(t0);
    assert_eq!(
        reg.handle_response(&response(200, "OK", &[]), t0),
        RegistrationEvent::Registered { expires: 3600 }
    );
}

#[test]
fn fails_without_retrying_when_the_second_challenge_follows_credentials() {
    let mut reg = Registration::new(config()).unwrap();
    let t0 = Instant::now();
    reg.register(t0);
    send(reg.handle_response(&challenge(401, "WWW-Authenticate"), t0));
    let ev = reg.handle_response(&challenge(401, "WWW-Authenticate"), t0);
    assert!(
        matches!(ev, RegistrationEvent::Failed { status: 401, .. }),
        "{ev:?}"
    );
}

#[test]
fn fails_on_a_403_after_credentials() {
    let mut reg = Registration::new(config()).unwrap();
    let t0 = Instant::now();
    reg.register(t0);
    send(reg.handle_response(&challenge(401, "WWW-Authenticate"), t0));
    let ev = reg.handle_response(&response(403, "Forbidden", &[]), t0);
    assert!(
        matches!(&ev, RegistrationEvent::Failed { status: 403, reason } if reason == "Forbidden"),
        "{ev:?}"
    );
}

#[test]
fn fails_when_a_401_carries_no_usable_challenge() {
    let mut reg = Registration::new(config()).unwrap();
    let t0 = Instant::now();
    reg.register(t0);
    let ev = reg.handle_response(&response(401, "Unauthorized", &[]), t0);
    assert!(
        matches!(ev, RegistrationEvent::Failed { status: 401, .. }),
        "{ev:?}"
    );
}

#[test]
fn refreshes_at_ninety_percent_with_the_same_call_id_and_next_cseq() {
    let mut reg = Registration::new(config()).unwrap();
    let t0 = Instant::now();
    let first = reg.register(t0);
    reg.handle_response(&ok(60), t0);
    assert_eq!(reg.next_refresh(), Some(t0 + Duration::from_secs(54)));
    assert!(reg.poll_refresh(t0 + Duration::from_secs(53)).is_none());
    let refresh = reg.poll_refresh(t0 + Duration::from_secs(54)).unwrap();
    assert_eq!(refresh.method, Method::Register);
    assert_eq!(refresh.headers.call_id(), first.headers.call_id());
    assert_eq!(cseq(&refresh), 2);
    assert_eq!(refresh.headers.get("Expires"), Some("3600"));
    // The refresh is due once: nothing more until the next 200 arrives.
    assert!(reg.poll_refresh(t0 + Duration::from_secs(55)).is_none());
}

#[test]
fn unregister_sends_expires_zero_on_the_same_call_id() {
    let mut reg = Registration::new(config()).unwrap();
    let t0 = Instant::now();
    let first = reg.register(t0);
    reg.handle_response(&ok(60), t0);
    let bye = reg.unregister(t0);
    assert_eq!(bye.method, Method::Register);
    assert_eq!(bye.headers.get("Expires"), Some("0"));
    assert_eq!(bye.headers.call_id(), first.headers.call_id());
    assert_eq!(cseq(&bye), 2);
    assert!(reg.next_refresh().is_none());
}

// A control character in any header field would let a caller (or a hostile registrar) inject
// header lines, so each is refused before a request exists.
fn assert_rejected(cfg: RegistrationConfig, field: &str) {
    let err = Registration::new(cfg).expect_err(field);
    assert_eq!(
        err.to_string(),
        format!("{field} contains a control character")
    );
}

macro_rules! rejects_control_chars {
    ($name:ident, $field:ident) => {
        #[test]
        fn $name() {
            for bad in ["a\r\nInjected: 1", "a\nb", "a\0b", "a\tb", "a\u{7f}b"] {
                let mut cfg = config();
                cfg.$field = bad.into();
                assert_rejected(cfg, stringify!($field));
            }
        }
    };
}

rejects_control_chars!(rejects_control_characters_in_user, user);
rejects_control_chars!(rejects_control_characters_in_domain, domain);
rejects_control_chars!(rejects_control_characters_in_contact_host, contact_host);
rejects_control_chars!(rejects_control_characters_in_call_id, call_id);
rejects_control_chars!(rejects_control_characters_in_from_tag, from_tag);
rejects_control_chars!(rejects_control_characters_in_cnonce, cnonce);

#[test]
fn fails_instead_of_answering_a_challenge_with_a_control_character_in_the_nonce() {
    let mut reg = Registration::new(config()).unwrap();
    let t0 = Instant::now();
    reg.register(t0);
    let bad = response(
        401,
        "Unauthorized",
        &[(
            "WWW-Authenticate",
            "Digest realm=\"asterisk\", nonce=\"ab\rInjected: 1\", algorithm=MD5",
        )],
    );
    let ev = reg.handle_response(&bad, t0);
    assert!(
        matches!(&ev, RegistrationEvent::Failed { status: 401, reason } if reason.contains("control character")),
        "{ev:?}"
    );
}

#[test]
fn a_200_granting_expires_zero_to_a_register_asking_for_more_is_a_failure() {
    for granted in [ok(0), response(200, "OK", &[("Expires", "0")])] {
        let mut reg = Registration::new(config()).unwrap();
        let t0 = Instant::now();
        reg.register(t0);
        let ev = reg.handle_response(&granted, t0);
        assert!(
            matches!(&ev, RegistrationEvent::Failed { status: 200, reason } if reason.contains("Expires 0")),
            "{ev:?}"
        );
        assert!(reg.next_refresh().is_none());
    }
}

#[test]
fn a_refresh_is_never_due_sooner_than_one_second_after_the_200() {
    let mut reg = Registration::new(config()).unwrap();
    let t0 = Instant::now();
    reg.register(t0);
    assert_eq!(
        reg.handle_response(&ok(1), t0),
        RegistrationEvent::Registered { expires: 1 }
    );
    assert_eq!(reg.next_refresh(), Some(t0 + Duration::from_secs(1)));
}

#[test]
fn a_move_takes_back_the_address_that_was_given_and_the_one_that_was_seen() {
    let contacts = |request: &Request| -> Vec<String> {
        let all = request.headers.iter();
        all.filter(|(name, _)| name.eq_ignore_ascii_case("Contact"))
            .map(|(_, value)| value.to_string())
            .collect()
    };
    let now = Instant::now();
    let mut config = config();
    config.contact_host = "192.0.2.10:40000;transport=tcp".into();
    let mut registration = Registration::new(config).unwrap();
    registration.register(now);
    // Behind a router: the registrar saw the request come from elsewhere.
    let via = "SIP/2.0/TCP 192.0.2.10:40000;branch=z9hG4bK1;received=203.0.113.7;rport=6123";
    let granted = response(200, "OK", &[("Via", via), ("Expires", "300")]);
    registration.handle_response(&granted, now);

    let there = "198.51.100.4:41000;transport=tcp";
    registration.move_to(there.into()).unwrap();
    let taken_back = [
        format!("<sip:1001@{there}>"),
        "<sip:1001@192.0.2.10:40000;transport=tcp>;expires=0".into(),
        "<sip:1001@203.0.113.7:6123;transport=tcp>;expires=0".into(),
    ];
    assert_eq!(contacts(&registration.register(now)), taken_back);

    // Until the registrar has granted it; afterwards there is nothing to take back.
    registration.handle_response(&granted, now);
    assert_eq!(contacts(&registration.register(now)), taken_back[..1]);
}
