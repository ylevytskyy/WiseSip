//! G.711 µ-law and A-law (ITU-T G.711), following the reference algorithms of the ITU-T G.191
//! software tools: 16-bit linear PCM in, one byte per sample out, and back.

use crate::AudioCodec;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Law {
    /// µ-law (PCMU), RTP payload type 0.
    Mu,
    /// A-law (PCMA), RTP payload type 8.
    A,
}

/// Encode one sample.
pub fn encode_sample(law: Law, sample: i16) -> u8 {
    match law {
        Law::Mu => mu_compress(sample),
        Law::A => a_compress(sample),
    }
}

/// Decode one code.
pub fn decode_sample(law: Law, code: u8) -> i16 {
    match law {
        Law::Mu => mu_expand(code),
        Law::A => a_expand(code),
    }
}

/// The magnitude G.711 works on: the sample for positive values, its one's complement for
/// negative ones.
fn magnitude(sample: i16) -> u16 {
    if sample < 0 {
        !sample as u16
    } else {
        sample as u16
    }
}

fn mu_compress(sample: i16) -> u8 {
    // 14 bits of magnitude plus the bias of 33, clipped to 13 bits.
    let biased = ((magnitude(sample) >> 2) + 33).min(0x1fff);
    // The segment is the position of the highest set bit above bit 5.
    let mut segment = 1;
    let mut rest = biased >> 6;
    while rest != 0 {
        segment += 1;
        rest >>= 1;
    }
    let high = 8 - segment;
    let low = 0xf - ((biased >> segment) & 0xf);
    let code = (high << 4 | low) as u8;
    if sample >= 0 { code | 0x80 } else { code }
}

fn mu_expand(code: u8) -> i16 {
    let inverted = !code;
    let exponent = i32::from((inverted >> 4) & 7);
    let mantissa = i32::from(inverted & 0xf);
    let step = 4 << (exponent + 1);
    let magnitude = (0x80 << exponent) + step * mantissa + step / 2 - 4 * 33;
    (if code < 0x80 { -magnitude } else { magnitude }) as i16
}

fn a_compress(sample: i16) -> u8 {
    // 12 bits of magnitude.
    let mut value = magnitude(sample) >> 4;
    if value > 15 {
        let mut exponent = 1;
        while value > 16 + 15 {
            value >>= 1;
            exponent += 1;
        }
        value = value - 16 + (exponent << 4);
    }
    if sample >= 0 {
        value |= 0x80;
    }
    // Every other bit is inverted on the wire.
    value as u8 ^ 0x55
}

fn a_expand(code: u8) -> i16 {
    let value = (code ^ 0x55) & 0x7f;
    let exponent = value >> 4;
    let mut mantissa = i32::from(value & 0xf);
    if exponent > 0 {
        mantissa += 16;
    }
    mantissa = (mantissa << 4) + 8;
    if exponent > 1 {
        mantissa <<= exponent - 1;
    }
    (if code > 127 { mantissa } else { -mantissa }) as i16
}

/// G.711 as a codec plugin: one byte per sample at 8 kHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct G711(pub Law);

impl AudioCodec for G711 {
    fn payload_type(&self) -> u8 {
        match self.0 {
            Law::Mu => 0,
            Law::A => 8,
        }
    }

    fn clock_rate(&self) -> u32 {
        8000
    }

    fn encode(&mut self, pcm: &[i16], out: &mut Vec<u8>) {
        out.extend(pcm.iter().map(|s| encode_sample(self.0, *s)));
    }

    fn decode(&mut self, payload: &[u8], out: &mut Vec<i16>) {
        out.extend(payload.iter().map(|c| decode_sample(self.0, *c)));
    }
}
