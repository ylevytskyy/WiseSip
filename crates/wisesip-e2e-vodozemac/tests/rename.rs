//! The real cipher follows a peer to its new name after an import under another domain (5.4.11).

use std::time::Instant;

use wisesip_core::{
    E2eEngine, E2eEvent, E2eOutput, IdentityKey, KEYS_CONTENT_TYPE, KeyBundle, MessageCipher,
};
use wisesip_e2e_vodozemac::VodozemacCipher;

fn identity_of(bundle: &KeyBundle, by: &VodozemacCipher) -> IdentityKey {
    by.bundle_identity(bundle).unwrap()
}

#[test]
fn a_session_and_an_issued_key_follow_a_peer_to_the_new_name() {
    let mut a = VodozemacCipher::new();
    let mut b = VodozemacCipher::new();
    let bundle = b.new_bundle("1201@old.host");
    let b_identity = identity_of(&bundle, &a);
    a.start_session("1202@old.host", &bundle).unwrap();
    assert!(a.has_session("1202@old.host", &b_identity));
    let issued = a.new_bundle("1202@old.host");

    a.rename_peers(&mut |peer| peer.replace("old.host", "new.host"));

    assert!(!a.has_session("1202@old.host", &b_identity));
    assert!(a.has_session("1202@new.host", &b_identity));
    // The key issued to 1202 is still held for 1202 under its new name: asking again gives the
    // same bundle, not a fresh one.
    assert_eq!(a.new_bundle("1202@new.host"), issued);
}

const KEY: [u8; 32] = [0x42; 32];

/// What the two engines said while they exchanged their messages: the events, and whether a key
/// request or bundle went out.
fn pump(a: (&mut E2eEngine, &str), b: (&mut E2eEngine, &str), now: Instant) -> (Vec<String>, bool) {
    let (mut events, mut key_traffic) = (Vec::new(), false);
    let (a, from_a) = a;
    let (b, from_b) = b;
    for _ in 0..8 {
        while let Some(output) = a.poll_output() {
            match output {
                E2eOutput::Send {
                    wire,
                    content_type,
                    body,
                    ..
                } => {
                    a.on_wire_outcome(wire, Ok(202));
                    key_traffic |= content_type == KEYS_CONTENT_TYPE;
                    b.on_message(now, from_a, content_type, &body);
                }
                E2eOutput::Event(E2eEvent::StateChanged) => {}
                E2eOutput::Event(event) => events.push(format!("{event:?}")),
            }
        }
        while let Some(output) = b.poll_output() {
            match output {
                E2eOutput::Send {
                    wire,
                    content_type,
                    body,
                    ..
                } => {
                    b.on_wire_outcome(wire, Ok(202));
                    key_traffic |= content_type == KEYS_CONTENT_TYPE;
                    a.on_message(now, from_b, content_type, &body);
                }
                E2eOutput::Event(E2eEvent::StateChanged) => {}
                E2eOutput::Event(event) => events.push(format!("{event:?}")),
            }
        }
    }
    (events, key_traffic)
}

#[test]
fn after_a_domain_edit_the_next_message_of_a_trusted_peer_decrypts_with_no_key_traffic() {
    let now = Instant::now();
    let mut a = E2eEngine::new(Box::new(VodozemacCipher::new()), "pbx.test");
    let mut b = E2eEngine::new(Box::new(VodozemacCipher::new()), "pbx.test");
    let (from_a, from_b) = ("<sip:1201@pbx.test>", "<sip:1202@pbx.test>");
    a.send_text(now, "1202", "one").unwrap();
    pump((&mut a, from_a), (&mut b, from_b), now);
    b.send_text(now, "1201", "two").unwrap();
    pump((&mut a, from_a), (&mut b, from_b), now);

    // The account's domain is edited: the state is imported on 10.0.0.5, the peer is the same.
    let blob = a.export(&KEY);
    let (cipher, extra) = VodozemacCipher::import(&blob, &KEY).unwrap();
    let mut moved = E2eEngine::import(Box::new(cipher), &extra, "10.0.0.5").unwrap();
    b.send_text(now, "1201", "three").unwrap();
    let (events, key_traffic) = pump((&mut moved, "<sip:1201@10.0.0.5>"), (&mut b, from_b), now);

    assert!(
        events.iter().any(|e| e.contains("TextReceived")),
        "{events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| e.contains("Undecryptable") || e.contains("KeyChanged")),
        "{events:?}"
    );
    assert!(!key_traffic, "the move cost a key request or a bundle");
}
