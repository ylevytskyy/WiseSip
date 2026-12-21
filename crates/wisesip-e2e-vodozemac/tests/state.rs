//! Exporting and importing the end-to-end engine's state over the real cipher (slice 2.5).

use std::sync::{Arc, Mutex};
use std::time::Instant;

use vodozemac::{
    Curve25519PublicKey, Curve25519SecretKey, base64_decode, base64_encode, hazmat::Cipher,
    olm::Account,
};
use wisesip_core::{
    CipherError, Decrypted, E2eEngine, E2eError, E2eEvent, E2eMessageId, E2eOutput, IdentityKey,
    KEYS_CONTENT_TYPE, KeyBundle, MessageCipher,
};
use wisesip_e2e_vodozemac::VodozemacCipher;

const DOMAIN: &str = "pbx.test";
/// What the PBX puts in `From` for 1201 and 1202.
const FROM_A: &str = "<sip:1201@pbx.test>";
const FROM_B: &str = "<sip:1202@pbx.test>";
const KEY: [u8; 32] = [0x42; 32];

/// One engine and every event it has raised, `StateChanged` left out.
struct Side {
    engine: E2eEngine,
    events: Vec<E2eEvent>,
    /// Key requests and bundles it has sent.
    key_messages: usize,
}

impl Side {
    fn new() -> Self {
        Self::from_engine(E2eEngine::new(Box::new(VodozemacCipher::new()), DOMAIN))
    }

    fn from_engine(engine: E2eEngine) -> Self {
        Self {
            engine,
            events: Vec::new(),
            key_messages: 0,
        }
    }

    fn texts(&self) -> Vec<String> {
        self.events
            .iter()
            .filter_map(|e| match e {
                E2eEvent::TextReceived { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn delivered(&self) -> Vec<E2eMessageId> {
        self.events
            .iter()
            .filter_map(|e| match e {
                E2eEvent::Delivered { message } => Some(*message),
                _ => None,
            })
            .collect()
    }
}

/// Hands everything `from` has to say to `to`, and the PBX's 202 back; true when it said anything.
fn deliver(from: &mut Side, to: &mut Side, from_uri: &str, now: Instant) -> bool {
    let mut moved = false;
    while let Some(output) = from.engine.poll_output() {
        moved = true;
        match output {
            E2eOutput::Send {
                wire,
                content_type,
                body,
                ..
            } => {
                if content_type == KEYS_CONTENT_TYPE {
                    from.key_messages += 1;
                }
                from.engine.on_wire_outcome(wire, Ok(202));
                to.engine.on_message(now, from_uri, content_type, &body);
            }
            E2eOutput::Event(E2eEvent::StateChanged) => {}
            E2eOutput::Event(event) => from.events.push(event),
        }
    }
    moved
}

/// Moves what either side says to the other until both are quiet.
fn pump(a: &mut Side, b: &mut Side, now: Instant) {
    for _ in 0..32 {
        let from_a = deliver(a, b, FROM_A, now);
        let from_b = deliver(b, a, FROM_B, now);
        if !from_a && !from_b {
            return;
        }
    }
    panic!("the two engines never went quiet");
}

/// Restores an engine the way an app does: the cipher's import, then the engine's.
fn restore(blob: &[u8], key: &[u8; 32]) -> Result<E2eEngine, CipherError> {
    let (cipher, extra) = VodozemacCipher::import(blob, key)?;
    E2eEngine::import(Box::new(cipher), &extra, DOMAIN)
}

/// A and B that have talked both ways, with receipts.
fn mid_conversation(now: Instant) -> (Side, Side, Vec<E2eMessageId>) {
    let (mut a, mut b) = (Side::new(), Side::new());
    let mut used = vec![a.engine.send_text(now, "1202", "hello bob").unwrap()];
    pump(&mut a, &mut b, now);
    b.engine.send_text(now, "1201", "hi alice").unwrap();
    pump(&mut a, &mut b, now);
    used.push(a.engine.send_text(now, "1202", "how are you").unwrap());
    pump(&mut a, &mut b, now);
    assert_eq!(b.texts(), ["hello bob", "how are you"]);
    assert_eq!(a.texts(), ["hi alice"]);
    (a, b, used)
}

#[test]
fn an_engine_exported_mid_conversation_and_imported_keeps_talking_with_the_same_trust_and_fresh_ids()
 {
    let now = Instant::now();
    let (a, mut b, used) = mid_conversation(now);
    let number_before = a.engine.safety_number("1202").expect("trusted");
    assert_eq!(Some(number_before.clone()), b.engine.safety_number("1201"));
    let blob = a.engine.export(&KEY);
    drop(a);

    let mut a = Side::from_engine(restore(&blob, &KEY).expect("a blob we exported imports"));
    assert_eq!(a.engine.safety_number("1202"), Some(number_before));

    b.key_messages = 0;
    let id = a.engine.send_text(now, "1202", "after the import").unwrap();
    assert!(used.iter().all(|u| *u < id), "{id:?} is not above {used:?}");
    b.engine.send_text(now, "1201", "and back").unwrap();
    pump(&mut a, &mut b, now);
    assert_eq!(
        b.texts().last().map(String::as_str),
        Some("after the import")
    );
    assert_eq!(a.texts(), ["and back"]);
    assert_eq!(a.delivered(), [id]);
    assert_eq!(a.key_messages, 0, "no key request after an import");
    assert_eq!(b.key_messages, 0);
}

#[test]
fn a_blob_with_any_byte_changed_or_cut_or_the_wrong_key_is_wrong_key_or_bad_state_and_never_a_panic()
 {
    let now = Instant::now();
    let (a, ..) = mid_conversation(now);
    let blob = a.engine.export(&KEY);
    assert!(restore(&blob, &KEY).is_ok(), "the untouched blob imports");

    assert_eq!(
        restore(&blob, &[0x43; 32]).err(),
        Some(CipherError::WrongKey)
    );
    for at in 0..blob.len() {
        for flip in [0x01u8, 0x80] {
            let mut bad = blob.clone();
            bad[at] ^= flip;
            let err = restore(&bad, &KEY).err();
            assert!(
                matches!(err, Some(CipherError::WrongKey | CipherError::BadState)),
                "byte {at}: {err:?}"
            );
        }
    }
    for len in (0..blob.len()).step_by(7) {
        let err = restore(&blob[..len], &KEY).err();
        assert!(
            matches!(err, Some(CipherError::WrongKey | CipherError::BadState)),
            "cut to {len}: {err:?}"
        );
    }
}

/// A cipher that remembers the `extra` of the last export, to look for it in the blob.
struct Recording {
    inner: VodozemacCipher,
    extra: Arc<Mutex<Vec<u8>>>,
}

impl MessageCipher for Recording {
    fn identity(&self) -> IdentityKey {
        self.inner.identity()
    }
    fn random(&mut self, out: &mut [u8]) {
        self.inner.random(out);
    }
    fn new_bundle(&mut self, peer: &str) -> KeyBundle {
        self.inner.new_bundle(peer)
    }
    fn bundle_identity(&self, bundle: &KeyBundle) -> Result<IdentityKey, CipherError> {
        self.inner.bundle_identity(bundle)
    }
    fn start_session(
        &mut self,
        peer: &str,
        bundle: &KeyBundle,
    ) -> Result<IdentityKey, CipherError> {
        self.inner.start_session(peer, bundle)
    }
    fn has_session(&self, peer: &str, identity: &IdentityKey) -> bool {
        self.inner.has_session(peer, identity)
    }
    fn encrypt(
        &mut self,
        peer: &str,
        identity: &IdentityKey,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, CipherError> {
        self.inner.encrypt(peer, identity, plaintext)
    }
    fn decrypt(&mut self, peer: &str, message: &[u8]) -> Result<Decrypted, CipherError> {
        self.inner.decrypt(peer, message)
    }
    fn forget(&mut self, peer: &str, identity: &IdentityKey) {
        self.inner.forget(peer, identity);
    }
    fn export(&self, key: &[u8; 32], extra: &[u8]) -> Vec<u8> {
        *self.extra.lock().unwrap() = extra.to_vec();
        self.inner.export(key, extra)
    }
}

/// A cipher around an account the test made, so the test knows its keys. It goes through the
/// public `import`, with a blob written by hand in the format of `export` (version 2, salt, AES-CBC,
/// HMAC; the keys derived from the app's key and the salt) holding no sessions.
fn cipher_around(account: &Account) -> VodozemacCipher {
    let key = [0x33u8; 32];
    let salt = [0x55u8; 32];
    let array = |mac: vodozemac::hazmat::Mac| -> [u8; 32] { mac.as_bytes().try_into().unwrap() };
    let seal = Cipher::new(&array(
        Cipher::new(&key).mac(&[b"WSE2E blob key".as_slice(), &salt].concat()),
    ));
    let item_key = array(seal.mac(&[b"WSE2E pickle key".as_slice(), &0u32.to_be_bytes()].concat()));
    let pickle = account.pickle().encrypt(&item_key);
    let mut plain = 0u32.to_be_bytes().to_vec(); // no extra
    plain.extend_from_slice(&0u64.to_be_bytes()); // the session clock
    plain.extend_from_slice(&u32::try_from(pickle.len()).unwrap().to_be_bytes());
    plain.extend_from_slice(pickle.as_bytes());
    plain.extend_from_slice(&0u32.to_be_bytes()); // no issued one-time keys
    plain.extend_from_slice(&0u32.to_be_bytes()); // no sessions
    let ciphertext = seal.encrypt(&plain);
    let tag = seal.mac(&[&[2u8][..], &salt, &ciphertext].concat());
    let mut blob = vec![2u8];
    blob.extend_from_slice(&salt);
    blob.extend_from_slice(&ciphertext);
    blob.extend_from_slice(tag.as_bytes());
    VodozemacCipher::import(&blob, &key)
        .expect("the hand-written blob imports")
        .0
}

/// The private keys of an account, read from its pickle (the account has no getter): the
/// Curve25519 identity key, then the Ed25519 signing key. The pickle writes each as a JSON array.
fn private_keys(account: &Account) -> [[u8; 32]; 2] {
    let pickle_key = [0x11u8; 32];
    let sealed = account.pickle().encrypt(&pickle_key);
    let json = Cipher::new_pickle(&pickle_key)
        .decrypt_pickle(&base64_decode(sealed).expect("a pickle is base64"))
        .expect("the pickle decrypts with its own key");
    let json = String::from_utf8(json).expect("a pickle is JSON text");
    let array_after = |marker: &str| -> [u8; 32] {
        let rest = &json[json.find(marker).expect("the marker is in the pickle") + marker.len()..];
        let numbers = &rest[..rest.find(']').expect("the array ends")];
        numbers
            .split(',')
            .map(|n| n.trim().parse::<u8>().expect("a byte"))
            .collect::<Vec<u8>>()
            .try_into()
            .expect("32 bytes")
    };
    let identity = array_after("\"diffie_hellman_key\":[");
    assert_eq!(
        Curve25519PublicKey::from(&Curve25519SecretKey::from_slice(&identity)).to_bytes(),
        account.curve25519_key().to_bytes(),
        "the bytes read are the identity key's secret"
    );
    [identity, array_after("\"signing_key\":{\"Normal\":[")]
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// Every decoding of a run of base64 or hex characters in `bytes`, and of those, again (three deep).
fn decodings(bytes: &[u8], depth: u32) -> Vec<Vec<u8>> {
    let mut found = Vec::new();
    if depth == 0 {
        return found;
    }
    let runs = |ok: fn(u8) -> bool| -> Vec<&[u8]> {
        bytes
            .split(|b| !ok(*b))
            .filter(|run| run.len() >= 16)
            .collect()
    };
    for run in runs(|b| b.is_ascii_alphanumeric() || b"+/-_=".contains(&b)) {
        let text: String = run
            .iter()
            .filter(|b| **b != b'=')
            .map(|b| match b {
                b'-' => '+',
                b'_' => '/',
                other => char::from(*other),
            })
            .collect();
        if let Ok(decoded) = base64_decode(text) {
            found.extend(decodings(&decoded, depth - 1));
            found.push(decoded);
        }
    }
    for run in runs(|b| b.is_ascii_hexdigit()) {
        let digits = &run[..run.len() / 2 * 2];
        let decoded: Vec<u8> = digits
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        found.extend(decodings(&decoded, depth - 1));
        found.push(decoded);
    }
    found
}

#[test]
fn the_exported_blob_shows_no_private_key_peer_address_or_trust_map_even_decoded_from_base64_or_hex()
 {
    let now = Instant::now();
    let account = Account::new();
    let [secret, signing_secret] = private_keys(&account);
    let extra = Arc::new(Mutex::new(Vec::new()));
    let recording = Recording {
        inner: cipher_around(&account),
        extra: Arc::clone(&extra),
    };
    let mut a = Side::from_engine(E2eEngine::new(Box::new(recording), DOMAIN));
    let mut b = Side::new();
    a.engine.send_text(now, "1202", "hello bob").unwrap();
    pump(&mut a, &mut b, now);
    b.engine.send_text(now, "1201", "hi alice").unwrap();
    pump(&mut a, &mut b, now);
    let blob = a.engine.export(&KEY);
    let extra = extra.lock().unwrap().clone();
    assert!(extra.len() > 50, "the engine's own state is in the export");

    let mut secrets: Vec<(&str, Vec<u8>)> = vec![
        ("the private identity key", secret.to_vec()),
        ("the private signing key", signing_secret.to_vec()),
        ("a peer address", b"1202@pbx.test".to_vec()),
        ("the trust map", extra.clone()),
    ];
    for (n, window) in extra.windows(16).enumerate() {
        secrets.push(("a run of the trust map's encoding", window.to_vec()));
        assert!(n < extra.len(), "unreachable");
    }
    let hex: String = secret.iter().map(|b| format!("{b:02x}")).collect();
    secrets.push(("the private key in hex", hex.into_bytes()));
    secrets.push((
        "the private key in base64",
        base64_encode(secret).into_bytes(),
    ));
    let mut views = vec![blob.clone()];
    views.extend(decodings(&blob, 3));
    for (what, needle) in &secrets {
        for view in &views {
            assert!(!contains(view, needle), "{what} is in the blob");
        }
    }
}

/// A (trusted, talked) and a new phone of 1202 that A has not seen; `a_state` is A's blob when
/// the new identity has been noted and waits for the app.
fn a_new_phone_of_b_shows_up(now: Instant, texting: bool) -> (Side, Side, String) {
    let (mut a, _b, _) = mid_conversation(now);
    let mut b2 = Side::new();
    b2.engine.send_text(now, "1201", "new phone hello").unwrap();
    if texting {
        // The whole key exchange runs: its pre-key text reaches A, which holds it.
        pump(&mut a, &mut b2, now);
    } else {
        // Only the bundle path: B2's request and bundle reach A; A's bundle never reaches B2.
        let mut requests = Vec::new();
        while let Some(output) = b2.engine.poll_output() {
            if let E2eOutput::Send {
                content_type, body, ..
            } = output
            {
                requests.push((content_type, body));
            }
        }
        for (content_type, body) in requests {
            a.engine.on_message(now, FROM_B, content_type, &body);
        }
        let mut asks = Vec::new();
        while let Some(output) = a.engine.poll_output() {
            match output {
                E2eOutput::Send {
                    content_type, body, ..
                } if body.starts_with(b"{\"v\":1,\"op\":\"request\"") => {
                    asks.push((content_type, body));
                }
                E2eOutput::Event(event) if event != E2eEvent::StateChanged => a.events.push(event),
                _ => {}
            }
        }
        assert_eq!(asks.len(), 1, "A asks the new phone for its bundle in turn");
        for (content_type, body) in asks {
            b2.engine.on_message(now, FROM_A, content_type, &body);
        }
        let mut replies = Vec::new();
        while let Some(output) = b2.engine.poll_output() {
            if let E2eOutput::Send {
                content_type, body, ..
            } = output
            {
                replies.push((content_type, body));
            }
        }
        for (content_type, body) in replies {
            a.engine.on_message(now, FROM_B, content_type, &body);
        }
        while let Some(output) = a.engine.poll_output() {
            if let E2eOutput::Event(event) = output
                && event != E2eEvent::StateChanged
            {
                a.events.push(event);
            }
        }
    }
    let number = a
        .events
        .iter()
        .find_map(|e| match e {
            E2eEvent::KeyChanged { safety_number, .. } => Some(safety_number.clone()),
            _ => None,
        })
        .expect("A raised a key change");
    (a, b2, number)
}

fn pending_survives_an_import(texting: bool) {
    let now = Instant::now();
    let (a, mut b2, number) = a_new_phone_of_b_shows_up(now, texting);
    let identity = a
        .events
        .iter()
        .find_map(|e| match e {
            E2eEvent::KeyChanged { identity, .. } => Some(*identity),
            _ => None,
        })
        .unwrap();
    assert!(a.engine.safety_number("1202").is_some());
    let blob = a.engine.export(&KEY);
    drop(a);

    let mut a = Side::from_engine(restore(&blob, &KEY).unwrap());
    assert_eq!(
        a.engine.send_text(now, "1202", "too early"),
        Err(E2eError::KeyChangePending)
    );
    assert_eq!(
        a.engine.accept_identity("1202", &IdentityKey([9; 32])),
        Err(E2eError::NoSuchIdentity)
    );
    a.engine
        .accept_identity("1202", &identity)
        .expect("the pending identity is still there");
    assert_eq!(a.engine.safety_number("1202"), Some(number));
    a.engine.send_text(now, "1202", "after accepting").unwrap();
    // Whatever B2 has said so far has reached A; now what A says reaches B2.
    for _ in 0..4 {
        deliver(&mut a, &mut b2, FROM_A, now);
        deliver(&mut b2, &mut a, FROM_B, now);
    }
    assert!(
        b2.texts().iter().any(|t| t == "after accepting"),
        "{:?}",
        b2.events
    );
    assert_eq!(
        b2.engine.safety_number("1201"),
        a.engine.safety_number("1202"),
        "both ends show the same safety number"
    );
}

#[test]
fn an_identity_noted_from_a_bundle_still_waits_for_the_app_after_an_import_and_can_be_accepted() {
    pending_survives_an_import(false);
}

#[test]
fn an_identity_noted_from_a_pre_key_message_still_waits_for_the_app_after_an_import_and_can_be_accepted()
 {
    pending_survives_an_import(true);
}
