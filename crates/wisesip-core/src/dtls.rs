//! The seam between the Core and a DTLS implementation, which agrees on the SRTP keys of a media
//! stream over the stream's own path (RFC 5764).
//!
//! The Core holds no DTLS: a plugin crate implements [`DtlsProvider`] (`wisesip-dtls`, ADR 0011).
//! It does no I/O. Whoever owns the socket passes datagrams in and sends what comes out.

use crate::srtp::{SrtpKeys, SrtpSuite};
use std::{fmt, io};

/// The SHA-256 digest of a certificate, as `a=fingerprint` of a session description names it.
pub type Fingerprint = [u8; 32];

/// The label of the exported keys (RFC 5764 §4.2).
pub const EXPORTER_LABEL: &str = "EXTRACTOR-dtls_srtp";

/// The side of the handshake that we take: `a=setup:active` is the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DtlsRole {
    Client,
    Server,
}

/// The SRTP keys that a handshake has given.
#[derive(Debug, PartialEq, Eq)]
pub struct DtlsKeys {
    /// What we send with.
    pub ours: SrtpKeys,
    /// What the far end sends with.
    pub theirs: SrtpKeys,
}

impl DtlsKeys {
    /// How many bytes are exported for either suite: two master keys and two salts.
    pub const EXPORTED: usize = 2 * (16 + 14);

    /// The keys in the exported `block`: the client's key, the server's key, the client's salt and
    /// the server's salt (RFC 5764 §4.2).
    pub fn from_exported(role: DtlsRole, suite: SrtpSuite, block: &[u8; Self::EXPORTED]) -> Self {
        let keys = |side: usize| {
            let mut keys = SrtpKeys {
                suite,
                master_key: [0; 16],
                master_salt: [0; 14],
            };
            keys.master_key.copy_from_slice(&block[side * 16..][..16]);
            keys.master_salt
                .copy_from_slice(&block[32 + side * 14..][..14]);
            keys
        };
        let (client, server) = (keys(0), keys(1));
        match role {
            DtlsRole::Client => DtlsKeys {
                ours: client,
                theirs: server,
            },
            DtlsRole::Server => DtlsKeys {
                ours: server,
                theirs: client,
            },
        }
    }
}

/// Why a handshake gave no keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DtlsError {
    /// The far end's certificate is not the one that its session description names.
    WrongFingerprint,
    /// The far end takes no SRTP suite of ours.
    NoSrtp,
    /// Anything else, as the DTLS library puts it.
    Failed(String),
}

impl fmt::Display for DtlsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongFingerprint => {
                f.write_str("the far end's DTLS certificate is not the one it announced")
            }
            Self::NoSrtp => f.write_str("the far end takes no SRTP suite of ours"),
            Self::Failed(detail) => write!(f, "the DTLS handshake failed ({detail})"),
        }
    }
}

impl std::error::Error for DtlsError {}

/// What one step of a handshake came to.
#[derive(Debug, Default)]
pub struct DtlsStep {
    /// The datagrams to send to the far end now, in order.
    pub outgoing: Vec<Vec<u8>>,
    /// The end of the handshake. After keys there may be others, never an error: see
    /// [`DtlsHandshake::step`].
    pub outcome: Option<Result<DtlsKeys, DtlsError>>,
}

/// One handshake with one far end.
pub trait DtlsHandshake: Send {
    /// Go on with a datagram of the far end, or without one. The first step of a client gives its
    /// first flight.
    ///
    /// Until the outcome is there, call it at least every 100 ms: that is when what was lost is
    /// sent again. After it, go on in the same way: the far end may have missed our last flight. A
    /// far end that was the client may also begin anew with the same certificate, having lost what
    /// was agreed, as often as [`may_begin_anew`](DtlsHandshake::may_begin_anew) was called; that
    /// gives new keys to use from then on. Anyone else who tries gets no keys and leaves those that
    /// are in use, but whoever can send from the far end's address can keep it from new ones.
    ///
    /// The caller sets the deadline: a server that hears nothing has no outcome, and a client whose
    /// far end is silent has one only after minutes. The caller also passes on only what comes from
    /// the far end's address: until the outcome, whoever is heard can end the handshake, though not
    /// get keys from it.
    fn step(&mut self, datagram: Option<&[u8]>) -> DtlsStep;

    /// The far end may begin anew once more than before: a re-INVITE may have had it forget the
    /// association. Nothing for a client, which itself begins.
    fn may_begin_anew(&mut self);
}

/// The DTLS implementation, supplied by a plugin. It has one certificate.
pub trait DtlsProvider: Send + Sync + 'static {
    /// The fingerprint of our certificate, for our session description.
    fn fingerprint(&self) -> Fingerprint;
    /// A handshake with the far end whose certificate has the fingerprint `peer`.
    fn handshake(&self, role: DtlsRole, peer: &Fingerprint) -> io::Result<Box<dyn DtlsHandshake>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dtls_keys_are_cut_from_the_block_in_the_order_of_rfc_5764() {
        let block: [u8; 60] = std::array::from_fn(|i| i as u8);
        let suite = SrtpSuite::AesCm128HmacSha1_32;
        let client = DtlsKeys::from_exported(DtlsRole::Client, suite, &block);
        assert_eq!(client.ours.master_key[..], block[..16]);
        assert_eq!(client.theirs.master_key[..], block[16..32]);
        assert_eq!(client.ours.master_salt[..], block[32..46]);
        assert_eq!(client.theirs.master_salt[..], block[46..]);
        assert_eq!((client.ours.suite, client.theirs.suite), (suite, suite));
        let server = DtlsKeys::from_exported(DtlsRole::Server, suite, &block);
        assert_eq!((server.ours, server.theirs), (client.theirs, client.ours));
    }

    #[test]
    fn dtls_debug_prints_no_key_bytes() {
        let keys = DtlsKeys::from_exported(
            DtlsRole::Client,
            SrtpSuite::AesCm128HmacSha1_80,
            &[0xAB; 60],
        );
        let step = DtlsStep {
            outgoing: Vec::new(),
            outcome: Some(Ok(keys)),
        };
        let shown = format!("{step:?}");
        assert!(shown.contains("SrtpKeys { suite"), "{shown}");
        for byte in ["171", "ab", "AB"] {
            assert!(!shown.contains(byte), "{shown}");
        }
    }
}
