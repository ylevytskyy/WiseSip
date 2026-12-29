//! How the two sides agree on SRTP keys in the session description: SDES keys, in the
//! `a=crypto` attribute (RFC 4568), or DTLS on the media path, with the certificate's
//! `a=fingerprint` and the role in `a=setup` (RFC 5763).

use crate::negotiate::{DTLS_PROFILE, PROFILE, SECURE_PROFILE};
use crate::session::{Attribute, Media, SessionDescription};
use std::fmt;
use zeroize::{Zeroize, Zeroizing};

/// The length of a key parameter for both suites: a 16-byte master key and a 14-byte salt.
const KEY_AND_SALT: usize = 30;
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
/// The tag of the one line we offer.
const OFFERED_TAG: u32 = 1;
/// The values of `a=setup` (RFC 4145): the far end chooses, we begin the handshake, it does.
const ACTPASS: &str = "actpass";
const ACTIVE: &str = "active";
const PASSIVE: &str = "passive";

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

/// The master key and salt one side encrypts with. `Debug` never shows it, and it is zeroed on drop,
/// as is each clone. The text it is written as in a description is not.
#[derive(Clone, PartialEq, Eq)]
pub struct InlineKey {
    pub master_key: [u8; 16],
    pub master_salt: [u8; 14],
}

impl Drop for InlineKey {
    fn drop(&mut self) {
        self.master_key.zeroize();
        self.master_salt.zeroize();
    }
}

impl fmt::Debug for InlineKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InlineKey(..)")
    }
}

impl InlineKey {
    fn to_base64(&self) -> String {
        let bytes = Zeroizing::new([&self.master_key[..], &self.master_salt[..]].concat());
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
        let mut bytes = Zeroizing::new(Vec::with_capacity(KEY_AND_SALT));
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
    /// Our side of DTLS-SRTP, if we do it. With it both ways of agreeing on keys are answered.
    pub dtls: Option<LocalDtls>,
}

/// Our side of DTLS-SRTP (RFC 5763), for all streams of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDtls {
    /// The SHA-256 of our certificate.
    pub fingerprint: [u8; 32],
    /// Our offers ask for DTLS, not for keys in the description.
    pub offered: bool,
    /// Where the far end leaves it to us, we begin the handshake of the audio.
    pub active: bool,
    /// The same for the video: each stream has a role of its own.
    pub video_active: bool,
}

impl LocalDtls {
    /// This for the video line.
    pub(crate) fn for_video(self) -> LocalDtls {
        LocalDtls {
            active: self.video_active,
            ..self
        }
    }
}

/// What both sides agreed for one stream: we encrypt with `local`, the peer with `remote`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegotiatedCrypto {
    pub suite: CryptoSuite,
    pub local: InlineKey,
    pub remote: InlineKey,
}

/// The far end of a DTLS handshake, one for each stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DtlsPeer {
    /// We begin the handshake (`a=setup:active`): we are its client.
    pub active: bool,
    /// The SHA-256 of the far end's certificate, as it announced it.
    pub fingerprint: [u8; 32],
}

/// How both sides agreed that the keys of one stream come about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgreedKeys {
    /// They are in the descriptions.
    Sdes(NegotiatedCrypto),
    /// A handshake on the stream's own port gives them. RTCP goes over that port too (RFC 5761).
    Dtls(DtlsPeer),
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

/// The attributes of a media line of ours that have to do with its keys.
#[derive(Debug, Clone)]
pub(crate) enum KeyLines {
    Sdes(CryptoLine),
    Dtls {
        fingerprint: [u8; 32],
        setup: &'static str,
    },
}

impl KeyLines {
    /// Those of our offer.
    pub(crate) fn offered(key: &InlineKey, dtls: Option<&LocalDtls>) -> KeyLines {
        match dtls.filter(|dtls| dtls.offered) {
            Some(dtls) => KeyLines::Dtls {
                fingerprint: dtls.fingerprint,
                setup: ACTPASS,
            },
            None => KeyLines::Sdes(CryptoLine::offered(key.clone())),
        }
    }

    pub(crate) fn attributes(&self) -> Vec<Attribute> {
        let attribute = |name: &str, value: Option<String>| Attribute {
            name: name.to_string(),
            value,
        };
        match self {
            KeyLines::Sdes(line) => vec![line.attribute()],
            KeyLines::Dtls { fingerprint, setup } => {
                let bytes: Vec<String> = fingerprint.iter().map(|b| format!("{b:02X}")).collect();
                vec![
                    attribute("fingerprint", Some(format!("sha-256 {}", bytes.join(":")))),
                    attribute("setup", Some(setup.to_string())),
                    attribute("rtcp-mux", None),
                ]
            }
        }
    }
}

/// Whether `media` has RTCP on the port of RTP (RFC 5761): agreed if the offered line and its answer do.
pub(crate) fn has_mux(media: &Media) -> bool {
    media.attributes.iter().any(|a| a.name == "rtcp-mux")
}

/// Take from `media`, a line of ours, what asks for encryption.
pub(crate) fn remove_keys(media: &mut Media) {
    media
        .attributes
        .retain(|a| !["crypto", "fingerprint", "setup"].contains(&a.name.as_str()));
}

/// Make `media`, a line of ours, one of an offer: the far end chooses the roles of the DTLS
/// handshake, also when there has been one (RFC 8842 section 5.5).
pub(crate) fn offer_setup(media: &mut Media) {
    for setup in media.attributes.iter_mut().filter(|a| a.name == "setup") {
        setup.value = Some(ACTPASS.to_string());
    }
}

/// The attributes `name` of `media`; those of the whole session if the line has none of its own.
pub(crate) fn attributes_for<'a>(
    session: &'a SessionDescription,
    media: &'a Media,
    name: &'a str,
) -> impl Iterator<Item = &'a str> {
    let named = move |a: &'a Attribute| (a.name == name).then(|| a.value.as_deref().unwrap_or(""));
    let own = media.attributes.iter().any(|a| a.name == name);
    let from = if own {
        &media.attributes
    } else {
        &session.attributes
    };
    from.iter().filter_map(named)
}

/// `sha-256` and 32 bytes in hex with colons between them (RFC 8122 section 5).
fn parse_fingerprint(value: &str) -> Option<[u8; 32]> {
    let (hash, bytes) = value.trim().split_once(' ')?;
    if !hash.eq_ignore_ascii_case("sha-256") {
        return None;
    }
    let mut fingerprint = [0; 32];
    let mut pairs = bytes.trim().split(':');
    for byte in &mut fingerprint {
        let pair = pairs.next()?;
        if pair.len() != 2 || !pair.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        *byte = u8::from_str_radix(pair, 16).ok()?;
    }
    pairs.next().is_none().then_some(fingerprint)
}

/// What the far end says about DTLS for `media`: its fingerprint and its `a=setup`. `None` unless
/// all that we need is there. RTCP has to share the port: there is one handshake for a stream.
fn dtls_of(session: &SessionDescription, media: &Media) -> Option<([u8; 32], String)> {
    let fingerprint = attributes_for(session, media, "fingerprint").find_map(parse_fingerprint)?;
    let setup = attributes_for(session, media, "setup").next()?;
    has_mux(media).then(|| (fingerprint, setup.trim().to_ascii_lowercase()))
}

/// What we encrypt a stream with, and whether we insist.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OurKeys<'a> {
    pub key: &'a InlineKey,
    pub dtls: Option<LocalDtls>,
    pub optional: bool,
}

impl LocalKey {
    pub(crate) fn ours(&self) -> OurKeys<'_> {
        OurKeys {
            key: &self.key,
            dtls: self.dtls,
            optional: self.optional,
        }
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

fn has_fingerprint(session: &SessionDescription, media: &Media) -> bool {
    attributes_for(session, media, "fingerprint")
        .next()
        .is_some()
}

/// Whether the far end wants `media` encrypted in a way that we know, DTLS only if we do `dtls`:
/// by its profile, or by keys or a fingerprint on a plain one, which means that plain RTP will do
/// too.
pub(crate) fn asks_for_encryption(session: &SessionDescription, media: &Media, dtls: bool) -> bool {
    match media.protocol.as_str() {
        SECURE_PROFILE => true,
        DTLS_PROFILE => dtls,
        PROFILE => has_keys(media) || (dtls && has_fingerprint(session, media)),
        _ => false,
    }
}

/// How we answer the offered line `media` with `ours`, if we encrypt: with our key lines and what
/// they agree to, or with neither, in the clear. `None` when we cannot take the line.
pub(crate) fn answer_keys(
    session: &SessionDescription,
    media: &Media,
    ours: Option<OurKeys<'_>>,
) -> Option<Option<(KeyLines, AgreedKeys)>> {
    let plain_will_do = media.protocol == PROFILE && ours.is_none_or(|ours| ours.optional);
    let keys = ours.and_then(|ours| {
        let sdes = || {
            let (line, agreed) = answer_with(media, ours.key)
                .filter(|_| [PROFILE, SECURE_PROFILE].contains(&media.protocol.as_str()))?;
            Some((KeyLines::Sdes(line), AgreedKeys::Sdes(agreed)))
        };
        let dtls = || {
            ours.dtls
                .filter(|_| [PROFILE, DTLS_PROFILE].contains(&media.protocol.as_str()))
                .and_then(|dtls| answer_dtls(session, media, &dtls))
        };
        // Offered both, we take the one that we would offer.
        match ours.dtls {
            Some(local) if local.offered => dtls().or_else(sdes),
            _ => sdes().or_else(dtls),
        }
    });
    (keys.is_some() || plain_will_do).then_some(keys)
}

/// What the line `media` of `answer` agrees to of our line `offered`: keys, or plain RTP when the
/// profile allows it and the answer has no keys. An answer with keys that are not for our line is
/// `None`: the far end does not expect plain RTP. So is another profile than the offered one
/// (RFC 3264 section 6).
pub(crate) fn accept_keys(
    offered: &Media,
    answer: &SessionDescription,
    media: &Media,
) -> Option<Option<AgreedKeys>> {
    if media.protocol != offered.protocol {
        return None;
    }
    let we_do_dtls = offered.attributes.iter().any(|a| a.name == "fingerprint");
    let they_answer = if we_do_dtls {
        has_fingerprint(answer, media)
    } else {
        has_keys(offered) && has_keys(media)
    };
    if offered.protocol == PROFILE && !they_answer {
        return Some(None);
    }
    if we_do_dtls {
        let (fingerprint, setup) = dtls_of(answer, media)?;
        let active = match setup.as_str() {
            ACTIVE => false,
            PASSIVE => true,
            _ => return None,
        };
        return Some(Some(AgreedKeys::Dtls(DtlsPeer {
            active,
            fingerprint,
        })));
    }
    accept(offered, media).map(|agreed| Some(AgreedKeys::Sdes(agreed)))
}

/// Our side of the handshake that the offered line `media` asks for (RFC 4145 section 4.1).
fn answer_dtls(
    session: &SessionDescription,
    media: &Media,
    local: &LocalDtls,
) -> Option<(KeyLines, AgreedKeys)> {
    let (fingerprint, setup) = dtls_of(session, media)?;
    let active = match setup.as_str() {
        ACTPASS => local.active,
        PASSIVE => true,
        ACTIVE => false,
        _ => return None,
    };
    let lines = KeyLines::Dtls {
        fingerprint: local.fingerprint,
        setup: if active { ACTIVE } else { PASSIVE },
    };
    let peer = DtlsPeer {
        active,
        fingerprint,
    };
    Some((lines, AgreedKeys::Dtls(peer)))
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
