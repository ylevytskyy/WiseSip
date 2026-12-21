//! The vodozemac plugin through the Core's `MessageCipher` trait (slice 2.1).

use wisesip_core::{CipherError, IdentityKey, KeyBundle, MessageCipher};
use wisesip_e2e_vodozemac::VodozemacCipher;

const ALICE: &str = "1201@pbx.test";
const BOB: &str = "1202@pbx.test";

/// A starts a session from B's bundle; returns B's identity as A saw it.
fn a_starts_from_b(a: &mut VodozemacCipher, b: &mut VodozemacCipher) -> IdentityKey {
    let bundle = b.new_bundle(ALICE);
    a.start_session(BOB, &bundle)
        .expect("session from a good bundle")
}

#[test]
fn two_fresh_ciphers_round_trip_every_plaintext_and_name_each_other() {
    let mut a = VodozemacCipher::new();
    let mut b = VodozemacCipher::new();
    let b_seen_by_a = a_starts_from_b(&mut a, &mut b);
    assert_eq!(b_seen_by_a, b.identity());
    assert!(a.has_session(BOB, &b.identity()));

    // A to B: the first message is a pre-key message and creates B's session.
    let wire = a.encrypt(BOB, &b.identity(), b"hello bob").unwrap();
    let got = b.decrypt(ALICE, &wire).unwrap();
    assert_eq!(got.plaintext, b"hello bob");
    assert_eq!(got.sender, a.identity());
    assert!(b.has_session(ALICE, &a.identity()));

    // B to A, then both ways again, with an empty text and non-UTF-8 bytes.
    for (i, text) in [
        &b"hi alice"[..],
        b"",
        &[0xFF, 0x00, 0x80],
        "Привіт 😀".as_bytes(),
    ]
    .iter()
    .enumerate()
    {
        let (from, to, from_name, to_name) = if i % 2 == 0 {
            (&mut b, &mut a, ALICE, BOB)
        } else {
            (&mut a, &mut b, BOB, ALICE)
        };
        let to_id = to.identity();
        let from_id = from.identity();
        let wire = from.encrypt(from_name, &to_id, text).unwrap();
        let got = to.decrypt(to_name, &wire).unwrap();
        assert_eq!(got.plaintext, *text);
        assert_eq!(got.sender, from_id);
    }
}

#[test]
fn a_replayed_or_garbled_ciphertext_fails_and_the_session_still_decrypts_the_next() {
    let mut a = VodozemacCipher::new();
    let mut b = VodozemacCipher::new();
    a_starts_from_b(&mut a, &mut b);
    let (a_id, b_id) = (a.identity(), b.identity());

    // Pre-key message: replayed after a good decrypt.
    let m1 = a.encrypt(BOB, &b_id, b"one").unwrap();
    assert_eq!(b.decrypt(ALICE, &m1).unwrap().plaintext, b"one");
    assert_eq!(
        b.decrypt(ALICE, &m1).unwrap_err(),
        CipherError::Undecryptable
    );
    let m2 = a.encrypt(BOB, &b_id, b"two").unwrap();
    assert_eq!(b.decrypt(ALICE, &m2).unwrap().plaintext, b"two");

    // Normal message: B answers, A decrypts it once, the replay fails, a bit-flipped copy fails, the next works.
    let r1 = b.encrypt(ALICE, &a_id, b"reply one").unwrap();
    assert_eq!(a.decrypt(BOB, &r1).unwrap().plaintext, b"reply one");
    assert_eq!(a.decrypt(BOB, &r1).unwrap_err(), CipherError::Undecryptable);
    let r2 = b.encrypt(ALICE, &a_id, b"reply two").unwrap();
    for i in 0..r2.len() {
        let mut bad = r2.clone();
        bad[i] ^= 0x01;
        assert!(
            a.decrypt(BOB, &bad).is_err(),
            "a flipped bit at byte {i} must not decrypt"
        );
    }
    assert_eq!(a.decrypt(BOB, &r2).unwrap().plaintext, b"reply two");
    // Garbage and an empty message are refused too.
    assert_eq!(a.decrypt(BOB, &[]).unwrap_err(), CipherError::Undecryptable);
    assert_eq!(
        a.decrypt(BOB, &[1, 2, 3]).unwrap_err(),
        CipherError::Undecryptable
    );
    let r3 = b.encrypt(ALICE, &a_id, b"reply three").unwrap();
    assert_eq!(a.decrypt(BOB, &r3).unwrap().plaintext, b"reply three");
}

#[test]
fn a_bundle_with_any_bit_flipped_is_a_bad_bundle() {
    let mut a = VodozemacCipher::new();
    let mut b = VodozemacCipher::new();
    let good = b.new_bundle(ALICE);
    // Control: the untouched bundle is accepted by both entry points.
    assert_eq!(a.bundle_identity(&good), Ok(b.identity()));
    assert!(!a.has_session(BOB, &b.identity()));

    // The identity key, the signing key, the one-time key, the signature and the framing: every bit of the bundle.
    for byte in 0..good.0.len() {
        for bit in 0..8 {
            let mut bad = good.clone();
            bad.0[byte] ^= 1 << bit;
            assert_eq!(
                a.bundle_identity(&bad),
                Err(CipherError::BadBundle),
                "bundle_identity, byte {byte} bit {bit}"
            );
            assert_eq!(
                a.start_session(BOB, &bad),
                Err(CipherError::BadBundle),
                "start_session, byte {byte} bit {bit}"
            );
        }
    }
    // A truncated or extended bundle too, and nothing was started by any of this.
    for len in [0, 1, good.0.len() - 1] {
        assert_eq!(
            a.start_session(BOB, &KeyBundle(good.0[..len].to_vec())),
            Err(CipherError::BadBundle)
        );
    }
    let mut longer = good.clone();
    longer.0.push(0);
    assert_eq!(a.start_session(BOB, &longer), Err(CipherError::BadBundle));
    assert!(!a.has_session(BOB, &b.identity()));
    // And the good bundle still works afterwards.
    assert_eq!(a.start_session(BOB, &good), Ok(b.identity()));
}

#[test]
fn sessions_started_at_once_both_decrypt_everything_and_converge_on_one() {
    let mut a = VodozemacCipher::new();
    let mut b = VodozemacCipher::new();
    let (a_id, b_id) = (a.identity(), b.identity());
    // Each side starts a session from the other's bundle before anything is sent.
    let bundle_b = b.new_bundle(ALICE);
    let bundle_a = a.new_bundle(BOB);
    a.start_session(BOB, &bundle_b).unwrap();
    b.start_session(ALICE, &bundle_a).unwrap();
    let a_sent_on = a.sending_session_id(BOB, &b_id).unwrap();
    let b_sent_on = b.sending_session_id(ALICE, &a_id).unwrap();
    assert_ne!(a_sent_on, b_sent_on, "two different sessions exist");

    // Both send three messages before either has received any: all six are pre-key messages.
    let from_a: Vec<Vec<u8>> = (0..3)
        .map(|i| a.encrypt(BOB, &b_id, format!("a{i}").as_bytes()).unwrap())
        .collect();
    let from_b: Vec<Vec<u8>> = (0..3)
        .map(|i| b.encrypt(ALICE, &a_id, format!("b{i}").as_bytes()).unwrap())
        .collect();
    assert!(
        from_a.iter().chain(&from_b).all(|m| m[0] == 0),
        "all six are pre-key messages"
    );
    for (i, m) in from_a.iter().enumerate() {
        assert_eq!(
            b.decrypt(ALICE, m).unwrap().plaintext,
            format!("a{i}").as_bytes()
        );
    }
    for (i, m) in from_b.iter().enumerate() {
        assert_eq!(
            a.decrypt(BOB, m).unwrap().plaintext,
            format!("b{i}").as_bytes()
        );
    }

    // Each now sends on the session the other last used (the one that decrypted a message from the pair).
    assert_eq!(a.sending_session_id(BOB, &b_id).unwrap(), b_sent_on);
    assert_eq!(b.sending_session_id(ALICE, &a_id).unwrap(), a_sent_on);
    let m = a.encrypt(BOB, &b_id, b"a3").unwrap();
    assert_eq!(m[0], 1, "an established session sends normal messages");
    assert_eq!(b.decrypt(ALICE, &m).unwrap().plaintext, b"a3");

    // After one round trip both sides send on the same session: the one B first used.
    let m = b.encrypt(ALICE, &a_id, b"b3").unwrap();
    assert_eq!(a.decrypt(BOB, &m).unwrap().plaintext, b"b3");
    assert_eq!(a.sending_session_id(BOB, &b_id).unwrap(), b_sent_on);
    assert_eq!(b.sending_session_id(ALICE, &a_id).unwrap(), b_sent_on);
    for i in 4..7 {
        let m = a.encrypt(BOB, &b_id, format!("a{i}").as_bytes()).unwrap();
        assert_eq!(
            b.decrypt(ALICE, &m).unwrap().plaintext,
            format!("a{i}").as_bytes()
        );
        let m = b.encrypt(ALICE, &a_id, format!("b{i}").as_bytes()).unwrap();
        assert_eq!(
            a.decrypt(BOB, &m).unwrap().plaintext,
            format!("b{i}").as_bytes()
        );
    }
}

#[test]
fn a_state_exported_before_a_ratchet_step_cannot_decrypt_after_it() {
    let key = [7u8; 32];
    let mut a = VodozemacCipher::new();
    let mut b = VodozemacCipher::new();
    let (a_id, b_id) = (a.identity(), b.identity());
    a_starts_from_b(&mut a, &mut b);
    let m1 = a.encrypt(BOB, &b_id, b"m1").unwrap();
    b.decrypt(ALICE, &m1).unwrap();
    let m2 = b.encrypt(ALICE, &a_id, b"m2").unwrap();
    a.decrypt(BOB, &m2).unwrap();

    // B's state now, before the next ratchet step.
    let (mut b_old, _) =
        VodozemacCipher::import(&b.export(&key, b""), &key).expect("a fresh export imports");

    // Both sides send once more: A (new ratchet key), B (answers), A again.
    let m3 = a.encrypt(BOB, &b_id, b"m3").unwrap();
    assert_eq!(b.decrypt(ALICE, &m3).unwrap().plaintext, b"m3");
    let m4 = b.encrypt(ALICE, &a_id, b"m4").unwrap();
    a.decrypt(BOB, &m4).unwrap();
    let m5 = a.encrypt(BOB, &b_id, b"m5").unwrap();

    // Control: the old copy is a working state and reads what the live one read before the step.
    let (mut b_control, _) = VodozemacCipher::import(&b_old.export(&key, b""), &key).unwrap();
    assert_eq!(b_control.decrypt(ALICE, &m3).unwrap().plaintext, b"m3");
    // The live state reads m5; the old one, whose ratchet keys are gone from the live one, cannot.
    assert_eq!(b.decrypt(ALICE, &m5).unwrap().plaintext, b"m5");
    assert_eq!(
        b_old.decrypt(ALICE, &m5).unwrap_err(),
        CipherError::Undecryptable
    );
}

#[test]
fn encrypting_without_a_session_or_after_forget_is_no_session() {
    let mut a = VodozemacCipher::new();
    let mut b = VodozemacCipher::new();
    let b_id = b.identity();
    assert_eq!(
        a.encrypt(BOB, &b_id, b"x").unwrap_err(),
        CipherError::NoSession
    );
    a_starts_from_b(&mut a, &mut b);
    assert!(a.has_session(BOB, &b_id));
    assert!(
        !a.has_session("1203@pbx.test", &b_id),
        "sessions are keyed by peer too"
    );
    a.encrypt(BOB, &b_id, b"x").unwrap();
    a.forget(BOB, &b_id);
    assert!(!a.has_session(BOB, &b_id));
    assert_eq!(
        a.encrypt(BOB, &b_id, b"x").unwrap_err(),
        CipherError::NoSession
    );
}

#[test]
fn random_fills_the_whole_buffer_with_fresh_bytes() {
    let mut a = VodozemacCipher::new();
    let (mut one, mut two) = ([0u8; 100], [0u8; 100]);
    a.random(&mut one);
    a.random(&mut two);
    assert_ne!(one, two);
    // 100 bytes is not a multiple of the generator's 32-byte step; the last bytes are filled too.
    assert!(one[96..].iter().any(|&b| b != 0) || two[96..].iter().any(|&b| b != 0));
    assert!(one[..32].iter().any(|&b| b != 0));
}

#[test]
fn an_export_round_trips_with_its_extra_and_refuses_a_wrong_key_or_a_changed_byte() {
    let key = [9u8; 32];
    let extra = b"core state: marker 7f3a91";
    let mut a = VodozemacCipher::new();
    let mut b = VodozemacCipher::new();
    let b_id = b.identity();
    a_starts_from_b(&mut a, &mut b);
    let m = a.encrypt(BOB, &b_id, b"before").unwrap();
    b.decrypt(ALICE, &m).unwrap();

    let blob = a.export(&key, extra);
    assert_ne!(blob, a.export(&key, extra), "a fresh salt each time");
    assert!(
        !blob.windows(extra.len()).any(|w| w == extra),
        "extra is sealed"
    );
    assert!(
        !blob.windows(BOB.len()).any(|w| w == BOB.as_bytes()),
        "peers are sealed"
    );

    let (mut a2, got_extra) = VodozemacCipher::import(&blob, &key).unwrap();
    assert_eq!(got_extra, extra);
    assert_eq!(a2.identity(), a.identity());
    assert!(a2.has_session(BOB, &b_id));
    let m = a2.encrypt(BOB, &b_id, b"after import").unwrap();
    assert_eq!(b.decrypt(ALICE, &m).unwrap().plaintext, b"after import");

    assert_eq!(
        VodozemacCipher::import(&blob, &[8u8; 32]).err(),
        Some(CipherError::WrongKey)
    );
    for i in 0..blob.len() {
        let mut bad = blob.clone();
        bad[i] ^= 0x01;
        let err = VodozemacCipher::import(&bad, &key).err();
        assert!(
            matches!(err, Some(CipherError::WrongKey | CipherError::BadState)),
            "byte {i}: {err:?}"
        );
    }
    for len in [0, 1, 40, blob.len() - 1] {
        assert!(VodozemacCipher::import(&blob[..len], &key).is_err());
    }
}

const MALLORY: &str = "1209@pbx.test";
const GHOST: &str = "1202@pbx.test";

/// Mallory (a cipher) starts a session from the bundle `a` made for her and writes to `a`.
fn mallory_first_message(a: &mut VodozemacCipher, m: &mut VodozemacCipher) -> Vec<u8> {
    let bundle = a.new_bundle(MALLORY);
    let a_identity = m.start_session(ALICE, &bundle).unwrap();
    m.encrypt(ALICE, &a_identity, b"i am the ghost").unwrap()
}

#[test]
fn a_pre_key_message_that_uses_a_one_time_key_issued_to_another_peer_is_undecryptable_and_changes_nothing()
 {
    let mut a = VodozemacCipher::new();
    let mut m = VodozemacCipher::new();
    let wire = mallory_first_message(&mut a, &mut m);
    let before = a.export(&[1; 32], b"").len();

    // Sent in the name of a peer the key was not issued to.
    assert_eq!(
        a.decrypt(GHOST, &wire).unwrap_err(),
        CipherError::Undecryptable
    );
    assert!(!a.has_session(GHOST, &m.identity()));
    assert_eq!(a.export(&[1; 32], b"").len(), before);

    // The key was not used up: the peer it was issued to can still start the session with it.
    let got = a.decrypt(MALLORY, &wire).unwrap();
    assert_eq!(got.plaintext, b"i am the ghost");
    assert!(a.has_session(MALLORY, &m.identity()));
}

#[test]
fn the_peer_a_one_time_key_was_issued_to_survives_an_export_and_an_import() {
    let key = [3u8; 32];
    let mut a = VodozemacCipher::new();
    let mut m = VodozemacCipher::new();
    let wire = mallory_first_message(&mut a, &mut m);
    let (mut a2, _) = VodozemacCipher::import(&a.export(&key, b""), &key).unwrap();
    assert_eq!(
        a2.decrypt(GHOST, &wire).unwrap_err(),
        CipherError::Undecryptable
    );
    assert_eq!(
        a2.decrypt(MALLORY, &wire).unwrap().plaintext,
        b"i am the ghost"
    );
}

#[test]
fn a_peer_that_holds_an_unused_one_time_key_gets_the_same_bundle_again_until_it_uses_it() {
    let mut a = VodozemacCipher::new();
    let first = a.new_bundle(MALLORY);
    assert_eq!(a.new_bundle(MALLORY), first, "same key re-sent");
    assert_ne!(
        a.new_bundle(BOB),
        first,
        "another peer gets a key of its own"
    );

    // Mallory uses the key: the next bundle for her carries a fresh one.
    let mut m = VodozemacCipher::new();
    let id = m.start_session(ALICE, &first).unwrap();
    let wire = m.encrypt(ALICE, &id, b"hi").unwrap();
    a.decrypt(MALLORY, &wire).unwrap();
    assert_ne!(a.new_bundle(MALLORY), first);
}

#[test]
fn repeated_key_requests_from_one_peer_do_not_grow_the_export() {
    let key = [4u8; 32];
    let mut a = VodozemacCipher::new();
    a.new_bundle(MALLORY);
    let one = a.export(&key, b"").len();
    for _ in 0..200 {
        a.new_bundle(MALLORY);
    }
    assert_eq!(a.export(&key, b"").len(), one);
}

#[test]
fn a_bundle_whose_one_time_key_cannot_start_a_session_is_a_bad_bundle() {
    let x = vodozemac::olm::Account::new();
    let ident = x.curve25519_key().to_bytes();
    let signing = *x.ed25519_key().as_bytes();
    let otk = [0u8; 32];
    let signed = [b"WSBUNDLE1".as_slice(), &ident, &signing, &otk].concat();
    let sig = x.sign(&signed).to_bytes();
    let bundle = KeyBundle([&[1u8][..], &ident, &signing, &otk, &sig].concat());
    let mut a = VodozemacCipher::new();
    assert_eq!(a.bundle_identity(&bundle), Err(CipherError::BadBundle));
    assert_eq!(a.start_session(BOB, &bundle), Err(CipherError::BadBundle));
}

/// The most peers that hold an unused one-time key at once (the cipher's ISSUED_MAX).
const ISSUED_MAX: usize = 1000;

#[test]
fn asking_for_keys_stays_fast_however_many_different_peers_asked_before() {
    // Each window is judged by its fastest batch, the one least disturbed: a real slow-down raises every batch, a busy
    // machine only some.
    let mut a = VodozemacCipher::new();
    let (window, batch) = (100, 10);
    let mut fastest = std::time::Duration::MAX;
    let mut began = std::time::Instant::now();
    for i in 0..5000 {
        a.new_bundle(&format!("peer{i}@pbx.test"));
        if (i + 1) % batch == 0 {
            fastest = fastest.min(began.elapsed() / batch as u32);
            began = std::time::Instant::now();
        }
        if (i + 1) % window == 0 {
            assert!(
                fastest < std::time::Duration::from_millis(5),
                "{fastest:?} per request at {i} peers"
            );
            fastest = std::time::Duration::MAX;
        }
    }
}

#[test]
fn the_export_stays_bounded_under_many_distinct_peers() {
    let key = [5u8; 32];
    let mut a = VodozemacCipher::new();
    for i in 0..(ISSUED_MAX + 300) {
        a.new_bundle(&format!("p{i}@pbx.test"));
    }
    let size = a.export(&key, b"").len();
    // Measured: about 211 B per peer (key in the account pickle, entry with a short name), 1000 peers at most.
    assert!(size < 260_000, "export is {size} B");
    // Long names (a peer may be 256 bytes) cost their length once per entry.
    let mut b = VodozemacCipher::new();
    for i in 0..(ISSUED_MAX + 300) {
        b.new_bundle(&format!("{i:0>250}"));
    }
    let size = b.export(&key, b"").len();
    assert!(size < 260_000 + ISSUED_MAX * 260, "export is {size} B");
}

#[test]
fn the_peer_whose_key_was_evicted_is_undecryptable_and_gets_a_fresh_key_while_the_others_still_work()
 {
    let mut a = VodozemacCipher::new();
    let mut oldest = VodozemacCipher::new();
    let mut newest = VodozemacCipher::new();
    let first = a.new_bundle("first@pbx.test");
    let late = oldest.start_session(ALICE, &first).unwrap();
    let late_wire = oldest.encrypt(ALICE, &late, b"late").unwrap();
    for i in 0..(ISSUED_MAX - 1) {
        a.new_bundle(&format!("p{i}@pbx.test"));
    }
    // One more peer than the cap: the oldest is evicted, its key is gone from the account.
    let last = a.new_bundle("last@pbx.test");
    let id = newest.start_session(ALICE, &last).unwrap();
    let wire = newest.encrypt(ALICE, &id, b"fresh").unwrap();
    assert_eq!(
        a.decrypt("first@pbx.test", &late_wire).unwrap_err(),
        CipherError::Undecryptable
    );
    assert_eq!(
        a.decrypt("last@pbx.test", &wire).unwrap().plaintext,
        b"fresh"
    );
    assert_ne!(a.new_bundle("first@pbx.test"), first);
}

#[test]
fn a_key_issued_before_an_export_and_an_import_is_still_issued_after_them() {
    let key = [6u8; 32];
    let mut a = VodozemacCipher::new();
    let mut m = VodozemacCipher::new();
    let bundle = a.new_bundle(MALLORY);
    let (mut a2, _) = VodozemacCipher::import(&a.export(&key, b""), &key).unwrap();
    assert_eq!(a2.new_bundle(MALLORY), bundle);
    let id = m.start_session(ALICE, &bundle).unwrap();
    let wire = m.encrypt(ALICE, &id, b"x").unwrap();
    assert_eq!(a2.decrypt(MALLORY, &wire).unwrap().plaintext, b"x");
}
