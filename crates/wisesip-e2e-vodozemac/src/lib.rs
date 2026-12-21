//! The plugin that implements the Core's `MessageCipher` with vodozemac (Olm).
//!
//! This is the only crate allowed to depend on `vodozemac` and its crypto tree (`deny.toml`).

use std::collections::{BTreeMap, HashMap, HashSet};

use vodozemac::{
    Curve25519PublicKey, Ed25519PublicKey, Ed25519SecretKey, Ed25519Signature,
    hazmat::Cipher,
    olm::{Account, AccountPickle, OlmMessage, Session, SessionConfig, SessionPickle},
};
use wisesip_core::{CipherError, Decrypted, IdentityKey, KeyBundle, MessageCipher};

/// Bundle framing: version, Curve25519 identity, Ed25519 key, one-time key, signature.
const BUNDLE_VERSION: u8 = 1;
const BUNDLE_LEN: usize = 1 + 32 + 32 + 32 + 64;
/// What the Ed25519 key signs: this tag, then the three keys.
const BUNDLE_TAG: &[u8] = b"WSBUNDLE1";

/// A bundle once its signature has checked out.
struct ParsedBundle {
    identity: Curve25519PublicKey,
    one_time_key: Curve25519PublicKey,
}

fn bundle_signed_part(identity: &[u8], signing: &[u8], one_time: &[u8]) -> Vec<u8> {
    [BUNDLE_TAG, identity, signing, one_time].concat()
}

fn parse_bundle(bundle: &KeyBundle) -> Result<ParsedBundle, CipherError> {
    let b = bundle.0.as_slice();
    if b.len() != BUNDLE_LEN || b[0] != BUNDLE_VERSION {
        return Err(CipherError::BadBundle);
    }
    let (identity, signing, one_time, signature) = (&b[1..33], &b[33..65], &b[65..97], &b[97..]);
    let signing_key =
        Ed25519PublicKey::from_slice(signing.try_into().map_err(|_| CipherError::BadBundle)?)
            .map_err(|_| CipherError::BadBundle)?;
    let signature = Ed25519Signature::from_slice(signature).map_err(|_| CipherError::BadBundle)?;
    signing_key
        .verify(&bundle_signed_part(identity, signing, one_time), &signature)
        .map_err(|_| CipherError::BadBundle)?;
    let key = |bytes: &[u8]| -> Result<Curve25519PublicKey, CipherError> {
        Curve25519PublicKey::from_slice(bytes).map_err(|_| CipherError::BadBundle)
    };
    Ok(ParsedBundle {
        identity: key(identity)?,
        one_time_key: key(one_time)?,
    })
}

/// Exported blob (version 2 adds the peer each one-time key was issued to): version, salt, AES-256-CBC ciphertext, then a full 32-byte HMAC-SHA-256 over all before it.
const BLOB_VERSION: u8 = 2;
const SALT_LEN: usize = 32;
const MAC_LEN: usize = 32;

/// The keys of one exported blob, all derived from the app's key and the blob's random salt, so no
/// two blobs share an AES key or an IV.
struct Seal {
    cipher: Cipher,
}

impl Seal {
    fn new(key: &[u8; 32], salt: &[u8]) -> Self {
        let blob_key = Cipher::new(key).mac(&[b"WSE2E blob key".as_slice(), salt].concat());
        Self {
            cipher: Cipher::new(&to_array(blob_key.as_bytes())),
        }
    }

    fn tag(&self, version: u8, salt: &[u8], ciphertext: &[u8]) -> [u8; MAC_LEN] {
        to_array(
            self.cipher
                .mac(&[&[version], salt, ciphertext].concat())
                .as_bytes(),
        )
    }

    /// The key of one pickle inside the blob (the account is 0, then each session in order).
    fn item_key(&self, index: u32) -> [u8; 32] {
        to_array(
            self.cipher
                .mac(&[b"WSE2E pickle key".as_slice(), &index.to_be_bytes()].concat())
                .as_bytes(),
        )
    }
}

fn to_array(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    for (to, from) in out.iter_mut().zip(bytes) {
        *to = *from;
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

/// Fills `out` from the OS generator, through vodozemac (the plugin adds no random-number crate).
fn os_random(out: &mut [u8]) {
    for chunk in out.chunks_mut(32) {
        let seed = Ed25519SecretKey::new().to_bytes();
        chunk.copy_from_slice(&seed[..chunk.len()]);
    }
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&u32::try_from(bytes.len()).unwrap_or(u32::MAX).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// A cursor over the authenticated plaintext of a blob; every read is bounds-checked.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], CipherError> {
        if n > self.0.len() {
            return Err(CipherError::BadState);
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Ok(head)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], CipherError> {
        self.take(N)?.try_into().map_err(|_| CipherError::BadState)
    }
    fn u8(&mut self) -> Result<u8, CipherError> {
        Ok(self.array::<1>()?[0])
    }
    fn u32(&mut self) -> Result<u32, CipherError> {
        Ok(u32::from_be_bytes(self.array()?))
    }
    fn u64(&mut self) -> Result<u64, CipherError> {
        Ok(u64::from_be_bytes(self.array()?))
    }
    fn bytes(&mut self) -> Result<&'a [u8], CipherError> {
        let n = usize::try_from(self.u32()?).map_err(|_| CipherError::BadState)?;
        self.take(n)
    }
    fn str(&mut self) -> Result<&'a str, CipherError> {
        std::str::from_utf8(self.bytes()?).map_err(|_| CipherError::BadState)
    }
}

/// Most sessions kept for one (peer, identity); the least recently used is dropped past it.
const MAX_SESSIONS_PER_PAIR: usize = 8;

/// The most peers that hold an unused one-time key at once. Issuing to one more evicts the peer
/// that was issued to longest ago and drops its key from the account, so the state stays bounded.
const ISSUED_MAX: usize = 1000;

/// The unused one-time key issued to each peer, at most one per peer, with the order of issue.
#[derive(Default)]
struct Issued {
    by_peer: HashMap<String, (Curve25519PublicKey, u64)>,
    by_key: HashMap<Curve25519PublicKey, String>,
    /// Issue order: the first entry is the one issued longest ago.
    order: BTreeMap<u64, String>,
    next: u64,
}

impl Issued {
    fn get(&self, peer: &str) -> Option<Curve25519PublicKey> {
        self.by_peer.get(peer).map(|&(key, _)| key)
    }

    fn insert(&mut self, peer: String, key: Curve25519PublicKey) {
        self.remove_peer(&peer);
        self.next += 1;
        self.order.insert(self.next, peer.clone());
        self.by_key.insert(key, peer.clone());
        self.by_peer.insert(peer, (key, self.next));
    }

    fn remove_peer(&mut self, peer: &str) {
        if let Some((key, seq)) = self.by_peer.remove(peer) {
            self.by_key.remove(&key);
            self.order.remove(&seq);
        }
    }

    fn remove_key(&mut self, key: &Curve25519PublicKey) {
        if let Some(peer) = self.by_key.get(key).cloned() {
            self.remove_peer(&peer);
        }
    }

    /// Removes and returns the entry issued longest ago.
    fn pop_oldest(&mut self) -> Option<Curve25519PublicKey> {
        let (_, peer) = self.order.pop_first()?;
        let (key, _) = self.by_peer.remove(&peer)?;
        self.by_key.remove(&key);
        Some(key)
    }

    fn len(&self) -> usize {
        self.by_peer.len()
    }

    /// Peer and key, oldest issue first.
    fn entries(&self) -> impl Iterator<Item = (&String, Curve25519PublicKey)> {
        self.order
            .values()
            .filter_map(|peer| self.by_peer.get(peer).map(|&(key, _)| (peer, key)))
    }
}

/// One Olm session and when it was made and last used to decrypt (ticks of a counter, not time).
struct Slot {
    session: Session,
    created: u64,
    decrypted: Option<u64>,
}

impl Slot {
    fn recency(&self) -> u64 {
        self.decrypted.unwrap_or(self.created)
    }
}

/// An Olm account and its sessions, keyed by (peer, identity).
///
/// More than one session can exist for a pair (both sides may start one at once). Sending uses the
/// one that most recently decrypted a message from the pair, or, if none has, the one created first.
pub struct VodozemacCipher {
    account: Account,
    /// The one-time key last issued to each peer (in a bundle) and not used yet: at most one per
    /// peer. Only that peer may start a session with it, see `decrypt`.
    issued: Issued,
    sessions: HashMap<(String, IdentityKey), Vec<Slot>>,
    clock: u64,
}

impl VodozemacCipher {
    pub fn new() -> Self {
        Self {
            account: Account::new(),
            issued: Issued::default(),
            sessions: HashMap::new(),
            clock: 0,
        }
    }

    /// The id of the session that `encrypt` would use for this pair (for tests and diagnostics).
    pub fn sending_session_id(&self, peer: &str, identity: &IdentityKey) -> Option<String> {
        let slots = self.sessions.get(&(peer.to_owned(), *identity))?;
        Some(slots[sending_index(slots)?].session.session_id())
    }

    fn add_session(
        &mut self,
        peer: &str,
        identity: IdentityKey,
        session: Session,
        decrypted: bool,
    ) {
        self.clock += 1;
        let slots = self
            .sessions
            .entry((peer.to_owned(), identity))
            .or_default();
        if slots.len() >= MAX_SESSIONS_PER_PAIR
            && let Some(oldest) = (0..slots.len()).min_by_key(|&i| slots[i].recency())
        {
            slots.remove(oldest);
        }
        slots.push(Slot {
            session,
            created: self.clock,
            decrypted: decrypted.then_some(self.clock),
        });
    }

    /// Restores what `export` wrote: the cipher and the `extra` bytes sealed with it.
    ///
    /// `WrongKey` when the blob does not authenticate (a wrong key or any changed byte);
    /// `BadState` when it authenticates but does not parse.
    pub fn import(blob: &[u8], key: &[u8; 32]) -> Result<(Self, Vec<u8>), CipherError> {
        let (&version, rest) = blob.split_first().ok_or(CipherError::BadState)?;
        if version != BLOB_VERSION || rest.len() < SALT_LEN + MAC_LEN {
            return Err(CipherError::BadState);
        }
        let (salt, rest) = rest.split_at(SALT_LEN);
        let (ciphertext, tag) = rest.split_at(rest.len() - MAC_LEN);
        let seal = Seal::new(key, salt);
        if !constant_time_eq(&seal.tag(version, salt, ciphertext), tag) {
            return Err(CipherError::WrongKey);
        }
        let plain = seal
            .cipher
            .decrypt(ciphertext)
            .map_err(|_| CipherError::BadState)?;
        let mut reader = Reader(&plain);
        let extra = reader.bytes()?.to_vec();
        let clock = reader.u64()?;
        let account = AccountPickle::from_encrypted(reader.str()?, &seal.item_key(0))
            .map_err(|_| CipherError::BadState)?;
        let mut listed = Vec::new();
        let mut seen = HashSet::new();
        for _ in 0..reader.u32()? {
            let peer = reader.str()?.to_owned();
            let key = Curve25519PublicKey::from_bytes(reader.array()?);
            if !seen.insert(peer.clone()) {
                return Err(CipherError::BadState);
            }
            listed.push((peer, key));
        }
        let mut item = 1u32;
        let mut sessions: HashMap<(String, IdentityKey), Vec<Slot>> = HashMap::new();
        for _ in 0..reader.u32()? {
            let peer = reader.str()?.to_owned();
            let identity = IdentityKey(reader.array()?);
            let mut slots = Vec::new();
            for _ in 0..reader.u32()? {
                let created = reader.u64()?;
                let decrypted = match reader.u8()? {
                    0 => None,
                    1 => Some(reader.u64()?),
                    _ => return Err(CipherError::BadState),
                };
                let pickle = SessionPickle::from_encrypted(reader.str()?, &seal.item_key(item))
                    .map_err(|_| CipherError::BadState)?;
                item = item.checked_add(1).ok_or(CipherError::BadState)?;
                slots.push(Slot {
                    session: Session::from_pickle(pickle),
                    created,
                    decrypted,
                });
            }
            if slots.is_empty() || slots.len() > MAX_SESSIONS_PER_PAIR {
                return Err(CipherError::BadState);
            }
            if sessions.insert((peer, identity), slots).is_some() {
                return Err(CipherError::BadState);
            }
        }
        if !reader.0.is_empty() {
            return Err(CipherError::BadState);
        }
        let mut account = Account::from_pickle(account);
        // Entries come oldest first. One whose key the account no longer holds was used up.
        let mut issued = Issued::default();
        for (peer, key) in listed {
            if account.find_one_time_key(&key).is_some() {
                issued.insert(peer, key);
            }
        }
        while issued.len() > ISSUED_MAX {
            if let Some(key) = issued.pop_oldest() {
                account.remove_one_time_key(key);
            }
        }
        Ok((
            Self {
                account,
                issued,
                sessions,
                clock,
            },
            extra,
        ))
    }
}

/// The slot to send on: the latest to have decrypted, else the first created.
fn sending_index(slots: &[Slot]) -> Option<usize> {
    let latest = (0..slots.len())
        .filter(|&i| slots[i].decrypted.is_some())
        .max_by_key(|&i| slots[i].decrypted);
    latest.or_else(|| (0..slots.len()).min_by_key(|&i| slots[i].created))
}

impl VodozemacCipher {
    /// A session towards the bundle's owner, not stored.
    fn outbound(&self, parsed: &ParsedBundle) -> Result<Session, CipherError> {
        self.account
            .create_outbound_session(
                SessionConfig::version_1(),
                parsed.identity,
                parsed.one_time_key,
            )
            .map_err(|_| CipherError::BadBundle)
    }
}

impl Default for VodozemacCipher {
    fn default() -> Self {
        Self::new()
    }
}

impl MessageCipher for VodozemacCipher {
    fn identity(&self) -> IdentityKey {
        IdentityKey(self.account.curve25519_key().to_bytes())
    }
    fn random(&mut self, out: &mut [u8]) {
        os_random(out);
    }
    fn new_bundle(&mut self, peer: &str) -> KeyBundle {
        let one_time = match self.issued.get(peer) {
            Some(key) => key,
            None => {
                if self.issued.len() >= ISSUED_MAX
                    && let Some(old) = self.issued.pop_oldest()
                {
                    self.account.remove_one_time_key(old);
                }
                let made = self.account.generate_one_time_keys(1);
                // Published, so the account pickle stores each key once.
                self.account.mark_keys_as_published();
                for key in &made.removed {
                    self.issued.remove_key(key);
                }
                let key = made.created[0];
                self.issued.insert(peer.to_owned(), key);
                key
            }
        };
        let keys = self.account.identity_keys();
        let (identity, signing, one_time) = (
            keys.curve25519.to_bytes(),
            *keys.ed25519.as_bytes(),
            one_time.to_bytes(),
        );
        let signature = self
            .account
            .sign(bundle_signed_part(&identity, &signing, &one_time));
        let mut bytes = vec![BUNDLE_VERSION];
        bytes.extend_from_slice(&identity);
        bytes.extend_from_slice(&signing);
        bytes.extend_from_slice(&one_time);
        bytes.extend_from_slice(&signature.to_bytes());
        KeyBundle(bytes)
    }
    fn bundle_identity(&self, bundle: &KeyBundle) -> Result<IdentityKey, CipherError> {
        let parsed = parse_bundle(bundle)?;
        // A one-time key that cannot start a session makes the bundle unusable.
        self.outbound(&parsed)?;
        Ok(IdentityKey(parsed.identity.to_bytes()))
    }
    fn start_session(
        &mut self,
        peer: &str,
        bundle: &KeyBundle,
    ) -> Result<IdentityKey, CipherError> {
        let parsed = parse_bundle(bundle)?;
        let identity = IdentityKey(parsed.identity.to_bytes());
        let session = self.outbound(&parsed)?;
        self.add_session(peer, identity, session, false);
        Ok(identity)
    }
    fn has_session(&self, peer: &str, identity: &IdentityKey) -> bool {
        self.sessions
            .get(&(peer.to_owned(), *identity))
            .is_some_and(|slots| !slots.is_empty())
    }
    fn encrypt(
        &mut self,
        peer: &str,
        identity: &IdentityKey,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, CipherError> {
        let slots = self
            .sessions
            .get_mut(&(peer.to_owned(), *identity))
            .ok_or(CipherError::NoSession)?;
        let index = sending_index(slots).ok_or(CipherError::NoSession)?;
        let (kind, mut bytes) = slots[index]
            .session
            .encrypt(plaintext)
            .map_err(|_| CipherError::BadState)?
            .to_parts();
        bytes.insert(0, u8::try_from(kind).map_err(|_| CipherError::BadState)?);
        Ok(bytes)
    }
    fn decrypt(&mut self, peer: &str, message: &[u8]) -> Result<Decrypted, CipherError> {
        let (kind, body) = message.split_first().ok_or(CipherError::Undecryptable)?;
        let message = OlmMessage::from_parts(usize::from(*kind), body)
            .map_err(|_| CipherError::Undecryptable)?;
        let tick = self.clock + 1;
        match message {
            OlmMessage::PreKey(pre_key) => {
                let identity = IdentityKey(pre_key.identity_key().to_bytes());
                let known = self
                    .sessions
                    .get_mut(&(peer.to_owned(), identity))
                    .and_then(|slots| {
                        slots
                            .iter_mut()
                            .find(|slot| slot.session.session_id() == pre_key.session_id())
                    });
                if let Some(slot) = known {
                    let plaintext = slot
                        .session
                        .decrypt(&OlmMessage::PreKey(pre_key))
                        .map_err(|_| CipherError::Undecryptable)?;
                    slot.decrypted = Some(tick);
                    self.clock = tick;
                    return Ok(Decrypted {
                        plaintext,
                        sender: identity,
                    });
                }
                // Only the peer a one-time key was issued to may start a session with it.
                if self.issued.get(peer) != Some(pre_key.one_time_key()) {
                    return Err(CipherError::Undecryptable);
                }
                let made = self
                    .account
                    .create_inbound_session(
                        SessionConfig::version_1(),
                        pre_key.identity_key(),
                        &pre_key,
                    )
                    .map_err(|_| CipherError::Undecryptable)?;
                self.add_session(peer, identity, made.session, true);
                // The account dropped the key with the session; the peer gets a fresh one next time.
                self.issued.remove_peer(peer);
                Ok(Decrypted {
                    plaintext: made.plaintext,
                    sender: identity,
                })
            }
            normal => {
                // Which session sent it is not on the wire: try the pair's sessions, newest use first.
                let mut order: Vec<(u64, IdentityKey, usize)> = self
                    .sessions
                    .iter()
                    .filter(|((p, _), _)| p == peer)
                    .flat_map(|((_, id), slots)| {
                        slots.iter().enumerate().map(|(i, s)| (s.recency(), *id, i))
                    })
                    .collect();
                order.sort_by_key(|&(recency, ..)| std::cmp::Reverse(recency));
                for (_, identity, index) in order {
                    let Some(slot) = self
                        .sessions
                        .get_mut(&(peer.to_owned(), identity))
                        .and_then(|slots| slots.get_mut(index))
                    else {
                        continue;
                    };
                    if let Ok(plaintext) = slot.session.decrypt(&normal) {
                        slot.decrypted = Some(tick);
                        self.clock = tick;
                        return Ok(Decrypted {
                            plaintext,
                            sender: identity,
                        });
                    }
                }
                Err(CipherError::Undecryptable)
            }
        }
    }
    fn forget(&mut self, peer: &str, identity: &IdentityKey) {
        self.sessions.remove(&(peer.to_owned(), *identity));
    }
    fn rename_peers(&mut self, rename: &mut dyn FnMut(&str) -> String) {
        let mut old: Vec<_> = self.sessions.drain().collect();
        old.sort_by(|a, b| a.0.cmp(&b.0));
        for ((peer, identity), slots) in old {
            self.sessions
                .entry((rename(&peer), identity))
                .or_insert(slots);
        }
        // Oldest issue first; a peer that already holds a key under its new name keeps that one
        // and the other key leaves the account.
        let entries: Vec<(String, Curve25519PublicKey)> = self
            .issued
            .entries()
            .map(|(peer, key)| (peer.clone(), key))
            .collect();
        let mut issued = Issued::default();
        for (peer, key) in entries {
            let peer = rename(&peer);
            if issued.get(&peer).is_some() {
                self.account.remove_one_time_key(key);
            } else {
                issued.insert(peer, key);
            }
        }
        self.issued = issued;
    }
    fn export(&self, key: &[u8; 32], extra: &[u8]) -> Vec<u8> {
        let mut salt = [0u8; SALT_LEN];
        os_random(&mut salt);
        let seal = Seal::new(key, &salt);

        let mut plain = Vec::new();
        put_bytes(&mut plain, extra);
        plain.extend_from_slice(&self.clock.to_be_bytes());
        put_bytes(
            &mut plain,
            self.account.pickle().encrypt(&seal.item_key(0)).as_bytes(),
        );
        plain.extend_from_slice(
            &u32::try_from(self.issued.len())
                .unwrap_or(u32::MAX)
                .to_be_bytes(),
        );
        for (peer, key) in self.issued.entries() {
            put_bytes(&mut plain, peer.as_bytes());
            plain.extend_from_slice(&key.to_bytes());
        }
        let mut item = 1u32;
        plain.extend_from_slice(
            &u32::try_from(self.sessions.len())
                .unwrap_or(u32::MAX)
                .to_be_bytes(),
        );
        for ((peer, identity), slots) in &self.sessions {
            put_bytes(&mut plain, peer.as_bytes());
            plain.extend_from_slice(&identity.0);
            plain.extend_from_slice(&u32::try_from(slots.len()).unwrap_or(u32::MAX).to_be_bytes());
            for slot in slots {
                plain.extend_from_slice(&slot.created.to_be_bytes());
                match slot.decrypted {
                    None => plain.push(0),
                    Some(tick) => {
                        plain.push(1);
                        plain.extend_from_slice(&tick.to_be_bytes());
                    }
                }
                put_bytes(
                    &mut plain,
                    slot.session
                        .pickle()
                        .encrypt(&seal.item_key(item))
                        .as_bytes(),
                );
                item = item.wrapping_add(1);
            }
        }

        let ciphertext = seal.cipher.encrypt(&plain);
        let mut blob = vec![BLOB_VERSION];
        blob.extend_from_slice(&salt);
        blob.extend_from_slice(&ciphertext);
        let tag = seal.tag(BLOB_VERSION, &salt, &ciphertext);
        blob.extend_from_slice(&tag);
        blob
    }
}
