//! Pager-mode MESSAGE (RFC 3428): content types, building, and the receive-side checks.

use bytes::Bytes;
use wisesip_sip::pager::{
    MESSAGE_BODY_MAX_RELIABLE, MESSAGE_BODY_MAX_UDP, MediaType, PagerError, check_incoming,
    message_request,
};
use wisesip_sip::{Address, Headers, Method, Request, SipMessage, Uri, parse};

fn from() -> Address {
    Address {
        display_name: Some("Alice".into()),
        uri: Uri::new("sip:1201@pbx.test"),
        params: vec![("tag".into(), Some("ftag1".into()))],
    }
}

fn text_plain() -> MediaType {
    MediaType::parse("text/plain").unwrap()
}

fn incoming(content_type: Option<&str>, body: &[u8]) -> Request {
    let mut h = Headers::new();
    h.push("Via", "SIP/2.0/UDP h;branch=z9hG4bK1");
    h.push("From", "<sip:1201@pbx.test>;tag=a");
    h.push("To", "<sip:1202@pbx.test>");
    h.push("Call-ID", "c1");
    h.push("CSeq", "1 MESSAGE");
    if let Some(ct) = content_type {
        h.push("Content-Type", ct);
    }
    h.push("Content-Length", body.len().to_string());
    Request {
        method: Method::Message,
        uri: Uri::new("sip:1202@pbx.test"),
        headers: h,
        body: Bytes::copy_from_slice(body),
    }
}

#[test]
fn a_content_type_parses_to_lowercase_essence_and_keeps_parameter_values() {
    let m = MediaType::parse("Text/Plain; Charset=UTF-8").unwrap();
    assert_eq!(m.essence(), "text/plain");
    assert_eq!(m.params, vec![("charset".to_string(), "UTF-8".to_string())]);
    assert_eq!(m.to_string(), "text/plain; charset=UTF-8");
}

#[test]
fn malformed_content_types_are_bad_content_type() {
    let too_long = format!("text/{}", "a".repeat(252)); // 257 bytes
    for bad in [
        "text",
        "/plain",
        "text/",
        "",
        "text/pl\nain",
        too_long.as_str(),
    ] {
        assert_eq!(
            MediaType::parse(bad),
            Err(PagerError::BadContentType),
            "{bad:?}"
        );
    }
    let exactly_256 = format!("text/{}", "a".repeat(251));
    assert!(MediaType::parse(&exactly_256).is_ok());
}

#[test]
fn a_body_over_the_cap_or_empty_is_refused_when_building() {
    assert_eq!(MESSAGE_BODY_MAX_UDP, 1300);
    assert_eq!(MESSAGE_BODY_MAX_RELIABLE, 16384);
    let build = |len: usize, reliable: bool| {
        message_request(
            &from(),
            "sip:1202@pbx.test",
            "call-1",
            1,
            &text_plain(),
            &vec![b'a'; len],
            reliable,
        )
    };
    assert_eq!(
        build(1301, false),
        Err(PagerError::BodyTooLarge { max: 1300 })
    );
    assert!(build(1300, false).is_ok());
    assert_eq!(
        build(16385, true),
        Err(PagerError::BodyTooLarge { max: 16384 })
    );
    assert!(build(16384, true).is_ok());
    assert_eq!(build(0, false), Err(PagerError::EmptyBody));
}

#[test]
fn a_built_request_survives_serialize_and_parse_with_exact_body_bytes() {
    let body = "Привіт, світе 👋".as_bytes();
    let ct = MediaType::parse("text/plain; charset=UTF-8").unwrap();
    let req = message_request(&from(), "sip:1202@pbx.test", "call-1", 7, &ct, body, false).unwrap();
    let parsed = match parse(&SipMessage::Request(req).to_bytes()).unwrap() {
        SipMessage::Request(r) => r,
        other => panic!("not a request: {other:?}"),
    };
    assert_eq!(parsed.method, Method::Message);
    assert_eq!(parsed.method.as_str(), "MESSAGE");
    assert_eq!(parsed.uri.as_str(), "sip:1202@pbx.test");
    assert_eq!(
        parsed.headers.get("Content-Type"),
        Some("text/plain; charset=UTF-8")
    );
    assert_eq!(parsed.headers.content_length().unwrap(), Some(body.len()));
    assert_eq!(parsed.headers.get("Max-Forwards"), Some("70"));
    assert_eq!(parsed.headers.get("Contact"), None);
    assert_eq!(parsed.headers.cseq().unwrap().seq, 7);
    assert_eq!(parsed.headers.cseq().unwrap().method, Method::Message);
    assert_eq!(parsed.headers.call_id(), Some("call-1"));
    assert_eq!(parsed.headers.from().unwrap().tag(), Some("ftag1"));
    assert_eq!(&parsed.body[..], body);
}

#[test]
fn check_incoming_answers_413_415_and_accepts_allowlisted_types() {
    let allow = [text_plain()];

    let r =
        check_incoming(&incoming(Some("text/plain"), &[b'a'; 1301]), &allow, false).unwrap_err();
    assert_eq!(r.status, 413);
    assert!(check_incoming(&incoming(Some("text/plain"), &[b'a'; 1301]), &allow, true).is_ok());
    let r =
        check_incoming(&incoming(Some("text/plain"), &[b'a'; 16385]), &allow, true).unwrap_err();
    assert_eq!(r.status, 413);

    let r = check_incoming(&incoming(Some("image/png"), b"x"), &allow, false).unwrap_err();
    assert_eq!(r.status, 415);
    assert_eq!(r.headers.get("Accept"), Some("text/plain"));

    let r = check_incoming(&incoming(None, b"x"), &allow, false).unwrap_err();
    assert_eq!(r.status, 415);

    let r = check_incoming(
        &incoming(Some("text/plain; charset=latin1"), b"x"),
        &allow,
        false,
    )
    .unwrap_err();
    assert_eq!(r.status, 415);

    for ok in [
        "text/plain",
        "TEXT/Plain; charset=UTF-8",
        "text/plain; charset=\"utf-8\"",
        "text/plain; foo=bar",
    ] {
        assert!(
            check_incoming(&incoming(Some(ok), "привіт".as_bytes()), &allow, false).is_ok(),
            "{ok}"
        );
    }
}
