//! The outgoing half of the call state machine (RFC 3261 section 13.2): INVITE, one answered
//! challenge, the ACK for a 2xx, and BYE.
use bytes::Bytes;
use wisesip_sip::call::{Call, CallConfig, CallError, CallEvent};
use wisesip_sip::message::{Headers, Method, Request, Response, Uri};

const OFFER: &str = "v=0\r\no=- 1 1 IN IP4 192.0.2.10\r\n";
const ANSWER: &str = "v=0\r\no=- 2 2 IN IP4 192.0.2.20\r\n";

fn cfg() -> CallConfig {
    CallConfig {
        user: "1001".into(),
        password: "test1001".into(),
        domain: "pbx.example.com".into(),
        target: "1003".into(),
        contact: Uri::new("sip:1001@192.0.2.10:40000"),
        call_id: "c1@192.0.2.10".into(),
        from_tag: "ft1".into(),
        cnonce: "cn1".into(),
        session_timer: None,
    }
}

fn start() -> (Call, Request) {
    Call::outgoing(cfg(), Bytes::from_static(OFFER.as_bytes())).expect("call")
}

/// A response to `invite` as a server would build it.
fn response(invite: &Request, status: u16, extra: &[(&str, &str)], body: &str) -> Response {
    let mut headers = Headers::new();
    headers.push("From", invite.headers.get("From").unwrap());
    let to = invite.headers.get("To").unwrap();
    headers.push(
        "To",
        if status == 100 {
            to.to_string()
        } else {
            format!("{to};tag=remote9")
        },
    );
    headers.push("Call-ID", invite.headers.get("Call-ID").unwrap());
    headers.push("CSeq", invite.headers.get("CSeq").unwrap());
    for (name, value) in extra {
        headers.push(*name, *value);
    }
    headers.push("Content-Length", body.len().to_string());
    Response {
        status,
        reason: "Reason".into(),
        headers,
        body: Bytes::copy_from_slice(body.as_bytes()),
    }
}

fn ok(invite: &Request) -> Response {
    response(
        invite,
        200,
        &[("Contact", "<sip:1003@198.51.100.7:5070>")],
        ANSWER,
    )
}

const CHALLENGE: (&str, &str) = (
    "WWW-Authenticate",
    r#"Digest realm="asterisk", nonce="n0nce", algorithm=MD5, qop="auth""#,
);

#[test]
fn the_first_invite_carries_the_offer_and_addresses_the_target_at_the_domain() {
    let (_, invite) = start();
    assert_eq!(invite.method, Method::Invite);
    assert_eq!(invite.uri.as_str(), "sip:1003@pbx.example.com");
    let h = &invite.headers;
    assert_eq!(h.get("From"), Some("<sip:1001@pbx.example.com>;tag=ft1"));
    assert_eq!(h.get("To"), Some("<sip:1003@pbx.example.com>"));
    assert_eq!(h.get("Call-ID"), Some("c1@192.0.2.10"));
    assert_eq!(h.get("CSeq"), Some("1 INVITE"));
    assert_eq!(h.get("Contact"), Some("<sip:1001@192.0.2.10:40000>"));
    assert_eq!(h.get("Max-Forwards"), Some("70"));
    assert_eq!(h.get("Content-Type"), Some("application/sdp"));
    // 5 bytes of "v=0" plus CRLF, 27 of the origin line plus CRLF.
    assert_eq!(h.get("Content-Length"), Some("32"));
    assert_eq!(invite.body, OFFER.as_bytes());
    assert_eq!(h.get("Authorization"), None);
}

#[test]
fn an_ipv6_domain_is_in_brackets() {
    let config = CallConfig {
        domain: "2001:db8::1".into(),
        ..cfg()
    };
    let (_, invite) = Call::outgoing(config, Bytes::new()).unwrap();
    assert_eq!(invite.uri.as_str(), "sip:1003@[2001:db8::1]");
    let from = invite.headers.get("From").unwrap();
    assert!(from.starts_with("<sip:1001@[2001:db8::1]>"), "{from}");
}

#[test]
fn a_target_that_is_a_sip_uri_is_used_as_it_is() {
    let mut c = cfg();
    c.target = "sip:echo@other.example.org".into();
    let (_, invite) = Call::outgoing(c, Bytes::new()).unwrap();
    assert_eq!(invite.uri.as_str(), "sip:echo@other.example.org");
    assert_eq!(
        invite.headers.get("To"),
        Some("<sip:echo@other.example.org>")
    );
}

#[test]
fn a_line_break_in_the_target_is_refused() {
    let mut c = cfg();
    c.target = "1003\r\nX: 1".into();
    assert_eq!(
        Call::outgoing(c, Bytes::new()).unwrap_err(),
        CallError::ControlCharacter("target")
    );
}

#[test]
fn one_challenge_is_answered_with_credentials_and_a_second_one_is_final() {
    let (mut call, first) = start();
    let CallEvent::Send(second) = call.handle_response(&response(&first, 401, &[CHALLENGE], ""))
    else {
        panic!("expected a new INVITE");
    };
    assert_eq!(second.method, Method::Invite);
    assert_eq!(second.uri, first.uri);
    assert_eq!(second.headers.get("Call-ID"), first.headers.get("Call-ID"));
    assert_eq!(second.headers.get("From"), first.headers.get("From"));
    assert_eq!(second.headers.get("To"), Some("<sip:1003@pbx.example.com>"));
    assert_eq!(second.headers.get("CSeq"), Some("2 INVITE"));
    assert_eq!(second.body, first.body);
    let auth = second.headers.get("Authorization").expect("credentials");
    assert!(auth.starts_with("Digest "), "{auth}");
    assert!(auth.contains(r#"username="1001""#), "{auth}");
    assert!(auth.contains(r#"uri="sip:1003@pbx.example.com""#), "{auth}");
    assert!(auth.contains(r#"nonce="n0nce""#), "{auth}");

    assert_eq!(
        call.handle_response(&response(&second, 401, &[CHALLENGE], "")),
        CallEvent::Failed {
            status: 401,
            reason: "Reason".into()
        }
    );
    assert_eq!(call.bye(), None);
}

#[test]
fn a_proxy_challenge_is_answered_in_proxy_authorization() {
    let (mut call, first) = start();
    let challenge = ("Proxy-Authenticate", CHALLENGE.1);
    let CallEvent::Send(second) = call.handle_response(&response(&first, 407, &[challenge], ""))
    else {
        panic!("expected a new INVITE");
    };
    assert!(second.headers.get("Proxy-Authorization").is_some());
    assert_eq!(second.headers.get("Authorization"), None);
}

#[test]
fn ringing_then_a_200_gives_the_answer_and_an_ack_to_the_contact() {
    let (mut call, invite) = start();
    assert_eq!(
        call.handle_response(&response(&invite, 100, &[], "")),
        CallEvent::Ignored
    );
    assert_eq!(
        call.handle_response(&response(&invite, 180, &[], "")),
        CallEvent::Ringing
    );
    let CallEvent::Answered { ack, answer } = call.handle_response(&ok(&invite)) else {
        panic!("expected Answered");
    };
    assert_eq!(&answer[..], ANSWER.as_bytes());
    assert_eq!(ack.method, Method::Ack);
    assert_eq!(ack.uri.as_str(), "sip:1003@198.51.100.7:5070");
    assert_eq!(ack.headers.get("CSeq"), Some("1 ACK"));
    assert_eq!(
        ack.headers.get("To"),
        Some("<sip:1003@pbx.example.com>;tag=remote9")
    );
    assert_eq!(ack.headers.get("From"), invite.headers.get("From"));
    assert_eq!(ack.headers.get("Call-ID"), invite.headers.get("Call-ID"));

    // The peer did not see the ACK and repeats its 200: the same ACK again, nothing else.
    assert_eq!(
        call.handle_response(&ok(&invite)),
        CallEvent::ResendAck(ack)
    );
}

#[test]
fn the_ack_for_an_authenticated_invite_repeats_its_credentials() {
    let (mut call, first) = start();
    let CallEvent::Send(second) = call.handle_response(&response(&first, 401, &[CHALLENGE], ""))
    else {
        panic!("expected a new INVITE");
    };
    let CallEvent::Answered { ack, .. } = call.handle_response(&ok(&second)) else {
        panic!("expected Answered");
    };
    assert_eq!(ack.headers.get("CSeq"), Some("2 ACK"));
    assert_eq!(
        ack.headers.get("Authorization"),
        second.headers.get("Authorization")
    );
}

#[test]
fn bye_exists_only_once_the_call_is_established_and_counts_on_from_the_invite() {
    let (mut call, invite) = start();
    assert_eq!(call.bye(), None);
    call.handle_response(&ok(&invite));
    let bye = call.bye().expect("BYE");
    assert_eq!(bye.method, Method::Bye);
    assert_eq!(bye.uri.as_str(), "sip:1003@198.51.100.7:5070");
    assert_eq!(bye.headers.get("CSeq"), Some("2 BYE"));
    // One BYE per call.
    assert_eq!(call.bye(), None);
}

#[test]
fn a_rejection_fails_the_call() {
    let (mut call, invite) = start();
    assert_eq!(
        call.handle_response(&response(&invite, 486, &[], "")),
        CallEvent::Failed {
            status: 486,
            reason: "Reason".into()
        }
    );
    assert_eq!(call.bye(), None);
    assert_eq!(call.handle_response(&ok(&invite)), CallEvent::Ignored);
}

#[test]
fn a_200_that_names_no_contact_fails_the_call() {
    let (mut call, invite) = start();
    let event = call.handle_response(&response(&invite, 200, &[], ANSWER));
    assert_eq!(
        event,
        CallEvent::Failed {
            status: 200,
            reason: "unusable answer: missing Contact".into()
        }
    );
}

const OTHER_OFFER: &str = "v=0\r\no=- 1 2 IN IP4 192.0.2.10\r\ns=other\r\n";

fn sent(event: CallEvent) -> Request {
    match event {
        CallEvent::Send(request) => request,
        other => panic!("expected a new INVITE, got {other:?}"),
    }
}

#[test]
fn a_488_is_answered_once_by_an_invite_with_the_other_offer_which_may_be_challenged_too() {
    let (mut call, invite) = start();
    call.offer_after_488(Bytes::from_static(OTHER_OFFER.as_bytes()));
    let first = sent(call.handle_response(&response(&invite, 401, &[CHALLENGE], "")));
    assert_eq!(first.body, invite.body);
    let other = sent(call.handle_response(&response(&first, 488, &[], "")));
    assert_eq!(other.body, OTHER_OFFER.as_bytes());
    let length = OTHER_OFFER.len().to_string();
    assert_eq!(other.headers.get("Content-Length"), Some(length.as_str()));
    assert_eq!(other.headers.get("CSeq"), Some("3 INVITE"));
    for name in ["Call-ID", "From", "To"] {
        assert_eq!(other.headers.get(name), invite.headers.get(name));
    }
    let again = sent(call.handle_response(&response(&other, 401, &[CHALLENGE], "")));
    assert_eq!(again.body, OTHER_OFFER.as_bytes());
    assert!(again.headers.get("Authorization").is_some());
    let end = call.handle_response(&response(&again, 488, &[], ""));
    assert!(
        matches!(end, CallEvent::Failed { status: 488, .. }),
        "{end:?}"
    );
}

#[test]
fn a_488_is_final_without_another_offer_and_for_a_cancelled_call() {
    let (mut call, invite) = start();
    let end = call.handle_response(&response(&invite, 488, &[], ""));
    assert!(
        matches!(end, CallEvent::Failed { status: 488, .. }),
        "{end:?}"
    );

    let (mut call, invite) = start();
    call.offer_after_488(Bytes::from_static(OTHER_OFFER.as_bytes()));
    call.handle_response(&response(&invite, 180, &[], ""));
    assert!(
        call.cancel("SIP/2.0/UDP 192.0.2.10;branch=z9hG4bKx")
            .is_some()
    );
    let end = call.handle_response(&response(&invite, 488, &[], ""));
    assert!(matches!(end, CallEvent::Cancelled), "{end:?}");
}
