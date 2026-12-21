//! Trust on first use, safety numbers and key change in the end-to-end engine (slice 2.4).

/// A safety number is 12 groups of 5 digits, one space between groups.
fn is_well_formed(number: &str) -> bool {
    let groups: Vec<&str> = number.split(' ').collect();
    groups.len() == 12
        && groups
            .iter()
            .all(|g| g.len() == 5 && g.bytes().all(|b| b.is_ascii_digit()))
}

/// A small deterministic generator (xorshift64), so the "random" key pairs are the same every run.
fn key_from(state: &mut u64) -> [u8; 32] {
    let mut key = [0u8; 32];
    for byte in &mut key {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *byte = (*state >> 24) as u8;
    }
    key
}

fn key_pairs() -> Vec<([u8; 32], [u8; 32])> {
    let mut pairs = vec![
        ([1; 32], [2; 32]),
        ([0; 32], [0xFF; 32]),
        (
            std::array::from_fn(|i| i as u8),
            std::array::from_fn(|i| 32 + i as u8),
        ),
    ];
    for seed in [7u64, 0xDEAD_BEEF, 0x1234_5678_9ABC_DEF1] {
        let mut state = seed;
        pairs.push((key_from(&mut state), key_from(&mut state)));
    }
    pairs
}

#[test]
fn a_safety_number_is_the_same_for_both_ends_well_formed_and_changes_with_any_bit_of_either_key() {
    for (a, b) in key_pairs() {
        let (ka, kb) = (IdentityKey(a), IdentityKey(b));
        let number = safety_number(&ka, &kb);
        assert!(is_well_formed(&number), "{number:?}");
        assert_eq!(number, safety_number(&kb, &ka));
        for bit in 0..256 {
            let (byte, mask) = (bit / 8, 1u8 << (bit % 8));
            let mut flipped = a;
            flipped[byte] ^= mask;
            assert_ne!(
                number,
                safety_number(&IdentityKey(flipped), &kb),
                "bit {bit} of a"
            );
            let mut flipped = b;
            flipped[byte] ^= mask;
            assert_ne!(
                number,
                safety_number(&ka, &IdentityKey(flipped)),
                "bit {bit} of b"
            );
        }
    }
}

#[test]
fn a_safety_number_matches_the_values_worked_out_independently() {
    // Computed with Python hashlib from the formula of the slice, not with this code.
    assert_eq!(
        safety_number(&IdentityKey([1; 32]), &IdentityKey([2; 32])),
        "00219 17023 89639 37384 25663 71354 02035 63854 51970 35677 52197 42531"
    );
    assert_eq!(
        safety_number(
            &IdentityKey(std::array::from_fn(|i| 32 + i as u8)),
            &IdentityKey(std::array::from_fn(|i| i as u8))
        ),
        "37702 70361 98071 55633 21088 80876 52962 94924 39825 38244 75436 07950"
    );
}

use std::time::Instant;

use wisesip_core::{
    E2eEngine, E2eError, E2eEvent, E2eMessageId, E2eOutput, IdentityKey, KEYS_CONTENT_TYPE,
    OLM_CONTENT_TYPE, safety_number,
};

#[path = "common/fake_cipher.rs"]
mod fake_cipher;

use fake_cipher::FakeCipher;

const DOMAIN: &str = "pbx.test";
/// What the PBX puts in `From` for 1201 and 1202.
const FROM_A: &str = "<sip:1201@pbx.test>";
const FROM_B: &str = "<sip:1202@pbx.test>";
const PEER_A: &str = "1201@pbx.test";
const PEER_B: &str = "1202@pbx.test";

fn id_of(seed: u8) -> IdentityKey {
    FakeCipher::identity_of(seed)
}

/// One engine, with everything it has said so far in order.
struct Side {
    engine: E2eEngine,
    log: Vec<E2eOutput>,
}

impl Side {
    fn new(seed: u8) -> Self {
        Self {
            engine: E2eEngine::new(Box::new(FakeCipher::new(seed)), DOMAIN),
            log: Vec::new(),
        }
    }

    /// The events (not the sends) it has raised, `StateChanged` left out.
    fn events(&self) -> Vec<E2eEvent> {
        self.log
            .iter()
            .filter_map(|o| match o {
                E2eOutput::Event(E2eEvent::StateChanged) => None,
                E2eOutput::Event(e) => Some(e.clone()),
                E2eOutput::Send { .. } => None,
            })
            .collect()
    }

    fn texts(&self) -> Vec<(E2eMessageId, String)> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                E2eEvent::TextReceived { message, text, .. } => Some((message, text)),
                _ => None,
            })
            .collect()
    }

    fn key_changes(&self) -> Vec<(String, IdentityKey, String)> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                E2eEvent::KeyChanged {
                    peer,
                    identity,
                    safety_number,
                } => Some((peer, identity, safety_number)),
                _ => None,
            })
            .collect()
    }

    fn trusted(&self) -> Vec<(String, IdentityKey, String)> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                E2eEvent::PeerTrusted {
                    peer,
                    identity,
                    safety_number,
                } => Some((peer, identity, safety_number)),
                _ => None,
            })
            .collect()
    }

    fn delivered(&self) -> Vec<E2eMessageId> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                E2eEvent::Delivered { message } => Some(message),
                _ => None,
            })
            .collect()
    }

    fn count_sends(&self, content_type: &str, needle: &[u8]) -> usize {
        self.log
            .iter()
            .filter(|o| {
                matches!(o, E2eOutput::Send { content_type: ct, body, .. }
                    if *ct == content_type && contains(body, needle))
            })
            .count()
    }

    fn olm_sends(&self) -> usize {
        self.count_sends(OLM_CONTENT_TYPE, b"")
    }

    fn requests(&self) -> usize {
        self.count_sends(KEYS_CONTENT_TYPE, b"\"op\":\"request\"")
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || haystack.windows(needle.len()).any(|w| w == needle)
}

/// Relays between two engines the way a PBX does until neither has more to say: every `Send` of
/// one is delivered to the other with `from`, and its sender hears a 202.
fn pump(a: &mut Side, from_a: &str, b: &mut Side, from_b: &str, now: Instant) {
    loop {
        let mut moved = false;
        while let Some(output) = a.engine.poll_output() {
            moved = true;
            if let E2eOutput::Send {
                wire,
                content_type,
                body,
                ..
            } = &output
            {
                a.engine.on_wire_outcome(*wire, Ok(202));
                b.engine.on_message(now, from_a, content_type, body);
            }
            a.log.push(output);
        }
        while let Some(output) = b.engine.poll_output() {
            moved = true;
            if let E2eOutput::Send {
                wire,
                content_type,
                body,
                ..
            } = &output
            {
                b.engine.on_wire_outcome(*wire, Ok(202));
                a.engine.on_message(now, from_b, content_type, body);
            }
            b.log.push(output);
        }
        if !moved {
            return;
        }
    }
}

/// A (1201, identity 1) and B (1202, identity 2) after A's first text went through.
fn exchanged(now: Instant) -> (Side, Side) {
    let (mut a, mut b) = (Side::new(1), Side::new(2));
    a.engine.send_text(now, "1202", "first").unwrap();
    pump(&mut a, FROM_A, &mut b, FROM_B, now);
    (a, b)
}

#[test]
fn after_a_first_exchange_each_end_trusts_the_other_and_both_show_the_same_safety_number() {
    let now = Instant::now();
    let (a, b) = exchanged(now);

    let a_trusted = a.trusted();
    let b_trusted = b.trusted();
    assert_eq!(a_trusted.len(), 1, "{:?}", a.events());
    assert_eq!(b_trusted.len(), 1, "{:?}", b.events());
    assert_eq!(
        (&a_trusted[0].0, a_trusted[0].1),
        (&PEER_B.to_owned(), id_of(2))
    );
    assert_eq!(
        (&b_trusted[0].0, b_trusted[0].1),
        (&PEER_A.to_owned(), id_of(1))
    );
    assert_eq!(a_trusted[0].2, b_trusted[0].2);
    // Worked out with Python hashlib from the formula of the slice (identities 1 and 2).
    assert_eq!(
        a_trusted[0].2,
        "00219 17023 89639 37384 25663 71354 02035 63854 51970 35677 52197 42531"
    );
    assert_eq!(a.engine.safety_number("1202"), Some(a_trusted[0].2.clone()));
    assert_eq!(
        b.engine.safety_number("<sip:1201@pbx.test>"),
        Some(b_trusted[0].2.clone())
    );
    assert_eq!(a.engine.safety_number("1299"), None);
}

/// The StateChanged is told before the event at `index` of the log.
fn state_changed_before(log: &[E2eOutput], index: usize) -> bool {
    index
        .checked_sub(1)
        .is_some_and(|at| log[at] == E2eOutput::Event(E2eEvent::StateChanged))
}

fn position(log: &[E2eOutput], wanted: impl Fn(&E2eOutput) -> bool) -> usize {
    log.iter().position(wanted).expect("output present")
}

/// A and B (identity 2) after a first exchange, and B re-created as identity `seed`.
fn recreated(now: Instant, seed: u8) -> (Side, Side) {
    let (a, _old_b) = exchanged(now);
    (a, Side::new(seed))
}

#[test]
fn a_new_identity_that_texts_first_raises_one_key_change_holds_its_text_and_blocks_sending_until_accepted()
 {
    let now = Instant::now();
    let (mut a, mut b) = recreated(now, 3);
    let id = b.engine.send_text(now, "1201", "it is me").unwrap();
    let olm_before = a.olm_sends();
    pump(&mut a, FROM_A, &mut b, FROM_B, now);

    let changes = a.key_changes();
    assert_eq!(changes.len(), 1, "{:?}", a.events());
    assert_eq!(changes[0].0, PEER_B);
    assert_eq!(changes[0].1, id_of(3));
    assert_eq!(changes[0].2, safety_number(&id_of(1), &id_of(3)));
    assert_eq!(a.texts().len(), 0, "the held text must not be raised");
    assert_eq!(a.olm_sends(), olm_before, "no receipt for a held text");
    assert!(b.delivered().is_empty());
    assert_eq!(
        a.engine.send_text(now, "1202", "hello"),
        Err(E2eError::KeyChangePending)
    );
    // The old identity stays the trusted one.
    assert_eq!(
        a.engine.safety_number("1202"),
        Some(safety_number(&id_of(1), &id_of(2)))
    );

    let mark = a.log.len();
    assert_eq!(a.engine.accept_identity("1202", &id_of(3)), Ok(()));
    pump(&mut a, FROM_A, &mut b, FROM_B, now);

    assert_eq!(a.texts(), vec![(id, "it is me".to_owned())]);
    // The trust change is told before the held text it releases.
    let text_at = mark
        + position(&a.log[mark..], |o| {
            matches!(o, E2eOutput::Event(E2eEvent::TextReceived { .. }))
        });
    assert!(
        state_changed_before(&a.log, text_at),
        "{:?}",
        &a.log[mark..]
    );
    assert_eq!(b.delivered(), vec![id], "B gets its receipt");
    assert_eq!(
        a.engine.safety_number("1202"),
        Some(safety_number(&id_of(1), &id_of(3)))
    );
    let sent = a.engine.send_text(now, "1202", "welcome back").unwrap();
    pump(&mut a, FROM_A, &mut b, FROM_B, now);
    assert!(b.texts().iter().any(|(_, text)| text == "welcome back"));
    assert!(a.delivered().contains(&sent));
}

#[test]
fn with_two_new_identities_pending_accepting_one_raises_only_its_texts_and_the_other_stays_pending()
{
    let now = Instant::now();
    let (mut a, mut x) = recreated(now, 3);
    let mut y = Side::new(4);
    let from_x = x.engine.send_text(now, "1201", "from x").unwrap();
    pump(&mut a, FROM_A, &mut x, FROM_B, now);
    let from_y = y.engine.send_text(now, "1201", "from y").unwrap();
    pump(&mut a, FROM_A, &mut y, FROM_B, now);

    let changed: Vec<IdentityKey> = a.key_changes().iter().map(|c| c.1).collect();
    assert_eq!(changed, vec![id_of(3), id_of(4)], "{:?}", a.events());
    assert!(a.texts().is_empty());

    assert_eq!(a.engine.accept_identity("1202", &id_of(3)), Ok(()));
    pump(&mut a, FROM_A, &mut x, FROM_B, now);
    assert_eq!(a.texts(), vec![(from_x, "from x".to_owned())]);
    assert_eq!(x.delivered(), vec![from_x]);
    assert!(y.delivered().is_empty());
    // Y still awaits its decision, and so does sending.
    assert_eq!(
        a.engine.send_text(now, "1202", "hi"),
        Err(E2eError::KeyChangePending)
    );
    assert_eq!(
        a.engine.accept_identity("1202", &id_of(3)),
        Err(E2eError::NoSuchIdentity)
    );
    assert_eq!(a.engine.accept_identity("1202", &id_of(4)), Ok(()));
    pump(&mut a, FROM_A, &mut y, FROM_B, now);
    assert_eq!(
        a.texts().len(),
        2,
        "Y's text is raised only once Y is accepted"
    );
    assert!(a.texts().contains(&(from_y, "from y".to_owned())));
}

#[test]
fn rejecting_a_pending_identity_drops_its_texts_and_sending_goes_to_the_old_identity_again() {
    let now = Instant::now();
    let (mut a, mut b) = recreated(now, 3);
    b.engine.send_text(now, "1201", "let me in").unwrap();
    pump(&mut a, FROM_A, &mut b, FROM_B, now);
    assert_eq!(a.key_changes().len(), 1);
    assert_eq!(
        a.engine.send_text(now, "1202", "blocked"),
        Err(E2eError::KeyChangePending)
    );

    assert_eq!(a.engine.reject_identity("1202", &id_of(3)), Ok(()));
    assert!(
        a.texts().is_empty(),
        "the held text is gone: {:?}",
        a.events()
    );
    // The identity is no longer pending, so there is nothing to accept.
    assert_eq!(
        a.engine.accept_identity("1202", &id_of(3)),
        Err(E2eError::NoSuchIdentity)
    );
    assert_eq!(
        a.engine.reject_identity("1202", &id_of(3)),
        Err(E2eError::NoSuchIdentity)
    );
    // The old identity is still the trusted one, and a text goes out on its session.
    assert_eq!(
        a.engine.safety_number("1202"),
        Some(safety_number(&id_of(1), &id_of(2)))
    );
    let mark = a.log.len();
    a.engine.send_text(now, "1202", "old friend").unwrap();
    let sends: Vec<Vec<u8>> = std::iter::from_fn(|| a.engine.poll_output())
        .filter_map(|o| match o {
            E2eOutput::Send {
                content_type: OLM_CONTENT_TYPE,
                body,
                ..
            } => Some(body),
            _ => None,
        })
        .collect();
    assert_eq!(sends.len(), 1, "{:?}", &a.log[mark..]);
    // The fake ciphertext names the identity it is for after its type byte and the sender's key.
    assert_eq!(sends[0][33..65], id_of(2).0);

    // The rejected texts are gone for good: if the identity comes back and is accepted, only what
    // it sends after that is raised.
    let again = b.engine.send_text(now, "1201", "second try").unwrap();
    pump(&mut a, FROM_A, &mut b, FROM_B, now);
    assert_eq!(a.key_changes().len(), 2);
    assert_eq!(a.engine.accept_identity("1202", &id_of(3)), Ok(()));
    pump(&mut a, FROM_A, &mut b, FROM_B, now);
    assert_eq!(a.texts(), vec![(again, "second try".to_owned())]);
}

#[test]
fn a_text_sent_to_a_peer_that_lost_its_state_is_sent_not_delivered_and_the_peers_bundle_raises_a_key_change()
 {
    let now = Instant::now();
    let (mut a, mut b) = recreated(now, 3);
    let id = a.engine.send_text(now, "1202", "are you there").unwrap();
    pump(&mut a, FROM_A, &mut b, FROM_B, now);

    assert!(a.events().contains(&E2eEvent::Sent {
        message: id,
        status: 202
    }));
    assert!(!a.delivered().contains(&id));
    assert_eq!(
        b.events(),
        vec![
            E2eEvent::Undecryptable {
                from: PEER_A.to_owned()
            },
            b.trusted().first().map_or_else(
                || panic!("B trusts A's bundle: {:?}", b.events()),
                |(peer, identity, number)| E2eEvent::PeerTrusted {
                    peer: peer.clone(),
                    identity: *identity,
                    safety_number: number.clone()
                }
            )
        ]
    );
    assert!(b.requests() >= 1, "B asks for a bundle");
    let changes = a.key_changes();
    assert_eq!(changes.len(), 1, "{:?}", a.events());
    assert_eq!(changes[0].1, id_of(3));
    assert_eq!(
        a.engine.send_text(now, "1202", "again"),
        Err(E2eError::KeyChangePending)
    );

    // Accepting the identity of a bundle starts the session: B's text now gets through.
    assert_eq!(a.engine.accept_identity("1202", &id_of(3)), Ok(()));
    let back = a.engine.send_text(now, "1202", "welcome").unwrap();
    pump(&mut a, FROM_A, &mut b, FROM_B, now);
    assert_eq!(b.texts(), vec![(back, "welcome".to_owned())]);
    assert!(a.delivered().contains(&back));
}

#[test]
fn texts_held_for_an_undecided_identity_are_capped_at_thirty_two_and_the_oldest_are_dropped() {
    let now = Instant::now();
    let (mut a, mut b) = recreated(now, 3);
    let mut ids = vec![b.engine.send_text(now, "1201", "t0").unwrap()];
    pump(&mut a, FROM_A, &mut b, FROM_B, now);
    for n in 1..40 {
        ids.push(b.engine.send_text(now, "1201", &format!("t{n}")).unwrap());
        pump(&mut a, FROM_A, &mut b, FROM_B, now);
    }
    assert!(a.texts().is_empty());
    assert_eq!(a.engine.accept_identity("1202", &id_of(3)), Ok(()));
    pump(&mut a, FROM_A, &mut b, FROM_B, now);
    let raised: Vec<E2eMessageId> = a.texts().iter().map(|(id, _)| *id).collect();
    assert_eq!(raised, ids[8..]);
}

#[test]
fn accepting_or_rejecting_an_identity_that_is_not_pending_is_no_such_identity() {
    let now = Instant::now();
    let (mut a, _b) = exchanged(now);
    // The trusted identity, an unknown one, and a peer never heard of.
    for (peer, identity) in [("1202", id_of(2)), ("1202", id_of(9)), ("1299", id_of(2))] {
        assert_eq!(
            a.engine.accept_identity(peer, &identity),
            Err(E2eError::NoSuchIdentity)
        );
        assert_eq!(
            a.engine.reject_identity(peer, &identity),
            Err(E2eError::NoSuchIdentity)
        );
    }
    assert_eq!(
        a.engine.accept_identity("", &id_of(2)),
        Err(E2eError::InvalidPeer)
    );
}

/// Every PeerTrusted and KeyChanged in the log comes right after a StateChanged: the app saves the
/// pin before it shows it.
fn announcements_follow_state_changed(side: &Side) -> usize {
    let mut seen = 0;
    for (at, output) in side.log.iter().enumerate() {
        if matches!(
            output,
            E2eOutput::Event(E2eEvent::PeerTrusted { .. } | E2eEvent::KeyChanged { .. })
        ) {
            seen += 1;
            assert!(
                at > 0 && side.log[at - 1] == E2eOutput::Event(E2eEvent::StateChanged),
                "no StateChanged before {output:?}: {:?}",
                side.log
            );
        }
    }
    seen
}

#[test]
fn a_trust_change_is_saved_before_it_is_shown_for_a_first_identity_and_for_a_key_change() {
    let now = Instant::now();
    // PeerTrusted from a pre-key message (B) and from a bundle (A).
    let (a, b) = exchanged(now);
    assert_eq!(announcements_follow_state_changed(&a), 1);
    assert_eq!(announcements_follow_state_changed(&b), 1);

    // KeyChanged from a message, and from a bundle (A sends first to the re-created B).
    let (mut a1, mut b1) = recreated(now, 3);
    b1.engine.send_text(now, "1201", "me").unwrap();
    pump(&mut a1, FROM_A, &mut b1, FROM_B, now);
    assert_eq!(announcements_follow_state_changed(&a1), 2);
    let (mut a2, mut b2) = recreated(now, 3);
    a2.engine.send_text(now, "1202", "you?").unwrap();
    pump(&mut a2, FROM_A, &mut b2, FROM_B, now);
    assert_eq!(announcements_follow_state_changed(&a2), 2);
}

/// The first ciphertext `side` sent.
fn first_ciphertext(side: &Side) -> Vec<u8> {
    side.log
        .iter()
        .find_map(|o| match o {
            E2eOutput::Send {
                content_type: OLM_CONTENT_TYPE,
                body,
                ..
            } => Some(body.clone()),
            _ => None,
        })
        .expect("a ciphertext was sent")
}

/// The same ciphertext marked as a normal message (type 1): it decrypts only on a session the
/// receiver still holds, where a pre-key message (type 0) would make one.
fn as_normal_message(mut body: Vec<u8>) -> Vec<u8> {
    body[0] = 1;
    body
}

fn undecryptable_count(side: &Side) -> usize {
    side.events()
        .iter()
        .filter(|e| matches!(e, E2eEvent::Undecryptable { .. }))
        .count()
}

#[test]
fn rejecting_an_identity_forgets_its_sessions() {
    let now = Instant::now();
    let (mut a, mut b) = recreated(now, 3);
    b.engine.send_text(now, "1201", "let me in").unwrap();
    pump(&mut a, FROM_A, &mut b, FROM_B, now);
    let body = as_normal_message(first_ciphertext(&b));
    // Control: while the identity is pending its session is held, so this decrypts (and is held).
    a.engine.on_message(now, FROM_B, OLM_CONTENT_TYPE, &body);
    pump(&mut a, FROM_A, &mut b, FROM_B, now);
    assert_eq!(undecryptable_count(&a), 0);

    assert_eq!(a.engine.reject_identity("1202", &id_of(3)), Ok(()));
    a.engine.on_message(now, FROM_B, OLM_CONTENT_TYPE, &body);
    pump(&mut a, FROM_A, &mut b, FROM_B, now);
    assert_eq!(undecryptable_count(&a), 1, "{:?}", a.events());
    assert_eq!(
        a.key_changes().len(),
        1,
        "no new key change from a forgotten session"
    );
}

#[test]
fn an_identity_dropped_beyond_eight_pending_loses_its_sessions() {
    let now = Instant::now();
    let (mut a, _old) = exchanged(now);
    let mut first_body = Vec::new();
    for seed in 10..19u8 {
        let mut b = Side::new(seed);
        b.engine.send_text(now, "1201", "hi").unwrap();
        pump(&mut a, FROM_A, &mut b, FROM_B, now);
        if seed == 10 {
            first_body = as_normal_message(first_ciphertext(&b));
        }
    }
    assert_eq!(a.key_changes().len(), 9);
    // Nine identities came, eight may wait: the first was dropped, and its session with it.
    assert_eq!(
        a.engine.accept_identity("1202", &id_of(10)),
        Err(E2eError::NoSuchIdentity)
    );
    let mut probe = Side::new(99);
    a.engine
        .on_message(now, FROM_B, OLM_CONTENT_TYPE, &first_body);
    pump(&mut a, FROM_A, &mut probe, FROM_B, now);
    assert_eq!(undecryptable_count(&a), 1, "{:?}", a.events());
}

#[test]
fn texts_waiting_for_an_identity_whose_session_cannot_start_fail_instead_of_waiting_for_ever() {
    let now = Instant::now();
    // A trusts 1202 but holds no session with it (the fake cipher keeps none in its export), so
    // a text to it waits for the bundle the new 1202 answers with.
    let (a_before, _old_b) = exchanged(now);
    let blob = a_before.engine.export(&[7; 32]);
    let mut a = Side {
        engine: E2eEngine::import(Box::new(FakeCipher::new(1)), &blob, DOMAIN).unwrap(),
        log: Vec::new(),
    };
    let mut b = Side {
        engine: E2eEngine::new(Box::new(FakeCipher::new_unstartable(3)), DOMAIN),
        log: Vec::new(),
    };
    let id = a.engine.send_text(now, "1202", "you?").unwrap();
    pump(&mut a, FROM_A, &mut b, FROM_B, now);
    assert_eq!(a.key_changes().len(), 1, "{:?}", a.events());

    assert_eq!(
        a.engine.accept_identity("1202", &id_of(3)),
        Err(E2eError::NoSuchIdentity)
    );
    let mut failed = Vec::new();
    while let Some(output) = a.engine.poll_output() {
        if let E2eOutput::Event(E2eEvent::Failed { message, .. }) = output {
            failed.push(message);
        }
    }
    assert_eq!(failed, vec![id]);
}

#[test]
fn a_new_identity_that_arrives_from_another_host_is_a_key_change_for_the_trusted_peer() {
    let now = Instant::now();
    let (mut a, mut b) = recreated(now, 3);
    b.engine.send_text(now, "1201", "spoof").unwrap();
    pump(&mut a, FROM_A, &mut b, "<sip:1202@evil.test>", now);

    let changes = a.key_changes();
    assert_eq!(changes.len(), 1, "{:?}", a.events());
    assert_eq!((changes[0].0.as_str(), changes[0].1), (PEER_B, id_of(3)));
    // PeerTrusted came only from the first exchange (one entry, the real 1202).
    assert_eq!(a.trusted().len(), 1, "{:?}", a.events());
    assert_eq!(a.trusted()[0].0, PEER_B);
    assert_eq!(a.texts().len(), 0, "the spoofed text must not be raised");
}

#[test]
fn a_key_change_that_arrived_from_another_host_is_accepted_and_rejected_by_the_bare_user() {
    let now = Instant::now();
    for accept in [true, false] {
        let (mut a, mut b) = recreated(now, 3);
        b.engine.send_text(now, "1201", "it is me").unwrap();
        pump(&mut a, FROM_A, &mut b, "<sip:1202@evil.test>", now);
        assert_eq!(a.key_changes().len(), 1, "{:?}", a.events());
        let decided = if accept {
            a.engine.accept_identity("1202", &id_of(3))
        } else {
            a.engine.reject_identity("1202", &id_of(3))
        };
        assert_eq!(decided, Ok(()), "accept={accept}");
    }
}

#[test]
fn a_key_change_is_accepted_and_rejected_by_a_target_typed_with_another_host() {
    let now = Instant::now();
    for accept in [true, false] {
        let (mut a, mut b) = recreated(now, 3);
        b.engine.send_text(now, "1201", "it is me").unwrap();
        pump(&mut a, FROM_A, &mut b, FROM_B, now);
        assert_eq!(a.key_changes().len(), 1, "{:?}", a.events());
        let decided = if accept {
            a.engine.accept_identity("1202@other.host", &id_of(3))
        } else {
            a.engine.reject_identity("sip:1202@other.host", &id_of(3))
        };
        assert_eq!(decided, Ok(()), "accept={accept}");
    }
}
