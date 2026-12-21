//! RFC 3261 section 17.1.1 INVITE client transaction, driven by a fake clock.
use std::time::{Duration, Instant};
use wisesip_sip::invite_client::InviteClient;
use wisesip_sip::message::{Headers, Method, Request, Response, SipMessage, Uri};
use wisesip_sip::parse;
use wisesip_sip::timers::Timers;
use wisesip_sip::transaction::TxEvent;

fn invite() -> Request {
    let mut headers = Headers::new();
    headers.push("Via", "SIP/2.0/UDP 192.0.2.1:5060;branch=z9hG4bKinv1");
    headers.push("Max-Forwards", "70");
    headers.push("From", "<sip:alice@example.com>;tag=a1");
    headers.push("To", "<sip:bob@example.com>");
    headers.push("Call-ID", "call-1@192.0.2.1");
    headers.push("CSeq", "7 INVITE");
    headers.push("Route", "<sip:proxy.example.com;lr>");
    headers.push("Contact", "<sip:alice@192.0.2.1:5060>");
    headers.push("Content-Type", "application/sdp");
    headers.push("Content-Length", "3");
    Request {
        method: Method::Invite,
        uri: Uri::new("sip:bob@example.com"),
        headers,
        body: "v=0".into(),
    }
}

fn response(status: u16) -> Response {
    let mut headers = Headers::new();
    headers.push("Via", "SIP/2.0/UDP 192.0.2.1:5060;branch=z9hG4bKinv1");
    headers.push("From", "<sip:alice@example.com>;tag=a1");
    headers.push("To", "<sip:bob@example.com>;tag=b9");
    headers.push("Call-ID", "call-1@192.0.2.1");
    headers.push("CSeq", "7 INVITE");
    headers.push("Content-Length", "0");
    Response {
        status,
        reason: "X".into(),
        headers,
        body: Default::default(),
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn start(reliable: bool, t0: Instant) -> InviteClient {
    let mut tx = InviteClient::new(invite(), reliable, Timers::default(), t0);
    assert_eq!(
        tx.poll_transmit(),
        Some(SipMessage::Request(invite()).to_bytes())
    );
    assert_eq!(tx.poll_transmit(), None);
    tx
}

/// Advance to `until`, firing every timer due on the way; returns transmit offsets and events.
fn run_until(
    tx: &mut InviteClient,
    t0: Instant,
    until: Duration,
) -> (Vec<Duration>, Vec<(Duration, TxEvent)>) {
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
fn unreliable_no_response_retransmits_on_timer_a_doubling_uncapped_until_timer_b() {
    let t0 = Instant::now();
    let mut tx = start(false, t0);
    let (sends, events) = run_until(&mut tx, t0, ms(60_000));
    assert_eq!(
        sends,
        [500, 1500, 3500, 7500, 15_500, 31_500].map(ms).to_vec()
    );
    assert_eq!(events, vec![(ms(32_000), TxEvent::Timeout)]);
    assert_eq!(tx.next_timeout(), None);
}

#[test]
fn a_provisional_response_stops_retransmission_and_a_200_ends_the_transaction_without_an_ack() {
    let t0 = Instant::now();
    let mut tx = start(false, t0);
    assert_eq!(
        tx.handle_response(response(180), t0 + ms(100)),
        Some(TxEvent::Provisional(response(180)))
    );
    let (sends, events) = run_until(&mut tx, t0, ms(20_000));
    assert_eq!((sends, events), (vec![], vec![]));
    assert_eq!(
        tx.handle_response(response(200), t0 + ms(20_000)),
        Some(TxEvent::Final(response(200)))
    );
    assert_eq!(tx.poll_transmit(), None);
    assert_eq!(tx.next_timeout(), None);
    assert_eq!(tx.handle_response(response(200), t0 + ms(20_100)), None);
}

#[test]
fn after_a_provisional_response_the_transaction_waits_for_a_final_one_without_a_timeout() {
    // Figure 5: Timer B exists only in Calling. A phone may ring for longer than 32 s.
    let t0 = Instant::now();
    let mut tx = start(false, t0);
    tx.handle_response(response(100), t0 + ms(100));
    assert_eq!(tx.next_timeout(), None);
    assert_eq!(
        tx.handle_response(response(200), t0 + ms(50_000)),
        Some(TxEvent::Final(response(200)))
    );
}

fn parse_request(bytes: &[u8]) -> Request {
    match parse(bytes).expect("ACK parses") {
        SipMessage::Request(r) => r,
        SipMessage::Response(_) => panic!("expected a request"),
    }
}

#[test]
fn a_486_is_final_once_and_is_acknowledged_by_the_transaction_each_time_it_arrives() {
    let t0 = Instant::now();
    let mut tx = start(false, t0);
    assert_eq!(
        tx.handle_response(response(486), t0 + ms(100)),
        Some(TxEvent::Final(response(486)))
    );
    let ack_bytes = tx.poll_transmit().expect("an ACK is queued");
    assert_eq!(tx.poll_transmit(), None);
    let ack = parse_request(&ack_bytes);
    // RFC 3261 section 17.1.1.3.
    assert_eq!(ack.method, Method::Ack);
    assert_eq!(ack.uri, Uri::new("sip:bob@example.com"));
    let h = &ack.headers;
    assert_eq!(
        h.get_all("Via").collect::<Vec<_>>(),
        ["SIP/2.0/UDP 192.0.2.1:5060;branch=z9hG4bKinv1"]
    );
    assert_eq!(h.get("From"), Some("<sip:alice@example.com>;tag=a1"));
    assert_eq!(h.get("To"), Some("<sip:bob@example.com>;tag=b9"));
    assert_eq!(h.get("Call-ID"), Some("call-1@192.0.2.1"));
    assert_eq!(h.get("CSeq"), Some("7 ACK"));
    assert_eq!(h.get("Route"), Some("<sip:proxy.example.com;lr>"));
    assert_eq!(h.get("Max-Forwards"), Some("70"));
    assert_eq!(h.get("Content-Length"), Some("0"));
    assert_eq!(h.get("Content-Type"), None);
    assert!(ack.body.is_empty());

    // A retransmitted 486 is acknowledged again, with no second Final.
    assert_eq!(tx.handle_response(response(486), t0 + ms(900)), None);
    assert_eq!(tx.poll_transmit(), Some(ack_bytes));
    // Timer D: 32 s after the first final response on an unreliable transport.
    let (sends, events) = run_until(&mut tx, t0, ms(60_000));
    assert_eq!(sends, vec![]);
    assert_eq!(events, vec![(ms(32_100), TxEvent::Terminated)]);
    assert_eq!(tx.next_timeout(), None);
}

#[test]
fn on_a_reliable_transport_a_486_terminates_at_once_after_its_ack() {
    let t0 = Instant::now();
    let mut tx = start(true, t0);
    let at = t0 + ms(100);
    assert!(matches!(
        tx.handle_response(response(486), at),
        Some(TxEvent::Final(_))
    ));
    assert!(tx.poll_transmit().is_some());
    assert_eq!(tx.next_timeout(), Some(at));
    assert_eq!(tx.handle_timeout(at), Some(TxEvent::Terminated));
    assert_eq!(tx.next_timeout(), None);
}

#[test]
fn reliable_no_response_never_retransmits_and_times_out_on_timer_b() {
    let t0 = Instant::now();
    let mut tx = start(true, t0);
    let (sends, events) = run_until(&mut tx, t0, ms(60_000));
    assert_eq!(sends, vec![]);
    assert_eq!(events, vec![(ms(32_000), TxEvent::Timeout)]);
}
