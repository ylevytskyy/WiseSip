//! The seam between the Core and an SRTP implementation (RFC 3711).
//!
//! The Core holds no SRTP crypto: a plugin crate implements [`SrtpProvider`]
//! (`wisesip-srtp-rustcrypto`, ADR 0011). Nothing here prints key material.

use std::fmt;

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
}

/// The SRTP implementation, supplied by a plugin.
pub trait SrtpProvider: Send + Sync + 'static {
    /// A session for one direction keyed with `keys`.
    fn session(&self, keys: &SrtpKeys) -> Box<dyn SrtpSession>;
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
