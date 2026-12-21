//! Requests from the far end during a call (RFC 3261 sections 12.2.2 and 15.1.2), and requests
//! that belong to no call.
use bytes::Bytes;
use wisesip_sip::call::{Call, CallConfig, outside_dialog};
use wisesip_sip::message::{Headers, Method, Request, Response, Uri};

fn established() -> Call {
    let (mut call, invite) = Call::outgoing(
        CallConfig {
            user: "1001".into(),
            password: "pw".into(),
            domain: "pbx.example.com".into(),
            target: "1003".into(),
            contact: Uri::new("sip:1001@192.0.2.10:40000"),
            call_id: "c1@192.0.2.10".into(),
            from_tag: "ft1".into(),
            cnonce: "cn1".into(),
            session_timer: None,
        },
        Bytes::from_static(b"v=0\r\n"),
    )
    .unwrap();
    let mut ok = Response::for_request(&invite, 200, "OK");
    let mut h = Headers::new();
    for (name, value) in ok.headers.iter() {
        if name == "To" {
            // The response already has a derived To tag: the far end's own replaces it.
            let bare = value.split(";tag=").next().unwrap_or(value);
            h.push("To", format!("{bare};tag=remote9"));
        } else {
            h.push(name, value);
        }
    }
    h.push("Contact", "<sip:1003@198.51.100.7:5070>");
    ok.headers = h;
    call.handle_response(&ok);
    call
}

/// A request from the far end inside the dialog of `established()`.
fn from_peer(method: Method, cseq: u32) -> Request {
    let mut h = Headers::new();
    h.push("Via", "SIP/2.0/UDP 198.51.100.7:5070;branch=z9hG4bKpeer");
    h.push("From", "<sip:1003@pbx.example.com>;tag=remote9");
    h.push("To", "<sip:1001@pbx.example.com>;tag=ft1");
    h.push("Call-ID", "c1@192.0.2.10");
    h.push("CSeq", format!("{cseq} {method}"));
    h.push("Content-Length", "0");
    Request {
        method,
        uri: Uri::new("sip:1001@192.0.2.10:40000"),
        headers: h,
        body: Bytes::new(),
    }
}

fn with_call_id(mut request: Request, call_id: &str) -> Request {
    let mut h = Headers::new();
    for (name, value) in request.headers.iter() {
        h.push(name, if name == "Call-ID" { call_id } else { value });
    }
    request.headers = h;
    request
}

#[test]
fn a_bye_from_the_far_end_is_answered_200_and_ends_the_call() {
    let mut call = established();
    let bye = from_peer(Method::Bye, 1);
    let reply = call.handle_request(&bye);
    assert_eq!(reply.response.status, 200);
    assert!(reply.ended);
    // The response echoes the dialog: the peer's Via, both tags, Call-ID and CSeq.
    for name in ["Via", "From", "To", "Call-ID", "CSeq"] {
        assert_eq!(
            reply.response.headers.get(name),
            bye.headers.get(name),
            "{name}"
        );
    }
    // The call is over: there is nothing left to hang up.
    assert_eq!(call.bye(), None);
}

#[test]
fn after_the_call_ended_its_dialog_no_longer_exists() {
    let mut call = established();
    call.handle_request(&from_peer(Method::Bye, 1));
    let again = call.handle_request(&from_peer(Method::Bye, 2));
    assert_eq!((again.response.status, again.ended), (481, false));
}

#[test]
fn a_bye_for_another_call_gets_481_and_changes_nothing() {
    let mut call = established();
    let reply = call.handle_request(&with_call_id(from_peer(Method::Bye, 1), "other@host"));
    assert_eq!((reply.response.status, reply.ended), (481, false));
    assert!(call.bye().is_some(), "our call is still up");
}

#[test]
fn a_request_with_a_cseq_not_above_the_last_one_gets_500() {
    let mut call = established();
    assert_eq!(
        call.handle_request(&from_peer(Method::Options, 5))
            .response
            .status,
        200
    );
    let stale = call.handle_request(&from_peer(Method::Bye, 5));
    assert_eq!((stale.response.status, stale.ended), (500, false));
    let older = call.handle_request(&from_peer(Method::Bye, 4));
    assert_eq!((older.response.status, older.ended), (500, false));
    let fresh = call.handle_request(&from_peer(Method::Bye, 6));
    assert_eq!((fresh.response.status, fresh.ended), (200, true));
}

#[test]
fn a_reinvite_without_a_body_is_refused_with_488_and_the_call_goes_on() {
    let mut call = established();
    let reply = call.handle_request(&from_peer(Method::Invite, 1));
    assert_eq!((reply.response.status, reply.ended), (488, false));
    assert!(call.bye().is_some());
}

#[test]
fn a_method_we_do_not_implement_gets_405_with_what_we_allow() {
    let mut call = established();
    let reply = call.handle_request(&from_peer(Method::Other("MESSAGE".into()), 1));
    assert_eq!((reply.response.status, reply.ended), (405, false));
    assert_eq!(
        reply.response.headers.get("Allow"),
        Some("INVITE, ACK, CANCEL, BYE, OPTIONS")
    );
}

#[test]
fn requests_outside_any_call_get_their_status() {
    let outside = |method: Method| {
        let request = with_call_id(from_peer(method, 1), "nobody@host");
        outside_dialog(&request)
    };
    let options = outside(Method::Options);
    assert_eq!(options.status, 200);
    assert_eq!(
        options.headers.get("Allow"),
        Some("INVITE, ACK, CANCEL, BYE, OPTIONS")
    );
    assert_eq!(outside(Method::Bye).status, 481);
    assert_eq!(outside(Method::Cancel).status, 481);
    // A re-INVITE (the To tag names a dialog) for a dialog that is not here.
    assert_eq!(outside(Method::Invite).status, 481);
    // A new call: nobody is taking calls here.
    let mut new_call = from_peer(Method::Invite, 1);
    let mut h = Headers::new();
    for (name, value) in new_call.headers.iter() {
        h.push(
            name,
            if name == "To" {
                "<sip:1001@pbx.example.com>"
            } else {
                value
            },
        );
    }
    new_call.headers = h;
    assert_eq!(outside_dialog(&new_call).status, 480);
    assert_eq!(outside(Method::Other("MESSAGE".into())).status, 405);
    assert_eq!(outside(Method::Register).status, 405);
}
