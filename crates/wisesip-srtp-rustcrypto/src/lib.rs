//! SRTP and SRTCP (RFC 3711) for AES_CM_128_HMAC_SHA1_80 and AES_CM_128_HMAC_SHA1_32.
//!
//! The primitives (AES, CTR, HMAC-SHA1) are RustCrypto's; the RFC 3711 framing is ours and is
//! checked against the RFC's vectors and libsrtp's packet vectors (ADR 0011).

use std::collections::HashMap;
use std::fmt;
use std::io;

use aes::Aes128;
use ctr::cipher::{KeyIvInit, StreamCipher};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use subtle::ConstantTimeEq;
use wisesip_core::{SrtpError, SrtpKeys, SrtpProvider, SrtpSession, SrtpSuite};
use zeroize::Zeroize;

type Aes128Cm = ctr::Ctr128BE<Aes128>;

/// Fills `out` with the AES-CM keystream for `key` starting at counter block `iv`
/// (RFC 3711 §4.1.1).
fn aes_cm_keystream(key: &[u8; 16], iv: &[u8; 16], out: &mut [u8]) {
    out.fill(0);
    Aes128Cm::new(key.into(), iv.into()).apply_keystream(out);
}

/// The key derivation PRF of RFC 3711 §4.3.1 and §4.3.3 with a key derivation rate of 0:
/// x = label || 0^48 XOR master_salt, input block = x * 2^16.
fn derive(keys: &SrtpKeys, label: u8, out: &mut [u8]) {
    let mut iv = [0u8; 16];
    iv[..14].copy_from_slice(&keys.master_salt);
    iv[7] ^= label;
    aes_cm_keystream(&keys.master_key, &iv, out);
}

/// Session keys derived from a master key for one of SRTP or SRTCP (RFC 3711 §4.3).
///
/// Zeroed on drop; `Debug` prints no key bytes.
struct DerivedKeys {
    cipher_key: [u8; 16],
    cipher_salt: [u8; 14],
    auth_key: [u8; 20],
}

impl DerivedKeys {
    /// The SRTP session keys (labels 0, 1, 2).
    fn rtp(keys: &SrtpKeys) -> Self {
        Self::with_labels(keys, 0x00, 0x01, 0x02)
    }

    /// The SRTCP session keys (labels 3, 4, 5).
    fn rtcp(keys: &SrtpKeys) -> Self {
        Self::with_labels(keys, 0x03, 0x04, 0x05)
    }

    fn with_labels(keys: &SrtpKeys, enc: u8, auth: u8, salt: u8) -> Self {
        let mut k = DerivedKeys {
            cipher_key: [0; 16],
            cipher_salt: [0; 14],
            auth_key: [0; 20],
        };
        derive(keys, enc, &mut k.cipher_key);
        derive(keys, auth, &mut k.auth_key);
        derive(keys, salt, &mut k.cipher_salt); // PERTURB-SALT
        k
    }
}

impl Drop for DerivedKeys {
    fn drop(&mut self) {
        self.cipher_key.zeroize();
        self.cipher_salt.zeroize();
        self.auth_key.zeroize();
    }
}

impl fmt::Debug for DerivedKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DerivedKeys(..)")
    }
}

/// The SRTP provider backed by RustCrypto primitives.
#[derive(Debug, Default, Clone, Copy)]
pub struct RustCryptoSrtp;

impl SrtpProvider for RustCryptoSrtp {
    fn session(&self, keys: &SrtpKeys) -> Box<dyn SrtpSession> {
        Box::new(SrtpContext::new(keys))
    }

    fn generate_keys(&self, suite: SrtpSuite) -> io::Result<SrtpKeys> {
        let mut keys = SrtpKeys {
            suite,
            master_key: [0; 16],
            master_salt: [0; 14],
        };
        getrandom::fill(&mut keys.master_key).map_err(io::Error::other)?;
        getrandom::fill(&mut keys.master_salt).map_err(io::Error::other)?;
        Ok(keys)
    }
}

/// The session keys of one of SRTP or SRTCP, ready to use.
struct Keyed {
    keys: DerivedKeys,
    mac: Hmac<Sha1>,
}

impl Keyed {
    fn new(keys: DerivedKeys) -> Self {
        let mac = Hmac::<Sha1>::new_from_slice(&keys.auth_key).expect("HMAC takes any key length");
        Keyed { keys, mac }
    }

    /// The counter block of RFC 3711 §4.1.1:
    /// IV = (k_s * 2^16) XOR (SSRC * 2^64) XOR (i * 2^16).
    fn iv(&self, ssrc: u32, index: u64) -> [u8; 16] {
        let mut iv = [0u8; 16];
        iv[..14].copy_from_slice(&self.keys.cipher_salt);
        for (b, s) in iv[4..8].iter_mut().zip(ssrc.to_be_bytes()) {
            *b ^= s;
        }
        for (b, s) in iv[8..14].iter_mut().zip(&index.to_be_bytes()[2..]) {
            *b ^= s;
        }
        iv
    }

    fn crypt(&self, ssrc: u32, index: u64, data: &mut [u8]) {
        let iv = self.iv(ssrc, index);
        Aes128Cm::new((&self.keys.cipher_key).into(), (&iv).into()).apply_keystream(data);
    }

    /// HMAC-SHA1 over `parts`, the full 160-bit output (RFC 3711 §4.2.1).
    fn tag(&self, parts: &[&[u8]]) -> [u8; 20] {
        let mut mac = self.mac.clone();
        for p in parts {
            mac.update(p);
        }
        mac.finalize().into_bytes().into()
    }
}

/// The highest index accepted and the 64-packet bitmap behind it (RFC 3711 §3.3.2).
#[derive(Debug, Clone, Copy)]
struct ReplayWindow {
    top: u64,
    seen: u64,
}

impl ReplayWindow {
    const SIZE: u64 = 64;

    fn check(&self, index: u64) -> Result<(), SrtpError> {
        if index > self.top {
            return Ok(());
        }
        let delta = self.top - index;
        if delta >= Self::SIZE {
            return Err(SrtpError::TooOld);
        }
        if self.seen & (1 << delta) != 0 {
            return Err(SrtpError::Replayed);
        }
        Ok(())
    }

    fn accept(&mut self, index: u64) {
        if index > self.top {
            let shift = index - self.top;
            self.seen = if shift >= Self::SIZE {
                0
            } else {
                self.seen << shift
            };
            self.seen |= 1;
            self.top = index;
        } else {
            self.seen |= 1 << (self.top - index);
        }
    }
}

/// The packet index of `seq` given the highest index so far, by RFC 3711 §3.3.1 and Appendix A.
fn estimate_index(highest: u64, seq: u16) -> Result<u64, SrtpError> {
    let roc = (highest >> 16) as i64;
    let s_l = (highest & 0xffff) as i64;
    let seq_i = i64::from(seq);
    let v = if s_l < 32768 {
        if seq_i - s_l > 32768 { roc - 1 } else { roc }
    } else if s_l - 32768 > seq_i {
        roc + 1
    } else {
        roc
    };
    if v < 0 {
        return Err(SrtpError::TooOld);
    }
    if v > i64::from(u32::MAX) {
        return Err(SrtpError::IndexExhausted);
    }
    Ok(((v as u64) << 16) | u64::from(seq))
}

/// The length of the RTP header, CSRCs and header extension (RFC 3550 §5.1, §5.3.1).
fn rtp_header_len(p: &[u8]) -> Result<usize, SrtpError> {
    if p.len() < 12 || p[0] >> 6 != 2 {
        return Err(SrtpError::Malformed);
    }
    let mut n = 12 + 4 * usize::from(p[0] & 0x0f);
    if p[0] & 0x10 != 0 {
        if p.len() < n + 4 {
            return Err(SrtpError::Malformed);
        }
        let words = u16::from_be_bytes([p[n + 2], p[n + 3]]);
        n += 4 + 4 * usize::from(words);
    }
    if n > p.len() {
        return Err(SrtpError::Malformed);
    }
    Ok(n)
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// The E-bit and 31-bit SRTCP index (RFC 3711 §3.4).
const SRTCP_TRAILER_LEN: usize = 4;
const SRTCP_E_BIT: u32 = 0x8000_0000;
const SRTCP_MAX_INDEX: u32 = 0x7fff_ffff;

/// One direction of SRTP and SRTCP under one master key, with per-SSRC state.
pub struct SrtpContext {
    suite: SrtpSuite,
    rtp: Keyed,
    rtcp: Keyed,
    /// Sender: the highest SRTP index sent, per SSRC.
    rtp_sent: HashMap<u32, u64>,
    /// Receiver: the SRTP replay window, per SSRC.
    rtp_received: HashMap<u32, ReplayWindow>,
    /// Receiver: the highest SRTP index per SSRC under the keys before these.
    rtp_before: HashMap<u32, u64>,
    /// Sender: the next SRTCP index, per SSRC.
    rtcp_next: HashMap<u32, u32>,
    /// The SRTCP index a new sending SSRC starts from.
    rtcp_first: u32,
    /// Receiver: the SRTCP replay window, per SSRC.
    rtcp_received: HashMap<u32, ReplayWindow>,
}

impl fmt::Debug for SrtpContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SrtpContext")
            .field("suite", &self.suite)
            .finish_non_exhaustive()
    }
}

impl SrtpContext {
    pub fn new(keys: &SrtpKeys) -> Self {
        SrtpContext {
            suite: keys.suite,
            rtp: Keyed::new(DerivedKeys::rtp(keys)),
            rtcp: Keyed::new(DerivedKeys::rtcp(keys)),
            rtp_sent: HashMap::new(),
            rtp_received: HashMap::new(),
            rtp_before: HashMap::new(),
            rtcp_next: HashMap::new(),
            rtcp_first: 0,
            rtcp_received: HashMap::new(),
        }
    }

    /// Starts every new sending SSRC's SRTCP index at `index` instead of 0 (RFC 3711 §3.4 starts
    /// at 0). For known-answer tests whose vector was made from another start.
    #[cfg(test)]
    fn with_first_srtcp_index(mut self, index: u32) -> Self {
        self.rtcp_first = index & SRTCP_MAX_INDEX;
        self
    }
}

impl SrtpSession for SrtpContext {
    fn protect_rtp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        let header = rtp_header_len(packet)?;
        let seq = u16::from_be_bytes([packet[2], packet[3]]);
        let ssrc = be32(&packet[8..12]);
        let index = match self.rtp_sent.get(&ssrc) {
            Some(&highest) => {
                // An index at or behind the highest sent would reuse keystream (RFC 3711 §9.1).
                let index = match estimate_index(highest, seq) {
                    Err(SrtpError::TooOld) => return Err(SrtpError::IndexReused),
                    other => other?,
                };
                if index <= highest {
                    return Err(SrtpError::IndexReused);
                }
                index
            }
            None => u64::from(seq),
        };
        let roc = (index >> 16) as u32;
        self.rtp.crypt(ssrc, index, &mut packet[header..]);
        let tag = self.rtp.tag(&[packet, &roc.to_be_bytes()]);
        packet.extend_from_slice(&tag[..self.suite.rtp_tag_len()]);
        self.rtp_sent.insert(ssrc, index);
        Ok(())
    }

    fn unprotect_rtp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        let tag_len = self.suite.rtp_tag_len();
        let body = packet
            .len()
            .checked_sub(tag_len)
            .ok_or(SrtpError::Malformed)?;
        let header = rtp_header_len(&packet[..body])?;
        let seq = u16::from_be_bytes([packet[2], packet[3]]);
        let ssrc = be32(&packet[8..12]);
        let authentic = |index: u64| {
            let roc = (index >> 16) as u32;
            let expected = self.rtp.tag(&[&packet[..body], &roc.to_be_bytes()]);
            bool::from(expected[..tag_len].ct_eq(&packet[body..]))
        };
        let index = match self.rtp_received.get(&ssrc) {
            Some(w) => {
                let index = estimate_index(w.top, seq)?;
                w.check(index)?;
                Some(index).filter(|index| authentic(*index))
            }
            // The first packet settles whether the sender's rollover counter went on or began again.
            None => {
                let before = self.rtp_before.get(&ssrc);
                let went_on = before.and_then(|top| estimate_index(*top, seq).ok());
                let began = Some(u64::from(seq)).filter(|began| went_on != Some(*began));
                [went_on, began]
                    .into_iter()
                    .flatten()
                    .find(|i| authentic(*i))
            }
        };
        let index = index.ok_or(SrtpError::AuthFailed)?;
        packet.truncate(body);
        self.rtp.crypt(ssrc, index, &mut packet[header..]);
        self.rtp_received
            .entry(ssrc)
            .or_insert(ReplayWindow {
                top: index,
                seen: 0,
            })
            .accept(index);
        Ok(())
    }

    fn rekeyed(&self, keys: &SrtpKeys) -> Box<dyn SrtpSession> {
        let mut next = SrtpContext::new(keys);
        next.rtp_sent = self.rtp_sent.clone();
        next.rtcp_next = self.rtcp_next.clone();
        next.rtp_before = self.rtp_before.clone();
        let heard = self.rtp_received.iter().map(|(ssrc, w)| (*ssrc, w.top));
        next.rtp_before.extend(heard);
        Box::new(next)
    }

    fn protect_rtcp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        if packet.len() < 8 || packet[0] >> 6 != 2 {
            return Err(SrtpError::Malformed);
        }
        let ssrc = be32(&packet[4..8]);
        let index = *self.rtcp_next.get(&ssrc).unwrap_or(&self.rtcp_first);
        if index > SRTCP_MAX_INDEX {
            return Err(SrtpError::IndexExhausted);
        }
        self.rtcp.crypt(ssrc, u64::from(index), &mut packet[8..]);
        packet.extend_from_slice(&(SRTCP_E_BIT | index).to_be_bytes());
        let tag = self.rtcp.tag(&[packet]);
        packet.extend_from_slice(&tag[..self.suite.rtcp_tag_len()]);
        self.rtcp_next.insert(ssrc, index + 1);
        Ok(())
    }

    fn unprotect_rtcp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        let tag_len = self.suite.rtcp_tag_len();
        if packet.len() < 8 + SRTCP_TRAILER_LEN + tag_len || packet[0] >> 6 != 2 {
            return Err(SrtpError::Malformed);
        }
        let authed = packet.len() - tag_len;
        let body = authed - SRTCP_TRAILER_LEN;
        let ssrc = be32(&packet[4..8]);
        let trailer = be32(&packet[body..authed]);
        let index = u64::from(trailer & SRTCP_MAX_INDEX);
        let window = self.rtcp_received.get(&ssrc).copied();
        if let Some(w) = window {
            w.check(index)?;
        }
        let expected = self.rtcp.tag(&[&packet[..authed]]);
        if !bool::from(expected[..tag_len].ct_eq(&packet[authed..])) {
            return Err(SrtpError::AuthFailed);
        }
        packet.truncate(body);
        if trailer & SRTCP_E_BIT != 0 {
            self.rtcp.crypt(ssrc, index, &mut packet[8..]);
        }
        self.rtcp_received
            .entry(ssrc)
            .or_insert(ReplayWindow {
                top: index,
                seen: 0,
            })
            .accept(index);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
