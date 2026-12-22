//! SDES keys in the session description: the `a=crypto` attribute (RFC 4568).

use crate::negotiate::{PROFILE, SECURE_PROFILE};
use crate::session::{Attribute, Media};
use std::fmt;

/// The length of a key parameter for both suites: a 16-byte master key and a 14-byte salt.
const KEY_AND_SALT: usize = 30;
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
/// The tag of the one line we offer.
const OFFERED_TAG: u32 = 1;

/// The SRTP suites we take (RFC 4568 section 6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CryptoSuite {
    AesCm128HmacSha1_80,
    AesCm128HmacSha1_32,
}

impl CryptoSuite {
    pub fn name(self) -> &'static str {
        match self {
            CryptoSuite::AesCm128HmacSha1_80 => "AES_CM_128_HMAC_SHA1_80",
            CryptoSuite::AesCm128HmacSha1_32 => "AES_CM_128_HMAC_SHA1_32",
        }
    }

    fn from_name(name: &str) -> Option<CryptoSuite> {
        [
            CryptoSuite::AesCm128HmacSha1_80,
            CryptoSuite::AesCm128HmacSha1_32,
        ]
        .into_iter()
        .find(|suite| suite.name() == name)
    }
}

/// The master key and salt one side encrypts with. `Debug` never shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct InlineKey {
    pub master_key: [u8; 16],
    pub master_salt: [u8; 14],
}

impl fmt::Debug for InlineKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InlineKey(..)")
    }
}

impl InlineKey {
    fn to_base64(&self) -> String {
        let bytes: Vec<u8> = [&self.master_key[..], &self.master_salt[..]].concat();
        let mut text = String::with_capacity(KEY_AND_SALT / 3 * 4);
        // 30 bytes are ten groups of three: there is never any padding.
        for group in bytes.as_chunks::<3>().0 {
            let bits = u32::from_be_bytes([0, group[0], group[1], group[2]]);
            for shift in [18, 12, 6, 0] {
                text.push(char::from(ALPHABET[(bits >> shift) as usize & 63]));
            }
        }
        text
    }

    fn from_base64(text: &str) -> Option<InlineKey> {
        if text.len() != KEY_AND_SALT / 3 * 4 {
            return None;
        }
        let mut bytes = Vec::with_capacity(KEY_AND_SALT);
        for group in text.as_bytes().as_chunks::<4>().0 {
            let mut bits = 0u32;
            for c in group {
                bits = bits << 6 | ALPHABET.iter().position(|a| a == c)? as u32;
            }
            bytes.extend_from_slice(&bits.to_be_bytes()[1..]);
        }
        Some(InlineKey {
            master_key: bytes[..16].try_into().ok()?,
            master_salt: bytes[16..].try_into().ok()?,
        })
    }
}

/// The key we encrypt a call's audio with, and whether we insist on encryption, for all of its
/// streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalKey {
    pub key: InlineKey,
    /// Plain RTP will do when the far end does not encrypt.
    pub optional: bool,
}

/// What both sides agreed for one stream: we encrypt with `local`, the peer with `remote`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegotiatedCrypto {
    pub suite: CryptoSuite,
    pub local: InlineKey,
    pub remote: InlineKey,
}

/// One usable `a=crypto` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CryptoLine {
    pub tag: u32,
    pub suite: CryptoSuite,
    pub key: InlineKey,
}

impl CryptoLine {
    /// The line of our offer.
    pub(crate) fn offered(key: InlineKey) -> CryptoLine {
        CryptoLine {
            tag: OFFERED_TAG,
            suite: CryptoSuite::AesCm128HmacSha1_80,
            key,
        }
    }

    pub(crate) fn attribute(&self) -> Attribute {
        Attribute {
            name: "crypto".to_string(),
            value: Some(format!(
                "{} {} inline:{}",
                self.tag,
                self.suite.name(),
                self.key.to_base64()
            )),
        }
    }

    /// `None` for a line we cannot honour in full: another suite, a key with a lifetime or an
    /// MKI (`|`), several keys (`;`), or a session parameter that is not marked optional with
    /// `-` (RFC 4568 section 6.3.7), such as `UNENCRYPTED_SRTP`.
    fn parse(value: &str) -> Option<CryptoLine> {
        let mut fields = value.split_ascii_whitespace();
        let tag = fields.next()?;
        if tag.is_empty() || tag.len() > 9 || !tag.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let suite = CryptoSuite::from_name(fields.next()?)?;
        let key = InlineKey::from_base64(fields.next()?.strip_prefix("inline:")?)?;
        if fields.any(|parameter| !parameter.starts_with('-')) {
            return None;
        }
        Some(CryptoLine {
            tag: tag.parse().ok()?,
            suite,
            key,
        })
    }
}

/// The first line of `media` we can use, in the peer's order of preference.
pub(crate) fn first_usable(media: &Media) -> Option<CryptoLine> {
    media
        .attributes
        .iter()
        .filter(|a| a.name == "crypto")
        .find_map(|a| CryptoLine::parse(a.value.as_deref()?))
}

fn has_keys(media: &Media) -> bool {
    media.attributes.iter().any(|a| a.name == "crypto")
}

/// Whether the far end wants `media` encrypted: by its profile, or by keys on a plain one, which
/// means that plain RTP will do too.
pub(crate) fn asks_for_encryption(media: &Media) -> bool {
    media.protocol == SECURE_PROFILE || (media.protocol == PROFILE && has_keys(media))
}

/// How we answer the offered line `media` with `key`, ours if we encrypt: with our crypto line
/// and what it agrees to, or with neither, in the clear. `None` when we cannot take the line.
pub(crate) fn answer_keys(
    media: &Media,
    key: Option<&InlineKey>,
    optional: bool,
) -> Option<Option<(CryptoLine, NegotiatedCrypto)>> {
    let plain_will_do = media.protocol == PROFILE && (key.is_none() || optional);
    let keys = key
        .filter(|_| asks_for_encryption(media))
        .and_then(|key| answer_with(media, key));
    (keys.is_some() || plain_will_do).then_some(keys)
}

/// What the answered line `media` agrees to of our line `offered`: keys, or plain RTP when the
/// profile allows it and the answer has no key. An answer with keys that are not for our line is
/// `None`: the far end does not expect plain RTP. So is another profile than the offered one
/// (RFC 3264 section 6).
pub(crate) fn accept_keys(offered: &Media, media: &Media) -> Option<Option<NegotiatedCrypto>> {
    if media.protocol != offered.protocol {
        return None;
    }
    let plain = offered.protocol == PROFILE && !(has_keys(offered) && has_keys(media));
    if plain {
        return Some(None);
    }
    accept(offered, media).map(Some)
}

/// Our line in the answer to the offered line `media`, and what is agreed with it: their tag and
/// suite with our own key (RFC 4568 section 5.1.2). `None` without a line we can use.
fn answer_with(media: &Media, key: &InlineKey) -> Option<(CryptoLine, NegotiatedCrypto)> {
    let theirs = first_usable(media)?;
    let agreed = NegotiatedCrypto {
        suite: theirs.suite,
        local: key.clone(),
        remote: theirs.key.clone(),
    };
    let ours = CryptoLine {
        key: key.clone(),
        ..theirs
    };
    Some((ours, agreed))
}

/// What the answered line `media` agrees to of our line `offered`: it takes the tag and suite we
/// offered, with the peer's key. `None` when it does not.
fn accept(offered: &Media, media: &Media) -> Option<NegotiatedCrypto> {
    let ours = first_usable(offered)?;
    let theirs = first_usable(media)
        .filter(|theirs| (theirs.tag, theirs.suite) == (ours.tag, ours.suite))?;
    Some(NegotiatedCrypto {
        suite: ours.suite,
        local: ours.key,
        remote: theirs.key,
    })
}
