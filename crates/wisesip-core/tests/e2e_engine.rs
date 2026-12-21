//! The end-to-end engine over the fake cipher: key exchange and encrypted text (slice 2.2).

#[path = "common/fake_cipher.rs"]
mod fake_cipher;

use std::time::{Duration, Instant};

use fake_cipher::FakeCipher;
use wisesip_core::{
    E2E_KEY_TIMEOUT, E2E_PENDING_MAX, E2E_TEXT_MAX, E2E_TEXT_MAX_UDP, E2eEngine, E2eError,
    E2eEvent, E2eMessageId, E2eOutput, KEYS_CONTENT_TYPE, OLM_CONTENT_TYPE, WireId,
};
use wisesip_sip::envelope::{base64_decode, base64_encode};

const DOMAIN: &str = "pbx.test";
/// What the PBX puts in `From` for 1201 and 1202.
const FROM_A: &str = "<sip:1201@pbx.test>";
const FROM_B: &str = "<sip:1202@pbx.test>";

fn engine(seed: u8) -> E2eEngine {
    E2eEngine::new(Box::new(FakeCipher::new(seed)), DOMAIN)
}

/// One message that crossed the wire, as the test saw it.
#[derive(Debug, Clone)]
struct Crossed {
    from_a: bool,
    content_type: &'static str,
    body: Vec<u8>,
}

impl Crossed {
    fn is_request(&self) -> bool {
        self.content_type == KEYS_CONTENT_TYPE && contains(&self.body, b"\"op\":\"request\"")
    }
    fn is_bundle(&self) -> bool {
        self.content_type == KEYS_CONTENT_TYPE && contains(&self.body, b"\"op\":\"bundle\"")
    }
    fn is_olm(&self) -> bool {
        self.content_type == OLM_CONTENT_TYPE
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Two engines wired to each other in memory, the way a PBX relays: every `Send` of one is
/// delivered to the other with the sender's `From`, and the sender hears a 202.
struct Pair {
    a: E2eEngine,
    b: E2eEngine,
    a_events: Vec<E2eEvent>,
    b_events: Vec<E2eEvent>,
    crossed: Vec<Crossed>,
    /// When set, B's ciphertexts are lost on the way to A (the PBX still told B 202).
    lose_b_olm: bool,
}

impl Pair {
    fn new() -> Self {
        Self {
            a: engine(1),
            b: engine(2),
            a_events: Vec::new(),
            b_events: Vec::new(),
            crossed: Vec::new(),
            lose_b_olm: false,
        }
    }

    /// Moves everything both engines have to say until neither has more.
    fn pump(&mut self, now: Instant) {
        loop {
            let mut moved = false;
            while let Some(output) = self.a.poll_output() {
                moved = true;
                match output {
                    E2eOutput::Event(event) => self.a_events.push(event),
                    E2eOutput::Send {
                        wire,
                        to,
                        content_type,
                        body,
                    } => {
                        assert_eq!(to, "1202@pbx.test");
                        self.crossed.push(Crossed {
                            from_a: true,
                            content_type,
                            body: body.clone(),
                        });
                        self.a.on_wire_outcome(wire, Ok(202));
                        self.b.on_message(now, FROM_A, content_type, &body);
                    }
                }
            }
            while let Some(output) = self.b.poll_output() {
                moved = true;
                match output {
                    E2eOutput::Event(event) => self.b_events.push(event),
                    E2eOutput::Send {
                        wire,
                        to,
                        content_type,
                        body,
                    } => {
                        assert_eq!(to, "1201@pbx.test");
                        self.crossed.push(Crossed {
                            from_a: false,
                            content_type,
                            body: body.clone(),
                        });
                        self.b.on_wire_outcome(wire, Ok(202));
                        if !(self.lose_b_olm && content_type == OLM_CONTENT_TYPE) {
                            self.a.on_message(now, FROM_B, content_type, &body);
                        }
                    }
                }
            }
            if !moved {
                return;
            }
        }
    }
}

/// The events without `StateChanged`.
fn visible(events: &[E2eEvent]) -> Vec<E2eEvent> {
    events
        .iter()
        .filter(|e| !matches!(e, E2eEvent::StateChanged | E2eEvent::PeerTrusted { .. }))
        .cloned()
        .collect()
}

#[test]
fn three_texts_to_a_bare_user_before_any_session_cost_one_request_and_one_bundle_and_arrive_in_order()
 {
    let now = Instant::now();
    let mut pair = Pair::new();
    let ids: Vec<E2eMessageId> = ["one", "two", "три 😀"]
        .iter()
        .map(|text| pair.a.send_text(now, "1202", text).expect("accepted"))
        .collect();
    pair.pump(now);

    assert_eq!(pair.crossed.iter().filter(|c| c.is_request()).count(), 1);
    assert_eq!(pair.crossed.iter().filter(|c| c.is_bundle()).count(), 1);
    // Three ciphertexts from A, and B's three receipts back (slice 2.3).
    assert_eq!(
        pair.crossed
            .iter()
            .filter(|c| c.is_olm() && c.from_a)
            .count(),
        3
    );
    assert_eq!(
        pair.crossed
            .iter()
            .filter(|c| c.is_olm() && !c.from_a)
            .count(),
        3
    );
    assert_eq!(
        visible(&pair.b_events),
        ["one", "two", "три 😀"]
            .iter()
            .zip(&ids)
            .map(|(text, id)| E2eEvent::TextReceived {
                from: "1201@pbx.test".into(),
                message: *id,
                text: (*text).into(),
            })
            .collect::<Vec<_>>()
    );
    assert_eq!(
        visible(&pair.a_events),
        ids.iter()
            .map(|id| E2eEvent::Sent {
                message: *id,
                status: 202
            })
            .chain(ids.iter().map(|id| E2eEvent::Delivered { message: *id }))
            .collect::<Vec<_>>()
    );
}

/// Everything the engine has to say right now.
fn drain(engine: &mut E2eEngine) -> Vec<E2eOutput> {
    std::iter::from_fn(|| engine.poll_output()).collect()
}

fn failed(message: E2eMessageId, reason: &str) -> E2eOutput {
    E2eOutput::Event(E2eEvent::Failed {
        message,
        reason: reason.into(),
    })
}

#[test]
fn each_queued_text_fails_with_no_key_bundle_once_ten_seconds_pass_without_one() {
    let start = Instant::now();
    let mut a = engine(1);
    let first = a.send_text(start, "1202", "one").unwrap();
    let second = a.send_text(start, "1202", "two").unwrap();
    let sent = drain(&mut a);
    assert_eq!(
        sends(&sent).len(),
        1,
        "one key request and nothing else: {sent:?}"
    );

    a.tick(start + E2E_KEY_TIMEOUT - Duration::from_millis(1));
    assert_eq!(drain(&mut a), vec![], "still waiting at 9.999 s");

    a.tick(start + E2E_KEY_TIMEOUT);
    assert_eq!(
        drain(&mut a),
        vec![
            failed(first, "no key bundle"),
            failed(second, "no key bundle")
        ]
    );
    a.tick(start + E2E_KEY_TIMEOUT * 2);
    assert_eq!(drain(&mut a), vec![], "each text fails once");
}

/// `{"v":1,"op":"bundle",...}` the way the Core writes it.
fn bundle_json(nonce: &[u8; 16], bundle: &wisesip_core::KeyBundle) -> Vec<u8> {
    format!(
        "{{\"v\":1,\"op\":\"bundle\",\"nonce\":\"{}\",\"bundle\":\"{}\"}}",
        base64_encode(nonce),
        base64_encode(&bundle.0)
    )
    .into_bytes()
}

/// The nonce of a key request body.
fn nonce_of(request: &[u8]) -> [u8; 16] {
    let text = std::str::from_utf8(request).unwrap();
    let start = text.find("\"nonce\":\"").unwrap() + 9;
    let nonce = base64_decode(&text[start..start + 24]).unwrap();
    nonce.try_into().unwrap()
}

#[test]
fn a_bundle_with_the_wrong_nonce_or_one_nobody_asked_for_starts_no_session() {
    use wisesip_core::MessageCipher;
    let now = Instant::now();
    let mut a = engine(1);
    let b_bundle = |n: u8| {
        let mut b = FakeCipher::new(2);
        (0..n).for_each(|_| drop(b.new_bundle("1201@pbx.test")));
        b.new_bundle("1201@pbx.test")
    };

    // Nobody asked for it.
    a.on_message(
        now,
        FROM_B,
        KEYS_CONTENT_TYPE,
        &bundle_json(&[7; 16], &b_bundle(0)),
    );
    assert_eq!(drain(&mut a), vec![]);

    // A text now asks for keys, and only that goes out.
    a.send_text(now, "1202", "hello").unwrap();
    let out: Vec<E2eOutput> = drain(&mut a)
        .into_iter()
        .filter(|o| !matches!(o, E2eOutput::Event(E2eEvent::StateChanged)))
        .collect();
    let [
        E2eOutput::Send {
            content_type, body, ..
        },
    ] = out.as_slice()
    else {
        panic!("one key request expected, got {out:?}");
    };
    assert_eq!(*content_type, KEYS_CONTENT_TYPE);
    let nonce = nonce_of(body);

    // A bundle that does not carry the request's nonce starts nothing: the text stays queued.
    let mut wrong = nonce;
    wrong[0] ^= 1;
    a.on_message(
        now,
        FROM_B,
        KEYS_CONTENT_TYPE,
        &bundle_json(&wrong, &b_bundle(1)),
    );
    assert_eq!(drain(&mut a), vec![], "a wrong nonce starts no session");

    // Control: the bundle with the right nonce does start it, and the text goes out.
    a.on_message(
        now,
        FROM_B,
        KEYS_CONTENT_TYPE,
        &bundle_json(&nonce, &b_bundle(2)),
    );
    let mut out = drain(&mut a);
    out.retain(|o| {
        !matches!(
            o,
            E2eOutput::Event(E2eEvent::StateChanged | E2eEvent::PeerTrusted { .. })
        )
    });
    assert!(
        matches!(
            out.as_slice(),
            [E2eOutput::Send {
                content_type: OLM_CONTENT_TYPE,
                ..
            }]
        ),
        "{out:?}"
    );
}

fn request_json(nonce: &[u8; 16]) -> Vec<u8> {
    format!(
        "{{\"v\":1,\"op\":\"request\",\"nonce\":\"{}\"}}",
        base64_encode(nonce)
    )
    .into_bytes()
}

/// How many of `outputs` are key bundles.
fn bundles_in(outputs: &[E2eOutput]) -> usize {
    outputs
        .iter()
        .filter(|o| {
            matches!(o, E2eOutput::Send { content_type: KEYS_CONTENT_TYPE, body, .. }
                if contains(body, b"\"op\":\"bundle\""))
        })
        .count()
}

#[test]
fn key_requests_from_two_hundred_peers_in_a_minute_get_at_most_sixty_bundles() {
    let start = Instant::now();
    let mut b = engine(2);
    let mut answered = 0;
    for n in 0..200u64 {
        let at = start + Duration::from_millis(n * 250); // 200 requests in 50 s
        let from = format!("<sip:{}@pbx.test>", 3000 + n);
        b.on_message(at, &from, KEYS_CONTENT_TYPE, &request_json(&[n as u8; 16]));
        answered += bundles_in(&drain(&mut b));
    }
    assert_eq!(answered, 60);
}

#[test]
fn one_peer_gets_at_most_ten_bundles_a_minute_and_more_once_the_minute_has_passed() {
    let start = Instant::now();
    let mut b = engine(2);
    let mut answered = 0;
    for n in 0..15u64 {
        let at = start + Duration::from_secs(n);
        b.on_message(at, FROM_A, KEYS_CONTENT_TYPE, &request_json(&[n as u8; 16]));
        answered += bundles_in(&drain(&mut b));
    }
    assert_eq!(answered, 10);

    // The first of the ten was at 0 s; at 60 s it has left the window, so one more is answered.
    b.on_message(
        start + Duration::from_secs(60),
        FROM_A,
        KEYS_CONTENT_TYPE,
        &request_json(&[99; 16]),
    );
    assert_eq!(bundles_in(&drain(&mut b)), 1);
}

#[test]
fn a_text_of_one_byte_more_than_the_maximum_is_too_long_and_nothing_goes_out() {
    let now = Instant::now();
    let mut a = engine(1);
    // By bytes, not characters: 'я' is two bytes.
    for text in [
        "a".repeat(E2E_TEXT_MAX + 1),
        "я".repeat(E2E_TEXT_MAX / 2 + 1),
    ] {
        assert!(text.len() > E2E_TEXT_MAX);
        assert_eq!(a.send_text(now, "1202", &text), Err(E2eError::TooLong));
        assert_eq!(drain(&mut a), vec![]);
    }
    // Control: the maximum itself is taken, and asks for keys.
    assert!(a.send_text(now, "1202", &"a".repeat(E2E_TEXT_MAX)).is_ok());
    assert_eq!(sends(&drain(&mut a)).len(), 1);
}

#[test]
fn an_empty_text_is_refused_and_nothing_goes_out() {
    let now = Instant::now();
    let mut a = engine(1);
    assert_eq!(a.send_text(now, "1202", ""), Err(E2eError::EmptyText));
    assert_eq!(drain(&mut a), vec![]);
}

#[test]
fn a_target_that_names_no_peer_is_refused_and_nothing_goes_out() {
    let now = Instant::now();
    let mut a = engine(1);
    for to in ["", "12 02", "sip:pbx.test", "<sip:1202@pbx.test"] {
        assert_eq!(
            a.send_text(now, to, "hi"),
            Err(E2eError::InvalidPeer),
            "{to:?}"
        );
    }
    assert_eq!(drain(&mut a), vec![]);
}

/// The output before `index`, not counting the PeerTrusted that follows its StateChanged, is one.
fn state_changed_before(log: &[E2eOutput], index: usize) -> bool {
    let mut at = index;
    while at > 0 && matches!(log[at - 1], E2eOutput::Event(E2eEvent::PeerTrusted { .. })) {
        at -= 1;
    }
    at.checked_sub(1)
        .is_some_and(|before| log[before] == E2eOutput::Event(E2eEvent::StateChanged))
}

#[test]
fn the_state_changes_are_told_before_the_outputs_that_depend_on_them() {
    let now = Instant::now();
    let mut pair = Pair::new();
    pair.a.send_text(now, "1202", "hi").unwrap();

    // Every output of either engine, in order, with who made it.
    let mut a_log = Vec::new();
    let mut b_log = Vec::new();
    loop {
        let mut moved = false;
        while let Some(output) = pair.a.poll_output() {
            moved = true;
            if let E2eOutput::Send {
                wire,
                content_type,
                body,
                ..
            } = &output
            {
                pair.a.on_wire_outcome(*wire, Ok(202));
                pair.b.on_message(now, FROM_A, content_type, body);
            }
            a_log.push(output);
        }
        while let Some(output) = pair.b.poll_output() {
            moved = true;
            if let E2eOutput::Send {
                wire,
                content_type,
                body,
                ..
            } = &output
            {
                pair.b.on_wire_outcome(*wire, Ok(202));
                pair.a.on_message(now, FROM_B, content_type, body);
            }
            b_log.push(output);
        }
        if !moved {
            break;
        }
    }

    // B: the bundle it sends depends on a one-time key it made; the text it shows, on a session.
    let index = |log: &[E2eOutput], wanted: fn(&E2eOutput) -> bool| log.iter().position(wanted);
    let b_bundle = index(&b_log, |o| matches!(o, E2eOutput::Send { .. })).unwrap();
    assert!(state_changed_before(&b_log, b_bundle), "bundle: {b_log:?}");
    let b_text = index(&b_log, |o| {
        matches!(o, E2eOutput::Event(E2eEvent::TextReceived { .. }))
    })
    .unwrap();
    assert!(state_changed_before(&b_log, b_text), "text: {b_log:?}");
    // A: the ciphertext it sends advanced a ratchet, and the session it used was new.
    let a_olm = index(&a_log, |o| {
        matches!(
            o,
            E2eOutput::Send {
                content_type: OLM_CONTENT_TYPE,
                ..
            }
        )
    })
    .unwrap();
    assert!(state_changed_before(&a_log, a_olm), "ciphertext: {a_log:?}");
}

/// A well-formed Olm message that B cannot decrypt (it is for nobody B has a session with).
fn garbage() -> Vec<u8> {
    vec![1; 80]
}

fn requests_in(outputs: &[E2eOutput]) -> usize {
    outputs
        .iter()
        .filter(|o| {
            matches!(o, E2eOutput::Send { content_type: KEYS_CONTENT_TYPE, body, .. }
                if contains(body, b"\"op\":\"request\""))
        })
        .count()
}

#[test]
fn a_message_that_does_not_decrypt_is_told_and_asks_the_peer_for_a_bundle_once_a_minute() {
    let start = Instant::now();
    let mut b = engine(2);
    b.on_message(start, FROM_A, OLM_CONTENT_TYPE, &garbage());
    let out = drain(&mut b);
    assert_eq!(
        out[0],
        E2eOutput::Event(E2eEvent::Undecryptable {
            from: "1201@pbx.test".into()
        })
    );
    assert_eq!(out.len(), 3, "{out:?}");
    // The asking is a change of the saved state: told before the request goes out.
    assert_eq!(out[1], E2eOutput::Event(E2eEvent::StateChanged));
    assert_eq!(requests_in(&out), 1, "{out:?}");

    // Twenty seconds on (the first request has timed out): told again, not asked again.
    let later = start + Duration::from_secs(20);
    b.on_message(later, FROM_A, OLM_CONTENT_TYPE, &garbage());
    let out = drain(&mut b);
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(matches!(
        out[0],
        E2eOutput::Event(E2eEvent::Undecryptable { .. })
    ));

    // A minute after the first request, it asks again.
    b.on_message(
        start + Duration::from_secs(60),
        FROM_A,
        OLM_CONTENT_TYPE,
        &garbage(),
    );
    assert_eq!(requests_in(&drain(&mut b)), 1);
}

#[test]
fn undecryptable_messages_from_two_hundred_peers_cost_at_most_sixty_requests_a_minute() {
    let start = Instant::now();
    let mut b = engine(2);
    let mut asked = 0;
    for n in 0..200u64 {
        let from = format!("<sip:{}@pbx.test>", 3000 + n);
        let at = start + Duration::from_millis(n * 250);
        b.on_message(at, &from, OLM_CONTENT_TYPE, &garbage());
        let out = drain(&mut b);
        assert!(matches!(
            out[0],
            E2eOutput::Event(E2eEvent::Undecryptable { .. })
        ));
        asked += requests_in(&out);
    }
    assert_eq!(asked, 60);
}

#[test]
fn the_thirty_third_waiting_text_for_a_peer_fails_with_queue_full_and_the_rest_go_out() {
    let now = Instant::now();
    let mut pair = Pair::new();
    let ids: Vec<E2eMessageId> = (0..33)
        .map(|n| pair.a.send_text(now, "1202", &format!("text {n}")).unwrap())
        .collect();
    pair.pump(now);

    assert!(
        visible(&pair.a_events).contains(&E2eEvent::Failed {
            message: ids[32],
            reason: "queue full".into()
        }),
        "{:?}",
        pair.a_events
    );
    let got: Vec<E2eMessageId> = visible(&pair.b_events)
        .iter()
        .map(|e| match e {
            E2eEvent::TextReceived { message, .. } => *message,
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(got, ids[..32]);
}

/// What B (seed 2) does with a message that decrypts to `plaintext`, sent by a third cipher.
fn b_receives(plaintext: &[u8]) -> Vec<E2eOutput> {
    use wisesip_core::MessageCipher;
    let mut sender = FakeCipher::new(9);
    let b_identity = sender
        .start_session(
            "1202@pbx.test",
            &FakeCipher::new(2).new_bundle("1201@pbx.test"),
        )
        .unwrap();
    let body = sender
        .encrypt("1202@pbx.test", &b_identity, plaintext)
        .unwrap();
    let mut b = engine(2);
    b.on_message(Instant::now(), FROM_A, OLM_CONTENT_TYPE, &body);
    drain(&mut b)
}

fn framed(version: u8, kind: u8, tail: &[u8]) -> Vec<u8> {
    let mut plain = vec![version, kind, 0, 0, 0, 0, 0, 0, 0, 5];
    plain.extend_from_slice(tail);
    plain
}

#[test]
fn an_inner_frame_with_a_wrong_version_kind_or_shape_is_dropped_as_undecryptable() {
    // Control: a good text frame is shown.
    let out = b_receives(&framed(1, 1, "hi".as_bytes()));
    assert!(
        out.contains(&E2eOutput::Event(E2eEvent::TextReceived {
            from: "1201@pbx.test".into(),
            message: E2eMessageId(5),
            text: "hi".into()
        })),
        "{out:?}"
    );
    let bad: Vec<(&str, Vec<u8>)> = vec![
        ("version 2", framed(2, 1, b"hi")),
        ("version 0", framed(0, 1, b"hi")),
        ("kind 3", framed(1, 3, b"hi")),
        ("kind 0", framed(1, 0, b"hi")),
        ("bytes after a receipt", framed(1, 2, b"x")),
        ("text that is not UTF-8", framed(1, 1, &[0xFF, 0xFE])),
        ("an id cut short", vec![1, 1, 0, 0, 0]),
        ("only a version", vec![1]),
        ("nothing", vec![]),
    ];
    for (what, plain) in bad {
        let out = b_receives(&plain);
        let shown: Vec<&E2eOutput> = out
            .iter()
            .filter(|o| !matches!(o, E2eOutput::Event(E2eEvent::StateChanged)))
            .collect();
        assert_eq!(
            shown,
            vec![&E2eOutput::Event(E2eEvent::Undecryptable {
                from: "1201@pbx.test".into()
            })],
            "{what}"
        );
    }
}

fn sends(outputs: &[E2eOutput]) -> Vec<(WireId, &'static str, Vec<u8>)> {
    outputs
        .iter()
        .filter_map(|o| match o {
            E2eOutput::Send {
                wire,
                content_type,
                body,
                ..
            } => Some((*wire, *content_type, body.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn the_outcome_of_the_ciphertext_on_the_wire_becomes_sent_with_its_status_or_failed_with_its_reason()
 {
    let now = Instant::now();
    let (mut a, mut b) = (engine(1), engine(2));
    let first = a.send_text(now, "1202", "one").unwrap();
    let second = a.send_text(now, "1202", "two").unwrap();
    let request = sends(&drain(&mut a));
    assert_eq!(request.len(), 1);
    // The outcome of the key request itself is no event.
    a.on_wire_outcome(request[0].0, Ok(202));
    assert_eq!(drain(&mut a), vec![]);

    b.on_message(now, FROM_A, request[0].1, &request[0].2);
    let bundle = sends(&drain(&mut b));
    a.on_message(now, FROM_B, bundle[0].1, &bundle[0].2);
    let ciphertexts = sends(&drain(&mut a));
    assert_eq!(ciphertexts.len(), 2);

    a.on_wire_outcome(
        ciphertexts[1].0,
        Err((Some(480), "Temporarily Unavailable".into())),
    );
    a.on_wire_outcome(ciphertexts[0].0, Ok(200));
    assert_eq!(
        drain(&mut a),
        vec![
            failed(second, "Temporarily Unavailable"),
            E2eOutput::Event(E2eEvent::Sent {
                message: first,
                status: 200
            }),
        ]
    );
    // An outcome is told once, and an unknown wire id says nothing.
    a.on_wire_outcome(ciphertexts[0].0, Ok(200));
    a.on_wire_outcome(WireId(9999), Ok(200));
    assert_eq!(drain(&mut a), vec![]);
}

#[test]
fn a_key_message_that_is_not_exactly_the_wire_format_is_dropped() {
    let now = Instant::now();
    let nonce = [3u8; 16];
    let good_request = String::from_utf8(request_json(&nonce)).unwrap();
    let mut a = engine(1);
    a.send_text(now, "1202", "hi").unwrap();
    let asked = sends(&drain(&mut a));
    let real_nonce = nonce_of(&asked[0].2);
    let bundle = {
        use wisesip_core::MessageCipher;
        FakeCipher::new(2).new_bundle("1201@pbx.test")
    };
    let good_bundle = String::from_utf8(bundle_json(&real_nonce, &bundle)).unwrap();

    let mutate = |good: &str, from: &str, to: &str| {
        assert!(good.contains(from), "{from}");
        good.replacen(from, to, 1).into_bytes()
    };
    let requests: Vec<(&str, Vec<u8>)> = vec![
        ("version 2", mutate(&good_request, "\"v\":1", "\"v\":2")),
        ("a space", mutate(&good_request, "\"v\":1,", "\"v\": 1,")),
        ("another op", mutate(&good_request, "request", "Request")),
        ("a line end", format!("{good_request}\n").into_bytes()),
        ("a field more", mutate(&good_request, "}", ",\"x\":1}")),
        (
            "keys in another order",
            format!(
                "{{\"op\":\"request\",\"v\":1,\"nonce\":\"{}\"}}",
                base64_encode(&nonce)
            )
            .into_bytes(),
        ),
        (
            "a short nonce",
            format!(
                "{{\"v\":1,\"op\":\"request\",\"nonce\":\"{}\"}}",
                base64_encode(&nonce[..8])
            )
            .into_bytes(),
        ),
        (
            "a nonce that is no base64",
            mutate(
                &good_request,
                &base64_encode(&nonce),
                "!!!!!!!!!!!!!!!!!!!!!!!!",
            ),
        ),
        ("empty", vec![]),
    ];
    let mut b = engine(2);
    for (what, body) in requests {
        b.on_message(now, FROM_A, KEYS_CONTENT_TYPE, &body);
        assert_eq!(drain(&mut b), vec![], "request with {what}");
    }
    b.on_message(now, FROM_A, KEYS_CONTENT_TYPE, good_request.as_bytes());
    assert_eq!(
        bundles_in(&drain(&mut b)),
        1,
        "control: the good request is answered"
    );

    let bundles: Vec<(&str, Vec<u8>)> = vec![
        ("version 2", mutate(&good_bundle, "\"v\":1", "\"v\":2")),
        (
            "a space",
            mutate(&good_bundle, "\",\"bundle\"", "\", \"bundle\""),
        ),
        ("a line end", format!("{good_bundle}\n").into_bytes()),
        ("a field more", mutate(&good_bundle, "}", ",\"x\":1}")),
        (
            "a bundle that is no base64",
            mutate(&good_bundle, &base64_encode(&bundle.0), "not base64!"),
        ),
        (
            "a bundle cut short",
            bundle_json(
                &real_nonce,
                &wisesip_core::KeyBundle(bundle.0[..20].to_vec()),
            ),
        ),
        (
            "a bundle that is too big",
            bundle_json(&real_nonce, &wisesip_core::KeyBundle(vec![7; 4000])),
        ),
        ("empty", vec![]),
    ];
    for (what, body) in bundles {
        a.on_message(now, FROM_B, KEYS_CONTENT_TYPE, &body);
        assert_eq!(drain(&mut a), vec![], "bundle with {what}");
    }
    a.on_message(now, FROM_B, KEYS_CONTENT_TYPE, good_bundle.as_bytes());
    assert_eq!(
        sends(&drain(&mut a)).len(),
        1,
        "control: the good bundle starts the session"
    );
}

#[test]
fn key_requests_are_matched_by_content_type_ignoring_case_and_parameters_and_other_types_are_ignored()
 {
    let now = Instant::now();
    let mut b = engine(2);
    let request = request_json(&[1; 16]);
    for ct in [
        "text/plain",
        "application/json",
        "application/vnd.wisesip.keys",
        "",
    ] {
        b.on_message(now, FROM_A, ct, &request);
        assert_eq!(drain(&mut b), vec![], "{ct:?}");
    }
    b.on_message(
        now,
        FROM_A,
        "Application/Vnd.WiseSip.Keys+JSON; charset=utf-8",
        &request,
    );
    assert_eq!(bundles_in(&drain(&mut b)), 1);
}

#[test]
fn a_text_event_does_not_print_its_text() {
    let event = E2eEvent::TextReceived {
        from: "1201@pbx.test".into(),
        message: E2eMessageId(1),
        text: "secret words".into(),
    };
    let shown = format!("{event:?} {:?}", E2eOutput::Event(event.clone()));
    assert!(!shown.contains("secret"), "{shown}");
}

#[test]
fn after_the_first_exchange_texts_go_both_ways_with_no_further_key_request() {
    let now = Instant::now();
    let mut pair = Pair::new();
    let sent = [
        pair.a.send_text(now, "1202", "a1").unwrap(),
        pair.a.send_text(now, "1202", "a2").unwrap(),
    ];
    pair.pump(now);
    let reply = pair.b.send_text(now, "1201", "b1").unwrap();
    pair.pump(now);
    let last = pair.a.send_text(now, "1202", "a3").unwrap();
    pair.pump(now);

    assert_eq!(pair.crossed.iter().filter(|c| c.is_request()).count(), 1);
    assert_eq!(pair.crossed.iter().filter(|c| c.is_bundle()).count(), 1);
    // Four texts, each answered with a receipt.
    assert_eq!(pair.crossed.iter().filter(|c| c.is_olm()).count(), 8);
    let texts = |events: &[E2eEvent]| -> Vec<(E2eMessageId, String)> {
        events
            .iter()
            .filter_map(|e| match e {
                E2eEvent::TextReceived { message, text, .. } => Some((*message, text.clone())),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        texts(&pair.b_events),
        vec![
            (sent[0], "a1".into()),
            (sent[1], "a2".into()),
            (last, "a3".into())
        ]
    );
    assert_eq!(texts(&pair.a_events), vec![(reply, "b1".into())]);
}

#[test]
fn a_peer_that_could_not_decrypt_asks_and_then_has_a_session_to_send_on() {
    let now = Instant::now();
    let mut pair = Pair::new();
    pair.b.on_message(now, FROM_A, OLM_CONTENT_TYPE, &garbage());
    pair.pump(now);
    assert_eq!(
        visible(&pair.b_events),
        vec![E2eEvent::Undecryptable {
            from: "1201@pbx.test".into()
        }]
    );
    assert_eq!(pair.crossed.iter().filter(|c| c.is_request()).count(), 1);
    assert_eq!(pair.crossed.iter().filter(|c| c.is_bundle()).count(), 1);

    // B has a session with A's identity now: its text goes out at once.
    let id = pair.b.send_text(now, "1201", "back again").unwrap();
    pair.pump(now);
    assert_eq!(pair.crossed.iter().filter(|c| c.is_request()).count(), 1);
    assert!(visible(&pair.a_events).contains(&E2eEvent::TextReceived {
        from: "1202@pbx.test".into(),
        message: id,
        text: "back again".into()
    }));
}

/// The ids of the `Delivered` events.
fn delivered(events: &[E2eEvent]) -> Vec<E2eMessageId> {
    events
        .iter()
        .filter_map(|e| match e {
            E2eEvent::Delivered { message } => Some(*message),
            _ => None,
        })
        .collect()
}

#[test]
fn a_text_that_arrives_is_answered_with_a_receipt_and_the_sender_sees_sent_then_delivered() {
    let now = Instant::now();
    let mut pair = Pair::new();
    let id = pair.a.send_text(now, "1202", "hello").unwrap();
    pair.pump(now);

    assert_eq!(
        visible(&pair.a_events),
        vec![
            E2eEvent::Sent {
                message: id,
                status: 202
            },
            E2eEvent::Delivered { message: id },
        ]
    );
    // One text and one receipt crossed on Olm; the receipt is kind 2 and carries the sender's id.
    let olm: Vec<&Crossed> = pair.crossed.iter().filter(|c| c.is_olm()).collect();
    assert_eq!(olm.len(), 2, "{olm:?}");
    assert!(olm[0].from_a && !olm[1].from_a);
    let mut receipt = vec![1, 2];
    receipt.extend_from_slice(&id.0.to_be_bytes());
    assert_eq!(FakeCipher::unmark(&olm[1].body), Some(receipt));
}

#[test]
fn a_receipt_lost_on_the_wire_leaves_the_text_sent_and_never_delivered() {
    let now = Instant::now();
    let mut pair = Pair::new();
    pair.lose_b_olm = true;
    let id = pair.a.send_text(now, "1202", "hello").unwrap();
    pair.pump(now);

    // The receipt was made and sent by B (so the loss is what the test is about)...
    assert!(pair.crossed.iter().any(|c| c.is_olm() && !c.from_a));
    assert!(
        visible(&pair.b_events)
            .iter()
            .any(|e| matches!(e, E2eEvent::TextReceived { .. }))
    );
    // ...and A never saw it.
    assert_eq!(
        visible(&pair.a_events),
        vec![E2eEvent::Sent {
            message: id,
            status: 202
        }]
    );
    // Later the PBX's clock runs on and nothing changes.
    pair.a.tick(now + Duration::from_secs(120));
    assert_eq!(drain(&mut pair.a), vec![]);
}

/// B's receipt for A's first text, as it crossed.
fn receipt_for_first_text() -> (E2eEngine, E2eMessageId, Vec<u8>) {
    let now = Instant::now();
    let mut pair = Pair::new();
    pair.lose_b_olm = true;
    let id = pair.a.send_text(now, "1202", "hello").unwrap();
    pair.pump(now);
    let receipt = pair
        .crossed
        .iter()
        .find(|c| c.is_olm() && !c.from_a)
        .expect("B answered")
        .body
        .clone();
    (pair.a, id, receipt)
}

#[test]
fn a_receipt_that_is_replayed_delivers_the_text_once() {
    let now = Instant::now();
    let (mut a, id, receipt) = receipt_for_first_text();
    drain(&mut a);
    a.on_message(now, FROM_B, OLM_CONTENT_TYPE, &receipt);
    a.on_message(now, FROM_B, OLM_CONTENT_TYPE, &receipt);
    let out: Vec<E2eEvent> = drain(&mut a)
        .into_iter()
        .map(|o| match o {
            E2eOutput::Event(e) => e,
            other => panic!("a receipt must cause no send: {other:?}"),
        })
        .collect();
    assert_eq!(delivered(&out), vec![id], "{out:?}");
}

#[test]
fn a_receipt_from_a_third_peer_for_a_text_sent_to_another_delivers_nothing() {
    use wisesip_core::MessageCipher;
    let now = Instant::now();
    let (mut a, id, receipt_from_b) = receipt_for_first_text();
    drain(&mut a);

    // C (1203) is a peer A trusts: its text arrived and A answered it.
    let mut c = FakeCipher::new(3);
    let a_identity = c
        .start_session(
            "1201@pbx.test",
            &FakeCipher::new(1).new_bundle("1201@pbx.test"),
        )
        .unwrap();
    let mut seal = |plain: &[u8]| c.encrypt("1201@pbx.test", &a_identity, plain).unwrap();
    const FROM_C: &str = "<sip:1203@pbx.test>";
    a.on_message(now, FROM_C, OLM_CONTENT_TYPE, &seal(&framed(1, 1, b"hi")));
    let out = drain(&mut a);
    assert!(
        out.iter()
            .any(|o| matches!(o, E2eOutput::Event(E2eEvent::TextReceived { .. }))),
        "C is a peer A trusts: {out:?}"
    );

    // C's receipt names the id A sent to B.
    let mut forged = vec![1, 2];
    forged.extend_from_slice(&id.0.to_be_bytes());
    a.on_message(now, FROM_C, OLM_CONTENT_TYPE, &seal(&forged));
    assert_eq!(
        delivered(&events_of(drain(&mut a))),
        vec![],
        "C delivers nothing"
    );

    // Control: B's own receipt still delivers it.
    a.on_message(now, FROM_B, OLM_CONTENT_TYPE, &receipt_from_b);
    assert_eq!(delivered(&events_of(drain(&mut a))), vec![id]);
}

fn events_of(outputs: Vec<E2eOutput>) -> Vec<E2eEvent> {
    outputs
        .into_iter()
        .filter_map(|o| match o {
            E2eOutput::Event(e) => Some(e),
            _ => None,
        })
        .collect()
}

/// A message from a cipher made with `seed`, as if sent to A (seed 1), sealed on a fresh session.
fn sealed_for_a(seed: u8, plain: &[u8]) -> Vec<u8> {
    use wisesip_core::MessageCipher;
    let mut sender = FakeCipher::new(seed);
    let a_identity = sender
        .start_session(
            "1201@pbx.test",
            &FakeCipher::new(1).new_bundle("1201@pbx.test"),
        )
        .unwrap();
    sender.encrypt("1201@pbx.test", &a_identity, plain).unwrap()
}

fn receipt_plain(id: E2eMessageId) -> Vec<u8> {
    let mut plain = vec![1, 2];
    plain.extend_from_slice(&id.0.to_be_bytes());
    plain
}

#[test]
fn a_receipt_for_an_unknown_id_or_from_another_identity_of_the_peer_delivers_nothing() {
    let now = Instant::now();
    let (mut a, id, receipt_from_b) = receipt_for_first_text();
    drain(&mut a);

    // An id A never used, from B itself.
    a.on_message(
        now,
        FROM_B,
        OLM_CONTENT_TYPE,
        &sealed_for_a(2, &receipt_plain(E2eMessageId(99))),
    );
    assert_eq!(delivered(&events_of(drain(&mut a))), vec![], "unknown id");

    // The right id, at B's address, from an identity A did not send it to.
    a.on_message(
        now,
        FROM_B,
        OLM_CONTENT_TYPE,
        &sealed_for_a(7, &receipt_plain(id)),
    );
    assert_eq!(
        delivered(&events_of(drain(&mut a))),
        vec![],
        "other identity"
    );

    // Control: the real receipt still delivers.
    a.on_message(now, FROM_B, OLM_CONTENT_TYPE, &receipt_from_b);
    assert_eq!(delivered(&events_of(drain(&mut a))), vec![id]);
}

#[test]
fn a_text_whose_ciphertext_failed_on_the_wire_is_not_delivered_by_a_late_receipt() {
    let now = Instant::now();
    let (mut a, mut b) = (engine(1), engine(2));
    let id = a.send_text(now, "1202", "one").unwrap();
    let request = sends(&drain(&mut a));
    b.on_message(now, FROM_A, request[0].1, &request[0].2);
    let bundle = sends(&drain(&mut b));
    a.on_message(now, FROM_B, bundle[0].1, &bundle[0].2);
    let ciphertext = sends(&drain(&mut a));
    assert_eq!(ciphertext.len(), 1);

    a.on_wire_outcome(ciphertext[0].0, Err((None, "timed out".into())));
    assert_eq!(drain(&mut a), vec![failed(id, "timed out")]);

    // B did get it after all, and answers.
    b.on_message(now, FROM_A, ciphertext[0].1, &ciphertext[0].2);
    let receipt = sends(&drain(&mut b));
    assert_eq!(receipt.len(), 1);
    a.on_message(now, FROM_B, receipt[0].1, &receipt[0].2);
    assert_eq!(
        delivered(&events_of(drain(&mut a))),
        vec![],
        "Failed is final"
    );
}

#[test]
fn the_outcome_of_a_receipt_on_the_wire_says_nothing_and_sends_nothing_more() {
    let now = Instant::now();
    let mut a = engine(1);
    let mut texts = Vec::new();
    for n in 1..=2 {
        let mut plain = vec![1, 1];
        plain.extend_from_slice(&(n as u64).to_be_bytes());
        plain.extend_from_slice(b"hi");
        a.on_message(now, FROM_B, OLM_CONTENT_TYPE, &sealed_for_a(2, &plain));
        texts.push(sends(&drain(&mut a)));
    }
    // One receipt for each text, and nothing else on the wire.
    assert_eq!(texts.iter().map(Vec::len).collect::<Vec<_>>(), [1, 1]);
    a.on_wire_outcome(texts[0][0].0, Ok(202));
    a.on_wire_outcome(
        texts[1][0].0,
        Err((Some(480), "Temporarily Unavailable".into())),
    );
    assert_eq!(drain(&mut a), vec![], "no event, no retry");
}

#[test]
fn a_text_that_waits_for_a_receipt_is_forgotten_after_a_thousand_and_more_newer_ones() {
    let now = Instant::now();
    let mut pair = Pair::new();
    pair.lose_b_olm = true;
    // The first text opens the session; the 1100 after it go out at once.
    let ids: Vec<E2eMessageId> = std::iter::once(pair.a.send_text(now, "1202", "first").unwrap())
        .chain({
            pair.pump(now);
            (0..1100).map(|n| pair.a.send_text(now, "1202", &format!("text {n}")).unwrap())
        })
        .collect::<Vec<_>>();
    pair.pump(now);
    let receipts: Vec<Vec<u8>> = pair
        .crossed
        .iter()
        .filter(|c| c.is_olm() && !c.from_a)
        .map(|c| c.body.clone())
        .collect();
    assert_eq!(receipts.len(), ids.len());
    assert_eq!(delivered(&pair.a_events), vec![], "no receipt got through");

    let now = now + Duration::from_secs(1);
    pair.a
        .on_message(now, FROM_B, OLM_CONTENT_TYPE, &receipts[0]);
    assert_eq!(
        delivered(&events_of(drain(&mut pair.a))),
        vec![],
        "the oldest text is forgotten"
    );
    let last = ids.len() - 1;
    pair.a
        .on_message(now, FROM_B, OLM_CONTENT_TYPE, &receipts[last]);
    assert_eq!(
        delivered(&events_of(drain(&mut pair.a))),
        vec![ids[last]],
        "the newest still delivers"
    );
}

/// The bodies of the ciphertexts among the outputs, in the order they go out.
fn ciphertexts(outputs: &[E2eOutput]) -> Vec<Vec<u8>> {
    sends(outputs)
        .into_iter()
        .filter(|(_, content_type, _)| *content_type == OLM_CONTENT_TYPE)
        .map(|(_, _, body)| body)
        .collect()
}

/// The body of the first key message among the outputs.
fn first_request(outputs: &[E2eOutput]) -> Vec<u8> {
    sends(outputs)
        .into_iter()
        .find(|(_, content_type, _)| *content_type == KEYS_CONTENT_TYPE)
        .map(|(_, _, body)| body)
        .expect("a key message goes out")
}

#[test]
fn texts_queued_for_a_bundle_go_out_in_order_once_it_comes_though_the_peers_first_message_came_first()
 {
    let now = Instant::now();
    let mut a = engine(1);
    let mut b = engine(2);

    // B writes first: it asks A for keys, A answers, and B sends its first (pre-key) message.
    b.send_text(now, "1201", "b1").unwrap();
    for (_, content_type, body) in sends(&drain(&mut b)) {
        a.on_message(now, FROM_B, content_type, &body);
    }
    for (_, content_type, body) in sends(&drain(&mut a)) {
        b.on_message(now, FROM_A, content_type, &body);
    }
    let first_from_b = ciphertexts(&drain(&mut b));
    assert_eq!(first_from_b.len(), 1, "B's first text is on the wire");

    // A writes t1 to B at the same time: the key request goes out, t1 waits for the bundle.
    let t1 = a.send_text(now, "1202", "t1").unwrap();
    let request = first_request(&drain(&mut a));

    // B's message arrives and pins B's identity; the later t2 queues behind t1, nothing goes out.
    a.on_message(now, FROM_B, OLM_CONTENT_TYPE, &first_from_b[0]);
    let t2 = a.send_text(now, "1202", "t2").unwrap();
    let out = drain(&mut a);
    assert_eq!(
        ciphertexts(&out).len(),
        1,
        "only the receipt for b1 goes out, no text before the bundle: {out:?}"
    );
    for (_, _, body) in sends(&out) {
        b.on_message(now, FROM_A, OLM_CONTENT_TYPE, &body);
    }
    drain(&mut b);

    // The bundle arrives and carries the pinned identity: t1 then t2 go out on the session.
    b.on_message(now, FROM_A, KEYS_CONTENT_TYPE, &request);
    for (_, content_type, body) in sends(&drain(&mut b)) {
        a.on_message(now, FROM_B, content_type, &body);
    }
    let out = drain(&mut a);
    assert!(
        !events_of(out.clone())
            .iter()
            .any(|e| matches!(e, E2eEvent::KeyChanged { .. })),
        "{out:?}"
    );
    for body in &ciphertexts(&out) {
        b.on_message(now, FROM_A, OLM_CONTENT_TYPE, body);
    }
    let received: Vec<(E2eMessageId, String)> = events_of(drain(&mut b))
        .into_iter()
        .filter_map(|e| match e {
            E2eEvent::TextReceived { message, text, .. } => Some((message, text)),
            _ => None,
        })
        .collect();
    assert_eq!(
        received,
        vec![(t1, "t1".to_owned()), (t2, "t2".to_owned())],
        "t1 before t2"
    );

    // Nothing is left to fail.
    a.tick(now + E2E_KEY_TIMEOUT * 2);
    let late = events_of(drain(&mut a));
    assert!(
        !late.iter().any(|e| matches!(e, E2eEvent::Failed { .. })),
        "{late:?}"
    );
}

#[test]
fn a_spoofed_first_message_that_pins_a_key_does_not_hide_the_genuine_bundle_or_get_the_queued_text()
{
    let now = Instant::now();
    let mut a = engine(1);
    let mut b = engine(2);
    let mut spoofer = engine(3);

    // A queues t1 for 1202; the real B answers the request, but its bundle is still on the way.
    a.send_text(now, "1202", "t1").unwrap();
    let request = first_request(&drain(&mut a));
    b.on_message(now, FROM_A, KEYS_CONTENT_TYPE, &request);
    let genuine = sends(&drain(&mut b));
    assert_eq!(genuine.len(), 1, "B's bundle");

    // Meanwhile a sender that claims to be 1202 gets A's bundle and sends a pre-key message.
    spoofer.send_text(now, "1201", "spoof").unwrap();
    for (_, content_type, body) in sends(&drain(&mut spoofer)) {
        a.on_message(now, FROM_B, content_type, &body);
    }
    for (_, content_type, body) in sends(&drain(&mut a)) {
        spoofer.on_message(now, FROM_A, content_type, &body);
    }
    for (_, content_type, body) in sends(&drain(&mut spoofer)) {
        a.on_message(now, FROM_B, content_type, &body);
    }
    let pinned = drain(&mut a);
    assert_eq!(
        ciphertexts(&pinned).len(),
        1,
        "only the receipt for the spoofed text goes out, not t1: {pinned:?}"
    );

    // The genuine bundle carries another identity: that is a key change, and t1 waits for the app.
    for (_, content_type, body) in &genuine {
        a.on_message(now, FROM_B, content_type, body);
    }
    let out = drain(&mut a);
    assert!(
        events_of(out.clone())
            .iter()
            .any(|e| matches!(e, E2eEvent::KeyChanged { .. })),
        "a key change is raised: {out:?}"
    );
    assert_eq!(ciphertexts(&out), Vec::<Vec<u8>>::new(), "{out:?}");
}

#[test]
fn a_first_text_between_accounts_that_spell_the_pbx_domain_differently_is_trusted_sent_and_delivered()
 {
    // One PBX; A's account names it `127.0.0.1`, B's names it `pbx.lan`, and the PBX keeps each
    // sender's own `From` host when it relays.
    let now = Instant::now();
    let mut a = E2eEngine::new(Box::new(FakeCipher::new(1)), "127.0.0.1");
    let mut b = E2eEngine::new(Box::new(FakeCipher::new(2)), "pbx.lan");
    let id = a.send_text(now, "1202", "hello").unwrap();
    let mut a_events = Vec::new();
    loop {
        let mut moved = false;
        while let Some(output) = a.poll_output() {
            moved = true;
            match output {
                E2eOutput::Event(event) => a_events.push(event),
                E2eOutput::Send {
                    wire,
                    content_type,
                    body,
                    ..
                } => {
                    a.on_wire_outcome(wire, Ok(202));
                    b.on_message(now, "<sip:1201@127.0.0.1>", content_type, &body);
                }
            }
        }
        while let Some(output) = b.poll_output() {
            moved = true;
            if let E2eOutput::Send {
                wire,
                content_type,
                body,
                ..
            } = output
            {
                b.on_wire_outcome(wire, Ok(202));
                a.on_message(now, "<sip:1202@pbx.lan>", content_type, &body);
            }
        }
        if !moved {
            break;
        }
    }
    let kinds: Vec<&str> = a_events
        .iter()
        .filter_map(|e| match e {
            E2eEvent::PeerTrusted { .. } => Some("trusted"),
            E2eEvent::Sent { message, .. } if *message == id => Some("sent"),
            E2eEvent::Delivered { message } if *message == id => Some("delivered"),
            E2eEvent::Failed { .. } => Some("failed"),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, ["trusted", "sent", "delivered"], "{a_events:?}");
}

#[test]
fn a_first_text_to_a_target_typed_with_another_host_goes_to_the_registrar_user_and_is_delivered() {
    let now = Instant::now();
    let mut pair = Pair::new();
    let id = pair.a.send_text(now, "1202@other.host", "hello").unwrap();
    pair.pump(now);

    assert_eq!(
        visible(&pair.a_events),
        vec![
            E2eEvent::Sent {
                message: id,
                status: 202
            },
            E2eEvent::Delivered { message: id },
        ]
    );
    assert_eq!(
        pair.a.safety_number("1202@other.host"),
        pair.a.safety_number("1202")
    );
    assert!(pair.a.safety_number("1202").is_some());
}

#[test]
fn a_transport_failure_after_the_receipt_raises_nothing_for_that_id() {
    let now = Instant::now();
    let (mut a, mut b) = (engine(1), engine(2));
    let id = a.send_text(now, "1202", "one").unwrap();
    let request = sends(&drain(&mut a));
    b.on_message(now, FROM_A, request[0].1, &request[0].2);
    let bundle = sends(&drain(&mut b));
    a.on_message(now, FROM_B, bundle[0].1, &bundle[0].2);
    let ciphertext = sends(&drain(&mut a));
    assert_eq!(ciphertext.len(), 1);

    // B got it and its receipt reaches A before A's own transaction ends (UDP: the PBX's answers
    // to A were lost, so A's MESSAGE times out later).
    b.on_message(now, FROM_A, ciphertext[0].1, &ciphertext[0].2);
    let receipt = sends(&drain(&mut b));
    assert_eq!(receipt.len(), 1);
    a.on_message(now, FROM_B, receipt[0].1, &receipt[0].2);
    assert_eq!(delivered(&events_of(drain(&mut a))), vec![id]);

    a.on_wire_outcome(ciphertext[0].0, Err((None, "timeout".into())));
    assert_eq!(
        drain(&mut a),
        vec![],
        "a delivered text is not failed afterwards"
    );
}

#[test]
fn on_a_udp_account_a_text_whose_request_would_pass_1300_bytes_is_refused_before_sending() {
    let now = Instant::now();
    // Short names: the floor goes out, a text of the reliable limit does not.
    let mut a = engine(1);
    a.set_reliable(false);
    a.set_own_user("1201");
    const {
        assert!(
            E2E_TEXT_MAX_UDP < E2E_TEXT_MAX,
            "UDP takes less than TCP and TLS"
        )
    };
    assert_eq!(
        a.send_text(now, "1202", &"a".repeat(E2E_TEXT_MAX)),
        Err(E2eError::TooLong)
    );
    assert_eq!(drain(&mut a), vec![]);
    assert!(
        a.send_text(now, "1202", &"a".repeat(E2E_TEXT_MAX_UDP))
            .is_ok()
    );
    assert_eq!(sends(&drain(&mut a)).len(), 1);
    // By bytes, not characters: 'я' is two bytes.
    assert_eq!(
        a.send_text(now, "1202", &"я".repeat(E2E_TEXT_MAX / 2)),
        Err(E2eError::TooLong)
    );
    // Long names (the 5.R review's longest: user 30, domain 64, peer 28): the same floor text
    // is refused, whatever its length is below the constant.
    let domain = format!("{}.com", "d".repeat(60));
    let mut b = E2eEngine::new(Box::new(FakeCipher::new(2)), &domain);
    b.set_reliable(false);
    b.set_own_user(&"u".repeat(30));
    assert_eq!(
        b.send_text(now, &"t".repeat(28), &"a".repeat(E2E_TEXT_MAX_UDP)),
        Err(E2eError::TooLong)
    );
    assert_eq!(drain(&mut b), vec![]);
    // With the realm counted as long as the domain, even a short text is over with these names;
    // shorter ones (user 18, peer 15, the same domain) take it.
    assert_eq!(
        b.send_text(now, &"t".repeat(28), "a short text"),
        Err(E2eError::TooLong)
    );
    let mut c = E2eEngine::new(Box::new(FakeCipher::new(3)), &domain);
    c.set_reliable(false);
    c.set_own_user(&"u".repeat(18));
    assert!(c.send_text(now, &"t".repeat(15), "a short text").is_ok());
}

#[test]
fn on_a_reliable_account_the_text_limit_stays_e2e_text_max() {
    let now = Instant::now();
    let mut a = engine(1);
    a.set_reliable(true);
    assert!(a.send_text(now, "1202", &"a".repeat(E2E_TEXT_MAX)).is_ok());
    assert_eq!(
        a.send_text(now, "1202", &"a".repeat(E2E_TEXT_MAX + 1)),
        Err(E2eError::TooLong)
    );
}

#[test]
fn the_pending_identity_cap_is_exported_as_eight_for_the_layers_that_copied_it() {
    // e2e_trust.rs `an_identity_dropped_beyond_eight_pending_loses_its_sessions` shows the engine
    // enforcing it; this is the number the ABI and the CLI read instead of their own copies.
    const { assert!(E2E_PENDING_MAX == 8) };
}
