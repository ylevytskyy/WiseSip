//! RBSP bit reader with Exp-Golomb codes (H.264 clause 9.1).

/// Why a bit read failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitError {
    /// The data ended before the syntax element did.
    Truncated,
    /// An Exp-Golomb code with more than 31 leading zeros: its value would not fit in 32 bits.
    ExpGolombOverflow,
}

/// Reads bits MSB first from an RBSP.
pub struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    /// Bit position of the `rbsp_stop_one_bit`: the last set bit of `data`, found once. `None` for all zeros.
    stop_bit: Option<usize>,
}

fn find_stop_bit(data: &[u8]) -> Option<usize> {
    let last = data.iter().rposition(|&b| b != 0)?;
    Some(last * 8 + 7 - data[last].trailing_zeros() as usize)
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        BitReader {
            data,
            pos: 0,
            stop_bit: find_stop_bit(data),
        }
    }

    /// A reader that starts `bit_offset` bits into `data`.
    pub fn from_bit_offset(data: &'a [u8], bit_offset: usize) -> Self {
        BitReader {
            data,
            pos: bit_offset,
            stop_bit: find_stop_bit(data),
        }
    }

    /// `more_rbsp_data()` (clause 7.2): true while a bit before the `rbsp_stop_one_bit` is unread. The stop
    /// bit is the last set bit of the data.
    pub fn more_rbsp_data(&self) -> bool {
        self.stop_bit.is_some_and(|stop_bit| self.pos < stop_bit)
    }

    /// Bits read so far.
    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn read_bit(&mut self) -> Result<bool, BitError> {
        let byte = self.data.get(self.pos / 8).ok_or(BitError::Truncated)?;
        let bit = (byte >> (7 - self.pos % 8)) & 1 == 1;
        self.pos += 1;
        Ok(bit)
    }

    /// `u(n)` for `n <= 32`.
    pub fn read_bits(&mut self, n: u32) -> Result<u32, BitError> {
        assert!(n <= 32, "read_bits reads at most 32 bits");
        let mut value = 0u64;
        for _ in 0..n {
            value = (value << 1) | u64::from(self.read_bit()?);
        }
        Ok(value as u32)
    }

    /// `ue(v)`: the range of codeNum is 0 to 2^32 - 2.
    pub fn read_ue(&mut self) -> Result<u32, BitError> {
        let mut leading_zeros = 0u32;
        while !self.read_bit()? {
            leading_zeros += 1;
            if leading_zeros > 31 {
                return Err(BitError::ExpGolombOverflow);
            }
        }
        let suffix = self.read_bits(leading_zeros)?;
        Ok(((1u64 << leading_zeros) - 1 + u64::from(suffix)) as u32)
    }

    /// `se(v)`.
    pub fn read_se(&mut self) -> Result<i32, BitError> {
        let code = i64::from(self.read_ue()?);
        let magnitude = ((code + 1) / 2) as i32;
        Ok(if code % 2 == 1 { magnitude } else { -magnitude })
    }
}
