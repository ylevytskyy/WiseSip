//! RTP data packets (RFC 3550 section 5.1).

/// The fixed header is 12 bytes.
const FIXED: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RtpError {
    #[error("the packet is shorter than its header says")]
    TooShort,
    #[error("RTP version {0}, expected 2")]
    BadVersion(u8),
    #[error("the padding count does not fit the packet")]
    BadPadding,
}

/// A received packet. `payload` borrows from the datagram, without padding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtpPacket<'a> {
    pub marker: bool,
    pub payload_type: u8,
    pub sequence: u16,
    pub timestamp: u32,
    pub ssrc: u32,
    pub csrc: Vec<u32>,
    pub payload: &'a [u8],
}

/// The header fields we set when sending. No padding, extension or CSRC list is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtpHeader {
    pub marker: bool,
    /// Only the low 7 bits are used.
    pub payload_type: u8,
    pub sequence: u16,
    pub timestamp: u32,
    pub ssrc: u32,
}

fn be32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

impl<'a> RtpPacket<'a> {
    /// Read one datagram. The header extension, if any, is skipped.
    pub fn parse(bytes: &'a [u8]) -> Result<RtpPacket<'a>, RtpError> {
        if bytes.len() < FIXED {
            return Err(RtpError::TooShort);
        }
        let version = bytes[0] >> 6;
        if version != 2 {
            return Err(RtpError::BadVersion(version));
        }
        let padded = bytes[0] & 0x20 != 0;
        let extended = bytes[0] & 0x10 != 0;
        let csrc_count = usize::from(bytes[0] & 0x0f);

        let mut rest = &bytes[FIXED..];
        let csrc_bytes = rest.get(..csrc_count * 4).ok_or(RtpError::TooShort)?;
        let csrc = csrc_bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_be_bytes(*c))
            .collect();
        rest = &rest[csrc_count * 4..];
        if extended {
            // 16 bits of profile, 16 bits of length in 32-bit words, then that many words.
            let head = rest.get(..4).ok_or(RtpError::TooShort)?;
            let words = usize::from(u16::from_be_bytes([head[2], head[3]]));
            rest = rest.get(4 + words * 4..).ok_or(RtpError::TooShort)?;
        }
        if padded {
            let count = usize::from(*rest.last().ok_or(RtpError::BadPadding)?);
            if count == 0 || count > rest.len() {
                return Err(RtpError::BadPadding);
            }
            rest = &rest[..rest.len() - count];
        }
        Ok(RtpPacket {
            marker: bytes[1] & 0x80 != 0,
            payload_type: bytes[1] & 0x7f,
            sequence: u16::from_be_bytes([bytes[2], bytes[3]]),
            timestamp: be32(&bytes[4..8]),
            ssrc: be32(&bytes[8..12]),
            csrc,
            payload: rest,
        })
    }
}

/// Build one datagram: the fixed header and `payload`.
pub fn write_rtp(header: &RtpHeader, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(FIXED + payload.len());
    out.push(0x80);
    out.push(u8::from(header.marker) << 7 | (header.payload_type & 0x7f));
    out.extend_from_slice(&header.sequence.to_be_bytes());
    out.extend_from_slice(&header.timestamp.to_be_bytes());
    out.extend_from_slice(&header.ssrc.to_be_bytes());
    out.extend_from_slice(payload);
    out
}
