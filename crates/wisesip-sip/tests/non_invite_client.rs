//! RFC 3261 section 17.1.2 non-INVITE client transaction, driven by a fake clock.
use std::time::{Duration, Instant};
use wisesip_sip::message::{Headers, Method, Request, Response, SipMessage, Uri};
use wisesip_sip::timers::Timers;
use wisesip_sip::transaction::{NonInviteClient, TxEvent};

fn request() -> Request {
    let mut headers = Headers::new();
    headers.push("Via", "SIP/2.0/UDP 192.0.2.1:5060;branch=z9hG4bKabc");
    headers.push("CSeq", "1 REGISTER");
    headers.push("Content-Length", "0");
    Request {
        method: Method::Register,
        uri: Uri::new("sip:example.com"),
        headers,
        body: Default::default(),
    }
}

fn response(status: u16) -> Response {
    let mut headers = Headers::new();
    headers.push("CSeq", "1 REGISTER");
    Response {
        status,
        reason: "X".into(),
        headers,
        body: Default::default(),
    }
}

fn wire() -> Vec<u8> {
    SipMessage::Request(request()).to_bytes()
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Advance to `at`, firing every timer due on the way (like a driver would); returns transmits
/// (as offsets) and events.
fn run_until(
    tx: &mut NonInviteClient,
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
fn default_timers_are_500ms_4s_5s() {
    let t = Timers::default();
    assert_eq!((t.t1, t.t2, t.t4), (ms(500), ms(4000), ms(5000)));
}

#[test]
fn first_transmit_is_the_serialized_request_and_only_once() {
    let t0 = Instant::now();
    let mut tx = NonInviteClient::new(request(), false, t0);
    assert_eq!(tx.poll_transmit(), Some(wire()));
    assert_eq!(tx.poll_transmit(), None);
}

#[test]
fn unreliable_no_response_retransmits_on_timer_e_doubling_capped_at_t2() {
    let t0 = Instant::now();
    let mut tx = NonInviteClient::new(request(), false, t0);
    assert!(tx.poll_transmit().is_some());
    assert_eq!(tx.next_timeout(), Some(t0 + ms(500)));
    let (sends, events) = run_until(&mut tx, t0, ms(31_999));
    // Section 17.1.2.2: intervals 500 ms, 1 s, 2 s, 4 s, 4 s ... => 0.5, 1.5, 3.5, 7.5, 11.5, ...
    let expect: Vec<Duration> = [
        500, 1500, 3500, 7500, 11500, 15500, 19500, 23500, 27500, 31500,
    ]
    .map(ms)
    .to_vec();
    assert_eq!(sends, expect);
    assert!(events.is_empty());
}

#[test]
fn timer_f_times_out_at_32s_on_unreliable_transport() {
    let t0 = Instant::now();
    let mut tx = NonInviteClient::new(request(), false, t0);
    let (_, events) = run_until(&mut tx, t0, Duration::from_secs(60));
    assert_eq!(events, vec![(Duration::from_secs(32), TxEvent::Timeout)]);
    assert_eq!(tx.next_timeout(), None);
}

#[test]
fn reliable_no_response_never_retransmits_and_times_out_at_32s() {
    let t0 = Instant::now();
    let mut tx = NonInviteClient::new(request(), true, t0);
    assert!(tx.poll_transmit().is_some());
    assert_eq!(tx.next_timeout(), Some(t0 + Duration::from_secs(32)));
    let (sends, events) = run_until(&mut tx, t0, Duration::from_secs(60));
    assert!(sends.is_empty());
    assert_eq!(events, vec![(Duration::from_secs(32), TxEvent::Timeout)]);
}

#[test]
fn provisional_in_trying_is_passed_up() {
    let t0 = Instant::now();
    let mut tx = NonInviteClient::new(request(), false, t0);
    let ev = tx.handle_response(response(100), t0 + ms(100));
    assert_eq!(ev, Some(TxEvent::Provisional(response(100))));
}

#[test]
fn after_1xx_retransmits_continue_every_t2() {
    let t0 = Instant::now();
    let mut tx = NonInviteClient::new(request(), false, t0);
    tx.poll_transmit();
    tx.handle_response(response(180), t0 + ms(100));
    // Timer E still pending from Trying (0.5 s); on firing in Proceeding it resets to T2.
    let (sends, events) = run_until(&mut tx, t0, ms(17_000));
    assert_eq!(sends, [500, 4500, 8500, 12500, 16500].map(ms).to_vec());
    assert!(events.is_empty());
}

#[test]
fn a_second_provisional_in_proceeding_is_passed_up_without_moving_timers() {
    let t0 = Instant::now();
    let mut tx = NonInviteClient::new(request(), false, t0);
    tx.handle_response(response(100), t0);
    let before = tx.next_timeout();
    let ev = tx.handle_response(response(183), t0 + ms(200));
    assert_eq!(ev, Some(TxEvent::Provisional(response(183))));
    assert_eq!(tx.next_timeout(), before);
}

#[test]
fn final_from_trying_stops_retransmits_and_terminates_after_t4_on_udp() {
    let t0 = Instant::now();
    let mut tx = NonInviteClient::new(request(), false, t0);
    tx.poll_transmit();
    let now = t0 + ms(200);
    assert_eq!(
        tx.handle_response(response(200), now),
        Some(TxEvent::Final(response(200)))
    );
    // Only Timer K (T4 = 5 s) remains.
    assert_eq!(tx.next_timeout(), Some(now + Duration::from_secs(5)));
    let (sends, events) = run_until(&mut tx, t0, Duration::from_secs(60));
    assert!(sends.is_empty());
    assert_eq!(events, vec![(ms(5200), TxEvent::Terminated)]);
    assert_eq!(tx.next_timeout(), None);
}

#[test]
fn final_from_proceeding_completes_and_timer_f_no_longer_fires() {
    let t0 = Instant::now();
    let mut tx = NonInviteClient::new(request(), false, t0);
    tx.handle_response(response(100), t0);
    let now = t0 + Duration::from_secs(30);
    assert_eq!(
        tx.handle_response(response(404), now),
        Some(TxEvent::Final(response(404)))
    );
    let (_, events) = run_until(&mut tx, t0, Duration::from_secs(120));
    assert_eq!(events, vec![(Duration::from_secs(35), TxEvent::Terminated)]);
}

#[test]
fn reliable_final_terminates_at_once_via_timer_k_zero() {
    let t0 = Instant::now();
    let mut tx = NonInviteClient::new(request(), true, t0);
    let now = t0 + ms(300);
    assert_eq!(
        tx.handle_response(response(200), now),
        Some(TxEvent::Final(response(200)))
    );
    assert_eq!(tx.next_timeout(), Some(now));
    assert_eq!(tx.handle_timeout(now), Some(TxEvent::Terminated));
    assert_eq!(tx.next_timeout(), None);
}

#[test]
fn final_retransmitted_in_completed_is_absorbed_and_not_emitted_again() {
    let t0 = Instant::now();
    let mut tx = NonInviteClient::new(request(), false, t0);
    tx.poll_transmit();
    tx.handle_response(response(200), t0 + ms(100));
    let k = tx.next_timeout();
    assert_eq!(tx.handle_response(response(200), t0 + ms(1000)), None);
    assert_eq!(tx.handle_response(response(486), t0 + ms(2000)), None);
    assert_eq!(tx.handle_response(response(180), t0 + ms(2000)), None);
    assert_eq!(tx.poll_transmit(), None);
    assert_eq!(tx.next_timeout(), k, "absorbing must not restart Timer K");
}

#[test]
fn responses_after_termination_are_ignored() {
    let t0 = Instant::now();
    let mut tx = NonInviteClient::new(request(), true, t0);
    let (_, events) = run_until(&mut tx, t0, Duration::from_secs(40));
    assert_eq!(events.len(), 1);
    assert_eq!(
        tx.handle_response(response(200), t0 + Duration::from_secs(41)),
        None
    );
    assert_eq!(tx.next_timeout(), None);
}

#[test]
fn handle_timeout_before_due_does_nothing() {
    let t0 = Instant::now();
    let mut tx = NonInviteClient::new(request(), false, t0);
    tx.poll_transmit();
    assert_eq!(tx.handle_timeout(t0 + ms(499)), None);
    assert_eq!(tx.poll_transmit(), None);
    assert_eq!(tx.next_timeout(), Some(t0 + ms(500)));
}

#[test]
fn next_timeout_is_the_earliest_pending_timer_throughout() {
    let t0 = Instant::now();
    let mut tx = NonInviteClient::new(request(), false, t0);
    let f = t0 + Duration::from_secs(32);
    // Trying: E at 0.5 s precedes F at 32 s.
    assert_eq!(tx.next_timeout(), Some(t0 + ms(500)));
    tx.handle_timeout(t0 + ms(500)); // E -> next 1 s later
    assert_eq!(tx.next_timeout(), Some(t0 + ms(1500)));
    // Late polling: a driver waking at 31 s still sees E (<= 31.5 s) before F.
    let (_, _) = run_until(&mut tx, t0, ms(31_400));
    assert_eq!(tx.next_timeout(), Some(t0 + ms(31_500)));
    run_until(&mut tx, t0, ms(31_500));
    // After E at 31.5 s the next E would be 35.5 s, so F is the earliest.
    assert_eq!(tx.next_timeout(), Some(f));
}

#[test]
fn custom_timers_are_honoured() {
    let t0 = Instant::now();
    let timers = Timers {
        t1: ms(100),
        t2: ms(400),
        t4: ms(1000),
    };
    let mut tx = NonInviteClient::with_timers(request(), false, timers, t0);
    assert!(tx.poll_transmit().is_some());
    let (sends, events) = run_until(&mut tx, t0, ms(6400));
    // E: 100, 300 (+200), 700 (+400), 1100... capped at T2=400; F = 64*100 = 6400 ms.
    assert_eq!(&sends[..4], &[ms(100), ms(300), ms(700), ms(1100)]);
    assert_eq!(events, vec![(ms(6400), TxEvent::Timeout)]);
}
