//! The end-to-end chat engine: key exchange and encrypted text over SIP MESSAGE.
//!
//! Sans-IO: the caller feeds it messages, wire outcomes and its clock, and polls its outputs. All
//! crypto goes through [`MessageCipher`]. Nothing here prints plaintext or key material.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::time::{Duration, Instant};

use wisesip_sip::envelope::{base64_decode, base64_encode};

use crate::cipher::{CipherError, IdentityKey, KeyBundle, MessageCipher};
use crate::peer::{normalise_peer, registrar_peer};
use crate::safety::safety_number;

/// The largest wire body a MESSAGE may carry through Asterisk's MessageSend.
pub const E2E_WIRE_MAX: usize = 1024;
/// The largest text (bytes of UTF-8) `send_text` takes: the largest whole number of 4-byte
/// characters whose pre-key message, in the `WSENV/1` envelope, is at most `E2E_WIRE_MAX` bytes
/// (measured over the real cipher by `wisesip-e2e-vodozemac/tests/engine_size.rs`: 1007 bytes for
/// this size, 1027 for 16 more).
pub const E2E_TEXT_MAX: usize = 548;
/// The text a UDP account takes for any account and peer with short names (about 8 characters of
/// user, 15 of domain, 8 of peer): the floor, not the cap. The limit depends on the names: longer
/// ones lower it (see [`E2eEngine::send_text`]), shorter ones raise it, never above
/// [`E2E_TEXT_MAX`]. The first text of a pair is a pre-key message; its MESSAGE
/// and the resend with the digest `Authorization` header (about 320 bytes more) stay within
/// [`UDP_REQUEST_MAX`] (RFC 3261 18.1.1: a request within 200 bytes of the path MTU), measured
/// over the real cipher by `wisesip-e2e-vodozemac/tests/udp_size.rs`. TCP and TLS keep
/// [`E2E_TEXT_MAX`].
pub const E2E_TEXT_MAX_UDP: usize = 192;
/// The largest request, with its headers, that a UDP account sends (RFC 3261 18.1.1).
pub const UDP_REQUEST_MAX: usize = 1300;
/// What a resend (the MESSAGE with the digest authorization header) is, in bytes, besides the
/// names and the body: the headers' fixed text, with `Proxy-Authorization` (a 407 challenge, 6
/// bytes longer than `Authorization`), measured over a real UDP socket by `udp_size.rs`. The
/// realm is counted as the worst case, as long as the domain (see `udp_request_len`). The
/// challenge's nonce and opaque are the lengths Asterisk's are, the local address in `Via` and
/// `Call-ID` is 127.0.0.1's; a longer one (an IPv4 address of 15 characters: 12 bytes more, an
/// IPv6 one: about 60) is not covered. No slack is kept: no test needs one.
const UDP_RESEND_FIXED: usize = 536;
/// A pre-key message's bytes besides the padded plain text (measured over the real cipher; an
/// upper bound: it is 2 more than the real one for short texts).
const PREKEY_FIXED: usize = 155;
/// The `WSENV/1` envelope's bytes around the base64 of the ciphertext (measured).
const ENVELOPE_FIXED: usize = 51;

/// The bytes of the wire body of the first (pre-key) message of a text of `text_len` bytes: the
/// plain text (a 10-byte header and the text) is padded to whole blocks of 16 bytes, and the
/// ciphertext is base64 in the envelope. Checked against the real cipher by `udp_size.rs`.
fn prekey_wire_len(text_len: usize) -> usize {
    let padded = (text_len + 10) / 16 * 16 + 16;
    (PREKEY_FIXED + padded).div_ceil(3) * 4 + ENVELOPE_FIXED
}

/// The bytes of the wire body of a message of `content_type` whose body is `len` bytes: the
/// envelope holds the type and the base64 of the body.
fn enveloped_len(content_type: &str, len: usize) -> usize {
    len.div_ceil(3) * 4 + ENVELOPE_FIXED + content_type.len().saturating_sub(OLM_CONTENT_TYPE.len())
}
/// How long a text waits for the peer's key bundle.
pub const E2E_KEY_TIMEOUT: Duration = Duration::from_secs(10);
/// Content type of a key request and a key bundle.
pub const KEYS_CONTENT_TYPE: &str = "application/vnd.wisesip.keys+json";
/// Content type of an Olm ciphertext.
pub const OLM_CONTENT_TYPE: &str = "application/vnd.wisesip.olm";

/// The sender's id of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct E2eMessageId(pub u64);

/// One message handed to the transport; its outcome comes back as [`E2eEngine::on_wire_outcome`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WireId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum E2eError {
    TooLong,
    EmptyText,
    InvalidPeer,
    KeyChangePending,
    NoSuchIdentity,
}

impl fmt::Display for E2eError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLong => "text too long",
            Self::EmptyText => "empty text",
            Self::InvalidPeer => "invalid peer",
            Self::KeyChangePending => "key change pending",
            Self::NoSuchIdentity => "no such identity",
        })
    }
}

impl std::error::Error for E2eError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum E2eOutput {
    Send {
        wire: WireId,
        to: String,
        content_type: &'static str,
        body: Vec<u8>,
    },
    Event(E2eEvent),
}

#[derive(Clone, PartialEq, Eq)]
pub enum E2eEvent {
    TextReceived {
        from: String,
        message: E2eMessageId,
        text: String,
    },
    Sent {
        message: E2eMessageId,
        status: u16,
    },
    Delivered {
        message: E2eMessageId,
    },
    Failed {
        message: E2eMessageId,
        reason: String,
    },
    PeerTrusted {
        peer: String,
        identity: IdentityKey,
        safety_number: String,
    },
    KeyChanged {
        peer: String,
        identity: IdentityKey,
        safety_number: String,
    },
    Undecryptable {
        from: String,
    },
    StateChanged,
}

/// `Debug` never shows a text.
impl fmt::Debug for E2eEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TextReceived {
                from,
                message,
                text,
            } => f
                .debug_struct("TextReceived")
                .field("from", from)
                .field("message", message)
                .field("text", &format_args!("<{} bytes>", text.len()))
                .finish(),
            Self::Sent { message, status } => f
                .debug_struct("Sent")
                .field("message", message)
                .field("status", status)
                .finish(),
            Self::Delivered { message } => f
                .debug_struct("Delivered")
                .field("message", message)
                .finish(),
            Self::Failed { message, reason } => f
                .debug_struct("Failed")
                .field("message", message)
                .field("reason", reason)
                .finish(),
            Self::PeerTrusted {
                peer,
                identity,
                safety_number,
            } => f
                .debug_struct("PeerTrusted")
                .field("peer", peer)
                .field("identity", identity)
                .field("safety_number", safety_number)
                .finish(),
            Self::KeyChanged {
                peer,
                identity,
                safety_number,
            } => f
                .debug_struct("KeyChanged")
                .field("peer", peer)
                .field("identity", identity)
                .field("safety_number", safety_number)
                .finish(),
            Self::Undecryptable { from } => {
                f.debug_struct("Undecryptable").field("from", from).finish()
            }
            Self::StateChanged => f.write_str("StateChanged"),
        }
    }
}

/// Texts that may wait for one peer's key bundle.
const QUEUE_MAX: usize = 32;
/// Key requests answered a minute over all peers.
const REQUESTS_IN_ALL: usize = 60;
/// Key requests answered a minute for one peer.
const REQUESTS_PER_PEER: usize = 10;
/// Texts we sent that may wait for a receipt; the oldest are forgotten beyond it.
const AWAITING_MAX: usize = 1024;
/// Texts held for one (peer, identity) the app has not decided on; the oldest are dropped beyond it.
const HELD_MAX: usize = 32;
/// Identities of one peer that may await the app's decision at once; the oldest are dropped beyond it.
pub const E2E_PENDING_MAX: usize = 8;
/// The span the rate limits count over.
const RATE_WINDOW: Duration = Duration::from_secs(60);

/// When the last events of a rate-limited kind happened, within `RATE_WINDOW`.
#[derive(Default)]
struct Window(VecDeque<Instant>);

impl Window {
    fn prune(&mut self, now: Instant) {
        while self
            .0
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= RATE_WINDOW)
        {
            self.0.pop_front();
        }
    }
}

/// A text waiting for a session with its peer.
struct Queued {
    id: E2eMessageId,
    text: String,
}

/// Who a text went to: only a receipt from that peer, from that identity, delivers it.
struct Awaiting {
    peer: String,
    identity: IdentityKey,
}

/// An identity of a peer, other than the trusted one, that awaits the app's decision.
struct Change {
    identity: IdentityKey,
    /// The bundle it came in, when it came in a bundle: the session starts when it is accepted.
    bundle: Option<KeyBundle>,
}

/// What a message handed to the transport was.
enum Wire {
    /// A ciphertext carrying the text with this id.
    Text(E2eMessageId),
    /// A delivery receipt.
    Receipt,
}

/// A key request we sent and have not had a bundle for.
struct Pending {
    nonce: [u8; 16],
    sent: Instant,
}

pub struct E2eEngine {
    cipher: Box<dyn MessageCipher>,
    own_domain: String,
    /// The id of the next text we send. The one counter of ids; it is part of the exported state.
    next_message: u64,
    next_wire: u64,
    /// The identity each peer is trusted at: the first one seen, then the one the app accepted.
    trusted: HashMap<String, IdentityKey>,
    /// The other identities each peer has shown, in the order they came, until the app decides.
    changes: HashMap<String, Vec<Change>>,
    /// The texts decrypted from an identity the app has not decided on, in order.
    held: HashMap<(String, IdentityKey), VecDeque<(E2eMessageId, String)>>,
    /// The latest time any call carried, for work the app's decision starts.
    last_now: Option<Instant>,
    pending: HashMap<String, Pending>,
    queues: HashMap<String, VecDeque<Queued>>,
    /// What each wire message in flight was sent for.
    wires: HashMap<WireId, Wire>,
    /// The texts we sent that no receipt has delivered yet.
    awaiting: BTreeMap<E2eMessageId, Awaiting>,
    /// The texts a receipt has delivered (the newest `AWAITING_MAX`): a transport failure that
    /// comes after it says nothing.
    delivered: BTreeSet<E2eMessageId>,
    /// When we answered key requests, over all peers.
    answered: Window,
    /// The same, for each peer that has been answered within the window.
    answered_peers: HashMap<String, Window>,
    /// When we last asked a peer for a bundle because its message did not decrypt, and how often
    /// we asked in all.
    asked_peers: HashMap<String, Instant>,
    asked: Window,
    out: VecDeque<E2eOutput>,
    /// False on a UDP account: its texts are at most [`E2E_TEXT_MAX_UDP`]. Not part of the state.
    reliable: bool,
    /// The length of the account's user name, for the size of a request on UDP. Not part of the state.
    own_user_len: usize,
    /// The rate limits an import brought, until the first call with a clock turns them into windows.
    restored: Option<Limits>,
}

/// The rate limits as ages: how long before the latest call each counted event happened.
#[derive(Clone, Default)]
struct Limits {
    answered: Vec<Duration>,
    answered_peers: Vec<(String, Vec<Duration>)>,
    asked: Vec<Duration>,
    asked_peers: Vec<(String, Duration)>,
}

/// The version byte of the engine's exported state.
const STATE_VERSION: u8 = 1;

fn put_u32(out: &mut Vec<u8>, n: usize) {
    out.extend_from_slice(&u32::try_from(n).unwrap_or(u32::MAX).to_be_bytes());
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    put_u32(out, bytes.len());
    out.extend_from_slice(bytes);
}

/// An age in milliseconds; every age is under `RATE_WINDOW`, so it fits.
fn age_ms(age: Duration) -> u32 {
    u32::try_from(age.as_millis()).unwrap_or(u32::MAX)
}

fn put_ages(out: &mut Vec<u8>, ages: &[Duration]) {
    put_u32(out, ages.len());
    for age in ages {
        out.extend_from_slice(&age_ms(*age).to_be_bytes());
    }
}

/// A cursor over an exported state; every read is bounds-checked and a count is checked against
/// the bytes left before anything is allocated for it.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], CipherError> {
        let (head, tail) = self.0.split_at_checked(n).ok_or(CipherError::BadState)?;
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
    /// A count of items that each take at least `min_item` bytes: more than fit is `BadState`.
    fn count(&mut self, min_item: usize) -> Result<usize, CipherError> {
        let n = usize::try_from(self.u32()?).map_err(|_| CipherError::BadState)?;
        if n > self.0.len() / min_item {
            return Err(CipherError::BadState);
        }
        Ok(n)
    }
    fn age(&mut self) -> Result<Duration, CipherError> {
        let age = Duration::from_millis(u64::from(self.u32()?));
        if age >= RATE_WINDOW {
            return Err(CipherError::BadState);
        }
        Ok(age)
    }
    /// A list of ages, at most `max` long, oldest first.
    fn ages(&mut self, max: usize) -> Result<Vec<Duration>, CipherError> {
        let n = self.count(4)?;
        if n > max {
            return Err(CipherError::BadState);
        }
        let mut ages = Vec::new();
        for _ in 0..n {
            ages.push(self.age()?);
        }
        if ages.windows(2).any(|pair| pair[0] < pair[1]) {
            return Err(CipherError::BadState);
        }
        Ok(ages)
    }
}

const REQUEST_PREFIX: &[u8] = b"{\"v\":1,\"op\":\"request\",\"nonce\":\"";
const BUNDLE_PREFIX: &[u8] = b"{\"v\":1,\"op\":\"bundle\",\"nonce\":\"";
const BUNDLE_MIDDLE: &[u8] = b"\",\"bundle\":\"";
const JSON_END: &[u8] = b"\"}";
/// A base64 text of 16 bytes, padding included.
const NONCE_CHARS: usize = 24;
/// The most a key message may weigh: a bundle is far below it.
const KEYS_BODY_MAX: usize = 2048;

fn nonce_from(text: &[u8]) -> Option<[u8; 16]> {
    let decoded = base64_decode(std::str::from_utf8(text).ok()?).ok()?;
    decoded.try_into().ok()
}

/// The nonce of `{"v":1,"op":"request","nonce":"<base64>"}`, written exactly so.
fn parse_request(body: &[u8]) -> Option<[u8; 16]> {
    let rest = body.strip_prefix(REQUEST_PREFIX)?.strip_suffix(JSON_END)?;
    nonce_from(rest)
}

/// The nonce and bundle of `{"v":1,"op":"bundle","nonce":"<base64>","bundle":"<base64>"}`.
fn parse_bundle(body: &[u8]) -> Option<([u8; 16], Vec<u8>)> {
    let rest = body.strip_prefix(BUNDLE_PREFIX)?.strip_suffix(JSON_END)?;
    let (nonce, rest) = rest.split_at_checked(NONCE_CHARS)?;
    let bundle = rest.strip_prefix(BUNDLE_MIDDLE)?;
    let bundle = base64_decode(std::str::from_utf8(bundle).ok()?).ok()?;
    Some((nonce_from(nonce)?, bundle))
}

fn request_body(nonce: &[u8; 16]) -> Vec<u8> {
    let mut body = REQUEST_PREFIX.to_vec();
    body.extend_from_slice(base64_encode(nonce).as_bytes());
    body.extend_from_slice(JSON_END);
    body
}

fn bundle_body(nonce: &[u8; 16], bundle: &KeyBundle) -> Vec<u8> {
    let mut body = BUNDLE_PREFIX.to_vec();
    body.extend_from_slice(base64_encode(nonce).as_bytes());
    body.extend_from_slice(BUNDLE_MIDDLE);
    body.extend_from_slice(base64_encode(&bundle.0).as_bytes());
    body.extend_from_slice(JSON_END);
    body
}

/// What is inside an Olm message.
enum Inner {
    Text { id: E2eMessageId, text: String },
    Receipt { id: E2eMessageId },
}

const INNER_VERSION: u8 = 1;
const KIND_TEXT: u8 = 1;
const KIND_RECEIPT: u8 = 2;

fn inner_text(id: E2eMessageId, text: &str) -> Vec<u8> {
    let mut plain = vec![INNER_VERSION, KIND_TEXT];
    plain.extend_from_slice(&id.0.to_be_bytes());
    plain.extend_from_slice(text.as_bytes());
    plain
}

fn inner_receipt(id: E2eMessageId) -> Vec<u8> {
    let mut plain = vec![INNER_VERSION, KIND_RECEIPT];
    plain.extend_from_slice(&id.0.to_be_bytes());
    plain
}

/// `None` for a wrong version, an unknown kind, bytes after a receipt or text that is not UTF-8.
fn parse_inner(plain: &[u8]) -> Option<Inner> {
    let (&version, rest) = plain.split_first()?;
    let (&kind, rest) = rest.split_first()?;
    let (id, rest) = rest.split_at_checked(8)?;
    let id = E2eMessageId(u64::from_be_bytes(id.try_into().ok()?));
    match (version, kind) {
        (INNER_VERSION, KIND_TEXT) => Some(Inner::Text {
            id,
            text: String::from_utf8(rest.to_vec()).ok()?,
        }),
        (INNER_VERSION, KIND_RECEIPT) if rest.is_empty() => Some(Inner::Receipt { id }),
        _ => None,
    }
}

/// True when `content_type` (parameters ignored, any case) is `wanted`.
fn is_type(content_type: &str, wanted: &str) -> bool {
    content_type
        .split(';')
        .next()
        .is_some_and(|essence| essence.trim().eq_ignore_ascii_case(wanted))
}

impl E2eEngine {
    pub fn new(cipher: Box<dyn MessageCipher>, own_domain: &str) -> Self {
        Self {
            cipher,
            own_domain: own_domain.to_owned(),
            next_message: 1,
            next_wire: 1,
            trusted: HashMap::new(),
            changes: HashMap::new(),
            held: HashMap::new(),
            last_now: None,
            pending: HashMap::new(),
            queues: HashMap::new(),
            wires: HashMap::new(),
            awaiting: BTreeMap::new(),
            delivered: BTreeSet::new(),
            answered: Window::default(),
            answered_peers: HashMap::new(),
            asked_peers: HashMap::new(),
            asked: Window::default(),
            out: VecDeque::new(),
            reliable: true,
            own_user_len: 0,
            restored: None,
        }
    }

    /// Tells the engine whether its account's transport is reliable (TCP, TLS: the default) or UDP,
    /// where texts are limited to [`E2E_TEXT_MAX_UDP`].
    pub fn set_reliable(&mut self, reliable: bool) {
        self.reliable = reliable;
    }

    /// Tells the engine the account's user name: on UDP a text is refused when the request that
    /// carries it, with the names of the account and of the peer, would pass [`UDP_REQUEST_MAX`].
    pub fn set_own_user(&mut self, user: &str) {
        self.own_user_len = user.len();
    }

    /// The bytes of the largest request a wire body of `wire_len` bytes to `peer` makes on UDP: the
    /// resend with the digest authorization header, for the worst challenge (a 407 whose realm is
    /// the domain). The user appears in it twice, the domain five times (the request line, `From`,
    /// `To`, the digest uri and the realm), the peer's user three times.
    fn udp_request_len(&self, peer: &str, wire_len: usize) -> usize {
        let target = peer
            .split_once('@')
            .map_or(peer.len(), |(user, _)| user.len());
        UDP_RESEND_FIXED + 2 * self.own_user_len + 5 * self.own_domain.len() + 3 * target + wire_len
    }

    /// Whether a request that carries a body of `body_len` bytes of `content_type` to `peer` would
    /// pass [`UDP_REQUEST_MAX`] on a UDP account. Every request the engine sends is checked by it.
    fn too_large_for_udp(&self, peer: &str, content_type: &str, body_len: usize) -> bool {
        !self.reliable
            && self.udp_request_len(peer, enveloped_len(content_type, body_len)) > UDP_REQUEST_MAX
    }

    /// Takes a text for `to`: it goes out at once on a session with the peer's trusted identity,
    /// else it waits for the peer's key bundle.
    pub fn send_text(
        &mut self,
        now: Instant,
        to: &str,
        text: &str,
    ) -> Result<E2eMessageId, E2eError> {
        self.expire(now);
        let peer = registrar_peer(to, &self.own_domain)?;
        if text.is_empty() {
            return Err(E2eError::EmptyText);
        }
        if text.len() > E2E_TEXT_MAX
            || (!self.reliable
                && self.udp_request_len(&peer, prekey_wire_len(text.len())) > UDP_REQUEST_MAX)
        {
            return Err(E2eError::TooLong);
        }
        if self.changes.contains_key(&peer) {
            return Err(E2eError::KeyChangePending);
        }
        let id = E2eMessageId(self.next_message);
        self.next_message += 1;
        // A text never overtakes the texts that wait for this peer's bundle: with a queue, it joins it.
        let session = self
            .trusted
            .get(&peer)
            .copied()
            .filter(|identity| self.cipher.has_session(&peer, identity))
            .filter(|_| self.queues.get(&peer).is_none_or(VecDeque::is_empty));
        match session {
            Some(identity) => self.send_encrypted(&peer, &identity, id, text),
            None => {
                // The text is not saved, but its id is spent: the next save must not issue it again.
                self.event(E2eEvent::StateChanged);
                let queue = self.queues.entry(peer.clone()).or_default();
                if queue.len() >= QUEUE_MAX {
                    self.event(E2eEvent::Failed {
                        message: id,
                        reason: "queue full".into(),
                    });
                    return Ok(id);
                }
                queue.push_back(Queued {
                    id,
                    text: text.to_owned(),
                });
                self.request_keys(now, &peer);
            }
        }
        Ok(id)
    }

    /// A MESSAGE that passed the registrar source check, from `from` (its `From`, in any form
    /// `normalise_peer` takes). Its sender is named `user@<own domain>` whatever host the `From`
    /// names, so requests, bundles, receipts and trust all use one name per registrar user.
    pub fn on_message(&mut self, now: Instant, from: &str, content_type: &str, body: &[u8]) {
        self.expire(now);
        let Ok(peer) = registrar_peer(from, &self.own_domain) else {
            tracing::debug!("e2e: message from an address that names no peer, dropped");
            return;
        };
        if is_type(content_type, KEYS_CONTENT_TYPE) {
            if body.len() > KEYS_BODY_MAX {
                tracing::debug!("e2e: oversize key message dropped");
            } else if let Some(nonce) = parse_request(body) {
                self.answer_request(now, &peer, &nonce);
            } else if let Some((nonce, bundle)) = parse_bundle(body) {
                self.take_bundle(&peer, &nonce, &KeyBundle(bundle));
            } else {
                tracing::debug!("e2e: malformed key message dropped");
            }
        } else if is_type(content_type, OLM_CONTENT_TYPE) {
            self.take_ciphertext(now, &peer, body);
        }
    }

    /// The outcome of a `Send`: the PBX took it (the status of its 2xx) or it failed.
    pub fn on_wire_outcome(&mut self, wire: WireId, outcome: Result<u16, (Option<u16>, String)>) {
        let message = match self.wires.remove(&wire) {
            Some(Wire::Text(message)) => {
                if outcome.is_err() {
                    if self.delivered.contains(&message) {
                        // The receipt came first (the far end has the text): nothing to report.
                        return;
                    }
                    // Failed is final: a late receipt does not turn it into Delivered.
                    self.awaiting.remove(&message);
                }
                message
            }
            Some(Wire::Receipt) => {
                if let Err((status, _)) = outcome {
                    // Not retried: the sender simply sees no `Delivered`.
                    tracing::debug!(?status, "e2e: a delivery receipt was not sent");
                }
                return;
            }
            None => return,
        };
        self.push(E2eOutput::Event(match outcome {
            Ok(status) => E2eEvent::Sent { message, status },
            Err((_, reason)) => E2eEvent::Failed { message, reason },
        }));
    }

    /// Lets time pass: a text whose peer sent no bundle within `E2E_KEY_TIMEOUT` fails.
    pub fn tick(&mut self, now: Instant) {
        self.expire(now);
    }

    fn expire(&mut self, now: Instant) {
        self.anchor_limits(now);
        self.last_now = Some(self.last_now.map_or(now, |last| last.max(now)));
        let mut late: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, p)| now.saturating_duration_since(p.sent) >= E2E_KEY_TIMEOUT)
            .map(|(peer, _)| peer.clone())
            .collect();
        late.sort();
        for peer in late {
            self.pending.remove(&peer);
            for Queued { id, .. } in self.queues.remove(&peer).unwrap_or_default() {
                self.event(E2eEvent::Failed {
                    message: id,
                    reason: "no key bundle".into(),
                });
            }
        }
    }

    pub fn poll_output(&mut self) -> Option<E2eOutput> {
        self.out.pop_front()
    }

    fn push(&mut self, output: E2eOutput) {
        self.out.push_back(output);
    }

    fn event(&mut self, event: E2eEvent) {
        self.push(E2eOutput::Event(event));
    }

    fn send_wire(&mut self, to: &str, content_type: &'static str, body: Vec<u8>) -> WireId {
        let wire = WireId(self.next_wire);
        self.next_wire += 1;
        self.push(E2eOutput::Send {
            wire,
            to: to.to_owned(),
            content_type,
            body,
        });
        wire
    }

    /// Sends one key request to `peer` unless one is out already.
    fn request_keys(&mut self, now: Instant, peer: &str) {
        if self.pending.contains_key(peer) {
            return;
        }
        let mut nonce = [0u8; 16];
        self.cipher.random(&mut nonce);
        let body = request_body(&nonce);
        if self.too_large_for_udp(peer, KEYS_CONTENT_TYPE, body.len()) {
            tracing::debug!("e2e: a key request too large for a UDP request not sent");
            return;
        }
        self.pending
            .insert(peer.to_owned(), Pending { nonce, sent: now });
        self.send_wire(peer, KEYS_CONTENT_TYPE, body);
    }

    /// The peer may have lost its state: ask for a new bundle, at most once a minute per peer and
    /// `REQUESTS_IN_ALL` a minute in all (the From of a message is not proof of who sent it).
    fn ask_after_undecryptable(&mut self, now: Instant, peer: &str) {
        self.asked.prune(now);
        self.asked_peers
            .retain(|_, at| now.saturating_duration_since(*at) < RATE_WINDOW);
        if self.asked_peers.contains_key(peer)
            || self.pending.contains_key(peer)
            || self.asked.0.len() >= REQUESTS_IN_ALL
        {
            return;
        }
        self.asked.0.push_back(now);
        self.asked_peers.insert(peer.to_owned(), now);
        // The limits are part of the saved state: saved before the request goes out.
        self.event(E2eEvent::StateChanged);
        self.request_keys(now, peer);
    }

    fn answer_request(&mut self, now: Instant, peer: &str, nonce: &[u8; 16]) {
        self.answered.prune(now);
        self.answered_peers.retain(|_, window| {
            window.prune(now);
            !window.0.is_empty()
        });
        let of_peer = self.answered_peers.get(peer).map_or(0, |w| w.0.len());
        if self.answered.0.len() >= REQUESTS_IN_ALL || of_peer >= REQUESTS_PER_PEER {
            tracing::warn!("e2e: key request over the limit dropped");
            return;
        }
        self.answered.0.push_back(now);
        self.answered_peers
            .entry(peer.to_owned())
            .or_default()
            .0
            .push_back(now);
        let bundle = self.cipher.new_bundle(peer);
        self.event(E2eEvent::StateChanged);
        let body = bundle_body(nonce, &bundle);
        // On UDP a bundle whose request would pass the limit is not sent: the asker's text fails
        // with "no key bundle" rather than a datagram that a path may drop.
        if self.too_large_for_udp(peer, KEYS_CONTENT_TYPE, body.len()) {
            tracing::debug!("e2e: a key bundle too large for a UDP request not sent");
            return;
        }
        self.send_wire(peer, KEYS_CONTENT_TYPE, body);
        // A peer we trust that asks for our bundle may have lost its state: ask for its bundle in
        // turn, so a new identity of it surfaces as a key change here (at the same limits).
        if self.trusted.contains_key(peer) {
            self.ask_after_undecryptable(now, peer);
        }
    }

    fn take_bundle(&mut self, peer: &str, nonce: &[u8; 16], bundle: &KeyBundle) {
        // Only the bundle that answers our request: its nonce is one we made for this peer.
        if self.pending.get(peer).is_none_or(|p| p.nonce != *nonce) {
            tracing::debug!("e2e: key bundle nobody asked for dropped");
            return;
        }
        let Ok(offered) = self.cipher.bundle_identity(bundle) else {
            tracing::debug!("e2e: bad key bundle dropped");
            return;
        };
        let known = self.trusted.get(peer).copied();
        if known.is_some_and(|trusted| trusted != offered) {
            // A different identity: no session until the app accepts it; the texts keep waiting.
            self.pending.remove(peer);
            if self.add_change(peer, offered, Some(bundle.clone())) {
                self.event(E2eEvent::StateChanged);
                self.announce_change(peer, offered);
            }
            return;
        }
        // The pinned identity may have a session already (its pre-key message made one): keep it.
        let identity = if known == Some(offered) && self.cipher.has_session(peer, &offered) {
            offered
        } else if let Ok(identity) = self.cipher.start_session(peer, bundle) {
            identity
        } else {
            tracing::debug!("e2e: bad key bundle dropped");
            return;
        };
        self.pending.remove(peer);
        // While the app has a decision to make, the texts wait for it.
        let queued = if self.changes.contains_key(peer) {
            VecDeque::new()
        } else {
            self.queues.remove(peer).unwrap_or_default()
        };
        if known.is_none() {
            self.trusted.insert(peer.to_owned(), identity);
            self.event(E2eEvent::StateChanged);
            self.announce_trust(peer, identity);
        } else if queued.is_empty() {
            self.event(E2eEvent::StateChanged);
        }
        for Queued { id, text } in queued {
            self.send_encrypted(peer, &identity, id, &text);
        }
    }

    /// Our safety number with `identity`.
    fn number_with(&self, identity: &IdentityKey) -> String {
        safety_number(&self.cipher.identity(), identity)
    }

    /// Tells the app the first identity of `peer` is trusted.
    fn announce_trust(&mut self, peer: &str, identity: IdentityKey) {
        let safety_number = self.number_with(&identity);
        self.event(E2eEvent::PeerTrusted {
            peer: peer.to_owned(),
            identity,
            safety_number,
        });
    }

    /// Tells the app `identity` is not the one it trusts for `peer`.
    fn announce_change(&mut self, peer: &str, identity: IdentityKey) {
        let safety_number = self.number_with(&identity);
        self.event(E2eEvent::KeyChanged {
            peer: peer.to_owned(),
            identity,
            safety_number,
        });
    }

    /// Notes `identity` as awaiting the app's decision; true when it was not noted before.
    fn add_change(&mut self, peer: &str, identity: IdentityKey, bundle: Option<KeyBundle>) -> bool {
        let list = self.changes.entry(peer.to_owned()).or_default();
        if list.iter().any(|change| change.identity == identity) {
            return false;
        }
        list.push(Change { identity, bundle });
        if list.len() > E2E_PENDING_MAX {
            let dropped = list.remove(0).identity;
            self.cipher.forget(peer, &dropped);
            self.held.remove(&(peer.to_owned(), dropped));
        }
        true
    }

    fn hold(&mut self, peer: &str, identity: IdentityKey, id: E2eMessageId, text: String) {
        let held = self.held.entry((peer.to_owned(), identity)).or_default();
        held.push_back((id, text));
        if held.len() > HELD_MAX {
            held.pop_front();
        }
    }

    /// The app trusts `identity`, one of those `peer` showed after the first: its held texts are
    /// raised with their receipts and the texts that wait go out to it.
    pub fn accept_identity(&mut self, peer: &str, identity: &IdentityKey) -> Result<(), E2eError> {
        let peer = registrar_peer(peer, &self.own_domain)?;
        let change = self.take_change(&peer, identity)?;
        if !self.cipher.has_session(&peer, identity) {
            let started = change
                .bundle
                .and_then(|bundle| self.cipher.start_session(&peer, &bundle).ok());
            if started != Some(*identity) {
                self.held.remove(&(peer.clone(), *identity));
                // No decision is left for the texts that waited on this identity: they fail.
                if !self.changes.contains_key(&peer) {
                    for Queued { id, .. } in self.queues.remove(&peer).unwrap_or_default() {
                        self.event(E2eEvent::Failed {
                            message: id,
                            reason: "no session with the new key".into(),
                        });
                    }
                }
                self.event(E2eEvent::StateChanged);
                return Err(E2eError::NoSuchIdentity);
            }
        }
        if let Some(old) = self.trusted.insert(peer.clone(), *identity)
            && old != *identity
        {
            self.cipher.forget(&peer, &old);
        }
        self.event(E2eEvent::StateChanged);
        let held = self
            .held
            .remove(&(peer.clone(), *identity))
            .unwrap_or_default();
        for (id, text) in held {
            self.event(E2eEvent::TextReceived {
                from: peer.clone(),
                message: id,
                text,
            });
            self.send_receipt(&peer, identity, id);
        }
        self.pending.remove(&peer);
        for Queued { id, text } in self.queues.remove(&peer).unwrap_or_default() {
            self.send_encrypted(&peer, identity, id, &text);
        }
        Ok(())
    }

    /// The app does not trust `identity`: its held texts are dropped and its sessions forgotten;
    /// the identity trusted before stays, and sending to `peer` goes to it again.
    pub fn reject_identity(&mut self, peer: &str, identity: &IdentityKey) -> Result<(), E2eError> {
        let peer = registrar_peer(peer, &self.own_domain)?;
        self.take_change(&peer, identity)?;
        self.held.remove(&(peer.clone(), *identity));
        self.cipher.forget(&peer, identity);
        self.event(E2eEvent::StateChanged);
        if !self.changes.contains_key(&peer) && self.queues.contains_key(&peer) {
            let trusted = self.trusted.get(&peer).copied();
            match trusted.filter(|t| self.cipher.has_session(&peer, t)) {
                Some(trusted) => {
                    for Queued { id, text } in self.queues.remove(&peer).unwrap_or_default() {
                        self.send_encrypted(&peer, &trusted, id, &text);
                    }
                }
                None => {
                    if let Some(now) = self.last_now {
                        self.request_keys(now, &peer);
                    }
                }
            }
        }
        Ok(())
    }

    /// The safety number with the identity trusted for `peer`.
    pub fn safety_number(&self, peer: &str) -> Option<String> {
        let peer = registrar_peer(peer, &self.own_domain).ok()?;
        self.trusted
            .get(&peer)
            .map(|identity| self.number_with(identity))
    }

    /// The state to save: the cipher's export with the engine's own state inside it (see
    /// `encode_state`). Texts that wait for a key or for the app's decision are not part of it.
    pub fn export(&self, key: &[u8; 32]) -> Vec<u8> {
        self.cipher.export(key, &self.encode_state())
    }

    /// An engine restored from `extra`, the bytes the cipher's own import gave back for a blob of
    /// `export`. Anything malformed is `BadState`.
    ///
    /// Every identity that awaited the app's decision when the state was saved is raised again as
    /// `KeyChanged` (peers in order, each peer's identities in the order they came).
    ///
    /// The rate limits come back as ages, counted from the first call that carries a clock; the
    /// time the app was down does not count, so an import never loosens a limit.
    pub fn import(
        cipher: Box<dyn MessageCipher>,
        extra: &[u8],
        own_domain: &str,
    ) -> Result<Self, CipherError> {
        let mut engine = Self::new(cipher, own_domain);
        engine.decode_state(extra)?;
        // The identities that await a decision are raised again, so the app can rebuild what it
        // keeps of them (its map from safety number to identity). The state is already saved.
        let mut peers: Vec<String> = engine.changes.keys().cloned().collect();
        peers.sort();
        for peer in peers {
            let identities: Vec<IdentityKey> =
                engine.changes[&peer].iter().map(|c| c.identity).collect();
            for identity in identities {
                engine.announce_change(&peer, identity);
            }
        }
        Ok(engine)
    }

    /// The engine's own state, version 1, all numbers big-endian, in this order: the version byte;
    /// the next message id (u64); the trusted identities (count, then peer and 32-byte identity);
    /// the identities that await a decision (count of peers; per peer its address, a count, then
    /// per identity its 32 bytes, a flag and, when 1, its key bundle); the rate limits as ages in
    /// milliseconds (key requests answered: all, then per peer; key requests we made after a
    /// message that did not decrypt: all, then per peer). A string or byte run has a u32 length.
    fn encode_state(&self) -> Vec<u8> {
        let mut out = vec![STATE_VERSION];
        out.extend_from_slice(&self.next_message.to_be_bytes());
        let mut trusted: Vec<_> = self.trusted.iter().collect();
        trusted.sort_by(|a, b| a.0.cmp(b.0));
        put_u32(&mut out, trusted.len());
        for (peer, identity) in trusted {
            put_bytes(&mut out, peer.as_bytes());
            out.extend_from_slice(&identity.0);
        }
        let mut changes: Vec<_> = self.changes.iter().collect();
        changes.sort_by(|a, b| a.0.cmp(b.0));
        put_u32(&mut out, changes.len());
        for (peer, list) in changes {
            put_bytes(&mut out, peer.as_bytes());
            put_u32(&mut out, list.len());
            for change in list {
                out.extend_from_slice(&change.identity.0);
                match &change.bundle {
                    None => out.push(0),
                    Some(bundle) => {
                        out.push(1);
                        put_bytes(&mut out, &bundle.0);
                    }
                }
            }
        }
        let limits = self.limits_now();
        put_ages(&mut out, &limits.answered);
        put_u32(&mut out, limits.answered_peers.len());
        for (peer, ages) in &limits.answered_peers {
            put_bytes(&mut out, peer.as_bytes());
            put_ages(&mut out, ages);
        }
        put_ages(&mut out, &limits.asked);
        put_u32(&mut out, limits.asked_peers.len());
        for (peer, age) in &limits.asked_peers {
            put_bytes(&mut out, peer.as_bytes());
            out.extend_from_slice(&age_ms(*age).to_be_bytes());
        }
        out
    }

    /// The rate limits as ages at the latest time any call carried (the ages of an imported engine
    /// that has seen no clock yet are the ones it was given). Sorted, so an export is repeatable.
    fn limits_now(&self) -> Limits {
        if let Some(restored) = &self.restored {
            return restored.clone();
        }
        let Some(now) = self.last_now else {
            return Limits::default();
        };
        let ages = |window: &Window| -> Vec<Duration> {
            // Oldest first, whatever order a clock that went back put them in.
            let mut ages: Vec<Duration> = window
                .0
                .iter()
                .map(|at| now.saturating_duration_since(*at))
                .filter(|age| *age < RATE_WINDOW)
                .collect();
            ages.sort_by(|a, b| b.cmp(a));
            ages
        };
        let mut answered_peers: Vec<(String, Vec<Duration>)> = self
            .answered_peers
            .iter()
            .map(|(peer, window)| (peer.clone(), ages(window)))
            .filter(|(_, ages)| !ages.is_empty())
            .collect();
        answered_peers.sort();
        let mut asked_peers: Vec<(String, Duration)> = self
            .asked_peers
            .iter()
            .map(|(peer, at)| (peer.clone(), now.saturating_duration_since(*at)))
            .filter(|(_, age)| *age < RATE_WINDOW)
            .collect();
        asked_peers.sort();
        Limits {
            answered: ages(&self.answered),
            answered_peers,
            asked: ages(&self.asked),
            asked_peers,
        }
    }

    fn decode_state(&mut self, extra: &[u8]) -> Result<(), CipherError> {
        let mut r = Reader(extra);
        if r.u8()? != STATE_VERSION {
            return Err(CipherError::BadState);
        }
        let next_message = r.u64()?;
        if next_message == 0 || next_message == u64::MAX {
            return Err(CipherError::BadState);
        }
        let peer = |r: &mut Reader<'_>, domain: &str| -> Result<String, CipherError> {
            let peer = r.str()?;
            match normalise_peer(peer, domain) {
                Ok(normal) if normal == peer => Ok(normal),
                _ => Err(CipherError::BadState),
            }
        };
        let mut trusted = HashMap::new();
        for _ in 0..r.count(4 + 32)? {
            let name = peer(&mut r, &self.own_domain)?;
            if trusted.insert(name, IdentityKey(r.array()?)).is_some() {
                return Err(CipherError::BadState);
            }
        }
        let mut changes = HashMap::new();
        for _ in 0..r.count(4 + 4)? {
            let name = peer(&mut r, &self.own_domain)?;
            let n = r.count(32 + 1)?;
            if n == 0 || n > E2E_PENDING_MAX {
                return Err(CipherError::BadState);
            }
            let mut list: Vec<Change> = Vec::new();
            for _ in 0..n {
                let identity = IdentityKey(r.array()?);
                let bundle = match r.u8()? {
                    0 => None,
                    1 => {
                        let bytes = r.bytes()?;
                        if bytes.len() > KEYS_BODY_MAX {
                            return Err(CipherError::BadState);
                        }
                        Some(KeyBundle(bytes.to_vec()))
                    }
                    _ => return Err(CipherError::BadState),
                };
                if list.iter().any(|c| c.identity == identity) {
                    return Err(CipherError::BadState);
                }
                list.push(Change { identity, bundle });
            }
            if changes.insert(name, list).is_some() {
                return Err(CipherError::BadState);
            }
        }
        let mut limits = Limits {
            answered: r.ages(REQUESTS_IN_ALL)?,
            ..Limits::default()
        };
        for _ in 0..r.count(4 + 4)?.min(REQUESTS_IN_ALL + 1) {
            let name = peer(&mut r, &self.own_domain)?;
            limits
                .answered_peers
                .push((name, r.ages(REQUESTS_PER_PEER)?));
        }
        limits.asked = r.ages(REQUESTS_IN_ALL)?;
        for _ in 0..r.count(4 + 4)?.min(REQUESTS_IN_ALL + 1) {
            let name = peer(&mut r, &self.own_domain)?;
            limits.asked_peers.push((name, r.age()?));
        }
        if !r.0.is_empty()
            || limits.answered_peers.len() > REQUESTS_IN_ALL
            || limits.asked_peers.len() > REQUESTS_IN_ALL
        {
            return Err(CipherError::BadState);
        }
        self.next_message = next_message;
        self.rekey(trusted, changes, &mut limits);
        self.restored = Some(limits);
        Ok(())
    }

    /// Takes the peers of an imported state to the names this account gives them: every key
    /// becomes `registrar_peer(key, own domain)`, in the engine's maps, the limits and the
    /// cipher's sessions and issued keys. A state saved under another domain (or by a build that
    /// kept the host a sender spelled) would otherwise leave every peer under a name nothing reads
    /// any more, and the next identity to answer for each would be trusted silently.
    ///
    /// When several stored keys collapse to one peer, the first in key order keeps its trust; a
    /// different identity of the same user is raised as a pending key change, never trusted.
    fn rekey(
        &mut self,
        stored_trusted: HashMap<String, IdentityKey>,
        stored_changes: HashMap<String, Vec<Change>>,
        limits: &mut Limits,
    ) {
        let domain = self.own_domain.clone();
        let rename = move |stored: &str| {
            registrar_peer(stored, &domain).unwrap_or_else(|_| stored.to_owned())
        };
        let mut trusted: HashMap<String, IdentityKey> = HashMap::new();
        let mut collapsed: Vec<(String, IdentityKey)> = Vec::new();
        let mut stored: Vec<_> = stored_trusted.into_iter().collect();
        stored.sort_by(|a, b| a.0.cmp(&b.0));
        for (old, identity) in stored {
            let peer = rename(&old);
            match trusted.get(&peer) {
                None => {
                    trusted.insert(peer, identity);
                }
                Some(first) if *first == identity => {}
                Some(_) => collapsed.push((peer, identity)),
            }
        }
        let mut changes: HashMap<String, Vec<Change>> = HashMap::new();
        let mut stored: Vec<_> = stored_changes.into_iter().collect();
        stored.sort_by(|a, b| a.0.cmp(&b.0));
        let later = collapsed.into_iter().map(|(peer, identity)| {
            (
                peer,
                vec![Change {
                    identity,
                    bundle: None,
                }],
            )
        });
        let renamed: Vec<_> = stored
            .into_iter()
            .map(|(old, list)| (rename(&old), list))
            .chain(later)
            .collect();
        for (peer, list) in renamed {
            for change in list {
                let known = changes
                    .get(&peer)
                    .is_some_and(|l| l.iter().any(|c| c.identity == change.identity));
                if known || trusted.get(&peer) == Some(&change.identity) {
                    continue;
                }
                let list = changes.entry(peer.clone()).or_default();
                list.push(change);
                if list.len() > E2E_PENDING_MAX {
                    list.remove(0);
                }
            }
        }
        self.trusted = trusted;
        self.changes = changes;

        let mut answered: HashMap<String, Vec<Duration>> = HashMap::new();
        for (old, ages) in std::mem::take(&mut limits.answered_peers) {
            answered.entry(rename(&old)).or_default().extend(ages);
        }
        limits.answered_peers = answered
            .into_iter()
            .map(|(peer, mut ages)| {
                // The youngest ages are the ones that still count against the limit.
                ages.sort();
                ages.truncate(REQUESTS_PER_PEER);
                (peer, ages)
            })
            .collect();
        limits.answered_peers.sort();
        let mut asked: HashMap<String, Duration> = HashMap::new();
        for (old, age) in std::mem::take(&mut limits.asked_peers) {
            let slot = asked.entry(rename(&old)).or_insert(age);
            *slot = (*slot).min(age);
        }
        limits.asked_peers = asked.into_iter().collect();
        limits.asked_peers.sort();
        self.cipher.rename_peers(&mut |stored| rename(stored));
    }

    /// Turns the ages of an import into instants, now that a clock has been seen.
    fn anchor_limits(&mut self, now: Instant) {
        let Some(limits) = self.restored.take() else {
            return;
        };
        let at = |age: Duration| now.checked_sub(age).unwrap_or(now);
        let window = |ages: &[Duration]| {
            let mut times: Vec<Instant> = ages.iter().map(|age| at(*age)).collect();
            times.sort();
            Window(times.into())
        };
        self.answered = window(&limits.answered);
        self.answered_peers = limits
            .answered_peers
            .iter()
            .map(|(peer, ages)| (peer.clone(), window(ages)))
            .collect();
        self.asked = window(&limits.asked);
        self.asked_peers = limits
            .asked_peers
            .iter()
            .map(|(peer, age)| (peer.clone(), at(*age)))
            .collect();
    }

    /// Removes `identity` from those of `peer` that await a decision.
    fn take_change(&mut self, peer: &str, identity: &IdentityKey) -> Result<Change, E2eError> {
        let list = self.changes.get_mut(peer).ok_or(E2eError::NoSuchIdentity)?;
        let at = list
            .iter()
            .position(|change| change.identity == *identity)
            .ok_or(E2eError::NoSuchIdentity)?;
        let change = list.remove(at);
        if list.is_empty() {
            self.changes.remove(peer);
        }
        Ok(change)
    }

    fn send_encrypted(&mut self, peer: &str, identity: &IdentityKey, id: E2eMessageId, text: &str) {
        match self.cipher.encrypt(peer, identity, &inner_text(id, text)) {
            Ok(body) => {
                // The ratchet moved: the state is saved before the ciphertext leaves.
                self.event(E2eEvent::StateChanged);
                let wire = self.send_wire(peer, OLM_CONTENT_TYPE, body);
                self.wires.insert(wire, Wire::Text(id));
                self.awaiting.insert(
                    id,
                    Awaiting {
                        peer: peer.to_owned(),
                        identity: *identity,
                    },
                );
                while self.awaiting.len() > AWAITING_MAX {
                    self.awaiting.pop_first();
                }
            }
            Err(error) => self.event(E2eEvent::Failed {
                message: id,
                reason: format!("encryption failed: {error}"),
            }),
        }
    }

    /// Answers a text we showed with a receipt carrying the sender's id. A receipt gets none.
    fn send_receipt(&mut self, peer: &str, identity: &IdentityKey, id: E2eMessageId) {
        match self.cipher.encrypt(peer, identity, &inner_receipt(id)) {
            Ok(body) => {
                self.event(E2eEvent::StateChanged);
                // On UDP a receipt whose request would pass the limit is not sent: the sender's
                // text stays "sent", never "delivered" (the session may predate the UDP account).
                if self.too_large_for_udp(peer, OLM_CONTENT_TYPE, body.len()) {
                    tracing::debug!("e2e: a delivery receipt too large for a UDP request not sent");
                    return;
                }
                let wire = self.send_wire(peer, OLM_CONTENT_TYPE, body);
                self.wires.insert(wire, Wire::Receipt);
            }
            Err(error) => tracing::debug!(%error, "e2e: a delivery receipt could not be made"),
        }
    }

    /// A receipt delivers the text it names once, and only from the peer and identity it went to.
    fn take_receipt(&mut self, peer: &str, identity: &IdentityKey, id: E2eMessageId) {
        let matches = self
            .awaiting
            .get(&id)
            .is_some_and(|a| a.peer == peer && a.identity == *identity);
        if matches {
            self.awaiting.remove(&id);
            self.delivered.insert(id);
            while self.delivered.len() > AWAITING_MAX {
                self.delivered.pop_first();
            }
            self.event(E2eEvent::Delivered { message: id });
        } else {
            tracing::debug!("e2e: a receipt that delivers nothing ignored");
        }
    }

    fn take_ciphertext(&mut self, now: Instant, peer: &str, body: &[u8]) {
        let Ok(decrypted) = self.cipher.decrypt(peer, body) else {
            self.event(E2eEvent::Undecryptable {
                from: peer.to_owned(),
            });
            self.ask_after_undecryptable(now, peer);
            return;
        };
        let sender = decrypted.sender;
        let known = self.trusted.get(peer).copied();
        let inner = parse_inner(&decrypted.plaintext);
        let Some(inner) = inner else {
            // A frame that is no text and no receipt pins no identity and starts no decision.
            if known != Some(sender) {
                self.cipher.forget(peer, &sender);
            }
            self.event(E2eEvent::StateChanged);
            self.event(E2eEvent::Undecryptable {
                from: peer.to_owned(),
            });
            return;
        };
        // The state changes first; StateChanged tells the app to save it, and only then is the
        // change shown, so the app saves a pin before it shows it.
        let mut shown: Option<bool> = None;
        match known {
            None => {
                self.trusted.insert(peer.to_owned(), sender);
                shown = Some(true);
            }
            Some(trusted) if trusted != sender => {
                if self.add_change(peer, sender, None) {
                    shown = Some(false);
                }
            }
            Some(_) => {}
        }
        self.event(E2eEvent::StateChanged);
        match shown {
            Some(true) => self.announce_trust(peer, sender),
            Some(false) => self.announce_change(peer, sender),
            None => {}
        }
        if known.is_some_and(|trusted| trusted != sender) {
            // Not the identity the app trusts: its text waits for the app's decision, unanswered.
            match inner {
                Inner::Text { id, text } => self.hold(peer, sender, id, text),
                Inner::Receipt { .. } => {
                    tracing::debug!("e2e: a receipt from an undecided identity ignored");
                }
            }
            return;
        }
        match inner {
            Inner::Text { id, text } => {
                self.event(E2eEvent::TextReceived {
                    from: peer.to_owned(),
                    message: id,
                    text,
                });
                self.send_receipt(peer, &sender, id);
            }
            Inner::Receipt { id } => self.take_receipt(peer, &sender, id),
        }
    }
}
