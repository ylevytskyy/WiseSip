//! The seam between the Core and an SRTP implementation (RFC 3711).
//!
//! The Core holds no SRTP crypto: a plugin crate implements [`SrtpProvider`]
//! (`wisesip-srtp-rustcrypto`, ADR 0011). Nothing here prints key material.

use std::{fmt, io, sync::Arc};
use wisesip_sdp::{CryptoSuite, InlineKey, NegotiatedCrypto};

/// An SRTP crypto suite (RFC 4568 §6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SrtpSuite {
    /// AES-128 counter mode, HMAC-SHA1 with an 80-bit tag on SRTP and SRTCP.
    AesCm128HmacSha1_80,
    /// AES-128 counter mode, HMAC-SHA1 with a 32-bit tag on SRTP; SRTCP keeps the 80-bit tag
    /// (RFC 5764 §4.1.2, `SRTP_AES128_CM_HMAC_SHA1_32`: "RTCP auth_tag_length: 80").
    AesCm128HmacSha1_32,
}

impl SrtpSuite {
    /// The RTP authentication tag length in bytes.
    pub fn rtp_tag_len(self) -> usize {
        match self {
            Self::AesCm128HmacSha1_80 => 10,
            Self::AesCm128HmacSha1_32 => 4,
        }
    }

    /// The RTCP authentication tag length in bytes: 80 bits for both suites.
    pub fn rtcp_tag_len(self) -> usize {
        10
    }
}

/// The master key and salt of one direction of one media stream.
///
/// `Debug` prints the suite only, never the key or salt. The key and salt are zeroed on drop;
/// there is no `Clone`, so no copy outlives it unnoticed.
#[derive(PartialEq, Eq)]
pub struct SrtpKeys {
    pub suite: SrtpSuite,
    pub master_key: [u8; 16],
    pub master_salt: [u8; 14],
}

impl Drop for SrtpKeys {
    fn drop(&mut self) {
        wipe(&mut self.master_key);
        wipe(&mut self.master_salt);
    }
}

/// Zeroes `bytes` with writes the compiler may not remove as dead stores.
fn wipe(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        // SAFETY: `b` is a valid, aligned, exclusive reference to a `u8`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

impl fmt::Debug for SrtpKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SrtpKeys")
            .field("suite", &self.suite)
            .finish_non_exhaustive()
    }
}

/// Why a packet was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SrtpError {
    /// Too short, not version 2, or its header runs past its end.
    Malformed,
    /// The authentication tag does not match.
    AuthFailed,
    /// The packet index was already received (RFC 3711 §3.3.2).
    Replayed,
    /// The packet index is behind the replay window (RFC 3711 §3.3.2).
    TooOld,
    /// The sender ran out of packet indexes for this master key (RFC 3711 §9.2).
    IndexExhausted,
    /// The sender already used this packet index, or a later one, for this SSRC: sending it
    /// again would reuse keystream (RFC 3711 §9.1).
    IndexReused,
}

impl fmt::Display for SrtpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "malformed packet",
            Self::AuthFailed => "authentication failed",
            Self::Replayed => "replayed packet",
            Self::TooOld => "packet older than the replay window",
            Self::IndexExhausted => "packet index exhausted for this key",
            Self::IndexReused => "packet index already sent",
        })
    }
}

impl std::error::Error for SrtpError {}

/// One direction of SRTP and SRTCP under one master key. Keeps per-SSRC state: the rollover
/// counter, the replay window and the SRTCP index. Every call works in place; on error the
/// buffer and the state are unchanged.
pub trait SrtpSession: Send {
    /// Encrypts and authenticates an RTP packet, appending the tag.
    fn protect_rtp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError>;
    /// Checks and decrypts an SRTP packet, removing the tag.
    fn unprotect_rtp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError>;
    /// Encrypts and authenticates an RTCP packet, appending the E-bit, index and tag.
    fn protect_rtcp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError>;
    /// Checks and decrypts an SRTCP packet, removing the index and tag.
    fn unprotect_rtcp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError>;
    /// The session that follows this one when the stream goes on under other keys. Its rollover
    /// counters and SRTCP indexes go on from this one's (RFC 3711 §3.3.1 and §3.4). As some
    /// senders start the rollover counter again, one of 0 is taken as well from a sender that
    /// has not been heard under the new keys.
    fn rekeyed(&self, keys: &SrtpKeys) -> Box<dyn SrtpSession>;
}

/// The SRTP implementation, supplied by a plugin.
pub trait SrtpProvider: Send + Sync + 'static {
    /// A session for one direction keyed with `keys`.
    fn session(&self, keys: &SrtpKeys) -> Box<dyn SrtpSession>;
    /// Fresh keys from a cryptographically secure random source. The Core has none of its own.
    fn generate_keys(&self, suite: SrtpSuite) -> io::Result<SrtpKeys>;
}

/// Whether calls encrypt their media.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MediaEncryption {
    /// Plain RTP.
    #[default]
    Off,
    /// SRTP with a far end that can, plain RTP with one that cannot. Whoever can change the
    /// signalling on the way, such as a SIP proxy, can make such a call plain.
    Optional,
    /// SRTP or no call: a far end without it is refused, and nothing goes out in the clear.
    Required,
}

/// How the two sides agree on the SRTP keys.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum KeyExchange {
    /// In the session description (RFC 4568), which only TLS keeps from others.
    #[default]
    Sdes,
    /// By a DTLS handshake on the media path (RFC 5764). Not supported yet.
    Dtls,
}

/// Why a client cannot encrypt its media as asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaEncryptionError {
    /// The signalling is not over TLS, so anyone on the way could read or change the keys.
    NeedsTls,
    /// DTLS-SRTP was asked for.
    DtlsNotSupported,
}

impl fmt::Display for MediaEncryptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NeedsTls => "media encryption needs SIP over TLS",
            Self::DtlsNotSupported => "DTLS-SRTP not supported yet",
        })
    }
}

impl std::error::Error for MediaEncryptionError {}

/// An [`SrtpProvider`] that can sit in a `Debug` type.
#[derive(Clone)]
pub(crate) struct Srtp(pub(crate) Arc<dyn SrtpProvider>);

impl fmt::Debug for Srtp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Srtp(..)")
    }
}

impl Srtp {
    /// A key of ours for one stream's session description.
    pub(crate) fn inline_key(&self) -> io::Result<InlineKey> {
        let keys = self.0.generate_keys(SrtpSuite::AesCm128HmacSha1_80)?;
        Ok(InlineKey {
            master_key: keys.master_key,
            master_salt: keys.master_salt,
        })
    }
}

/// What a stream's datagrams go through between the RTP stack and the socket.
pub(crate) struct Protection {
    srtp: Option<Srtp>,
    state: State,
}

enum State {
    /// Plain RTP was agreed.
    Plain,
    Srtp {
        agreed: NegotiatedCrypto,
        ours: Box<dyn SrtpSession>,
        theirs: Box<dyn SrtpSession>,
        /// Their key before the last change, until a packet under the new one has come: both are
        /// in use for a while (RFC 4568 section 7.1.4).
        previous: Option<Box<dyn SrtpSession>>,
    },
    /// Keys were agreed but there is no SRTP implementation: nothing passes, in or out.
    Blocked,
}

impl Protection {
    pub(crate) fn new(agreed: Option<&NegotiatedCrypto>, srtp: Option<&Srtp>) -> Protection {
        let mut protection = Protection {
            srtp: srtp.cloned(),
            state: State::Plain,
        };
        if let Some(agreed) = agreed {
            protection.rekey(agreed, false);
        }
        protection
    }

    /// Go on with the keys of `new`. A key that stays keeps its session, and so its packet
    /// counters: a new session under an old key would use its keystream again (RFC 3711 section
    /// 9.1). `moved` says that the far end is at another address now, so that nothing under its
    /// old key is from there.
    pub(crate) fn rekey(&mut self, new: &NegotiatedCrypto, moved: bool) {
        let Some(srtp) = &self.srtp else {
            tracing::error!("encrypted media was agreed without an SRTP implementation");
            self.state = State::Blocked;
            return;
        };
        let keys = |key: &InlineKey| SrtpKeys {
            suite: match new.suite {
                CryptoSuite::AesCm128HmacSha1_80 => SrtpSuite::AesCm128HmacSha1_80,
                CryptoSuite::AesCm128HmacSha1_32 => SrtpSuite::AesCm128HmacSha1_32,
            },
            master_key: key.master_key,
            master_salt: key.master_salt,
        };
        // A far end that has moved may not know the counters: they start again on both sides
        // (RFC 4568 section 7.1.4).
        let next = |old: &dyn SrtpSession, key: &InlineKey| match moved {
            true => srtp.0.session(&keys(key)),
            false => old.rekeyed(&keys(key)),
        };
        let State::Srtp {
            agreed,
            ours,
            theirs,
            previous,
        } = &mut self.state
        else {
            self.state = State::Srtp {
                agreed: new.clone(),
                ours: srtp.0.session(&keys(&new.local)),
                theirs: srtp.0.session(&keys(&new.remote)),
                previous: None,
            };
            return;
        };
        let same_suite = agreed.suite == new.suite;
        if !same_suite || agreed.local != new.local {
            *ours = next(ours.as_ref(), &new.local);
        }
        if !same_suite || agreed.remote != new.remote {
            let new = next(theirs.as_ref(), &new.remote);
            let old = std::mem::replace(theirs, new);
            *previous = (!moved).then_some(old);
        } else if moved {
            *previous = None;
        }
        *agreed = new.clone();
    }

    /// The call is encrypted now, and this stream has no keys: nothing plain goes out or comes in.
    pub(crate) fn end_plain(&mut self) {
        if matches!(self.state, State::Plain) {
            self.state = State::Blocked;
        }
    }

    /// `packet` as it goes on the wire, once per packet: `None` when it must not go out.
    pub(crate) fn seal_rtp(&mut self, packet: Vec<u8>) -> Option<Vec<u8>> {
        self.pass(packet, true, |session, packet| session.protect_rtp(packet))
    }

    pub(crate) fn seal_rtcp(&mut self, packet: Vec<u8>) -> Option<Vec<u8>> {
        self.pass(packet, true, |session, packet| session.protect_rtcp(packet))
    }

    /// The packet in `datagram`: `None` for one that is not from the holder of the peer's key,
    /// or was here before.
    pub(crate) fn open_rtp(&mut self, datagram: &[u8]) -> Option<Vec<u8>> {
        self.pass(datagram.to_vec(), false, |session, packet| {
            session.unprotect_rtp(packet)
        })
    }

    pub(crate) fn open_rtcp(&mut self, datagram: &[u8]) -> Option<Vec<u8>> {
        self.pass(datagram.to_vec(), false, |session, packet| {
            session.unprotect_rtcp(packet)
        })
    }

    fn pass(
        &mut self,
        mut packet: Vec<u8>,
        outgoing: bool,
        change: impl Fn(&mut dyn SrtpSession, &mut Vec<u8>) -> Result<(), SrtpError>,
    ) -> Option<Vec<u8>> {
        let result = match &mut self.state {
            State::Plain => return Some(packet),
            State::Blocked => return None,
            State::Srtp { ours, .. } if outgoing => change(ours.as_mut(), &mut packet),
            State::Srtp {
                theirs, previous, ..
            } => match (change(theirs.as_mut(), &mut packet), &mut *previous) {
                (Ok(()), _) => {
                    *previous = None;
                    Ok(())
                }
                // A packet that is refused is left as it came.
                (Err(_), Some(old)) => change(old.as_mut(), &mut packet),
                (refused, None) => refused,
            },
        };
        match result {
            Ok(()) => Some(packet),
            Err(e) => {
                tracing::debug!(outgoing, "SRTP packet dropped: {e}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srtp_keys_debug_prints_no_key_bytes() {
        let keys = SrtpKeys {
            suite: SrtpSuite::AesCm128HmacSha1_80,
            master_key: [0xAB; 16],
            master_salt: [0xCD; 14],
        };
        let shown = format!("{keys:?}");
        assert_eq!(shown, "SrtpKeys { suite: AesCm128HmacSha1_80, .. }");
    }

    struct Refusing;
    impl SrtpProvider for Refusing {
        fn session(&self, _: &SrtpKeys) -> Box<dyn SrtpSession> {
            Box::new(Refusing)
        }
        fn generate_keys(&self, _: SrtpSuite) -> io::Result<SrtpKeys> {
            Err(io::Error::other("no randomness"))
        }
    }
    impl SrtpSession for Refusing {
        fn protect_rtp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
            Err(SrtpError::IndexExhausted)
        }
        fn unprotect_rtp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
            Err(SrtpError::AuthFailed)
        }
        fn protect_rtcp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
            Err(SrtpError::IndexExhausted)
        }
        fn unprotect_rtcp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
            Err(SrtpError::AuthFailed)
        }
        fn rekeyed(&self, _: &SrtpKeys) -> Box<dyn SrtpSession> {
            Box::new(Refusing)
        }
    }

    #[test]
    fn a_packet_that_cannot_be_encrypted_or_checked_goes_nowhere() {
        let key = InlineKey {
            master_key: [1; 16],
            master_salt: [2; 14],
        };
        let agreed = NegotiatedCrypto {
            suite: CryptoSuite::AesCm128HmacSha1_80,
            local: key.clone(),
            remote: key,
        };
        let srtp = Srtp(Arc::new(Refusing));
        for srtp in [Some(&srtp), None] {
            let mut protection = Protection::new(Some(&agreed), srtp);
            assert_eq!(protection.seal_rtp(vec![0x80; 172]), None);
            assert_eq!(protection.seal_rtcp(vec![0x80; 60]), None);
            assert_eq!(protection.open_rtp(&[0x80; 172]), None);
            assert_eq!(protection.open_rtcp(&[0x80; 60]), None);
        }
        assert!(srtp.inline_key().is_err());
        let mut plain = Protection::new(None, None);
        assert_eq!(plain.seal_rtp(vec![7; 9]), Some(vec![7; 9]));
        assert_eq!(plain.open_rtcp(&[7; 9]), Some(vec![7; 9]));
    }

    #[test]
    fn wipe_zeroes_every_byte() {
        let mut bytes = [0xA5u8; 30];
        wipe(&mut bytes);
        assert_eq!(bytes, [0u8; 30]);
    }

    #[test]
    fn the_32_suite_keeps_an_80_bit_srtcp_tag() {
        assert_eq!(SrtpSuite::AesCm128HmacSha1_32.rtp_tag_len(), 4);
        assert_eq!(SrtpSuite::AesCm128HmacSha1_32.rtcp_tag_len(), 10);
        assert_eq!(SrtpSuite::AesCm128HmacSha1_80.rtp_tag_len(), 10);
    }
}
