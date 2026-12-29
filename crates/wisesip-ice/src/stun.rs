//! STUN messages (RFC 8489): reading, writing, and the two checks a message can carry.

use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
};
use wisesip_crypto::{hmac_sha1, md5};

pub(crate) const COOKIE: [u8; 4] = 0x2112_a442u32.to_be_bytes();
pub(crate) const HEADER: usize = 20;
/// An attribute's type and length.
const ATTRIBUTE_HEADER: usize = 4;
const INTEGRITY: usize = 20;
const FINGERPRINT: usize = 4;
const FINGERPRINT_XOR: u32 = 0x5354_554e;

/// The Binding method, the only one that RFC 8489 itself defines.
pub const BINDING: u16 = 1;

/// Attribute types (RFC 8489 section 18.3, RFC 8445 section 16.1 for ICE, RFC 8656 section 18 for TURN). One below 0x8000
/// must be understood by who receives it.
pub mod attr {
    pub const MAPPED_ADDRESS: u16 = 0x0001;
    pub const USERNAME: u16 = 0x0006;
    pub const MESSAGE_INTEGRITY: u16 = 0x0008;
    pub const ERROR_CODE: u16 = 0x0009;
    pub const UNKNOWN_ATTRIBUTES: u16 = 0x000a;
    pub const CHANNEL_NUMBER: u16 = 0x000c;
    pub const LIFETIME: u16 = 0x000d;
    pub const XOR_PEER_ADDRESS: u16 = 0x0012;
    pub const DATA: u16 = 0x0013;
    pub const REALM: u16 = 0x0014;
    pub const NONCE: u16 = 0x0015;
    pub const XOR_RELAYED_ADDRESS: u16 = 0x0016;
    pub const REQUESTED_TRANSPORT: u16 = 0x0019;
    pub const XOR_MAPPED_ADDRESS: u16 = 0x0020;
    pub const PRIORITY: u16 = 0x0024;
    pub const USE_CANDIDATE: u16 = 0x0025;
    pub const ADDITIONAL_ADDRESS_FAMILY: u16 = 0x8000;
    pub const SOFTWARE: u16 = 0x8022;
    pub const FINGERPRINT: u16 = 0x8028;
    pub const ICE_CONTROLLED: u16 = 0x8029;
    pub const ICE_CONTROLLING: u16 = 0x802a;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Request,
    Indication,
    Success,
    Error,
}

/// Names a request and its answer. It must be random and hard to guess: it is all that tells an
/// answer from a forged one when a message carries no integrity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TransactionId(pub [u8; 12]);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StunError {
    /// Some other protocol's packet.
    NotStun,
    /// A STUN header, but what follows it does not fit together.
    Malformed,
    /// The message was damaged, or is not STUN after all.
    WrongFingerprint,
    /// The message to write is longer than its length field can say.
    TooLong,
}

impl fmt::Display for StunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            StunError::NotStun => "not a STUN message",
            StunError::Malformed => "malformed STUN message",
            StunError::WrongFingerprint => "STUN message with a wrong fingerprint",
            StunError::TooLong => "STUN message too long",
        })
    }
}

impl std::error::Error for StunError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegrityError {
    /// The message carries no MESSAGE-INTEGRITY.
    Missing,
    /// It was made with another key, or the message was changed.
    Wrong,
}

impl fmt::Display for IntegrityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            IntegrityError::Missing => "STUN message without integrity",
            IntegrityError::Wrong => "STUN message with a wrong integrity",
        })
    }
}

impl std::error::Error for IntegrityError {}

/// A received message whose attributes all fit and whose fingerprint, if it has one, is right.
#[derive(Debug, Clone, Copy)]
pub struct Message<'a> {
    bytes: &'a [u8],
    /// Where MESSAGE-INTEGRITY starts.
    integrity: Option<usize>,
    /// Where FINGERPRINT starts.
    fingerprint: Option<usize>,
}

impl<'a> Message<'a> {
    /// Reads one whole message, such as a datagram.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, StunError> {
        if bytes.len() < HEADER || bytes[0] & 0xc0 != 0 || bytes[4..8] != COOKIE {
            return Err(StunError::NotStun);
        }
        let len = usize::from(u16_at(bytes, 2));
        if len != bytes.len() - HEADER || !len.is_multiple_of(4) {
            return Err(StunError::Malformed);
        }
        let mut message = Message {
            bytes,
            integrity: None,
            fingerprint: None,
        };
        let mut at = HEADER;
        while at < bytes.len() {
            // The fingerprint is the last attribute (RFC 8489 section 14.7).
            if message.fingerprint.is_some() {
                return Err(StunError::Malformed);
            }
            let (kind, value, next) = attribute_at(bytes, at).ok_or(StunError::Malformed)?;
            match kind {
                attr::MESSAGE_INTEGRITY if message.integrity.is_none() => {
                    if value.len() != INTEGRITY {
                        return Err(StunError::Malformed);
                    }
                    message.integrity = Some(at);
                }
                attr::FINGERPRINT => {
                    if value.len() != FINGERPRINT {
                        return Err(StunError::Malformed);
                    }
                    if value != fingerprint(&bytes[..at]) {
                        return Err(StunError::WrongFingerprint);
                    }
                    message.fingerprint = Some(at);
                }
                _ => {}
            }
            at = next;
        }
        Ok(message)
    }

    pub fn class(&self) -> Class {
        match (self.bytes[0] & 1, self.bytes[1] & 0x10) {
            (0, 0) => Class::Request,
            (0, _) => Class::Indication,
            (_, 0) => Class::Success,
            _ => Class::Error,
        }
    }

    pub fn method(&self) -> u16 {
        let kind = u16_at(self.bytes, 0);
        (kind & 0x000f) | (kind & 0x00e0) >> 1 | (kind & 0x3e00) >> 2
    }

    pub fn transaction(&self) -> TransactionId {
        let mut id = [0; 12];
        id.copy_from_slice(&self.bytes[8..HEADER]);
        TransactionId(id)
    }

    /// The attributes up to the integrity or the fingerprint. What follows the integrity is not
    /// covered by it, so it is not shown at all (RFC 8489 section 14.5).
    fn attributes(&self) -> impl Iterator<Item = (u16, &'a [u8])> + use<'a> {
        let bytes = self.bytes;
        let end = self.integrity.or(self.fingerprint).unwrap_or(bytes.len());
        let mut at = HEADER;
        std::iter::from_fn(move || {
            if at >= end {
                return None;
            }
            let (kind, value, next) = attribute_at(bytes, at)?;
            at = next;
            Some((kind, value))
        })
    }

    /// The first attribute of this type, which is the one that counts (RFC 8489 section 14).
    pub fn attribute(&self, kind: u16) -> Option<&'a [u8]> {
        self.attributes()
            .find(|(k, _)| *k == kind)
            .map(|(_, value)| value)
    }

    /// The attributes that must be understood and are not among `known`.
    pub fn unknown_required(&self, known: &[u16]) -> Vec<u16> {
        self.attributes()
            .map(|(kind, _)| kind)
            .filter(|kind| *kind < 0x8000 && !known.contains(kind))
            .collect()
    }

    pub fn xor_mapped_address(&self) -> Option<SocketAddr> {
        self.xor_address(attr::XOR_MAPPED_ADDRESS)
    }

    /// An address attribute in the form of XOR-MAPPED-ADDRESS (RFC 8489 section 14.2).
    pub fn xor_address(&self, kind: u16) -> Option<SocketAddr> {
        self.read_address(self.attribute(kind)?)
    }

    /// Every such attribute of this type, for the one that may be there twice (RFC 8656 section 7.3).
    pub fn xor_addresses(&self, kind: u16) -> impl Iterator<Item = SocketAddr> {
        let all = self.attributes().filter(move |(k, _)| *k == kind);
        all.filter_map(|(_, value)| self.read_address(value))
    }

    fn read_address(&self, value: &[u8]) -> Option<SocketAddr> {
        let (head, address) = value.split_at_checked(4)?;
        let port = u16_at(head, 2) ^ u16_at(&COOKIE, 0);
        let mask = address_mask(self.transaction());
        let ip = match (head[1], address.len()) {
            (1, 4) => IpAddr::V4(Ipv4Addr::from(xor::<4>(address, &mask))),
            (2, 16) => IpAddr::V6(Ipv6Addr::from(xor::<16>(address, &mask))),
            _ => return None,
        };
        Some(SocketAddr::new(ip, port))
    }

    /// The code of an error response and the server's words for it (RFC 8489 section 14.8). The
    /// words come from the network: escape them before showing them.
    pub fn error_code(&self) -> Option<(u16, String)> {
        let (head, reason) = self.attribute(attr::ERROR_CODE)?.split_at_checked(4)?;
        let (class, number) = (head[2] & 7, head[3]);
        if !(3..=6).contains(&class) || number > 99 {
            return None;
        }
        let code = u16::from(class) * 100 + u16::from(number);
        Some((code, String::from_utf8_lossy(reason).into_owned()))
    }

    /// Whether the message carries a fingerprint, which is then right. Where STUN shares a port with
    /// other protocols, refuse a message without one: damage can hide the fingerprint.
    pub fn has_fingerprint(&self) -> bool {
        self.fingerprint.is_some()
    }

    /// Whether who sent this knows the key, and nobody changed it on the way: the password for
    /// ICE, [`long_term_key`] for TURN.
    pub fn check_integrity(&self, key: &[u8]) -> Result<(), IntegrityError> {
        let at = self.integrity.ok_or(IntegrityError::Missing)?;
        let received = &self.bytes[at + ATTRIBUTE_HEADER..][..INTEGRITY];
        if same(received, &integrity(&self.bytes[..at], key)) {
            Ok(())
        } else {
            Err(IntegrityError::Wrong)
        }
    }
}

/// Writes a message.
pub struct Builder {
    bytes: Vec<u8>,
    too_long: bool,
}

impl Builder {
    /// `method` has 12 bits; the rest are dropped.
    pub fn new(class: Class, method: u16, transaction: TransactionId) -> Self {
        let class = match class {
            Class::Request => 0x0000,
            Class::Indication => 0x0010,
            Class::Success => 0x0100,
            Class::Error => 0x0110,
        };
        let method = (method & 0x000f) | (method & 0x0070) << 1 | (method & 0x0f80) << 2;
        let mut bytes = Vec::with_capacity(128);
        bytes.extend((class | method).to_be_bytes());
        bytes.extend([0; 2]);
        bytes.extend(COOKIE);
        bytes.extend(transaction.0);
        Builder {
            bytes,
            too_long: false,
        }
    }

    pub fn attribute(mut self, kind: u16, value: &[u8]) -> Self {
        match u16::try_from(value.len()) {
            Ok(len) => {
                self.bytes.extend(kind.to_be_bytes());
                self.bytes.extend(len.to_be_bytes());
                self.bytes.extend(value);
                self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
            }
            Err(_) => self.too_long = true,
        }
        self
    }

    /// An address in the form of XOR-MAPPED-ADDRESS (RFC 8489 section 14.2).
    pub fn xor_address(self, kind: u16, address: SocketAddr) -> Self {
        let mut id = [0; 12];
        id.copy_from_slice(&self.bytes[8..HEADER]);
        let mask = address_mask(TransactionId(id));
        let port = address.port() ^ u16_at(&COOKIE, 0);
        let mut value = Vec::with_capacity(20);
        match address.ip() {
            IpAddr::V4(ip) => {
                value.extend([0, 1]);
                value.extend(port.to_be_bytes());
                value.extend(xor::<4>(&ip.octets(), &mask));
            }
            IpAddr::V6(ip) => {
                value.extend([0, 2]);
                value.extend(port.to_be_bytes());
                value.extend(xor::<16>(&ip.octets(), &mask));
            }
        }
        self.attribute(kind, &value)
    }

    /// The finished message: signed when there is a key, then with a fingerprint when asked.
    pub fn finish(self, key: Option<&[u8]>, with_fingerprint: bool) -> Result<Vec<u8>, StunError> {
        let mut bytes = self.bytes;
        let mut len = bytes.len() - HEADER;
        if key.is_some() {
            len += ATTRIBUTE_HEADER + INTEGRITY;
        }
        if with_fingerprint {
            len += ATTRIBUTE_HEADER + FINGERPRINT;
        }
        let len = u16::try_from(len).map_err(|_| StunError::TooLong)?;
        if self.too_long {
            return Err(StunError::TooLong);
        }
        bytes[2..4].copy_from_slice(&len.to_be_bytes());
        if let Some(key) = key {
            let value = integrity(&bytes, key);
            bytes.extend(attr::MESSAGE_INTEGRITY.to_be_bytes());
            bytes.extend((INTEGRITY as u16).to_be_bytes());
            bytes.extend(value);
        }
        if with_fingerprint {
            let value = fingerprint(&bytes);
            bytes.extend(attr::FINGERPRINT.to_be_bytes());
            bytes.extend((FINGERPRINT as u16).to_be_bytes());
            bytes.extend(value);
        }
        Ok(bytes)
    }
}

/// The key of a user with a long-term password (RFC 8489 section 9.2.2), as TURN uses it. Text
/// outside ASCII must have been through SASLprep already.
pub fn long_term_key(username: &str, realm: &str, password: &str) -> [u8; 16] {
    md5(format!("{username}:{realm}:{password}").as_bytes())
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

/// The attribute at `at`: its type, its value and where the next one starts. None when the
/// message ends before it does.
fn attribute_at(bytes: &[u8], at: usize) -> Option<(u16, &[u8], usize)> {
    let head = bytes.get(at..at + ATTRIBUTE_HEADER)?;
    let len = usize::from(u16_at(head, 2));
    let start = at + ATTRIBUTE_HEADER;
    let next = start + len.next_multiple_of(4);
    // The padding must be there too.
    let padded = bytes.get(start..next)?;
    Some((u16_at(head, 0), &padded[..len], next))
}

/// The value of MESSAGE-INTEGRITY for a message that so far is `head`. Its length field counts
/// up to the end of that attribute, whatever follows it (RFC 8489 section 14.5).
fn integrity(head: &[u8], key: &[u8]) -> [u8; INTEGRITY] {
    let (header, attributes) = head.split_at(HEADER);
    let len = (attributes.len() + ATTRIBUTE_HEADER + INTEGRITY) as u16;
    hmac_sha1(
        key,
        &[&header[..2], &len.to_be_bytes(), &header[4..], attributes],
    )
}

/// The value of FINGERPRINT for a message that so far is `head`, whose length field already
/// counts it (RFC 8489 section 14.7).
fn fingerprint(head: &[u8]) -> [u8; FINGERPRINT] {
    (crc32(head) ^ FINGERPRINT_XOR).to_be_bytes()
}

/// The CRC-32 of ITU V.42 (sample code in RFC 1952 section 8).
fn crc32(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut n = 0;
        while n < 256 {
            let mut c = n as u32;
            let mut bit = 0;
            while bit < 8 {
                c = if c & 1 == 1 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
                bit += 1;
            }
            table[n] = c;
            n += 1;
        }
        table
    };
    !bytes
        .iter()
        .fold(!0, |crc, b| TABLE[usize::from(crc as u8 ^ b)] ^ (crc >> 8))
}

/// What an address is mixed with: the cookie, and for IPv6 the transaction too.
fn address_mask(transaction: TransactionId) -> [u8; 16] {
    let mut mask = [0; 16];
    mask[..4].copy_from_slice(&COOKIE);
    mask[4..].copy_from_slice(&transaction.0);
    mask
}

fn xor<const N: usize>(bytes: &[u8], mask: &[u8; 16]) -> [u8; N] {
    std::array::from_fn(|i| bytes[i] ^ mask[i])
}

/// Compares without stopping at the first difference, so that the time it takes does not tell
/// how much of a guess was right.
fn same(a: &[u8], b: &[u8; INTEGRITY]) -> bool {
    let differences = a.iter().zip(b).fold(0, |all, (a, b)| all | (a ^ b));
    a.len() == b.len() && std::hint::black_box(differences) == 0
}
