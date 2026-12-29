//! The far end's re-INVITE inside an established call (RFC 3261 sections 14.2, 14.1, 13.3.1.4
//! and 12.2.2), as caller and as callee: the offer handed up, the 2xx and its repetition until
//! the ACK, and every refusal and clash.
use bytes::Bytes;
use std::time::{Duration, Instant};
use wisesip_sip::call::{
    Call, CallConfig, InDialogEvent, ReinviteAnswerError, ReinviteError, ReinviteEvent,
};
use wisesip_sip::message::{Headers, Method, Request, Response, Uri};

const PEER_OFFER: &[u8] = b"v=0\r\no=- 5 6 IN IP4 198.51.100.7\r\na=sendonly\r\n";
const OUR_ANSWER: &[u8] = b"v=0\r\no=- 1 2 IN IP4 192.0.2.10\r\na=recvonly\r\n";
const OUR_OFFER: &[u8] = b"v=0\r\no=- 1 3 IN IP4 192.0.2.10\r\na=sendonly\r\n";

#[derive(Clone, Copy, Debug)]
enum Side {
    Caller,
    Callee,
}

const SIDES: [Side; 2] = [Side::Caller, Side::Callee];

/// An established call and the facts about its dialog, written down independently of the code.
struct Fixture {
    call: Call,
    call_id: &'static str,
    local_tag: &'static str,
    remote_tag: &'static str,
    local_contact: &'static str,
    /// The CSeq number of the first request we send in the dialog.
    first_cseq: u32,
    /// The CSeq number of the first request the far end may send in the dialog.
    first_peer_cseq: u32,
    /// Our address in the To header of the far end's requests.
    to_uri: &'static str,
}

fn caller_config(call_id: &str) -> CallConfig {
    CallConfig {
        user: "1001".into(),
        password: "pw".into(),
        domain: "pbx.example.com".into(),
        target: "1003".into(),
        contact: Uri::new("sip:1001@192.0.2.10:40000"),
        call_id: call_id.into(),
        from_tag: "ft1".into(),
        cnonce: "cn1".into(),
        session_timer: None,
    }
}

fn established(side: Side) -> Fixture {
    match side {
        Side::Caller => {
            let (mut call, invite) = Call::outgoing(
                caller_config("c1@192.0.2.10"),
                Bytes::from_static(b"v=0\r\n"),
            )
            .unwrap();
            let mut ok = Response::for_request(&invite, 200, "OK");
            let mut h = Headers::new();
            for (name, value) in ok.headers.iter() {
                if name == "To" {
                    // The response already has a derived To tag: the far end's own replaces it.
                    let bare = value.split(";tag=").next().unwrap_or(value);
                    h.push("To", format!("{bare};tag=rt9"));
                } else {
                    h.push(name, value);
                }
            }
            h.push("Contact", "<sip:1003@198.51.100.7:5070>");
            ok.headers = h;
            call.handle_response(&ok);
            Fixture {
                call,
                call_id: "c1@192.0.2.10",
                local_tag: "ft1",
                remote_tag: "rt9",
                local_contact: "<sip:1001@192.0.2.10:40000>",
                first_cseq: 2,
                first_peer_cseq: 1,
                to_uri: "<sip:1001@pbx.example.com>",
            }
        }
        Side::Callee => {
            let mut h = Headers::new();
            h.push("Via", "SIP/2.0/UDP 198.51.100.7:5070;branch=z9hG4bKinv");
            h.push("From", "<sip:1003@pbx.example.com>;tag=rt9");
            h.push("To", "<sip:1001@192.0.2.10:40000>");
            h.push("Call-ID", "c2@198.51.100.7");
            h.push("CSeq", "102 INVITE");
            h.push("Contact", "<sip:1003@198.51.100.7:5070>");
            h.push("Content-Length", "0");
            let invite = Request {
                method: Method::Invite,
                uri: Uri::new("sip:1001@192.0.2.10:40000"),
                headers: h,
                body: Bytes::new(),
            };
            let mut call =
                Call::incoming(&invite, "lt1".into(), Uri::new("sip:1001@192.0.2.10:40000"))
                    .unwrap();
            call.answer(Bytes::from_static(b"v=0\r\n"), Instant::now());
            call.handle_ack(&first_ack());
            Fixture {
                call,
                call_id: "c2@198.51.100.7",
                local_tag: "lt1",
                remote_tag: "rt9",
                local_contact: "<sip:1001@192.0.2.10:40000>",
                first_cseq: 1,
                first_peer_cseq: 103,
                to_uri: "<sip:1001@192.0.2.10:40000>",
            }
        }
    }
}

/// The ACK for the callee fixture's first INVITE (CSeq 102).
fn first_ack() -> Request {
    let mut ack = Request {
        method: Method::Ack,
        uri: Uri::new("sip:1001@192.0.2.10:40000"),
        headers: Headers::new(),
        body: Bytes::new(),
    };
    ack.headers
        .push("From", "<sip:1003@pbx.example.com>;tag=rt9");
    ack.headers
        .push("To", "<sip:1001@192.0.2.10:40000>;tag=lt1");
    ack.headers.push("Call-ID", "c2@198.51.100.7");
    ack.headers.push("CSeq", "102 ACK");
    ack
}

/// An in-dialog request from the far end, as it arrives off the wire.
fn from_peer(f: &Fixture, method: Method, cseq: u32, body: &[u8]) -> Request {
    let mut h = Headers::new();
    h.push("Via", "SIP/2.0/UDP 198.51.100.7:5070;branch=z9hG4bKpeer");
    h.push(
        "From",
        format!("<sip:1003@pbx.example.com>;tag={}", f.remote_tag),
    );
    h.push("To", format!("{};tag={}", f.to_uri, f.local_tag));
    h.push("Call-ID", f.call_id);
    h.push("CSeq", format!("{cseq} {method}"));
    if method == Method::Invite {
        h.push("Contact", "<sip:1003@198.51.100.7:5070>");
        if !body.is_empty() {
            h.push("Content-Type", "application/sdp");
        }
    }
    h.push("Content-Length", body.len().to_string());
    Request {
        method,
        uri: Uri::new("sip:1001@192.0.2.10:40000"),
        headers: h,
        body: Bytes::copy_from_slice(body),
    }
}

fn peer_invite(f: &Fixture, cseq: u32) -> Request {
    from_peer(f, Method::Invite, cseq, PEER_OFFER)
}

fn peer_ack(f: &Fixture, cseq: u32) -> Request {
    from_peer(f, Method::Ack, cseq, b"")
}

/// The call after an offer from the far end was handed up and not yet answered.
fn offered(side: Side) -> (Fixture, Request) {
    let mut f = established(side);
    let invite = peer_invite(&f, f.first_peer_cseq);
    let reply = f.call.handle_request(&invite);
    assert!(reply.event.is_some(), "{side:?}: the offer is handed up");
    (f, invite)
}

/// The call after the far end's re-INVITE was answered 200 and not yet acknowledged.
fn answered(side: Side, now: Instant) -> (Fixture, Request, Response) {
    let (mut f, invite) = offered(side);
    let ok = f
        .call
        .answer_reinvite(Bytes::from_static(OUR_ANSWER), now)
        .unwrap();
    (f, invite, ok)
}

#[test]
fn an_in_dialog_invite_with_a_body_hands_the_offer_up_with_a_100() {
    for side in SIDES {
        let mut f = established(side);
        let invite = peer_invite(&f, f.first_peer_cseq);
        let reply = f.call.handle_request(&invite);
        let ctx = format!("{side:?}");
        assert_eq!(
            reply.event,
            Some(InDialogEvent::Reinvite {
                offer: Bytes::from_static(PEER_OFFER).into()
            }),
            "{ctx}"
        );
        assert_eq!((reply.response.status, reply.ended), (100, false), "{ctx}");
        assert_eq!(reply.unfinished, None, "{ctx}");
    }
}

#[test]
fn the_answer_is_a_200_with_contact_the_given_sdp_and_the_dialog() {
    for side in SIDES {
        let (f, invite, ok) = answered(side, Instant::now());
        let ctx = format!("{side:?}");
        assert_eq!((ok.status, ok.reason.as_str()), (200, "OK"), "{ctx}");
        assert_eq!(&ok.body[..], OUR_ANSWER, "{ctx}");
        assert_eq!(ok.headers.get("Contact"), Some(f.local_contact), "{ctx}");
        assert_eq!(
            ok.headers.get("Content-Type"),
            Some("application/sdp"),
            "{ctx}"
        );
        assert_eq!(
            ok.headers.get("Content-Length"),
            Some(OUR_ANSWER.len().to_string().as_str()),
            "{ctx}"
        );
        assert_eq!(ok.headers.get_all("Content-Length").count(), 1, "{ctx}");
        assert_eq!(
            ok.headers.get("Allow"),
            Some("INVITE, ACK, CANCEL, BYE, OPTIONS"),
            "{ctx}"
        );
        // The echo of the re-INVITE, not of the first INVITE: its CSeq, Via and both tags.
        for name in ["Via", "From", "To", "Call-ID", "CSeq"] {
            assert_eq!(
                ok.headers.get(name),
                invite.headers.get(name),
                "{ctx} {name}"
            );
        }
    }
}

#[test]
fn answering_without_a_waiting_offer_is_an_error() {
    for side in SIDES {
        let mut f = established(side);
        assert_eq!(
            f.call
                .answer_reinvite(Bytes::from_static(OUR_ANSWER), Instant::now()),
            Err(ReinviteAnswerError::NoRequest),
            "{side:?}"
        );
        assert_eq!(
            f.call.refuse_reinvite(488, "Not Acceptable Here"),
            Err(ReinviteAnswerError::NoRequest),
            "{side:?}"
        );
    }
}

#[test]
fn an_offer_can_be_refused_with_a_status_and_the_call_goes_on() {
    for side in SIDES {
        let (mut f, invite) = offered(side);
        let ctx = format!("{side:?}");
        let refusal = f.call.refuse_reinvite(488, "Not Acceptable Here").unwrap();
        assert_eq!(
            (refusal.status, refusal.reason.as_str()),
            (488, "Not Acceptable Here"),
            "{ctx}"
        );
        for name in ["Via", "From", "To", "Call-ID", "CSeq"] {
            assert_eq!(
                refusal.headers.get(name),
                invite.headers.get(name),
                "{ctx} {name}"
            );
        }
        assert!(refusal.body.is_empty(), "{ctx}");
        // Nothing is left waiting: a second answer fails, and we may start our own.
        assert_eq!(
            f.call
                .answer_reinvite(Bytes::from_static(OUR_ANSWER), Instant::now()),
            Err(ReinviteAnswerError::NoRequest),
            "{ctx}"
        );
        assert!(f.call.may_reinvite(), "{ctx}");
        assert!(f.call.bye().is_some(), "{ctx}");
    }
}

#[test]
fn a_refusal_needs_a_failure_status() {
    for side in SIDES {
        let (mut f, _) = offered(side);
        for status in [100, 180, 200, 299, 700] {
            assert_eq!(
                f.call.refuse_reinvite(status, "x"),
                Err(ReinviteAnswerError::NotAFailure),
                "{side:?} {status}"
            );
        }
        // The offer is still waiting.
        assert!(f.call.refuse_reinvite(603, "Decline").is_ok(), "{side:?}");
    }
}

const T1: Duration = Duration::from_millis(500);

#[test]
fn the_2xx_is_repeated_at_t1_doubling_up_to_t2_until_the_ack() {
    for side in SIDES {
        let t0 = Instant::now();
        let (mut f, _, ok) = answered(side, t0);
        let ctx = format!("{side:?}");
        let ms = |n: u64| t0 + Duration::from_millis(n);
        assert_eq!(f.call.next_timeout(), Some(ms(500)), "{ctx}");
        assert_eq!(f.call.poll_retransmit(ms(499)), None, "{ctx}");
        // The repeats come at 0.5 s, then 1 s, 2 s, 4 s and 4 s later (T2 caps the interval).
        for due in [500, 1500, 3500, 7500, 11500] {
            assert_eq!(
                f.call.poll_retransmit(ms(due)),
                Some(ok.clone()),
                "{ctx} {due}"
            );
            assert_eq!(f.call.poll_retransmit(ms(due)), None, "{ctx} {due} again");
        }
        assert_eq!(f.call.poll_retransmit(ms(15499)), None, "{ctx}");
        assert_eq!(f.call.poll_retransmit(ms(15500)), Some(ok.clone()), "{ctx}");
    }
}

#[test]
fn a_reliable_transport_does_not_repeat_the_2xx() {
    for side in SIDES {
        let t0 = Instant::now();
        let mut f = established(side);
        f.call.set_transport(Default::default(), true);
        let invite = peer_invite(&f, f.first_peer_cseq);
        f.call.handle_request(&invite);
        f.call
            .answer_reinvite(Bytes::from_static(OUR_ANSWER), t0)
            .unwrap();
        let ctx = format!("{side:?}");
        assert_eq!(
            f.call.poll_retransmit(t0 + Duration::from_secs(10)),
            None,
            "{ctx}"
        );
        // The wait for the ACK is bounded all the same.
        assert_eq!(f.call.next_timeout(), Some(t0 + T1 * 64), "{ctx}");
    }
}

#[test]
fn the_ack_of_the_reinvite_ends_the_repeats_and_frees_the_call() {
    for side in SIDES {
        let t0 = Instant::now();
        let (mut f, _, _) = answered(side, t0);
        let ctx = format!("{side:?}");
        assert!(!f.call.may_reinvite(), "{ctx}: refused until the ACK");
        let ack = peer_ack(&f, f.first_peer_cseq);
        assert!(f.call.handle_ack(&ack), "{ctx}: the far end has our answer");
        assert!(!f.call.handle_ack(&ack), "{ctx}: no news the second time");
        assert_eq!(
            f.call.poll_retransmit(t0 + Duration::from_secs(1)),
            None,
            "{ctx}"
        );
        assert_eq!(f.call.next_timeout(), None, "{ctx}");
        assert_eq!(
            f.call.handle_timeout(t0 + Duration::from_secs(40)),
            None,
            "{ctx}"
        );
        assert!(f.call.may_reinvite(), "{ctx}");
        assert!(f.call.bye().is_some(), "{ctx}: the call stands");
    }
}

#[test]
fn an_ack_that_is_not_for_the_reinvite_leaves_the_repeats_going() {
    let t0 = Instant::now();
    for side in SIDES {
        let (mut f, _, ok) = answered(side, t0);
        let ctx = format!("{side:?}");
        // A CSeq other than the re-INVITE's.
        assert!(
            !f.call.handle_ack(&peer_ack(&f, f.first_peer_cseq + 1)),
            "{ctx}"
        );
        assert!(
            !f.call.handle_ack(&peer_ack(&f, f.first_peer_cseq - 1)),
            "{ctx}"
        );
        // Another dialog.
        let mut other = peer_ack(&f, f.first_peer_cseq);
        let mut h = Headers::new();
        for (name, value) in other.headers.iter() {
            h.push(
                name,
                if name == "Call-ID" {
                    "other@host"
                } else {
                    value
                },
            );
        }
        other.headers = h;
        assert!(!f.call.handle_ack(&other), "{ctx}");
        assert_eq!(f.call.poll_retransmit(t0 + T1), Some(ok), "{ctx}");
        assert!(!f.call.may_reinvite(), "{ctx}");
    }
}

#[test]
fn the_first_invites_ack_arriving_late_does_not_close_the_reinvite() {
    let t0 = Instant::now();
    let (mut f, _, ok) = answered(Side::Callee, t0);
    assert!(!f.call.handle_ack(&first_ack()));
    assert_eq!(f.call.poll_retransmit(t0 + T1), Some(ok));
    assert!(!f.call.may_reinvite());
}

#[test]
fn without_an_ack_in_64_t1_the_call_ends_with_a_bye() {
    for side in SIDES {
        let t0 = Instant::now();
        let (mut f, _, _) = answered(side, t0);
        let ctx = format!("{side:?}");
        assert_eq!(
            f.call
                .handle_timeout(t0 + T1 * 64 - Duration::from_millis(1)),
            None,
            "{ctx}"
        );
        let bye = f.call.handle_timeout(t0 + T1 * 64).expect(&ctx);
        assert_eq!(bye.method, Method::Bye, "{ctx}");
        assert_eq!(
            bye.headers.cseq().unwrap().seq,
            f.first_cseq,
            "{ctx}: the next CSeq of ours"
        );
        assert_eq!(bye.headers.get("Call-ID"), Some(f.call_id), "{ctx}");
        // The call is over: no more repeats, no timers, no second BYE.
        assert_eq!(
            f.call.poll_retransmit(t0 + Duration::from_secs(40)),
            None,
            "{ctx}"
        );
        assert_eq!(f.call.next_timeout(), None, "{ctx}");
        assert_eq!(
            f.call.handle_timeout(t0 + Duration::from_secs(80)),
            None,
            "{ctx}"
        );
        assert_eq!(f.call.bye(), None, "{ctx}");
    }
}

#[test]
fn headers_added_to_the_2xx_are_on_its_repeats() {
    for side in SIDES {
        let t0 = Instant::now();
        let mut f = established(side);
        f.call.handle_request(&peer_invite(&f, f.first_peer_cseq));
        let ok = f
            .call
            .answer_reinvite_with(
                Bytes::from_static(OUR_ANSWER),
                &[("Session-Expires", "1800;refresher=uac")],
                t0,
            )
            .unwrap();
        let ctx = format!("{side:?}");
        assert_eq!(
            ok.headers.get("Session-Expires"),
            Some("1800;refresher=uac"),
            "{ctx}"
        );
        let repeat = f.call.poll_retransmit(t0 + T1).unwrap();
        assert_eq!(repeat, ok, "{ctx}");
    }
}

/// A response to `request` as the far end would send it: its Via, From, To and CSeq echoed.
fn answer_to(request: &Request, status: u16, reason: &str) -> Response {
    let mut request = request.clone();
    request
        .headers
        .push("Via", "SIP/2.0/UDP 192.0.2.10:40000;branch=z9hG4bKre1");
    let mut response = Response::for_request(&request, status, reason);
    response
        .headers
        .push("Contact", "<sip:1003@198.51.100.7:5070>");
    response
}

/// `Retry-After` as whole seconds, which section 14.2 puts between 0 and 10.
fn retry_after(response: &Response) -> u32 {
    response
        .headers
        .get("Retry-After")
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or_else(|| panic!("a Retry-After in whole seconds on {response:?}"))
}

#[test]
fn an_invite_while_ours_is_pending_gets_491_and_ours_goes_on() {
    for side in SIDES {
        let mut f = established(side);
        let ctx = format!("{side:?}");
        let ours = f.call.reinvite(Bytes::from_static(OUR_OFFER)).unwrap();
        let theirs = peer_invite(&f, f.first_peer_cseq);
        let reply = f.call.handle_request(&theirs);
        assert_eq!(
            (reply.response.status, reply.ended, reply.event),
            (491, false, None),
            "{ctx}"
        );
        assert_eq!(
            reply.response.headers.get("CSeq"),
            theirs.headers.get("CSeq")
        );
        assert!(f.call.reinvite_pending(), "{ctx}: ours is still pending");
        // Nothing of theirs waits for an answer.
        assert_eq!(
            f.call
                .answer_reinvite(Bytes::from_static(OUR_ANSWER), Instant::now()),
            Err(ReinviteAnswerError::NoRequest),
            "{ctx}"
        );
        // Our own 2xx still completes ours.
        let event = f
            .call
            .handle_reinvite_response(&answer_to(&ours, 200, "OK"), 0);
        assert!(matches!(event, ReinviteEvent::Answered { .. }), "{ctx}");
        // A later one of theirs is taken.
        let again = f
            .call
            .handle_request(&peer_invite(&f, f.first_peer_cseq + 1));
        assert!(again.event.is_some(), "{ctx}");
    }
}

#[test]
fn an_invite_while_another_is_unanswered_gets_500_with_retry_after() {
    for side in SIDES {
        let (mut f, _) = offered(side);
        let ctx = format!("{side:?}");
        let second = peer_invite(&f, f.first_peer_cseq + 1);
        let reply = f.call.handle_request(&second);
        assert_eq!(
            (reply.response.status, reply.ended, reply.event),
            (500, false, None),
            "{ctx}"
        );
        assert_eq!(
            reply.response.headers.get("CSeq"),
            second.headers.get("CSeq")
        );
        assert!(retry_after(&reply.response) <= 10, "{ctx}");
        // The first is still the one waiting.
        assert!(
            f.call
                .answer_reinvite(Bytes::from_static(OUR_ANSWER), Instant::now())
                .is_ok(),
            "{ctx}"
        );
    }
}

#[test]
fn an_invite_while_another_awaits_its_ack_gets_500_with_retry_after() {
    for side in SIDES {
        let (mut f, _, _) = answered(side, Instant::now());
        let ctx = format!("{side:?}");
        let reply = f
            .call
            .handle_request(&peer_invite(&f, f.first_peer_cseq + 1));
        assert_eq!(
            (reply.response.status, reply.ended, reply.event),
            (500, false, None),
            "{ctx}"
        );
        assert!(retry_after(&reply.response) <= 10, "{ctx}");
        // Once the ACK is in, the next one is taken.
        f.call.handle_ack(&peer_ack(&f, f.first_peer_cseq));
        let next = f
            .call
            .handle_request(&peer_invite(&f, f.first_peer_cseq + 2));
        assert!(next.event.is_some(), "{ctx}");
    }
}

#[test]
fn an_invite_before_the_ack_of_the_first_invite_gets_500_with_retry_after() {
    let mut f = established(Side::Callee);
    // A callee whose first 2xx is still unacknowledged.
    let mut h = Headers::new();
    h.push("Via", "SIP/2.0/UDP 198.51.100.7:5070;branch=z9hG4bKinv");
    h.push("From", "<sip:1003@pbx.example.com>;tag=rt9");
    h.push("To", "<sip:1001@192.0.2.10:40000>");
    h.push("Call-ID", "c2@198.51.100.7");
    h.push("CSeq", "102 INVITE");
    h.push("Contact", "<sip:1003@198.51.100.7:5070>");
    h.push("Content-Length", "0");
    let first = Request {
        method: Method::Invite,
        uri: Uri::new("sip:1001@192.0.2.10:40000"),
        headers: h,
        body: Bytes::new(),
    };
    f.call = Call::incoming(&first, "lt1".into(), Uri::new("sip:1001@192.0.2.10:40000")).unwrap();
    let t0 = Instant::now();
    f.call.answer(Bytes::from_static(b"v=0\r\n"), t0);
    let reply = f.call.handle_request(&peer_invite(&f, f.first_peer_cseq));
    assert_eq!(
        (reply.response.status, reply.ended, reply.event),
        (500, false, None)
    );
    assert!(retry_after(&reply.response) <= 10);
    // The first INVITE's ACK is the first INVITE's: it ends that wait, not a re-INVITE's.
    f.call.handle_ack(&first_ack());
    assert_eq!(f.call.next_timeout(), None);
    assert!(f.call.may_reinvite());
}

#[test]
fn an_invite_without_a_body_gets_488_and_the_call_goes_on() {
    for side in SIDES {
        let mut f = established(side);
        let ctx = format!("{side:?}");
        let bare = from_peer(&f, Method::Invite, f.first_peer_cseq, b"");
        let reply = f.call.handle_request(&bare);
        assert_eq!(
            (reply.response.status, reply.ended, reply.event),
            (488, false, None),
            "{ctx}"
        );
        assert!(f.call.may_reinvite(), "{ctx}");
        let next = f
            .call
            .handle_request(&peer_invite(&f, f.first_peer_cseq + 1));
        assert!(next.event.is_some(), "{ctx}: the next one is taken");
    }
}

#[test]
fn an_invite_with_a_cseq_not_above_the_last_gets_500_and_no_offer() {
    for side in SIDES {
        let (mut f, _, _) = answered(side, Instant::now());
        f.call.handle_ack(&peer_ack(&f, f.first_peer_cseq));
        let ctx = format!("{side:?}");
        let replay = f.call.handle_request(&peer_invite(&f, f.first_peer_cseq));
        assert_eq!(
            (replay.response.status, replay.event),
            (500, None),
            "{ctx}: the same CSeq again"
        );
        let old = f
            .call
            .handle_request(&peer_invite(&f, f.first_peer_cseq - 1));
        assert_eq!(
            (old.response.status, old.event),
            (500, None),
            "{ctx}: lower"
        );
        assert!(f.call.may_reinvite(), "{ctx}");
    }
}

#[test]
fn our_own_reinvite_is_refused_from_the_far_ends_invite_until_its_ack() {
    for side in SIDES {
        let (mut f, _) = offered(side);
        let ctx = format!("{side:?}");
        assert!(!f.call.may_reinvite(), "{ctx}: unanswered");
        assert_eq!(
            f.call.reinvite(Bytes::from_static(OUR_OFFER)),
            Err(ReinviteError::RemotePending),
            "{ctx}"
        );
        f.call
            .answer_reinvite(Bytes::from_static(OUR_ANSWER), Instant::now())
            .unwrap();
        assert!(!f.call.may_reinvite(), "{ctx}: answered, no ACK");
        assert_eq!(
            f.call.reinvite(Bytes::from_static(OUR_OFFER)),
            Err(ReinviteError::RemotePending),
            "{ctx}"
        );
        f.call.handle_ack(&peer_ack(&f, f.first_peer_cseq));
        assert!(f.call.may_reinvite(), "{ctx}");
        let ours = f.call.reinvite(Bytes::from_static(OUR_OFFER)).unwrap();
        assert_eq!(ours.headers.cseq().unwrap().seq, f.first_cseq, "{ctx}");
    }
}

#[test]
fn a_refused_offer_frees_our_own_reinvite() {
    for side in SIDES {
        let (mut f, _) = offered(side);
        f.call.refuse_reinvite(488, "Not Acceptable Here").unwrap();
        assert!(
            f.call.reinvite(Bytes::from_static(OUR_OFFER)).is_ok(),
            "{side:?}"
        );
    }
}

#[test]
fn a_bye_while_the_reinvite_is_unanswered_ends_the_call_and_487s_the_reinvite() {
    for side in SIDES {
        let (mut f, invite) = offered(side);
        let ctx = format!("{side:?}");
        let bye = from_peer(&f, Method::Bye, f.first_peer_cseq + 1, b"");
        let reply = f.call.handle_request(&bye);
        assert_eq!((reply.response.status, reply.ended), (200, true), "{ctx}");
        let unfinished = reply.unfinished.expect(&ctx);
        assert_eq!(unfinished.status, 487, "{ctx}");
        assert_eq!(
            unfinished.headers.get("CSeq"),
            invite.headers.get("CSeq"),
            "{ctx}"
        );
        assert_eq!(
            unfinished.headers.get("Via"),
            invite.headers.get("Via"),
            "{ctx}"
        );
        assert_eq!(
            f.call
                .answer_reinvite(Bytes::from_static(OUR_ANSWER), Instant::now()),
            Err(ReinviteAnswerError::NoRequest),
            "{ctx}"
        );
        assert_eq!(f.call.bye(), None, "{ctx}");
    }
}

#[test]
fn a_bye_while_the_2xx_awaits_its_ack_ends_the_call_and_the_repeats() {
    for side in SIDES {
        let t0 = Instant::now();
        let (mut f, _, _) = answered(side, t0);
        let ctx = format!("{side:?}");
        let bye = from_peer(&f, Method::Bye, f.first_peer_cseq + 1, b"");
        let reply = f.call.handle_request(&bye);
        assert_eq!((reply.response.status, reply.ended), (200, true), "{ctx}");
        assert_eq!(reply.unfinished, None, "{ctx}: it has its final response");
        assert_eq!(f.call.poll_retransmit(t0 + T1), None, "{ctx}");
        assert_eq!(f.call.next_timeout(), None, "{ctx}");
    }
}

#[test]
fn a_bye_while_our_own_reinvite_is_pending_ends_the_call() {
    for side in SIDES {
        let mut f = established(side);
        let ours = f.call.reinvite(Bytes::from_static(OUR_OFFER)).unwrap();
        let bye = from_peer(&f, Method::Bye, f.first_peer_cseq, b"");
        let reply = f.call.handle_request(&bye);
        let ctx = format!("{side:?}");
        assert_eq!((reply.response.status, reply.ended), (200, true), "{ctx}");
        assert!(!f.call.reinvite_pending(), "{ctx}");
        assert_eq!(
            f.call
                .handle_reinvite_response(&answer_to(&ours, 200, "OK"), 0),
            ReinviteEvent::Ignored,
            "{ctx}"
        );
    }
}

#[test]
fn a_new_contact_in_the_reinvite_moves_our_requests_to_it() {
    for side in SIDES {
        let mut f = established(side);
        let mut invite = peer_invite(&f, f.first_peer_cseq);
        let mut h = Headers::new();
        for (name, value) in invite.headers.iter() {
            h.push(
                name,
                if name == "Contact" {
                    "<sip:1003@198.51.100.99:5090>"
                } else {
                    value
                },
            );
        }
        invite.headers = h;
        f.call.handle_request(&invite);
        f.call
            .answer_reinvite(Bytes::from_static(OUR_ANSWER), Instant::now())
            .unwrap();
        f.call.handle_ack(&peer_ack(&f, f.first_peer_cseq));
        let bye = f.call.bye().unwrap();
        assert_eq!(bye.uri.as_str(), "sip:1003@198.51.100.99:5090", "{side:?}");
    }
}

#[test]
fn a_reinvite_of_ours_without_a_final_response_ends_the_call_like_a_408() {
    for side in SIDES {
        let mut f = established(side);
        let ctx = format!("{side:?}");
        assert_eq!(
            f.call.reinvite_timed_out(),
            ReinviteEvent::Ignored,
            "{ctx}: none pending"
        );
        f.call.reinvite(Bytes::from_static(OUR_OFFER)).unwrap();
        let ReinviteEvent::Ended { status, bye } = f.call.reinvite_timed_out() else {
            panic!("{ctx}: the call ends");
        };
        assert_eq!((status, bye.method), (408, Method::Bye), "{ctx}");
        assert_eq!(bye.headers.cseq().unwrap().seq, f.first_cseq + 1, "{ctx}");
        assert!(!f.call.reinvite_pending(), "{ctx}");
        assert_eq!(f.call.bye(), None, "{ctx}");
        assert_eq!(
            f.call.reinvite_timed_out(),
            ReinviteEvent::Ignored,
            "{ctx}: once"
        );
    }
}

#[test]
fn our_bye_while_the_2xx_awaits_its_ack_ends_the_repeats_and_the_timeout() {
    for side in SIDES {
        let t0 = Instant::now();
        let (mut f, _, _) = answered(side, t0);
        let ctx = format!("{side:?}");
        assert!(f.call.bye().is_some(), "{ctx}");
        assert_eq!(f.call.poll_retransmit(t0 + T1), None, "{ctx}");
        assert_eq!(f.call.next_timeout(), None, "{ctx}");
        assert_eq!(
            f.call.take_unfinished(),
            None,
            "{ctx}: it has its final response"
        );
    }
}

#[test]
fn our_bye_while_the_reinvite_is_unanswered_hands_out_its_487_once() {
    for side in SIDES {
        let (mut f, invite) = offered(side);
        let ctx = format!("{side:?}");
        assert!(f.call.bye().is_some(), "{ctx}");
        assert_eq!(f.call.next_timeout(), None, "{ctx}");
        let unfinished = f.call.take_unfinished().expect(&ctx);
        assert_eq!(unfinished.status, 487, "{ctx}");
        assert_eq!(
            unfinished.headers.get("CSeq"),
            invite.headers.get("CSeq"),
            "{ctx}"
        );
        assert_eq!(f.call.take_unfinished(), None, "{ctx}");
        assert_eq!(
            f.call
                .answer_reinvite(Bytes::from_static(OUR_ANSWER), Instant::now()),
            Err(ReinviteAnswerError::NoRequest),
            "{ctx}"
        );
    }
}

#[test]
fn a_move_ends_the_wait_for_the_ack_of_the_reinvite() {
    for side in SIDES {
        let t0 = Instant::now();
        let (mut f, _, _) = answered(side, t0);
        f.call.moved(Uri::new("sip:1001@203.0.113.9:41000"));
        let ctx = format!("{side:?}");
        assert_eq!(f.call.next_timeout(), None, "{ctx}");
        assert!(f.call.may_reinvite(), "{ctx}");
        let later = t0 + Duration::from_secs(40);
        assert_eq!(f.call.handle_timeout(later), None, "{ctx}");
        assert!(f.call.bye().is_some(), "{ctx}: the call stands");
    }
}
