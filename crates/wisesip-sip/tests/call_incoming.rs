//! The incoming half of the call state machine (RFC 3261 section 13.3): ring, answer with a
//! 2xx that is repeated until the ACK, and give up when no ACK ever comes.
use bytes::Bytes;
use std::time::{Duration, Instant};
use wisesip_sip::call::Call;
use wisesip_sip::message::{Headers, Method, Request, Uri};
use wisesip_sip::timers::Timers;

const OFFER: &str = "v=0\r\no=- 1 1 IN IP4 198.51.100.7\r\n";
const ANSWER: &str = "v=0\r\no=- 2 2 IN IP4 192.0.2.10\r\n";

fn invite() -> Request {
    let mut h = Headers::new();
    h.push("Via", "SIP/2.0/UDP 198.51.100.7:5070;branch=z9hG4bKinv");
    h.push("Record-Route", "<sip:198.51.100.7:5070;lr>");
    h.push("From", "\"Caller\" <sip:1001@pbx.example.com>;tag=from7");
    h.push("To", "<sip:1003@192.0.2.10:40000>");
    h.push("Call-ID", "in-1@pbx");
    h.push("CSeq", "102 INVITE");
    h.push("Contact", "<sip:1001@198.51.100.7:5070>");
    h.push("Content-Type", "application/sdp");
    h.push("Content-Length", OFFER.len().to_string());
    Request {
        method: Method::Invite,
        uri: Uri::new("sip:1003@192.0.2.10:40000"),
        headers: h,
        body: Bytes::from_static(OFFER.as_bytes()),
    }
}

fn without(mut request: Request, header: &str) -> Request {
    let mut h = Headers::new();
    for (name, value) in request.headers.iter() {
        if !name.eq_ignore_ascii_case(header) {
            h.push(name, value);
        }
    }
    request.headers = h;
    request
}

fn contact() -> Uri {
    Uri::new("sip:1003@192.0.2.10:40000")
}

fn incoming() -> Call {
    Call::incoming(&invite(), "to9".into(), contact()).expect("call")
}

/// A request from the caller inside the dialog.
fn from_caller(method: Method, cseq: u32) -> Request {
    let mut h = Headers::new();
    h.push("Via", "SIP/2.0/UDP 198.51.100.7:5070;branch=z9hG4bKnext");
    h.push("From", "\"Caller\" <sip:1001@pbx.example.com>;tag=from7");
    h.push("To", "<sip:1003@192.0.2.10:40000>;tag=to9");
    h.push("Call-ID", "in-1@pbx");
    h.push("CSeq", format!("{cseq} {method}"));
    h.push("Content-Length", "0");
    Request {
        method,
        uri: contact(),
        headers: h,
        body: Bytes::new(),
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

const TO: &str = "<sip:1003@192.0.2.10:40000>;tag=to9";

#[test]
fn the_offer_and_the_caller_are_readable_before_answering() {
    let call = incoming();
    assert_eq!(call.offer(), OFFER.as_bytes());
    assert_eq!(
        call.caller(),
        "\"Caller\" <sip:1001@pbx.example.com>;tag=from7"
    );
}

#[test]
fn ringing_and_the_answer_carry_our_tag_contact_and_the_route_back() {
    let mut call = incoming();
    let ringing = call.ringing();
    assert_eq!((ringing.status, ringing.reason.as_str()), (180, "Ringing"));
    assert_eq!(ringing.headers.get("To"), Some(TO));
    assert_eq!(
        ringing.headers.get("Contact"),
        Some("<sip:1003@192.0.2.10:40000>")
    );
    assert!(ringing.body.is_empty());

    let ok = call.answer(Bytes::from_static(ANSWER.as_bytes()), Instant::now());
    assert_eq!((ok.status, ok.reason.as_str()), (200, "OK"));
    let h = &ok.headers;
    assert_eq!(h.get("To"), Some(TO));
    assert_eq!(h.get("Via"), invite().headers.get("Via"));
    assert_eq!(h.get("From"), invite().headers.get("From"));
    assert_eq!(h.get("Call-ID"), Some("in-1@pbx"));
    assert_eq!(h.get("CSeq"), Some("102 INVITE"));
    assert_eq!(h.get("Record-Route"), Some("<sip:198.51.100.7:5070;lr>"));
    assert_eq!(h.get("Contact"), Some("<sip:1003@192.0.2.10:40000>"));
    assert_eq!(h.get("Content-Type"), Some("application/sdp"));
    assert_eq!(h.get("Content-Length"), Some("32"));
    assert_eq!(ok.body, ANSWER.as_bytes());
}

#[test]
fn the_200_is_repeated_at_t1_doubling_to_t2_until_the_ack() {
    let t0 = Instant::now();
    let mut call = incoming();
    let ok = call.answer(Bytes::from_static(ANSWER.as_bytes()), t0);
    let mut repeats = Vec::new();
    while let Some(next) = call.next_timeout() {
        if next > t0 + ms(12_000) {
            break;
        }
        assert_eq!(call.handle_timeout(next), None);
        if let Some(again) = call.poll_retransmit(next) {
            assert_eq!(again, ok);
            repeats.push(next - t0);
        }
    }
    assert_eq!(repeats, [500, 1500, 3500, 7500, 11_500].map(ms).to_vec());

    call.handle_ack(&from_caller(Method::Ack, 102));
    assert_eq!(call.next_timeout(), None);
    assert_eq!(call.poll_retransmit(t0 + ms(60_000)), None);
    assert_eq!(call.handle_timeout(t0 + ms(60_000)), None);
}

#[test]
fn without_an_ack_the_call_is_given_up_with_a_bye_after_64_t1() {
    let t0 = Instant::now();
    let mut call = incoming();
    call.answer(Bytes::from_static(ANSWER.as_bytes()), t0);
    let mut gave_up = None;
    while let Some(next) = call.next_timeout() {
        if let Some(bye) = call.handle_timeout(next) {
            gave_up = Some((next - t0, bye));
            break;
        }
        call.poll_retransmit(next);
    }
    let (at, bye) = gave_up.expect("a BYE");
    assert_eq!(at, ms(32_000));
    assert_eq!(bye.method, Method::Bye);
    assert_eq!(bye.uri.as_str(), "sip:1001@198.51.100.7:5070");
    assert_eq!(bye.headers.get("Route"), Some("<sip:198.51.100.7:5070;lr>"));
    assert_eq!(bye.headers.get("From"), Some(TO));
    assert_eq!(
        bye.headers.get("To"),
        Some("\"Caller\" <sip:1001@pbx.example.com>;tag=from7")
    );
    assert_eq!(bye.headers.get("CSeq"), Some("1 BYE"));
    assert_eq!(call.next_timeout(), None);
    assert_eq!(call.bye(), None);
}

#[test]
fn on_a_reliable_transport_the_200_is_not_repeated_but_the_ack_is_still_awaited() {
    let t0 = Instant::now();
    let mut call =
        Call::incoming_with(&invite(), "to9".into(), contact(), Timers::default(), true).unwrap();
    call.answer(Bytes::from_static(ANSWER.as_bytes()), t0);
    assert_eq!(call.next_timeout(), Some(t0 + ms(32_000)));
    assert_eq!(call.poll_retransmit(t0 + ms(31_000)), None);
    assert!(call.handle_timeout(t0 + ms(32_000)).is_some());
}

#[test]
fn an_ack_for_another_dialog_does_not_establish_the_call() {
    let t0 = Instant::now();
    let mut call = incoming();
    call.answer(Bytes::from_static(ANSWER.as_bytes()), t0);
    let mut stray = from_caller(Method::Ack, 102);
    let mut h = Headers::new();
    for (name, value) in stray.headers.iter() {
        h.push(
            name,
            if name == "Call-ID" {
                "other@pbx"
            } else {
                value
            },
        );
    }
    stray.headers = h;
    call.handle_ack(&stray);
    assert!(call.next_timeout().is_some(), "still waiting for our ACK");
}

#[test]
fn once_acknowledged_either_side_can_hang_up() {
    let t0 = Instant::now();
    let mut ours = incoming();
    assert_eq!(ours.bye(), None, "nothing to hang up before the call is up");
    ours.answer(Bytes::from_static(ANSWER.as_bytes()), t0);
    ours.handle_ack(&from_caller(Method::Ack, 102));
    let bye = ours.bye().expect("BYE");
    assert_eq!(bye.headers.get("CSeq"), Some("1 BYE"));
    assert_eq!(bye.uri.as_str(), "sip:1001@198.51.100.7:5070");

    let mut theirs = incoming();
    theirs.answer(Bytes::from_static(ANSWER.as_bytes()), t0);
    theirs.handle_ack(&from_caller(Method::Ack, 102));
    let reply = theirs.handle_request(&from_caller(Method::Bye, 103));
    assert_eq!((reply.response.status, reply.ended), (200, true));
}

#[test]
fn a_bye_before_the_ack_also_ends_the_call_and_stops_the_repeats() {
    let t0 = Instant::now();
    let mut call = incoming();
    call.answer(Bytes::from_static(ANSWER.as_bytes()), t0);
    let reply = call.handle_request(&from_caller(Method::Bye, 103));
    assert_eq!((reply.response.status, reply.ended), (200, true));
    assert_eq!(call.next_timeout(), None);
}

#[test]
fn the_invite_arriving_again_after_the_answer_gets_the_same_200() {
    let t0 = Instant::now();
    let mut call = incoming();
    assert_eq!(
        call.duplicate_invite_reply(&invite()),
        None,
        "not answered yet"
    );
    let ok = call.answer(Bytes::from_static(ANSWER.as_bytes()), t0);
    assert_eq!(call.duplicate_invite_reply(&invite()), Some(ok.clone()));
    call.handle_ack(&from_caller(Method::Ack, 102));
    assert_eq!(call.duplicate_invite_reply(&invite()), Some(ok));
    // Another INVITE (a re-INVITE, or another call) is not a duplicate.
    assert_eq!(
        call.duplicate_invite_reply(&from_caller(Method::Invite, 104)),
        None
    );
}

#[test]
fn a_rejected_call_gets_a_tagged_response_and_is_over() {
    let mut call = incoming();
    let no = call.reject(488, "Not Acceptable Here");
    assert_eq!(
        (no.status, no.reason.as_str()),
        (488, "Not Acceptable Here")
    );
    assert_eq!(no.headers.get("To"), Some(TO));
    assert_eq!(call.next_timeout(), None);
    assert_eq!(call.bye(), None);
}

#[test]
fn an_invite_that_cannot_start_a_dialog_is_refused_with_400() {
    for header in ["Contact", "Call-ID"] {
        let refusal =
            Call::incoming(&without(invite(), header), "to9".into(), contact()).expect_err(header);
        assert_eq!(refusal.status, 400, "{header}");
        assert_eq!(refusal.headers.get("CSeq"), Some("102 INVITE"));
    }
}

#[test]
fn a_calls_requests_are_those_of_its_dialog_its_invite_again_and_its_cancel() {
    let with = |mut request: Request, header: &str, value: &str| {
        let mut h = Headers::new();
        for (name, old) in request.headers.iter() {
            h.push(name, if name == header { value } else { old });
        }
        request.headers = h;
        request
    };
    let own = incoming().requests().expect("an incoming call");
    for method in [Method::Ack, Method::Bye, Method::Invite, Method::Options] {
        assert!(own.contains(&from_caller(method.clone(), 103)), "{method}");
    }
    assert!(own.contains(&invite()));
    let mut cancel = with(invite(), "CSeq", "102 CANCEL");
    cancel.method = Method::Cancel;
    assert!(own.contains(&cancel));

    let bye = || from_caller(Method::Bye, 103);
    let other_tag = "<sip:1003@192.0.2.10:40000>;tag=other";
    assert!(!own.contains(&with(bye(), "To", other_tag)));
    assert!(!own.contains(&with(bye(), "From", "<sip:1001@pbx.example.com>;tag=other")));
    assert!(!own.contains(&with(bye(), "Call-ID", "in-2@pbx")));
    // The same caller's next INVITE, and the CANCEL of it.
    let next = with(invite(), "CSeq", "103 INVITE");
    assert!(!own.contains(&next));
    let via = "SIP/2.0/UDP 198.51.100.7:5070;branch=z9hG4bKnext";
    assert!(!own.contains(&with(cancel, "Via", via)));
}

#[test]
fn a_call_awaits_its_ack_from_the_answer_until_the_ack_or_the_end() {
    let mut call = incoming();
    assert!(!call.awaits_ack());
    call.answer(Bytes::from_static(ANSWER.as_bytes()), Instant::now());
    assert!(call.awaits_ack());
    assert_eq!(call.bye(), None, "no BYE before the ACK");
    call.handle_ack(&from_caller(Method::Ack, 102));
    assert!(!call.awaits_ack());
    assert!(call.bye().is_some());
}
