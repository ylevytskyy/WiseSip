//! RFC 3261 sections 17.2.1 (INVITE) and 17.2.2 (non-INVITE) server transactions, driven by a
//! fake clock.
use std::time::{Duration, Instant};
use wisesip_sip::message::{Headers, Method, Request, Response, SipMessage, Uri};
use wisesip_sip::parse;
use wisesip_sip::server_tx::{InviteServer, NonInviteServer, ServerEvent};
use wisesip_sip::timers::Timers;

fn request(method: Method) -> Request {
    let mut headers = Headers::new();
    headers.push("Via", "SIP/2.0/UDP 198.51.100.1:5060;branch=z9hG4bKs1");
    headers.push("Via", "SIP/2.0/UDP 203.0.113.9:5060;branch=z9hG4bKup");
    headers.push("From", "<sip:a@example.com>;tag=a1");
    headers.push("To", "<sip:b@example.com>");
    headers.push("Call-ID", "call-1");
    headers.push("CSeq", format!("4 {method}"));
    headers.push("Contact", "<sip:a@198.51.100.1>");
    headers.push("Content-Length", "0");
    Request {
        method,
        uri: Uri::new("sip:b@192.0.2.1"),
        headers,
        body: Default::default(),
    }
}

fn reply(request: &Request, status: u16) -> Response {
    Response::for_request(request, status, "Reason")
}

fn wire(r: &Response) -> Vec<u8> {
    SipMessage::Response(r.clone()).to_bytes()
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn status_of(bytes: &[u8]) -> u16 {
    match parse(bytes).expect("transmit parses") {
        SipMessage::Response(r) => r.status,
        SipMessage::Request(_) => panic!("expected a response"),
    }
}

fn drain(next: impl FnMut() -> Option<Vec<u8>>) -> Vec<u16> {
    std::iter::from_fn(next).map(|b| status_of(&b)).collect()
}

#[test]
fn a_response_for_a_request_echoes_what_the_request_must_see_again() {
    let invite = request(Method::Invite);
    let r = Response::for_request(&invite, 180, "Ringing");
    assert_eq!((r.status, r.reason.as_str()), (180, "Ringing"));
    assert_eq!(
        r.headers.get_all("Via").collect::<Vec<_>>(),
        invite.headers.get_all("Via").collect::<Vec<_>>()
    );
    for name in ["From", "Call-ID", "CSeq"] {
        assert_eq!(r.headers.get(name), invite.headers.get(name), "{name}");
    }
    // To is the request's, with the tag a response outside a dialog now carries.
    let to = invite.headers.get("To").unwrap();
    let answered = r.headers.get("To").unwrap();
    assert!(answered.starts_with(&format!("{to};tag=")), "{answered}");
    assert_eq!(r.headers.get("Content-Length"), Some("0"));
    assert_eq!(r.headers.get("Contact"), None);
    assert!(r.body.is_empty());
}

#[test]
fn an_invite_gets_100_trying_at_once_and_its_retransmission_the_latest_provisional() {
    let t0 = Instant::now();
    let invite = request(Method::Invite);
    let mut tx = InviteServer::new(&invite, false, Timers::default(), t0);
    assert_eq!(
        tx.poll_transmit(),
        Some(wire(&Response::for_request(&invite, 100, "Trying")))
    );
    assert_eq!(tx.poll_transmit(), None);
    assert_eq!(tx.next_timeout(), None);

    tx.handle_retransmit(t0 + ms(500));
    assert_eq!(drain(|| tx.poll_transmit()), [100]);
    tx.respond(reply(&invite, 180), t0 + ms(600));
    assert_eq!(drain(|| tx.poll_transmit()), [180]);
    tx.handle_retransmit(t0 + ms(1500));
    assert_eq!(drain(|| tx.poll_transmit()), [180]);
}

#[test]
fn a_2xx_is_sent_once_and_ends_the_invite_transaction() {
    let t0 = Instant::now();
    let invite = request(Method::Invite);
    let mut tx = InviteServer::new(&invite, false, Timers::default(), t0);
    tx.poll_transmit();
    let ok = reply(&invite, 200);
    tx.respond(ok.clone(), t0 + ms(100));
    assert_eq!(tx.poll_transmit(), Some(wire(&ok)));
    assert_eq!(tx.poll_transmit(), None);
    assert!(tx.is_terminated());
    assert_eq!(tx.next_timeout(), None);
    // Retransmitting the 2xx is the call's job, not the transaction's.
    tx.handle_retransmit(t0 + ms(600));
    assert_eq!(tx.poll_transmit(), None);
}

/// Advance to `until`, firing timers; returns the offsets of transmits and the events.
fn run_invite(
    tx: &mut InviteServer,
    t0: Instant,
    until: Duration,
) -> (Vec<Duration>, Vec<(Duration, ServerEvent)>) {
    let mut sends = Vec::new();
    let mut events = Vec::new();
    while let Some(next) = tx.next_timeout() {
        if next > t0 + until {
            break;
        }
        if let Some(e) = tx.handle_timeout(next) {
            events.push((next - t0, e));
        }
        while tx.poll_transmit().is_some() {
            sends.push(next - t0);
        }
    }
    (sends, events)
}

#[test]
fn a_rejection_is_retransmitted_on_timer_g_until_the_ack_then_ends_after_timer_i() {
    let t0 = Instant::now();
    let invite = request(Method::Invite);
    let mut tx = InviteServer::new(&invite, false, Timers::default(), t0);
    tx.poll_transmit();
    tx.respond(reply(&invite, 488), t0);
    assert_eq!(drain(|| tx.poll_transmit()), [488]);

    // Timer G: T1, doubling, capped at T2.
    let (sends, events) = run_invite(&mut tx, t0, ms(12_000));
    assert_eq!(sends, [500, 1500, 3500, 7500, 11_500].map(ms).to_vec());
    assert_eq!(events, []);
    // A retransmitted INVITE also gets the 488 again.
    tx.handle_retransmit(t0 + ms(12_000));
    assert_eq!(drain(|| tx.poll_transmit()), [488]);

    tx.handle_ack(t0 + ms(12_100));
    assert!(!tx.is_terminated());
    // Confirmed: nothing more is sent; Timer I (T4) absorbs further ACKs.
    let (sends, events) = run_invite(&mut tx, t0, ms(60_000));
    assert_eq!(sends, []);
    assert_eq!(events, [(ms(17_100), ServerEvent::Terminated)]);
    assert!(tx.is_terminated());
}

#[test]
fn a_rejection_that_is_never_acknowledged_times_out_on_timer_h() {
    let t0 = Instant::now();
    let invite = request(Method::Invite);
    let mut tx = InviteServer::new(&invite, false, Timers::default(), t0);
    tx.respond(reply(&invite, 486), t0);
    assert_eq!(drain(|| tx.poll_transmit()), [100, 486]);
    let (sends, events) = run_invite(&mut tx, t0, ms(60_000));
    assert_eq!(
        sends,
        [
            500, 1500, 3500, 7500, 11_500, 15_500, 19_500, 23_500, 27_500, 31_500
        ]
        .map(ms)
        .to_vec()
    );
    assert_eq!(events, [(ms(32_000), ServerEvent::AckTimeout)]);
    assert!(tx.is_terminated());
}

#[test]
fn on_a_reliable_transport_a_rejection_is_not_retransmitted_and_the_ack_ends_it_at_once() {
    let t0 = Instant::now();
    let invite = request(Method::Invite);
    let mut tx = InviteServer::new(&invite, true, Timers::default(), t0);
    tx.respond(reply(&invite, 488), t0);
    tx.poll_transmit();
    tx.poll_transmit();
    // Only Timer H is running.
    assert_eq!(tx.next_timeout(), Some(t0 + ms(32_000)));
    tx.handle_ack(t0 + ms(100));
    assert_eq!(tx.next_timeout(), Some(t0 + ms(100)));
    assert_eq!(
        tx.handle_timeout(t0 + ms(100)),
        Some(ServerEvent::Terminated)
    );
    assert_eq!(tx.poll_transmit(), None);
}

#[test]
fn a_non_invite_request_gets_its_final_response_again_until_timer_j() {
    let t0 = Instant::now();
    let bye = request(Method::Bye);
    let mut tx = NonInviteServer::new(&bye, false, Timers::default(), t0);
    // Trying: nothing to send, nothing to repeat, no timer.
    assert_eq!(tx.poll_transmit(), None);
    tx.handle_retransmit(t0 + ms(500));
    assert_eq!(tx.poll_transmit(), None);
    assert_eq!(tx.next_timeout(), None);

    let ok = reply(&bye, 200);
    tx.respond(ok.clone(), t0 + ms(600));
    assert_eq!(tx.poll_transmit(), Some(wire(&ok)));
    tx.handle_retransmit(t0 + ms(1000));
    tx.handle_retransmit(t0 + ms(2000));
    assert_eq!(drain(|| tx.poll_transmit()), [200, 200]);
    // A second final response from the transaction user is not sent.
    tx.respond(reply(&bye, 481), t0 + ms(2100));
    assert_eq!(tx.poll_transmit(), None);

    assert_eq!(tx.next_timeout(), Some(t0 + ms(32_600)));
    assert_eq!(
        tx.handle_timeout(t0 + ms(32_600)),
        Some(ServerEvent::Terminated)
    );
    assert!(tx.is_terminated());
}

#[test]
fn a_non_invite_provisional_response_is_repeated_and_reliable_transports_end_at_once() {
    let t0 = Instant::now();
    let options = request(Method::Options);
    let mut tx = NonInviteServer::new(&options, true, Timers::default(), t0);
    tx.respond(reply(&options, 100), t0);
    tx.handle_retransmit(t0 + ms(10));
    assert_eq!(drain(|| tx.poll_transmit()), [100, 100]);
    tx.respond(reply(&options, 200), t0 + ms(20));
    assert_eq!(drain(|| tx.poll_transmit()), [200]);
    assert_eq!(tx.next_timeout(), Some(t0 + ms(20)));
    assert_eq!(
        tx.handle_timeout(t0 + ms(20)),
        Some(ServerEvent::Terminated)
    );
}
