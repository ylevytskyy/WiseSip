//! The transaction layer: routes messages to transactions (RFC 3261 sections 17.1.3 and
//! 17.2.3) and collects what they want sent. Driven by a fake clock, no sockets.
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use wisesip_sip::message::{Headers, Method, Request, Response, SipMessage, Uri};
use wisesip_sip::parse;
use wisesip_sip::timers::Timers;
use wisesip_sip::transaction_layer::{LayerError, LayerEvent, TransactionLayer, Transmit};

fn addr(s: &str) -> SocketAddr {
    s.parse().unwrap()
}

const PBX: &str = "198.51.100.1:5060";
const OTHER: &str = "198.51.100.2:5060";

fn request(method: Method, branch: &str, cseq: u32) -> Request {
    let mut headers = Headers::new();
    headers.push("Via", format!("SIP/2.0/UDP 192.0.2.1:5060;branch={branch}"));
    headers.push("From", "<sip:a@example.com>;tag=a1");
    headers.push("To", "<sip:b@example.com>");
    headers.push("Call-ID", format!("call-{branch}"));
    headers.push("CSeq", format!("{cseq} {method}"));
    headers.push("Content-Length", "0");
    Request {
        method,
        uri: Uri::new("sip:b@example.com"),
        headers,
        body: Default::default(),
    }
}

/// A response as a server would send it: the request's Via, From, Call-ID and CSeq.
fn response_to(request: &Request, status: u16) -> SipMessage {
    let mut headers = Headers::new();
    for name in ["Via", "From", "Call-ID", "CSeq"] {
        headers.push(name, request.headers.get(name).unwrap());
    }
    headers.push("To", "<sip:b@example.com>;tag=b1");
    headers.push("Content-Length", "0");
    SipMessage::Response(Response {
        status,
        reason: "X".into(),
        headers,
        body: Default::default(),
    })
}

fn events(layer: &mut TransactionLayer) -> Vec<LayerEvent> {
    std::iter::from_fn(|| layer.poll_event()).collect()
}

fn transmits(layer: &mut TransactionLayer) -> Vec<Transmit> {
    std::iter::from_fn(|| layer.poll_transmit()).collect()
}

fn method_of(t: &Transmit) -> Method {
    match parse(&t.bytes).expect("transmit parses") {
        SipMessage::Request(r) => r.method,
        SipMessage::Response(_) => panic!("expected a request"),
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn a_request_is_transmitted_to_its_destination_when_it_is_sent() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), false);
    let register = request(Method::Register, "z9hG4bKr1", 1);
    layer.send_request(register.clone(), addr(PBX), t0).unwrap();
    let sent = transmits(&mut layer);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, addr(PBX));
    assert_eq!(sent[0].bytes, SipMessage::Request(register).to_bytes());
}

#[test]
fn each_response_reaches_the_transaction_with_its_branch_and_cseq_method() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), false);
    let invite = request(Method::Invite, "z9hG4bKi1", 1);
    let register = request(Method::Register, "z9hG4bKr1", 1);
    let invite_tx = layer.send_request(invite.clone(), addr(PBX), t0).unwrap();
    let register_tx = layer.send_request(register.clone(), addr(PBX), t0).unwrap();
    assert_ne!(invite_tx, register_tx);

    layer.handle_message(response_to(&register, 200), addr(PBX), t0);
    layer.handle_message(response_to(&invite, 180), addr(PBX), t0);
    layer.handle_message(response_to(&invite, 200), addr(PBX), t0);
    let got: Vec<_> = events(&mut layer)
        .into_iter()
        .map(|e| match e {
            LayerEvent::Response { tx, response } => (tx, response.status),
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(
        got,
        [(register_tx, 200), (invite_tx, 180), (invite_tx, 200)]
    );
}

#[test]
fn a_response_with_an_unknown_branch_or_another_cseq_method_reaches_nobody() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), false);
    let invite = request(Method::Invite, "z9hG4bKi1", 1);
    layer.send_request(invite.clone(), addr(PBX), t0).unwrap();

    // The INVITE's branch, but the response says it answers a BYE (section 17.1.3).
    let bye_with_same_branch = request(Method::Bye, "z9hG4bKi1", 1);
    let stray = response_to(&bye_with_same_branch, 200);
    assert_eq!(
        layer.handle_message(stray.clone(), addr(PBX), t0),
        Some(stray)
    );
    let stranger = request(Method::Invite, "z9hG4bKzzz", 1);
    assert!(
        layer
            .handle_message(response_to(&stranger, 200), addr(PBX), t0)
            .is_some()
    );
    assert_eq!(events(&mut layer), []);

    assert_eq!(
        layer.handle_message(response_to(&invite, 200), addr(PBX), t0),
        None
    );
    assert_eq!(events(&mut layer).len(), 1);
}

#[test]
fn a_rejected_invite_is_acknowledged_each_time_and_reported_once() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), false);
    let invite = request(Method::Invite, "z9hG4bKi1", 1);
    let tx = layer.send_request(invite.clone(), addr(OTHER), t0).unwrap();
    transmits(&mut layer);

    layer.handle_message(response_to(&invite, 486), addr(OTHER), t0 + ms(100));
    layer.handle_message(response_to(&invite, 486), addr(OTHER), t0 + ms(700));
    let acks = transmits(&mut layer);
    assert_eq!(acks.len(), 2);
    for ack in &acks {
        assert_eq!(ack.to, addr(OTHER));
        assert_eq!(method_of(ack), Method::Ack);
    }
    let got = events(&mut layer);
    assert!(
        matches!(got.as_slice(), [LayerEvent::Response { tx: t, response }] if *t == tx && response.status == 486),
        "{got:?}"
    );
}

#[test]
fn an_unanswered_request_is_retransmitted_and_then_times_out() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), false);
    let tx = layer
        .send_request(request(Method::Register, "z9hG4bKr1", 1), addr(PBX), t0)
        .unwrap();
    assert_eq!(transmits(&mut layer).len(), 1);

    assert_eq!(layer.next_timeout(), Some(t0 + ms(500)));
    layer.handle_timeout(t0 + ms(500));
    assert_eq!(transmits(&mut layer).len(), 1);
    assert_eq!(events(&mut layer), []);

    let mut now = t0 + ms(500);
    while let Some(next) = layer.next_timeout() {
        now = next;
        layer.handle_timeout(now);
    }
    assert_eq!(now, t0 + ms(32_000));
    assert_eq!(events(&mut layer), [LayerEvent::ClientTimeout { tx }]);
    assert_eq!(layer.live(), 0);
}

#[test]
fn a_reliable_layer_never_retransmits() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), true);
    layer
        .send_request(request(Method::Register, "z9hG4bKr1", 1), addr(PBX), t0)
        .unwrap();
    transmits(&mut layer);
    assert_eq!(layer.next_timeout(), Some(t0 + ms(32_000)));
    layer.handle_timeout(t0 + ms(32_000));
    assert_eq!(transmits(&mut layer), []);
}

#[test]
fn finished_transactions_are_dropped() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), false);
    let invite = request(Method::Invite, "z9hG4bKi1", 1);
    let register = request(Method::Register, "z9hG4bKr1", 1);
    layer.send_request(invite.clone(), addr(PBX), t0).unwrap();
    layer.send_request(register.clone(), addr(PBX), t0).unwrap();
    assert_eq!(layer.live(), 2);

    // A ringing INVITE has no timer running and is still alive.
    layer.handle_message(response_to(&invite, 180), addr(PBX), t0);
    layer.handle_message(response_to(&register, 200), addr(PBX), t0);
    assert_eq!(layer.live(), 2);
    // The 2xx ends the INVITE transaction at once; the REGISTER waits out Timer K (T4, 5 s).
    layer.handle_message(response_to(&invite, 200), addr(PBX), t0);
    assert_eq!(layer.live(), 1);
    assert_eq!(layer.next_timeout(), Some(t0 + ms(5000)));
    layer.handle_timeout(t0 + ms(5000));
    assert_eq!(layer.live(), 0);
    assert_eq!(layer.next_timeout(), None);
}

#[test]
fn an_ack_is_never_a_transaction_and_goes_out_statelessly() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), false);
    let ack = request(Method::Ack, "z9hG4bKa1", 1);
    assert_eq!(
        layer.send_request(ack.clone(), addr(PBX), t0),
        Err(LayerError::AckIsStateless)
    );
    layer.send_stateless(SipMessage::Request(ack.clone()), addr(PBX));
    let sent = transmits(&mut layer);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].bytes, SipMessage::Request(ack).to_bytes());
    assert_eq!(sent[0].tx, None);
    assert_eq!(layer.live(), 0);
}

#[test]
fn a_request_without_a_branch_or_reusing_a_live_one_is_refused() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), false);
    let mut no_via = request(Method::Register, "z9hG4bKr1", 1);
    let mut h = Headers::new();
    h.push("CSeq", "1 REGISTER");
    no_via.headers = h;
    assert_eq!(
        layer.send_request(no_via, addr(PBX), t0),
        Err(LayerError::MissingBranch)
    );
    let register = request(Method::Register, "z9hG4bKr1", 1);
    layer.send_request(register.clone(), addr(PBX), t0).unwrap();
    assert_eq!(
        layer.send_request(register, addr(PBX), t0),
        Err(LayerError::DuplicateBranch)
    );
}

// ---- server side (section 17.2.3) ----

/// A request as it arrives from a peer whose top Via is `sent_by` with `branch`.
fn incoming(method: Method, branch: &str, sent_by: &str) -> Request {
    let mut r = request(method, branch, 1);
    let mut h = Headers::new();
    h.push("Via", format!("SIP/2.0/UDP {sent_by};branch={branch}"));
    for (name, value) in r.headers.iter() {
        if name != "Via" {
            h.push(name, value);
        }
    }
    r.headers = h;
    r
}

fn status_of(t: &Transmit) -> u16 {
    match parse(&t.bytes).expect("transmit parses") {
        SipMessage::Response(r) => r.status,
        SipMessage::Request(_) => panic!("expected a response"),
    }
}

fn statuses(layer: &mut TransactionLayer) -> Vec<u16> {
    transmits(layer).iter().map(status_of).collect()
}

/// Feed `request` and return the id of the server transaction it started.
fn receive(
    layer: &mut TransactionLayer,
    request: &Request,
    now: Instant,
) -> wisesip_sip::transaction_layer::TxId {
    assert_eq!(
        layer.handle_message(SipMessage::Request(request.clone()), addr(PBX), now),
        None
    );
    match events(layer).as_slice() {
        [
            LayerEvent::Request {
                tx,
                request: got,
                from,
            },
        ] => {
            assert_eq!(got, request);
            assert_eq!(*from, addr(PBX));
            *tx
        }
        other => panic!("expected one Request event, got {other:?}"),
    }
}

#[test]
fn an_incoming_invite_starts_a_transaction_and_its_retransmission_does_not() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), false);
    let invite = incoming(Method::Invite, "z9hG4bKin1", "198.51.100.1:5060");
    let tx = receive(&mut layer, &invite, t0);
    // 100 Trying goes back to where the request came from.
    let sent = transmits(&mut layer);
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].to, status_of(&sent[0])), (addr(PBX), 100));

    layer
        .send_response(tx, Response::for_request(&invite, 180, "Ringing"), t0)
        .unwrap();
    assert_eq!(statuses(&mut layer), [180]);
    layer.handle_message(SipMessage::Request(invite.clone()), addr(PBX), t0 + ms(500));
    assert_eq!(events(&mut layer), []);
    assert_eq!(statuses(&mut layer), [180]);

    // The 2xx ends the transaction; the layer forgets it.
    layer
        .send_response(tx, Response::for_request(&invite, 200, "OK"), t0 + ms(600))
        .unwrap();
    assert_eq!(statuses(&mut layer), [200]);
    assert_eq!(layer.live(), 0);
    assert_eq!(
        layer.send_response(tx, Response::for_request(&invite, 200, "OK"), t0 + ms(700)),
        Err(LayerError::NoSuchTransaction)
    );
}

#[test]
fn a_retransmitted_bye_gets_the_same_response_and_no_second_event() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), false);
    let bye = incoming(Method::Bye, "z9hG4bKbye1", "198.51.100.1:5060");
    let tx = receive(&mut layer, &bye, t0);
    assert_eq!(transmits(&mut layer), []);
    layer
        .send_response(tx, Response::for_request(&bye, 200, "OK"), t0)
        .unwrap();
    assert_eq!(statuses(&mut layer), [200]);

    layer.handle_message(SipMessage::Request(bye.clone()), addr(PBX), t0 + ms(500));
    assert_eq!(events(&mut layer), []);
    assert_eq!(statuses(&mut layer), [200]);

    // Timer J (64*T1) ends it.
    assert_eq!(layer.next_timeout(), Some(t0 + ms(32_000)));
    layer.handle_timeout(t0 + ms(32_000));
    assert_eq!(layer.live(), 0);
}

#[test]
fn an_ack_goes_to_its_invite_transaction_or_else_to_the_call() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), false);
    let invite = incoming(Method::Invite, "z9hG4bKin1", "198.51.100.1:5060");
    let tx = receive(&mut layer, &invite, t0);
    layer
        .send_response(
            tx,
            Response::for_request(&invite, 488, "Not Acceptable Here"),
            t0,
        )
        .unwrap();
    transmits(&mut layer);

    // The ACK for a 300-699 response carries the INVITE's branch: it stops Timer G and is
    // not shown to the call.
    let ack = incoming(Method::Ack, "z9hG4bKin1", "198.51.100.1:5060");
    assert_eq!(
        layer.handle_message(SipMessage::Request(ack), addr(PBX), t0 + ms(100)),
        None
    );
    assert_eq!(events(&mut layer), []);
    layer.handle_timeout(t0 + ms(500));
    assert_eq!(transmits(&mut layer), []);

    // The ACK for a 2xx has a branch of its own and belongs to the call.
    let ack_2xx = incoming(Method::Ack, "z9hG4bKack2", "198.51.100.1:5060");
    layer.handle_message(
        SipMessage::Request(ack_2xx.clone()),
        addr(PBX),
        t0 + ms(600),
    );
    assert_eq!(
        events(&mut layer),
        [LayerEvent::Ack {
            request: ack_2xx,
            from: addr(PBX)
        }]
    );
}

#[test]
fn an_unacknowledged_rejection_is_reported_as_a_server_timeout() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), false);
    let invite = incoming(Method::Invite, "z9hG4bKin1", "198.51.100.1:5060");
    let tx = receive(&mut layer, &invite, t0);
    layer
        .send_response(tx, Response::for_request(&invite, 486, "Busy Here"), t0)
        .unwrap();
    let mut now = t0;
    while let Some(next) = layer.next_timeout() {
        now = next;
        layer.handle_timeout(now);
    }
    assert_eq!(now, t0 + ms(32_000));
    assert_eq!(events(&mut layer), [LayerEvent::ServerTimeout { tx }]);
    assert_eq!(layer.live(), 0);
}

#[test]
fn the_same_branch_from_another_sender_or_for_another_method_is_another_transaction() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), false);
    let invite = incoming(Method::Invite, "z9hG4bKsame", "198.51.100.1:5060");
    let a = receive(&mut layer, &invite, t0);
    // Section 17.2.3: branch, sent-by and method all have to match.
    let other_sender = incoming(Method::Invite, "z9hG4bKsame", "198.51.100.2:5060");
    let b = receive(&mut layer, &other_sender, t0);
    let bye = incoming(Method::Bye, "z9hG4bKsame", "198.51.100.1:5060");
    let c = receive(&mut layer, &bye, t0);
    assert!(a != b && b != c && a != c);
    assert_eq!(layer.live(), 3);
}

#[test]
fn a_request_without_an_rfc_3261_branch_is_refused_with_400() {
    let t0 = Instant::now();
    let mut layer = TransactionLayer::new(Timers::default(), false);
    let old = incoming(Method::Options, "1234", "198.51.100.1:5060");
    assert_eq!(
        layer.handle_message(SipMessage::Request(old), addr(PBX), t0),
        None
    );
    assert_eq!(events(&mut layer), []);
    assert_eq!(statuses(&mut layer), [400]);
    assert_eq!(layer.live(), 0);
    // An ACK is never answered.
    let ack = incoming(Method::Ack, "1234", "198.51.100.1:5060");
    layer.handle_message(SipMessage::Request(ack), addr(PBX), t0);
    assert_eq!(transmits(&mut layer), []);
}
