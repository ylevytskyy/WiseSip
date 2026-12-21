//! A `MessageCipher` with no crypto, so engine tests are deterministic.
//!
//! The "ciphertext" is a reversible marking: a type byte (0 pre-key, 1 normal, as the real plugin
//! frames it), the sender's identity, the recipient's identity, a counter, and the plaintext with
//! every byte XOR-ed with `MARK`. A pre-key message makes the recipient's session, as in Olm; a
//! normal message needs one. Identities are 32 bytes of the seed; randomness is a counter.

#![allow(dead_code)]

use std::collections::HashMap;

use wisesip_core::{CipherError, Decrypted, IdentityKey, KeyBundle, MessageCipher};

/// The one-time key of a bundle that cannot start a session.
const UNSTARTABLE: u64 = u64::MAX;
const MARK: u8 = 0xA5;
const BUNDLE_MAGIC: u8 = 0xB0;
const BUNDLE_LEN: usize = 1 + 32 + 8 + 1;
/// Type byte, sender, recipient, counter.
const HEADER_LEN: usize = 1 + 32 + 32 + 8;

pub struct FakeCipher {
    identity: IdentityKey,
    counter: u64,
    random_state: u64,
    /// Whether the bundles it makes carry a one-time key no session can start from (it still
    /// reports their identity, as a real cipher that missed the defect would).
    unstartable: bool,
    /// (peer, identity) -> whether a message has come in on that session (so we answer normally).
    sessions: HashMap<(String, IdentityKey), bool>,
}

impl FakeCipher {
    pub fn new(seed: u8) -> Self {
        Self {
            identity: IdentityKey([seed; 32]),
            counter: 0,
            random_state: u64::from(seed) << 32 | 0x9E37_79B9,
            unstartable: false,
            sessions: HashMap::new(),
        }
    }

    /// A cipher whose bundles name its identity but cannot start a session.
    pub fn new_unstartable(seed: u8) -> Self {
        Self {
            unstartable: true,
            ..Self::new(seed)
        }
    }

    /// The identity a cipher made with `seed` has.
    pub fn identity_of(seed: u8) -> IdentityKey {
        IdentityKey([seed; 32])
    }

    /// How many (peer, identity) sessions this cipher holds.
    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    /// The plaintext inside a message this cipher family made, without any session (for tests).
    pub fn unmark(message: &[u8]) -> Option<Vec<u8>> {
        let rest = message.get(HEADER_LEN..)?;
        Some(rest.iter().map(|b| b ^ MARK).collect())
    }

    fn next_counter(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0x5C, |acc, b| acc.rotate_left(1) ^ b)
}

impl MessageCipher for FakeCipher {
    fn identity(&self) -> IdentityKey {
        self.identity
    }

    fn random(&mut self, out: &mut [u8]) {
        for byte in out {
            // xorshift64: deterministic, and different on every call.
            self.random_state ^= self.random_state << 13;
            self.random_state ^= self.random_state >> 7;
            self.random_state ^= self.random_state << 17;
            *byte = (self.random_state >> 24) as u8;
        }
    }

    fn new_bundle(&mut self, _peer: &str) -> KeyBundle {
        let one_time = if self.unstartable {
            UNSTARTABLE
        } else {
            self.next_counter()
        };
        let mut bytes = vec![BUNDLE_MAGIC];
        bytes.extend_from_slice(&self.identity.0);
        bytes.extend_from_slice(&one_time.to_be_bytes());
        bytes.push(checksum(&bytes));
        KeyBundle(bytes)
    }

    fn bundle_identity(&self, bundle: &KeyBundle) -> Result<IdentityKey, CipherError> {
        let bytes = &bundle.0;
        if bytes.len() != BUNDLE_LEN
            || bytes[0] != BUNDLE_MAGIC
            || checksum(&bytes[..BUNDLE_LEN - 1]) != bytes[BUNDLE_LEN - 1]
        {
            return Err(CipherError::BadBundle);
        }
        let mut key = [0; 32];
        key.copy_from_slice(&bytes[1..33]);
        Ok(IdentityKey(key))
    }

    fn start_session(
        &mut self,
        peer: &str,
        bundle: &KeyBundle,
    ) -> Result<IdentityKey, CipherError> {
        let identity = self.bundle_identity(bundle)?;
        if bundle.0[33..41] == UNSTARTABLE.to_be_bytes() {
            return Err(CipherError::BadBundle);
        }
        self.sessions
            .entry((peer.to_owned(), identity))
            .or_insert(false);
        Ok(identity)
    }

    fn has_session(&self, peer: &str, identity: &IdentityKey) -> bool {
        self.sessions.contains_key(&(peer.to_owned(), *identity))
    }

    fn encrypt(
        &mut self,
        peer: &str,
        identity: &IdentityKey,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, CipherError> {
        let received = *self
            .sessions
            .get(&(peer.to_owned(), *identity))
            .ok_or(CipherError::NoSession)?;
        let counter = self.next_counter();
        let mut message = vec![u8::from(received)];
        message.extend_from_slice(&self.identity.0);
        message.extend_from_slice(&identity.0);
        message.extend_from_slice(&counter.to_be_bytes());
        message.extend(plaintext.iter().map(|b| b ^ MARK));
        Ok(message)
    }

    fn decrypt(&mut self, peer: &str, message: &[u8]) -> Result<Decrypted, CipherError> {
        if message.len() < HEADER_LEN {
            return Err(CipherError::Undecryptable);
        }
        let mut sender = [0; 32];
        sender.copy_from_slice(&message[1..33]);
        let sender = IdentityKey(sender);
        if message[33..65] != self.identity.0 {
            return Err(CipherError::Undecryptable);
        }
        let key = (peer.to_owned(), sender);
        match message[0] {
            0 => {}
            1 if self.sessions.contains_key(&key) => {}
            _ => return Err(CipherError::Undecryptable),
        }
        self.sessions.insert(key, true);
        Ok(Decrypted {
            plaintext: message[HEADER_LEN..].iter().map(|b| b ^ MARK).collect(),
            sender,
        })
    }

    fn forget(&mut self, peer: &str, identity: &IdentityKey) {
        self.sessions.remove(&(peer.to_owned(), *identity));
    }

    fn rename_peers(&mut self, rename: &mut dyn FnMut(&str) -> String) {
        let mut old: Vec<_> = self.sessions.drain().collect();
        old.sort_by(|a, b| a.0.cmp(&b.0));
        for ((peer, identity), received) in old {
            self.sessions
                .entry((rename(&peer), identity))
                .or_insert(received);
        }
    }

    fn export(&self, _key: &[u8; 32], extra: &[u8]) -> Vec<u8> {
        extra.to_vec()
    }
}
