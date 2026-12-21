//! RBSP bit writer with Exp-Golomb codes (clause 9.1) and the NAL unit wrapper with emulation prevention
//! (clause 7.4.1): the write side of [`crate::bits::BitReader`] and [`crate::nal`].

/// Writes bits MSB first into an RBSP.
#[derive(Debug, Default, Clone)]
pub struct BitWriter {
    bytes: Vec<u8>,
    /// Bits of the last byte already written, 0 to 7; 0 means the writer is byte aligned.
    used: u32,
}

/// Where a [`BitWriter`] was: [`BitWriter::rollback`] goes back to it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Checkpoint {
    bytes: usize,
    used: u32,
    /// The last byte as it was, since later bits are or-ed into it.
    last: u8,
    bits: usize,
}

impl Checkpoint {
    /// Bits written when the checkpoint was taken.
    pub(super) fn bit_len(&self) -> usize {
        self.bits
    }
}

impl BitWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the next bit starts a byte.
    pub fn is_aligned(&self) -> bool {
        self.used == 0
    }

    /// Bits written so far.
    pub fn bit_len(&self) -> usize {
        match self.used {
            0 => self.bytes.len() * 8,
            used => (self.bytes.len() - 1) * 8 + used as usize,
        }
    }

    /// The writer's position, for [`BitWriter::rollback`].
    pub(super) fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            bytes: self.bytes.len(),
            used: self.used,
            last: self.bytes.last().copied().unwrap_or(0),
            bits: self.bit_len(),
        }
    }

    /// Takes back every bit written since `checkpoint`.
    pub(super) fn rollback(&mut self, checkpoint: Checkpoint) {
        self.bytes.truncate(checkpoint.bytes);
        if let Some(last) = self.bytes.last_mut() {
            *last = checkpoint.last;
        }
        self.used = checkpoint.used;
    }

    pub fn put_bit(&mut self, bit: bool) {
        self.put_bits(u32::from(bit), 1);
    }

    /// `u(n)`: the low `n` bits of `value`, MSB first; `n` is at most 32.
    pub fn put_bits(&mut self, value: u32, n: u32) {
        debug_assert!(n <= 32);
        let mut left = n;
        while left > 0 {
            if self.used == 0 {
                self.bytes.push(0);
            }
            let take = (8 - self.used).min(left);
            let chunk = (value >> (left - take)) & ((1 << take) - 1);
            let last = self.bytes.len() - 1;
            self.bytes[last] |= (chunk << (8 - self.used - take)) as u8;
            self.used = (self.used + take) % 8;
            left -= take;
        }
    }

    /// `ue(v)`.
    pub fn put_ue(&mut self, value: u32) {
        let code = u64::from(value) + 1;
        let len = 64 - code.leading_zeros();
        self.put_bits(0, len - 1);
        if len > 32 {
            self.put_bits(1, len - 32);
        }
        self.put_bits(code as u32, len.min(32));
    }

    /// `se(v)`. `i32::MIN` has no code of at most 32 leading zeros that the reader accepts and is not used
    /// by any syntax element.
    pub fn put_se(&mut self, value: i32) {
        let magnitude = value.unsigned_abs();
        self.put_ue(if value > 0 {
            2 * magnitude - 1
        } else {
            magnitude.wrapping_mul(2)
        });
    }

    /// Zero bits up to the next byte boundary (`pcm_alignment_zero_bit`); nothing when already aligned.
    pub fn align_with_zeros(&mut self) {
        self.used = 0;
    }

    /// Whole bytes; the writer must be byte aligned.
    pub fn put_bytes(&mut self, bytes: &[u8]) {
        debug_assert!(self.is_aligned());
        if self.is_aligned() {
            self.bytes.extend_from_slice(bytes);
        } else {
            for &byte in bytes {
                self.put_bits(u32::from(byte), 8);
            }
        }
    }

    /// Appends `rbsp_trailing_bits` (a one, then zeros to the byte boundary) and returns the RBSP.
    pub fn finish_rbsp(mut self) -> Vec<u8> {
        self.put_bit(true);
        self.bytes
    }
}

/// One NAL unit in the form [`crate::Decoder::decode_nal`] takes: the header byte, then `rbsp` with an
/// emulation-prevention byte `03` before every byte of 0 to 3 that follows two zero bytes, so the payload
/// never contains a start code. A payload ending in two zero bytes gets a final `03`, so the zeros are not
/// taken for padding after the NAL unit.
pub fn nal_unit(nal_ref_idc: u8, nal_unit_type: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rbsp.len() + rbsp.len() / 64 + 2);
    out.push((nal_ref_idc & 3) << 5 | (nal_unit_type & 0x1f));
    let mut zeros = 0;
    for &byte in rbsp {
        if zeros >= 2 && byte <= 3 {
            out.push(3);
            zeros = 0;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    if zeros >= 2 {
        out.push(3);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bits written the plain way, to compare a rolled-back writer with.
    fn straight(bits: &[(u32, u32)]) -> Vec<u8> {
        let mut w = BitWriter::new();
        for &(value, n) in bits {
            w.put_bits(value, n);
        }
        w.finish_rbsp()
    }

    #[test]
    fn a_rollback_takes_back_every_bit_written_since_the_checkpoint_whatever_the_alignment() {
        // The checkpoint falls at every bit position of a byte, and the writes after it end at every
        // other one, so the half-filled last byte must come back as it was.
        for before in 0..=17u32 {
            for after in 1..=20u32 {
                let mut w = BitWriter::new();
                w.put_bits(0b10_1010_1010_1010_1010 & ((1 << before) - 1), before);
                let checkpoint = w.checkpoint();
                assert_eq!(checkpoint.bit_len(), before as usize);
                w.put_bits((1 << after) - 1, after);
                w.rollback(checkpoint);
                assert_eq!(w.bit_len(), before as usize);
                w.put_bits(0, 3);
                let expected = straight(&[
                    (0b10_1010_1010_1010_1010 & ((1 << before) - 1), before),
                    (0, 3),
                ]);
                assert_eq!(
                    w.finish_rbsp(),
                    expected,
                    "{before} bits kept, {after} undone"
                );
            }
        }
    }
}
