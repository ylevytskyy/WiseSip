//! The encoding of the end-to-end engine's own state, over the fake cipher (slice 2.5).
//!
//! The fake cipher's export is its `extra` unchanged, so a blob here is the engine's encoding.

use std::time::{Duration, Instant};

use wisesip_core::envelope::base64_encode;
use wisesip_core::{
    CipherError, E2eEngine, E2eEvent, E2eOutput, IdentityKey, KEYS_CONTENT_TYPE, MessageCipher,
    OLM_CONTENT_TYPE, safety_number,
};

#[path = "common/fake_cipher.rs"]
mod fake_cipher;

use fake_cipher::FakeCipher;

const DOMAIN: &str = "pbx.test";
const KEY: [u8; 32] = [7; 32];

fn from(user: u32) -> String {
    format!("<sip:{user}@{DOMAIN}>")
}

fn request(nonce: u8) -> Vec<u8> {
    format!(
        "{{\"v\":1,\"op\":\"request\",\"nonce\":\"{}\"}}",
        base64_encode(&[nonce; 16])
    )
    .into_bytes()
}

fn bundle_reply(nonce: &[u8], seed: u8) -> Vec<u8> {
    format!(
        "{{\"v\":1,\"op\":\"bundle\",\"nonce\":\"{}\",\"bundle\":\"{}\"}}",
        std::str::from_utf8(nonce).unwrap(),
        base64_encode(&FakeCipher::new(seed).new_bundle("1201@pbx.test").0)
    )
    .into_bytes()
}

/// Everything the engine has queued, taken out: its sends (content type, body) and events.
fn drain(engine: &mut E2eEngine) -> (Vec<(&'static str, Vec<u8>)>, Vec<E2eEvent>) {
    let (mut sends, mut events) = (Vec::new(), Vec::new());
    while let Some(output) = engine.poll_output() {
        match output {
            E2eOutput::Send {
                content_type, body, ..
            } => sends.push((content_type, body)),
            E2eOutput::Event(event) => events.push(event),
        }
    }
    (sends, events)
}

/// The 24 base64 characters of the nonce of a key request the engine sent.
fn nonce_of(request_body: &[u8]) -> Vec<u8> {
    let prefix = b"{\"v\":1,\"op\":\"request\",\"nonce\":\"".len();
    request_body[prefix..prefix + 24].to_vec()
}

fn is_bundle(sends: &[(&str, Vec<u8>)]) -> bool {
    sends
        .iter()
        .any(|(t, body)| *t == KEYS_CONTENT_TYPE && body.starts_with(b"{\"v\":1,\"op\":\"bundle\""))
}

fn fresh(now: Instant) -> E2eEngine {
    let mut engine = E2eEngine::new(Box::new(FakeCipher::new(1)), DOMAIN);
    engine.tick(now);
    engine
}

fn restore(blob: &[u8]) -> Result<E2eEngine, CipherError> {
    E2eEngine::import(Box::new(FakeCipher::new(1)), blob, DOMAIN)
}

/// An engine with a trusted peer (1202), a pending identity of it that came in a bundle, a key
/// request answered, and a peer (1203) it asked for a bundle after a message that did not decrypt.
fn busy(now: Instant) -> (E2eEngine, IdentityKey, IdentityKey) {
    let mut engine = fresh(now);
    // 1202 asks for our bundle: answered (a rate-limit entry), not yet trusted, so no request back.
    engine.on_message(now, &from(1202), KEYS_CONTENT_TYPE, &request(1));
    drain(&mut engine);
    // We text 1202, it answers our request with the bundle of identity 2: trusted.
    engine.send_text(now, "1202", "hello").unwrap();
    let (sends, _) = drain(&mut engine);
    let nonce = nonce_of(&sends[0].1);
    engine.on_message(
        now,
        &from(1202),
        KEYS_CONTENT_TYPE,
        &bundle_reply(&nonce, 2),
    );
    drain(&mut engine);
    // 1202 asks again; we answer and ask it in turn; it answers with a bundle of identity 22.
    engine.on_message(now, &from(1202), KEYS_CONTENT_TYPE, &request(2));
    let (sends, _) = drain(&mut engine);
    let ours = sends
        .iter()
        .find(|(_, body)| body.starts_with(b"{\"v\":1,\"op\":\"request\""))
        .expect("a request back");
    engine.on_message(
        now,
        &from(1202),
        KEYS_CONTENT_TYPE,
        &bundle_reply(&nonce_of(&ours.1), 22),
    );
    let (_, events) = drain(&mut engine);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, E2eEvent::KeyChanged { .. })),
        "{events:?}"
    );
    // A message from 1203 that does not decrypt: we ask it for a bundle.
    engine.on_message(now, &from(1203), OLM_CONTENT_TYPE, b"garbage");
    let (sends, _) = drain(&mut engine);
    assert!(sends.iter().any(|(t, _)| *t == KEYS_CONTENT_TYPE));
    (
        engine,
        FakeCipher::identity_of(2),
        FakeCipher::identity_of(22),
    )
}

#[test]
fn an_imported_engine_exports_the_same_state_it_was_given_even_before_it_has_seen_a_clock() {
    let now = Instant::now();
    let (engine, trusted, pending) = busy(now);
    let blob = engine.export(&KEY);
    assert_eq!(blob, engine.export(&KEY), "an export is repeatable");
    assert!(blob.len() > 100, "{} bytes", blob.len());

    let mut again = restore(&blob).expect("the engine's own export imports");
    assert_eq!(again.export(&KEY), blob);
    assert!(again.safety_number("1202").is_some());
    // The first call that carries a clock anchors the limits; they come out as the same ages.
    again.tick(now + Duration::from_secs(500));
    assert_eq!(again.export(&KEY), blob);
    // The pending identity is still pending after the import, and accepting it works.
    assert_ne!(trusted, pending);
    assert!(again.accept_identity("1202", &pending).is_ok());
    assert!(again.safety_number("1202").is_some());
}

#[test]
fn every_changed_byte_of_the_state_is_a_bad_state_or_a_different_valid_state_and_never_a_panic() {
    let now = Instant::now();
    let (engine, ..) = busy(now);
    let blob = engine.export(&KEY);
    for at in 0..blob.len() {
        for flip in [0x01u8, 0x80, 0xFF] {
            let mut bad = blob.clone();
            bad[at] ^= flip;
            match restore(&bad) {
                Ok(_) | Err(CipherError::BadState) => {}
                Err(other) => panic!("byte {at}: {other:?}"),
            }
        }
    }
    // The count of trusted peers (bytes 9..13) says more peers than there are bytes.
    let mut huge = blob.clone();
    huge[9..13].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(restore(&huge).err(), Some(CipherError::BadState));
    for len in 0..blob.len() {
        assert_eq!(
            restore(&blob[..len]).err(),
            Some(CipherError::BadState),
            "cut to {len}"
        );
    }
    let mut longer = blob.clone();
    longer.push(0);
    assert_eq!(restore(&longer).err(), Some(CipherError::BadState));
    let mut other_version = blob;
    other_version[0] = 2;
    assert_eq!(restore(&other_version).err(), Some(CipherError::BadState));
}

#[test]
fn an_import_does_not_reset_the_limit_on_key_requests_answered_for_one_peer() {
    let now = Instant::now();
    let mut engine = fresh(now);
    for n in 0..10 {
        engine.on_message(now, &from(1202), KEYS_CONTENT_TYPE, &request(n));
        assert!(is_bundle(&drain(&mut engine).0), "request {n}");
    }
    engine.on_message(now, &from(1202), KEYS_CONTENT_TYPE, &request(10));
    assert!(
        drain(&mut engine).0.is_empty(),
        "the eleventh is over the limit"
    );

    let mut again = restore(&engine.export(&KEY)).unwrap();
    again.on_message(now, &from(1202), KEYS_CONTENT_TYPE, &request(11));
    assert!(
        drain(&mut again).0.is_empty(),
        "still over the limit after an import"
    );
    again.on_message(
        now + Duration::from_secs(61),
        &from(1202),
        KEYS_CONTENT_TYPE,
        &request(12),
    );
    assert!(is_bundle(&drain(&mut again).0), "a minute later it answers");
}

#[test]
fn an_import_does_not_reset_the_limit_on_key_requests_answered_in_all() {
    let now = Instant::now();
    let mut engine = fresh(now);
    for peer in 1300..1360 {
        engine.on_message(now, &from(peer), KEYS_CONTENT_TYPE, &request(1));
        assert!(is_bundle(&drain(&mut engine).0), "peer {peer}");
    }
    let mut again = restore(&engine.export(&KEY)).unwrap();
    again.on_message(now, &from(1400), KEYS_CONTENT_TYPE, &request(1));
    assert!(
        drain(&mut again).0.is_empty(),
        "the sixty-first is over the limit"
    );
}

#[test]
fn an_import_does_not_reset_the_once_a_minute_request_after_a_message_that_does_not_decrypt() {
    let now = Instant::now();
    let mut engine = fresh(now);
    engine.on_message(now, &from(1203), OLM_CONTENT_TYPE, b"garbage");
    assert_eq!(drain(&mut engine).0.len(), 1, "the first asks for a bundle");

    let mut again = restore(&engine.export(&KEY)).unwrap();
    again.on_message(
        now + Duration::from_secs(5),
        &from(1203),
        OLM_CONTENT_TYPE,
        b"garbage",
    );
    let (sends, events) = drain(&mut again);
    assert!(sends.is_empty(), "no second request within the minute");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, E2eEvent::Undecryptable { .. }))
    );
}

/// Hands the app's side of the contract: it saves the state at every `StateChanged` (before it
/// acts on the outputs that follow) and returns the last save.
fn drain_saving(engine: &mut E2eEngine, saved: &mut Vec<u8>) -> Vec<E2eOutput> {
    let mut outputs = Vec::new();
    while let Some(output) = engine.poll_output() {
        if matches!(output, E2eOutput::Event(E2eEvent::StateChanged)) {
            *saved = engine.export(&KEY);
        }
        outputs.push(output);
    }
    outputs
}

#[test]
fn a_message_that_does_not_decrypt_changes_the_state_before_the_key_request_goes_out() {
    let now = Instant::now();
    let mut engine = fresh(now);
    engine.on_message(now, &from(1203), OLM_CONTENT_TYPE, b"garbage");
    let outputs: Vec<E2eOutput> = std::iter::from_fn(|| engine.poll_output()).collect();
    let send = outputs
        .iter()
        .position(|o| matches!(o, E2eOutput::Send { .. }))
        .expect("a key request");
    assert!(
        outputs[..send]
            .iter()
            .any(|o| matches!(o, E2eOutput::Event(E2eEvent::StateChanged))),
        "no StateChanged before the request: {outputs:?}"
    );
}

#[test]
fn ids_of_texts_that_wait_or_fail_for_a_full_queue_are_never_issued_again_after_the_last_save() {
    let now = Instant::now();
    let mut engine = fresh(now);
    let mut saved = engine.export(&KEY);
    let mut issued = Vec::new();
    // 32 wait for a bundle, the 33rd and 34th fail with "queue full".
    for n in 0..34 {
        issued.push(engine.send_text(now, "1202", &format!("text {n}")).unwrap());
        drain_saving(&mut engine, &mut saved);
    }
    let mut again = restore(&saved).unwrap();
    let next = again.send_text(now, "1202", "after the restart").unwrap();
    assert!(
        issued.iter().all(|id| *id < next),
        "{next:?} was issued before: {issued:?}"
    );
}

#[test]
fn a_clock_that_goes_back_still_gives_an_export_that_imports() {
    let now = Instant::now();
    let mut engine = fresh(now);
    engine.on_message(
        now + Duration::from_secs(10),
        &from(1202),
        KEYS_CONTENT_TYPE,
        &request(1),
    );
    engine.on_message(now, &from(1202), KEYS_CONTENT_TYPE, &request(2));
    engine.on_message(now, &from(1203), OLM_CONTENT_TYPE, b"garbage");
    engine.on_message(
        now + Duration::from_secs(10),
        &from(1204),
        OLM_CONTENT_TYPE,
        b"garbage",
    );
    engine.on_message(now, &from(1205), OLM_CONTENT_TYPE, b"garbage");
    let blob = engine.export(&KEY);
    assert!(restore(&blob).is_ok(), "the engine refuses its own export");
}

#[test]
fn the_next_id_is_part_of_the_state_and_an_import_never_starts_again_at_one() {
    let now = Instant::now();
    let mut engine = fresh(now);
    for n in 0..5 {
        engine.send_text(now, "1202", &format!("text {n}")).unwrap();
    }
    let mut again = restore(&engine.export(&KEY)).unwrap();
    let next = again.send_text(now, "1202", "six").unwrap();
    assert_eq!(next.0, 6);
}

/// A state written by hand, version 1, valid unless a test spoils one part.
struct Raw {
    next_message: u64,
    trusted: Vec<(String, u8)>,
    /// A peer and the seeds of its pending identities.
    changes: Vec<(String, Vec<u8>)>,
    answered: Vec<u32>,
}

impl Raw {
    fn valid() -> Self {
        Self {
            next_message: 5,
            trusted: vec![("1202@pbx.test".into(), 2)],
            changes: vec![("1202@pbx.test".into(), vec![22])],
            answered: vec![30_000, 100],
        }
    }

    fn bytes(&self) -> Vec<u8> {
        fn put_str(out: &mut Vec<u8>, s: &str) {
            out.extend_from_slice(&(s.len() as u32).to_be_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        let mut out = vec![1];
        out.extend_from_slice(&self.next_message.to_be_bytes());
        out.extend_from_slice(&(self.trusted.len() as u32).to_be_bytes());
        for (peer, seed) in &self.trusted {
            put_str(&mut out, peer);
            out.extend_from_slice(&[*seed; 32]);
        }
        out.extend_from_slice(&(self.changes.len() as u32).to_be_bytes());
        for (peer, seeds) in &self.changes {
            put_str(&mut out, peer);
            out.extend_from_slice(&(seeds.len() as u32).to_be_bytes());
            for seed in seeds {
                out.extend_from_slice(&[*seed; 32]);
                out.push(0);
            }
        }
        out.extend_from_slice(&(self.answered.len() as u32).to_be_bytes());
        for age in &self.answered {
            out.extend_from_slice(&age.to_be_bytes());
        }
        // No per-peer answers, no asks, no asked peers.
        out.extend_from_slice(&[0; 4 + 4 + 4]);
        out
    }
}

#[test]
fn a_hand_written_state_imports_and_each_way_of_spoiling_it_is_a_bad_state() {
    assert!(
        restore(&Raw::valid().bytes()).is_ok(),
        "the valid state imports"
    );
    let spoilt: Vec<(&str, Raw)> = vec![
        (
            "a peer trusted twice",
            Raw {
                trusted: vec![("1202@pbx.test".into(), 2), ("1202@pbx.test".into(), 3)],
                ..Raw::valid()
            },
        ),
        (
            "a bare user as a peer",
            Raw {
                trusted: vec![("1202".into(), 2)],
                ..Raw::valid()
            },
        ),
        (
            "an upper-case host",
            Raw {
                trusted: vec![("1202@PBX.test".into(), 2)],
                ..Raw::valid()
            },
        ),
        (
            "next id 0",
            Raw {
                next_message: 0,
                ..Raw::valid()
            },
        ),
        (
            "next id u64::MAX",
            Raw {
                next_message: u64::MAX,
                ..Raw::valid()
            },
        ),
        (
            "an age as old as the window",
            Raw {
                answered: vec![60_000],
                ..Raw::valid()
            },
        ),
        (
            "ages youngest first",
            Raw {
                answered: vec![100, 30_000],
                ..Raw::valid()
            },
        ),
        (
            "more answers than the limit",
            Raw {
                answered: vec![5; 61],
                ..Raw::valid()
            },
        ),
        (
            "an identity pending twice",
            Raw {
                changes: vec![("1202@pbx.test".into(), vec![22, 22])],
                ..Raw::valid()
            },
        ),
        (
            "a peer with no pending identity",
            Raw {
                changes: vec![("1202@pbx.test".into(), vec![])],
                ..Raw::valid()
            },
        ),
        (
            "nine pending identities",
            Raw {
                changes: vec![("1202@pbx.test".into(), (10..19).collect())],
                ..Raw::valid()
            },
        ),
        (
            "a peer with pending identities twice",
            Raw {
                changes: vec![
                    ("1202@pbx.test".into(), vec![22]),
                    ("1202@pbx.test".into(), vec![23]),
                ],
                ..Raw::valid()
            },
        ),
    ];
    for (what, raw) in spoilt {
        assert_eq!(
            restore(&raw.bytes()).err(),
            Some(CipherError::BadState),
            "{what}"
        );
    }
}

#[test]
fn an_import_raises_key_changed_again_for_every_identity_that_awaits_a_decision_in_order() {
    let now = Instant::now();
    let (mut engine, _trusted, first) = busy(now);
    // A second new identity of 1202 comes a minute later, through our request back to it.
    let later = now + Duration::from_secs(61);
    engine.on_message(later, &from(1202), KEYS_CONTENT_TYPE, &request(3));
    let (sends, _) = drain(&mut engine);
    let ours = sends
        .iter()
        .find(|(_, body)| body.starts_with(b"{\"v\":1,\"op\":\"request\""))
        .expect("a request back");
    engine.on_message(
        later,
        &from(1202),
        KEYS_CONTENT_TYPE,
        &bundle_reply(&nonce_of(&ours.1), 23),
    );
    let second = FakeCipher::identity_of(23);
    let (_, raised) = drain(&mut engine);
    assert!(
        raised
            .iter()
            .any(|e| matches!(e, E2eEvent::KeyChanged { identity, .. } if *identity == second))
    );

    let mut again = restore(&engine.export(&KEY)).unwrap();
    let (_, events) = drain(&mut again);
    let changed: Vec<(String, IdentityKey, String)> = events
        .into_iter()
        .filter_map(|e| match e {
            E2eEvent::KeyChanged {
                peer,
                identity,
                safety_number: number,
            } => Some((peer, identity, number)),
            _ => None,
        })
        .collect();
    let own = FakeCipher::identity_of(1);
    assert_eq!(
        changed,
        vec![
            (
                "1202@pbx.test".to_owned(),
                first,
                safety_number(&own, &first)
            ),
            (
                "1202@pbx.test".to_owned(),
                second,
                safety_number(&own, &second)
            ),
        ]
    );
    // They are still pending: the app can decide about them.
    assert_eq!(again.accept_identity("1202", &first), Ok(()));
}

/// An engine on `domain` with the fake cipher of seed 1 imported from `blob`.
fn restore_on(blob: &[u8], domain: &str) -> E2eEngine {
    E2eEngine::import(Box::new(FakeCipher::new(1)), blob, domain).unwrap()
}

#[test]
fn a_state_imported_on_another_domain_still_raises_key_changed_for_an_impostor_of_a_trusted_peer() {
    let now = Instant::now();
    // Domain A: 1202 answers our request with the bundle of identity 2 and is trusted.
    let mut engine = fresh(now);
    engine.send_text(now, "1202", "hello").unwrap();
    let (sends, _) = drain(&mut engine);
    engine.on_message(
        now,
        &from(1202),
        KEYS_CONTENT_TYPE,
        &bundle_reply(&nonce_of(&sends[0].1), 2),
    );
    let (_, events) = drain(&mut engine);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, E2eEvent::PeerTrusted { .. }))
    );

    // Domain B: the same state, the account's host respelled.
    let mut moved = restore_on(&engine.export(&KEY), "10.0.0.5");
    drain(&mut moved);
    // The impostor answers our next request for 1202's keys.
    moved.send_text(now, "1202", "hello again").unwrap();
    let (sends, _) = drain(&mut moved);
    moved.on_message(
        now,
        "<sip:1202@10.0.0.5>",
        KEYS_CONTENT_TYPE,
        &bundle_reply(&nonce_of(&sends[0].1), 22),
    );
    let (_, events) = drain(&mut moved);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, E2eEvent::KeyChanged { peer, identity, .. }
            if peer == "1202@10.0.0.5" && *identity == FakeCipher::identity_of(22))),
        "{events:?}"
    );
    assert!(
        !events.iter().any(|e| matches!(
            e,
            E2eEvent::PeerTrusted { .. } | E2eEvent::TextReceived { .. }
        )),
        "{events:?}"
    );
    assert_eq!(
        moved.safety_number("1202"),
        Some(safety_number(
            &FakeCipher::identity_of(1),
            &FakeCipher::identity_of(2)
        ))
    );
}

#[test]
fn two_stored_keys_of_one_user_import_as_one_trusted_identity_and_one_pending_key_change() {
    let raw = Raw {
        trusted: vec![("1202@b.test".into(), 3), ("1202@a.test".into(), 2)],
        changes: vec![],
        ..Raw::valid()
    };
    let mut engine = restore(&raw.bytes()).unwrap();
    let (_, events) = drain(&mut engine);
    let own = FakeCipher::identity_of(1);
    // The first in order (1202@a.test, identity 2) stays trusted; the other one is pending.
    assert_eq!(
        engine.safety_number("1202"),
        Some(safety_number(&own, &FakeCipher::identity_of(2)))
    );
    let changed: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            E2eEvent::KeyChanged { peer, identity, .. } => Some((peer.clone(), *identity)),
            _ => None,
        })
        .collect();
    assert_eq!(
        changed,
        vec![("1202@pbx.test".to_owned(), FakeCipher::identity_of(3))]
    );
    // The collapsed state exports and imports again.
    assert!(restore(&engine.export(&KEY)).is_ok());
}

#[test]
fn a_pending_key_change_stored_under_another_host_is_raised_for_the_domains_peer() {
    let raw = Raw {
        trusted: vec![("1202@old.host".into(), 2)],
        changes: vec![("1202@old.host".into(), vec![22])],
        ..Raw::valid()
    };
    let mut engine = restore(&raw.bytes()).unwrap();
    let (_, events) = drain(&mut engine);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, E2eEvent::KeyChanged { peer, identity, .. }
            if peer == "1202@pbx.test" && *identity == FakeCipher::identity_of(22))),
        "{events:?}"
    );
}

#[test]
fn the_per_peer_answer_limit_follows_the_peer_to_a_new_domain_on_import() {
    let now = Instant::now();
    let mut engine = fresh(now);
    for n in 0..10 {
        engine.on_message(now, &from(1202), KEYS_CONTENT_TYPE, &request(n));
        assert!(is_bundle(&drain(&mut engine).0), "request {n}");
    }
    // The same state, imported on another domain: 1202 is now 1202@10.0.0.5, and its allowance
    // of bundles is still spent.
    let mut again = E2eEngine::import(
        Box::new(FakeCipher::new(1)),
        &engine.export(&KEY),
        "10.0.0.5",
    )
    .unwrap();
    again.on_message(now, "<sip:1202@10.0.0.5>", KEYS_CONTENT_TYPE, &request(11));
    assert!(
        drain(&mut again).0.is_empty(),
        "an import on another domain gave the peer a fresh allowance"
    );
}
