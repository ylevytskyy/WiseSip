//! CANCEL in the call state machine (RFC 3261 sections 9.1 and 9.2): the caller cancels its
//! INVITE, the callee is cancelled while it rings.
use bytes::Bytes;
use wisesip_sip::call::{Call, CallConfig, CallEvent};
use wisesip_sip::message::{Headers, Method, Request, Response, Uri};

const OFFER: &str = "v=0\r\no=- 1 1 IN IP4 192.0.2.10\r\n";
const ANSWER: &str = "v=0\r\no=- 2 2 IN IP4 192.0.2.20\r\n";
/// The top Via of our INVITE, which the driver adds; the Call never sees it.
const VIA: &str = "SIP/2.0/UDP 192.0.2.10:40000;branch=z9hG4bKfirst";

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

const IN_OFFER: &str = "v=0\r\no=- 1 1 IN IP4 198.51.100.7\r\n";
const IN_TO: &str = "<sip:1003@192.0.2.10:40000>;tag=to9";
const IN_VIA: &str = "SIP/2.0/UDP 198.51.100.7:5070;branch=z9hG4bKinv";

fn incoming_invite() -> Request {
    let mut h = Headers::new();
    h.push("Via", IN_VIA);
    h.push("Record-Route", "<sip:198.51.100.7:5070;lr>");
    h.push("From", "\"Caller\" <sip:1001@pbx.example.com>;tag=from7");
    h.push("To", "<sip:1003@192.0.2.10:40000>");
    h.push("Call-ID", "in-1@pbx");
    h.push("CSeq", "102 INVITE");
    h.push("Contact", "<sip:1001@198.51.100.7:5070>");
    h.push("Content-Type", "application/sdp");
    h.push("Content-Length", IN_OFFER.len().to_string());
    Request {
        method: Method::Invite,
        uri: Uri::new("sip:1003@192.0.2.10:40000"),
        headers: h,
        body: Bytes::from_static(IN_OFFER.as_bytes()),
    }
}

fn incoming() -> Call {
    let contact = Uri::new("sip:1003@192.0.2.10:40000");
    Call::incoming(&incoming_invite(), "to9".into(), contact).expect("call")
}

/// The CANCEL for `incoming_invite()` as the caller's side builds it, with `via` on top.
fn incoming_cancel(via: &str, call_id: &str) -> Request {
    let invite = incoming_invite();
    let mut h = Headers::new();
    h.push("Via", via);
    h.push("From", invite.headers.get("From").unwrap());
    h.push("To", invite.headers.get("To").unwrap());
    h.push("Call-ID", call_id);
    h.push("CSeq", "102 CANCEL");
    h.push("Max-Forwards", "70");
    h.push("Content-Length", "0");
    Request {
        method: Method::Cancel,
        uri: invite.uri,
        headers: h,
        body: Bytes::new(),
    }
}

#[test]
fn a_cancel_for_the_ringing_invite_gets_200_and_the_invite_gets_487_with_our_tag() {
    let mut call = incoming();
    call.ringing();
    let reply = call.handle_cancel(&incoming_cancel(IN_VIA, "in-1@pbx"));
    assert!(reply.cancelled);
    let ok = reply.response;
    assert_eq!((ok.status, ok.reason.as_str()), (200, "OK"));
    assert_eq!(ok.headers.get("CSeq"), Some("102 CANCEL"));
    assert_eq!(ok.headers.get("Via"), Some(IN_VIA));
    assert_eq!(ok.headers.get("To"), Some(IN_TO));
    let terminated = reply.invite_response.expect("a 487 for the INVITE");
    assert_eq!(
        (terminated.status, terminated.reason.as_str()),
        (487, "Request Terminated")
    );
    assert_eq!(terminated.headers.get("CSeq"), Some("102 INVITE"));
    assert_eq!(terminated.headers.get("Via"), Some(IN_VIA));
    assert_eq!(terminated.headers.get("To"), Some(IN_TO));
    assert_eq!(terminated.headers.get("Call-ID"), Some("in-1@pbx"));
    // The call is over: no 2xx is repeated, no BYE is possible.
    assert_eq!(call.next_timeout(), None);
    assert_eq!(call.bye(), None);
}

#[test]
fn a_cancel_after_the_2xx_gets_200_only_and_the_call_goes_on() {
    let mut call = incoming();
    call.ringing();
    let t0 = std::time::Instant::now();
    call.answer(Bytes::from_static(b"v=0\r\n"), t0);
    let reply = call.handle_cancel(&incoming_cancel(IN_VIA, "in-1@pbx"));
    assert_eq!(reply.response.status, 200);
    assert_eq!(reply.response.headers.get("To"), Some(IN_TO));
    assert_eq!(reply.invite_response, None);
    assert!(!reply.cancelled);
    // The 2xx is still repeated until its ACK, and the call still comes up.
    assert!(call.next_timeout().is_some());
    let mut ack = incoming_cancel(
        "SIP/2.0/UDP 198.51.100.7:5070;branch=z9hG4bKack",
        "in-1@pbx",
    );
    ack.method = Method::Ack;
    let mut h = Headers::new();
    for (name, value) in ack.headers.iter() {
        match name {
            "To" => h.push("To", IN_TO),
            "CSeq" => h.push("CSeq", "102 ACK"),
            _ => h.push(name, value),
        }
    }
    ack.headers = h;
    call.handle_ack(&ack);
    assert!(call.bye().is_some());
}

#[test]
fn a_cancel_after_a_refusal_or_a_cancel_gets_200_only() {
    let mut call = incoming();
    call.reject(486, "Busy Here");
    let reply = call.handle_cancel(&incoming_cancel(IN_VIA, "in-1@pbx"));
    assert_eq!(reply.response.status, 200);
    assert_eq!(reply.invite_response, None);
    assert!(!reply.cancelled);

    // The CANCEL again (the far end repeats it): 200, no second 487.
    let mut call = incoming();
    assert!(
        call.handle_cancel(&incoming_cancel(IN_VIA, "in-1@pbx"))
            .cancelled
    );
    let again = call.handle_cancel(&incoming_cancel(IN_VIA, "in-1@pbx"));
    assert_eq!(again.response.status, 200);
    assert_eq!(again.response.headers.get("To"), Some(IN_TO));
    assert_eq!(again.invite_response, None);
    assert!(!again.cancelled);
}

#[test]
fn a_cancel_with_another_branch_gets_481_and_the_call_rings_on() {
    let mut call = incoming();
    let other = "SIP/2.0/UDP 198.51.100.7:5070;branch=z9hG4bKother";
    let reply = call.handle_cancel(&incoming_cancel(other, "in-1@pbx"));
    assert_eq!(reply.response.status, 481);
    assert_eq!(reply.response.headers.get("CSeq"), Some("102 CANCEL"));
    assert_eq!(reply.invite_response, None);
    assert!(!reply.cancelled);
    // Still ringing: it can be answered.
    let ok = call.answer(Bytes::new(), std::time::Instant::now());
    assert_eq!(ok.status, 200);
    assert!(call.next_timeout().is_some());
}

#[test]
fn a_cancel_with_another_call_id_or_sent_by_gets_481() {
    let mut call = incoming();
    let reply = call.handle_cancel(&incoming_cancel(IN_VIA, "other@pbx"));
    assert_eq!(reply.response.status, 481);
    assert!(!reply.cancelled);
    let elsewhere = "SIP/2.0/UDP 203.0.113.9:5070;branch=z9hG4bKinv";
    let reply = call.handle_cancel(&incoming_cancel(elsewhere, "in-1@pbx"));
    assert_eq!(reply.response.status, 481);
    assert!(!reply.cancelled);
    assert!(call.next_timeout().is_none() && call.reject(486, "Busy Here").status == 486);
}

#[test]
fn a_calling_call_answers_a_cancel_with_481() {
    let (mut call, _) = start();
    let reply = call.handle_cancel(&incoming_cancel(IN_VIA, "c1@192.0.2.10"));
    assert_eq!(reply.response.status, 481);
    assert!(!reply.cancelled);
}

#[test]
fn after_a_180_cancel_returns_a_cancel_that_matches_the_invite() {
    let (mut call, invite) = start();
    assert_eq!(
        call.handle_response(&response(&invite, 180, &[], "")),
        CallEvent::Ringing
    );
    let cancel = call.cancel(VIA).expect("a CANCEL after a 180");
    assert_eq!(cancel.method, Method::Cancel);
    assert_eq!(cancel.uri, invite.uri);
    let h = &cancel.headers;
    assert_eq!(h.get_all("Via").collect::<Vec<_>>(), [VIA]);
    assert_eq!(h.get("Call-ID"), Some("c1@192.0.2.10"));
    assert_eq!(h.get("From"), Some("<sip:1001@pbx.example.com>;tag=ft1"));
    assert_eq!(h.get("To"), Some("<sip:1003@pbx.example.com>"));
    assert_eq!(h.get("CSeq"), Some("1 CANCEL"));
    assert_eq!(h.get("Max-Forwards"), Some("70"));
    assert_eq!(h.get("Content-Length"), Some("0"));
    assert!(cancel.body.is_empty());
}

#[test]
fn before_any_provisional_response_cancel_waits_and_the_first_one_brings_it() {
    let (mut call, invite) = start();
    assert_eq!(call.cancel(VIA), None);
    let CallEvent::Cancel(cancel) = call.handle_response(&response(&invite, 180, &[], "")) else {
        panic!("the 180 should bring the CANCEL");
    };
    assert_eq!(cancel.method, Method::Cancel);
    assert_eq!(cancel.headers.get("CSeq"), Some("1 CANCEL"));
    assert_eq!(cancel.headers.get_all("Via").collect::<Vec<_>>(), [VIA]);
    assert_eq!(cancel.headers.get("Call-ID"), invite.headers.get("Call-ID"));
    // It is handed out once.
    assert_eq!(call.cancel(VIA), None);
    assert_eq!(
        call.handle_response(&response(&invite, 183, &[], "")),
        CallEvent::Ringing
    );
}

#[test]
fn the_487_after_a_cancel_ends_the_call_as_cancelled_not_failed() {
    let (mut call, invite) = start();
    call.handle_response(&response(&invite, 180, &[], ""));
    call.cancel(VIA).expect("a CANCEL");
    assert_eq!(
        call.handle_response(&response(&invite, 487, &[], "")),
        CallEvent::Cancelled
    );
    assert_eq!(call.bye(), None);
    assert_eq!(call.cancel(VIA), None);
}

#[test]
fn a_487_nobody_asked_for_is_still_a_failure() {
    let (mut call, invite) = start();
    call.handle_response(&response(&invite, 180, &[], ""));
    assert_eq!(
        call.handle_response(&response(&invite, 487, &[], "")),
        CallEvent::Failed {
            status: 487,
            reason: "Reason".into()
        }
    );
}

#[test]
fn any_other_final_failure_after_a_cancel_also_ends_it_as_cancelled() {
    for status in [486, 603, 500] {
        let (mut call, invite) = start();
        call.handle_response(&response(&invite, 180, &[], ""));
        call.cancel(VIA).expect("a CANCEL");
        assert_eq!(
            call.handle_response(&response(&invite, status, &[], "")),
            CallEvent::Cancelled,
            "{status}"
        );
    }
}

#[test]
fn a_final_failure_that_comes_before_the_held_back_cancel_ends_it_as_cancelled() {
    let (mut call, invite) = start();
    assert_eq!(call.cancel(VIA), None);
    assert_eq!(
        call.handle_response(&response(&invite, 404, &[], "")),
        CallEvent::Cancelled
    );
}

#[test]
fn a_challenge_after_a_cancel_is_not_answered() {
    let (mut call, invite) = start();
    call.handle_response(&response(&invite, 180, &[], ""));
    call.cancel(VIA).expect("a CANCEL");
    let challenge = (
        "WWW-Authenticate",
        r#"Digest realm="asterisk", nonce="n0nce", algorithm=MD5, qop="auth""#,
    );
    assert_eq!(
        call.handle_response(&response(&invite, 401, &[challenge], "")),
        CallEvent::Cancelled
    );
}

fn ok(invite: &Request) -> Response {
    response(
        invite,
        200,
        &[("Contact", "<sip:1003@198.51.100.7:5070>")],
        ANSWER,
    )
}

#[test]
fn a_2xx_that_crosses_the_cancel_gives_the_ack_and_a_bye_and_ends_the_call() {
    let (mut call, invite) = start();
    call.handle_response(&response(&invite, 180, &[], ""));
    call.cancel(VIA).expect("a CANCEL");
    let CallEvent::HungUp { ack, bye } = call.handle_response(&ok(&invite)) else {
        panic!("expected the ACK and a BYE");
    };
    assert_eq!(ack.method, Method::Ack);
    assert_eq!(ack.uri.as_str(), "sip:1003@198.51.100.7:5070");
    assert_eq!(ack.headers.get("CSeq"), Some("1 ACK"));
    assert_eq!(
        ack.headers.get("To"),
        Some("<sip:1003@pbx.example.com>;tag=remote9")
    );
    assert_eq!(bye.method, Method::Bye);
    assert_eq!(bye.uri.as_str(), "sip:1003@198.51.100.7:5070");
    assert_eq!(bye.headers.get("CSeq"), Some("2 BYE"));
    assert_eq!(bye.headers.get("Call-ID"), invite.headers.get("Call-ID"));
    assert_eq!(
        bye.headers.get("To"),
        Some("<sip:1003@pbx.example.com>;tag=remote9")
    );
    assert_eq!(call.bye(), None, "the call is over: one BYE only");
    assert_eq!(call.cancel(VIA), None);
}

#[test]
fn a_2xx_before_any_provisional_response_also_gives_the_ack_and_a_bye() {
    let (mut call, invite) = start();
    assert_eq!(call.cancel(VIA), None);
    assert!(matches!(
        call.handle_response(&ok(&invite)),
        CallEvent::HungUp { .. }
    ));
}

#[test]
fn cancel_on_an_established_or_ended_call_does_nothing() {
    let (mut call, invite) = start();
    call.handle_response(&response(&invite, 180, &[], ""));
    assert!(matches!(
        call.handle_response(&ok(&invite)),
        CallEvent::Answered { .. }
    ));
    assert_eq!(call.cancel(VIA), None);
    assert!(call.bye().is_some(), "the call is still up");

    let (mut call, invite) = start();
    call.handle_response(&response(&invite, 180, &[], ""));
    call.handle_response(&response(&invite, 486, &[], ""));
    assert_eq!(call.cancel(VIA), None);
    // Nothing is held back either: a late response is ignored.
    assert_eq!(
        call.handle_response(&response(&invite, 180, &[], "")),
        CallEvent::Ignored
    );
}

#[test]
fn a_retried_invite_is_cancelled_by_its_own_branch_and_cseq() {
    const VIA2: &str = "SIP/2.0/UDP 192.0.2.10:40000;branch=z9hG4bKsecond";
    let challenge = (
        "WWW-Authenticate",
        r#"Digest realm="asterisk", nonce="n0nce", algorithm=MD5, qop="auth""#,
    );
    let (mut call, first) = start();
    call.handle_response(&response(&first, 100, &[], ""));
    let CallEvent::Send(second) = call.handle_response(&response(&first, 401, &[challenge], ""))
    else {
        panic!("expected a new INVITE");
    };
    // The 100 belonged to the first INVITE: the second has drawn nothing yet.
    assert_eq!(call.cancel(VIA2), None);
    let CallEvent::Cancel(cancel) = call.handle_response(&response(&second, 180, &[], "")) else {
        panic!("the second INVITE's 180 should bring the CANCEL");
    };
    let h = &cancel.headers;
    assert_eq!(h.get_all("Via").collect::<Vec<_>>(), [VIA2]);
    assert_eq!(h.get("CSeq"), Some("2 CANCEL"));
    assert_eq!(h.get("Call-ID"), second.headers.get("Call-ID"));
    assert_eq!(h.get("To"), second.headers.get("To"));
    assert_eq!(h.get("From"), second.headers.get("From"));
    assert_eq!(cancel.uri, second.uri);
    assert_eq!(h.get("Authorization"), None);
    assert_eq!(
        call.handle_response(&response(&second, 487, &[], "")),
        CallEvent::Cancelled
    );
}

#[test]
fn a_late_provisional_response_of_the_first_invite_does_not_release_the_second_ones_cancel() {
    const VIA2: &str = "SIP/2.0/UDP 192.0.2.10:40000;branch=z9hG4bKsecond";
    let challenge = (
        "WWW-Authenticate",
        r#"Digest realm="asterisk", nonce="n0nce", algorithm=MD5, qop="auth""#,
    );
    let (mut call, first) = start();
    let CallEvent::Send(second) = call.handle_response(&response(&first, 401, &[challenge], ""))
    else {
        panic!("expected a new INVITE");
    };
    assert_eq!(call.cancel(VIA2), None);
    // A 180 for CSeq 1 is not a provisional response for CSeq 2 (section 9.1).
    assert_eq!(
        call.handle_response(&response(&first, 180, &[], "")),
        CallEvent::Ringing
    );
    assert!(matches!(
        call.handle_response(&response(&second, 180, &[], "")),
        CallEvent::Cancel(_)
    ));
}

#[test]
fn a_100_trying_is_a_provisional_response_for_a_cancel() {
    let (mut call, invite) = start();
    assert_eq!(call.cancel(VIA), None);
    let CallEvent::Cancel(cancel) = call.handle_response(&response(&invite, 100, &[], "")) else {
        panic!("the 100 should bring the CANCEL");
    };
    assert_eq!(cancel.headers.get("CSeq"), Some("1 CANCEL"));

    let (mut call, invite) = start();
    assert_eq!(
        call.handle_response(&response(&invite, 100, &[], "")),
        CallEvent::Ignored
    );
    assert!(call.cancel(VIA).is_some());
}

/// A ringing call for an INVITE with `to` as its To value, and the CANCEL for that INVITE.
fn ringing_call_with_to(to: &str) -> (Call, Request) {
    let with_to = |request: &mut Request| {
        let mut h = Headers::new();
        for (name, value) in request.headers.iter() {
            if name == "To" {
                h.push("To", to);
            } else {
                h.push(name, value);
            }
        }
        request.headers = h;
    };
    let mut invite = incoming_invite();
    with_to(&mut invite);
    let call =
        Call::incoming(&invite, "to9".into(), Uri::new("sip:1003@192.0.2.10:40000")).expect("call");
    call.ringing();
    let mut cancel = incoming_cancel(IN_VIA, "in-1@pbx");
    with_to(&mut cancel);
    (call, cancel)
}

#[test]
fn the_200_to_a_cancel_keeps_the_whole_to_value_and_adds_only_our_tag() {
    for to in [
        "<sip:1003@192.0.2.10:40000;transport=tcp>",
        "\"A;B\" <sip:1003@192.0.2.10:40000>",
        "<sip:1003@192.0.2.10:40000>;x=y",
    ] {
        let (mut call, cancel) = ringing_call_with_to(to);
        let reply = call.handle_cancel(&cancel);
        let expected = format!("{to};tag=to9");
        assert_eq!(reply.response.headers.get("To"), Some(expected.as_str()));
        let terminated = reply.invite_response.expect("487");
        assert_eq!(terminated.headers.get("To"), Some(expected.as_str()));
    }
}

/// A BYE as the far end with `tag` sends it in the dialog its 2xx makes.
fn bye_from(tag: &str, call_id: &str, our_tag: &str) -> Request {
    let mut h = Headers::new();
    h.push("Via", "SIP/2.0/UDP 198.51.100.7:5070;branch=z9hG4bKbye");
    h.push("From", format!("<sip:1003@pbx.example.com>;tag={tag}"));
    h.push("To", format!("<sip:1001@pbx.example.com>;tag={our_tag}"));
    h.push("Call-ID", call_id);
    h.push("CSeq", "1 BYE");
    h.push("Content-Length", "0");
    Request {
        method: Method::Bye,
        uri: Uri::new("sip:1001@192.0.2.10:40000"),
        headers: h,
        body: Bytes::new(),
    }
}

#[test]
fn a_bye_before_the_2xx_ends_the_call_and_each_copy_of_the_2xx_gets_only_the_ack() {
    // With the cancel that gives the INVITE up, and without one.
    for cancels in [true, false] {
        let (mut call, invite) = start();
        call.handle_response(&response(&invite, 180, &[], ""));
        let reply = call.handle_request(&bye_from("remote9", "c1@192.0.2.10", "ft1"));
        assert_eq!((reply.response.status, reply.ended), (200, true));
        if cancels {
            assert!(call.cancel(VIA).is_some());
        }
        for _ in 0..2 {
            let CallEvent::ResendAck(ack) = call.handle_response(&ok(&invite)) else {
                panic!("expected the ACK alone");
            };
            assert_eq!(ack.method, Method::Ack);
            assert_eq!(ack.headers.get("CSeq"), Some("1 ACK"));
            assert_eq!(
                ack.headers.get("To"),
                Some("<sip:1003@pbx.example.com>;tag=remote9")
            );
        }
        assert_eq!(call.bye(), None, "the far end has hung up already");
    }
}

#[test]
fn after_a_bye_before_the_2xx_another_forks_2xx_is_still_hung_up() {
    let (mut call, invite) = start();
    call.handle_response(&response(&invite, 180, &[], ""));
    assert!(
        call.handle_request(&bye_from("fork1", "c1@192.0.2.10", "ft1"))
            .ended
    );
    assert!(call.cancel(VIA).is_some());
    // This 2xx has the tag `remote9`.
    assert!(matches!(
        call.handle_response(&ok(&invite)),
        CallEvent::HungUp { .. }
    ));
}

#[test]
fn a_bye_that_is_not_for_the_invite_in_flight_gets_481_and_the_call_can_still_be_answered() {
    let (mut call, invite) = start();
    for (call_id, our_tag) in [("other@host", "ft1"), ("c1@192.0.2.10", "other")] {
        let reply = call.handle_request(&bye_from("remote9", call_id, our_tag));
        assert_eq!((reply.response.status, reply.ended), (481, false));
    }
    assert!(matches!(
        call.handle_response(&ok(&invite)),
        CallEvent::Answered { .. }
    ));
}

/// The 2xx of the far end with `tag`, as `ok` is that of `remote9`.
fn ok_from(invite: &Request, tag: &str) -> Response {
    let mut response = ok(invite);
    let mut h = Headers::new();
    for (name, value) in response.headers.iter() {
        if name == "To" {
            h.push(name, value.replace("remote9", tag));
        } else {
            h.push(name, value);
        }
    }
    response.headers = h;
    response
}

#[test]
fn after_the_call_was_given_up_each_fork_gets_its_own_ack_and_one_bye() {
    let to = |tag: &str| format!("<sip:1003@pbx.example.com>;tag={tag}");
    // Who hung up first with a BYE, if anyone (else we cancelled), and the order of the 2xx.
    for (left_by, forks) in [
        (Some("fork1"), ["fork1", "fork2"]),
        (Some("fork1"), ["fork2", "fork1"]),
        (None, ["fork1", "fork2"]),
    ] {
        let (mut call, invite) = start();
        call.handle_response(&response(&invite, 180, &[], ""));
        if let Some(tag) = left_by {
            let reply = call.handle_request(&bye_from(tag, "c1@192.0.2.10", "ft1"));
            assert!(reply.ended);
        }
        call.cancel(VIA);
        for tag in forks {
            match call.handle_response(&ok_from(&invite, tag)) {
                CallEvent::ResendAck(ack) => {
                    assert_eq!(left_by, Some(tag), "{tag} was not hung up");
                    assert_eq!(ack.headers.get("To"), Some(to(tag).as_str()));
                }
                CallEvent::HungUp { ack, bye } => {
                    assert_ne!(left_by, Some(tag), "{tag} has hung up already");
                    assert_eq!(ack.headers.get("To"), Some(to(tag).as_str()));
                    assert_eq!(bye.headers.get("To"), Some(to(tag).as_str()));
                }
                other => panic!("{left_by:?}, {forks:?}, {tag}: {other:?}"),
            }
        }
        // Copies: the ACK of that fork, and no other BYE.
        for tag in forks {
            let CallEvent::ResendAck(ack) = call.handle_response(&ok_from(&invite, tag)) else {
                panic!("{left_by:?}, {forks:?}: a copy from {tag}");
            };
            assert_eq!(ack.headers.get("To"), Some(to(tag).as_str()));
        }
    }
}
