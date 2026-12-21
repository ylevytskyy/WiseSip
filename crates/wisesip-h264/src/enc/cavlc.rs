//! CAVLC residual block writer (clause 9.2 in reverse): the write side of
//! [`crate::cavlc::read_residual_block`], over the same code tables.

use super::bitwriter::BitWriter;
use crate::cavlc::{ResidualBlock, tables};

/// The largest level magnitude every `suffixLength` can code with a `level_prefix` of at most 15, the
/// limit of Constrained Baseline (clause 9.2.2.1).
pub(crate) const MAX_LEVEL: i32 = 2063;

/// Writes one `residual_block_cavlc` holding `coeffs` and returns the block as the reader will parse it.
///
/// `coeffs[k]` is the level at the block's `k`-th scan position (for an AC block, scan position `k + 1`);
/// `nc` is the `nC` of clause 9.2.1 (-1 for a chroma DC block) and `max_num_coeff` is 4 (chroma DC), 15
/// (AC) or 16. Levels past `max_num_coeff` must be 0 and every level within `-MAX_LEVEL..=MAX_LEVEL`.
pub(crate) fn write_residual_block(
    w: &mut BitWriter,
    nc: i32,
    max_num_coeff: usize,
    coeffs: &[i32; 16],
) -> ResidualBlock {
    debug_assert!(matches!(max_num_coeff, 4 | 15 | 16) && (nc == -1) == (max_num_coeff == 4));
    debug_assert!(coeffs[max_num_coeff..].iter().all(|&c| c == 0));
    debug_assert!(coeffs.iter().all(|c| c.abs() <= MAX_LEVEL));

    // The levels from the highest frequency down, each with the run of zeros before it.
    let mut levels = [0i32; 16];
    let mut runs = [0usize; 16];
    let mut total_coeff = 0;
    let mut end = max_num_coeff;
    for k in (0..max_num_coeff).rev() {
        if coeffs[k] != 0 {
            if total_coeff > 0 {
                runs[total_coeff - 1] = end - k - 1;
            }
            levels[total_coeff] = coeffs[k];
            total_coeff += 1;
            end = k;
        }
    }
    let total_zeros = match total_coeff {
        0 => 0,
        // The zeros below the lowest coefficient complete the count; they are not sent as a run.
        _ => {
            let last = coeffs.iter().rposition(|&c| c != 0).expect("a coefficient");
            last + 1 - total_coeff
        }
    };
    let trailing_ones = levels[..total_coeff]
        .iter()
        .take(3)
        .take_while(|l| l.abs() == 1)
        .count();

    write_coeff_token(w, nc, total_coeff, trailing_ones);
    let block = ResidualBlock {
        nc,
        total_coeff: total_coeff as u8,
        trailing_ones: trailing_ones as u8,
        total_zeros: total_zeros as u8,
        coeffs: *coeffs,
    };
    if total_coeff == 0 {
        return block;
    }

    // Clause 9.2.2 in reverse: the signs of the trailing ones, then every other level.
    let mut suffix_length: u32 = if total_coeff > 10 && trailing_ones < 3 {
        1
    } else {
        0
    };
    for (i, &level) in levels[..total_coeff].iter().enumerate() {
        if i < trailing_ones {
            w.put_bit(level < 0);
            continue;
        }
        let mut level_code = if level > 0 {
            2 * level - 2
        } else {
            -2 * level - 1
        } as u32;
        // With fewer than 3 trailing ones the first other level cannot be 1 or -1.
        if i == trailing_ones && trailing_ones < 3 {
            level_code -= 2;
        }
        let (prefix, suffix, suffix_size) = if suffix_length == 0 {
            match level_code {
                0..14 => (level_code, 0, 0),
                14..30 => (14, level_code - 14, 4),
                _ => (15, level_code - 30, 12),
            }
        } else if level_code < 15 << suffix_length {
            (
                level_code >> suffix_length,
                level_code & ((1 << suffix_length) - 1),
                suffix_length,
            )
        } else {
            (15, level_code - (15 << suffix_length), 12)
        };
        debug_assert!(suffix_size == 0 || suffix < 1 << suffix_size);
        w.put_bits(1, prefix + 1);
        w.put_bits(suffix, suffix_size);
        if suffix_length == 0 {
            suffix_length = 1;
        }
        if level.abs() > (3 << (suffix_length - 1)) && suffix_length < 6 {
            suffix_length += 1;
        }
    }

    // total_zeros (clause 9.2.3), then the run before each coefficient but the lowest while zeros are
    // left (clause 9.2.4).
    if total_coeff < max_num_coeff {
        let (len, code) = if max_num_coeff == 4 {
            (
                tables::CHROMA_DC_TOTAL_ZEROS_LEN[total_coeff - 1][total_zeros],
                tables::CHROMA_DC_TOTAL_ZEROS_CODE[total_coeff - 1][total_zeros],
            )
        } else {
            (
                tables::TOTAL_ZEROS_LEN[total_coeff - 1][total_zeros],
                tables::TOTAL_ZEROS_CODE[total_coeff - 1][total_zeros],
            )
        };
        w.put_bits(u32::from(code), u32::from(len));
    }
    let mut zeros_left = total_zeros;
    for &run in &runs[..total_coeff - 1] {
        if zeros_left == 0 {
            break;
        }
        let table = zeros_left.min(7) - 1;
        w.put_bits(
            u32::from(tables::RUN_BEFORE_CODE[table][run]),
            u32::from(tables::RUN_BEFORE_LEN[table][run]),
        );
        zeros_left -= run;
    }
    block
}

/// `coeff_token` for `nc` (clause 9.2.1, Table 9-5).
fn write_coeff_token(w: &mut BitWriter, nc: i32, total_coeff: usize, trailing_ones: usize) {
    let column = match nc {
        -1 => {
            w.put_bits(
                u32::from(tables::CHROMA_DC_TOKEN_CODE[trailing_ones][total_coeff]),
                u32::from(tables::CHROMA_DC_TOKEN_LEN[trailing_ones][total_coeff]),
            );
            return;
        }
        0..=1 => 0,
        2..=3 => 1,
        4..=7 => 2,
        _ => {
            // 8 <= nC: 6 bits, `total_coeff - 1` then `trailing_ones`; 000011 is an empty block.
            let code = match total_coeff {
                0 => 3,
                _ => (total_coeff - 1) << 2 | trailing_ones,
            };
            w.put_bits(code as u32, 6);
            return;
        }
    };
    w.put_bits(
        u32::from(tables::COEFF_TOKEN_CODE[column][trailing_ones][total_coeff]),
        u32::from(tables::COEFF_TOKEN_LEN[column][trailing_ones][total_coeff]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bits::BitReader;
    use crate::cavlc::read_residual_block;

    /// xorshift32: a seeded source of test blocks.
    struct Rng(u32);

    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0
        }
        fn below(&mut self, n: u32) -> u32 {
            self.next() % n
        }
    }

    fn bit_string(w: &BitWriter) -> String {
        let bits = w.bit_len();
        let bytes = w.clone().finish_rbsp();
        (0..bits)
            .map(|i| {
                if bytes[i / 8] & (0x80 >> (i % 8)) != 0 {
                    '1'
                } else {
                    '0'
                }
            })
            .collect()
    }

    #[test]
    fn a_block_is_written_as_the_bits_of_a_worked_example() {
        // Scan order 0, 3, 0, 1, -1, -1, 0, 1 with nC 0: coeff_token for 5 coefficients and 3 trailing
        // ones (0000100), their signs from the highest frequency (0, 1, 1), level 1 (1), level 3 (0010),
        // total_zeros 3 (111), then run_before 1, 0, 0, 1 (10, 1, 1, 01).
        let mut coeffs = [0; 16];
        coeffs[..8].copy_from_slice(&[0, 3, 0, 1, -1, -1, 0, 1]);
        let mut w = BitWriter::new();
        let block = write_residual_block(&mut w, 0, 16, &coeffs);
        assert_eq!(bit_string(&w), "000010001110010111101101");
        assert_eq!(
            (block.total_coeff, block.trailing_ones, block.total_zeros),
            (5, 3, 3)
        );
    }

    #[test]
    fn any_block_is_read_back_by_the_decoders_reader_with_equal_levels_and_bit_count() {
        let mut rng = Rng(0x1234_5678);
        let ncs = [-1, 0, 1, 2, 3, 4, 5, 7, 8, 9, 16];
        // What the random blocks covered: (nC, total_coeff) pairs, trailing-ones counts, and the three
        // level forms: a prefix below 14, the prefix 14 with a 4-bit suffix, the escape (prefix 15).
        let mut seen_tokens = std::collections::BTreeSet::new();
        let mut seen_trailing_ones = [false; 4];
        let mut largest = 0;
        let mut blocks_with_a_large_first_level = 0;
        for round in 0..40_000 {
            let nc = ncs[rng.below(ncs.len() as u32) as usize];
            let max_num_coeff = match nc {
                -1 => 4,
                _ if rng.below(2) == 0 => 15,
                _ => 16,
            };
            let total = rng.below(max_num_coeff as u32 + 1) as usize;
            let mut coeffs = [0i32; 16];
            let mut placed = 0;
            while placed < total {
                let at = rng.below(max_num_coeff as u32) as usize;
                if coeffs[at] != 0 {
                    continue;
                }
                let magnitude = match rng.below(8) {
                    0..=3 => 1,
                    4 => 1 + rng.below(3) as i32,
                    5 => 1 + rng.below(20) as i32,
                    6 => 1 + rng.below(200) as i32,
                    _ => 1 + rng.below(MAX_LEVEL as u32) as i32,
                };
                coeffs[at] = if rng.below(2) == 0 {
                    magnitude
                } else {
                    -magnitude
                };
                placed += 1;
            }
            // The extremes, which random draws rarely reach.
            if total > 0 && round % 97 == 0 {
                let last = coeffs.iter().rposition(|&c| c != 0).expect("a level");
                coeffs[last] = if round % 2 == 0 {
                    MAX_LEVEL
                } else {
                    -MAX_LEVEL
                };
            }

            let mut w = BitWriter::new();
            let written = write_residual_block(&mut w, nc, max_num_coeff, &coeffs);
            let bits = w.bit_len();
            let bytes = w.finish_rbsp();
            let mut r = BitReader::new(&bytes);
            let read = read_residual_block(&mut r, nc, max_num_coeff).unwrap_or_else(|e| {
                panic!("round {round}: nC {nc}, {max_num_coeff} coefficients, {coeffs:?}: {e}")
            });
            assert_eq!(read.coeffs, coeffs, "round {round}: nC {nc}");
            assert_eq!(usize::from(read.total_coeff), total, "round {round}");
            assert_eq!(r.position(), bits, "round {round}: bit count, {coeffs:?}");
            assert_eq!(written, read, "round {round}: the block the writer reports");

            seen_tokens.insert((nc, total));
            seen_trailing_ones[usize::from(read.trailing_ones)] = true;
            largest = largest.max(coeffs.iter().map(|c| c.abs()).max().unwrap_or(0));
            // The level coded first is the one at the highest frequency: with no trailing one before it,
            // 16 or more needs the escape at suffixLength 0.
            if coeffs
                .iter()
                .rev()
                .find(|&&c| c != 0)
                .is_some_and(|c| c.abs() >= 16)
            {
                blocks_with_a_large_first_level += 1;
            }
        }
        for nc in ncs {
            let max = if nc == -1 { 4 } else { 16 };
            for total in 0..=max {
                assert!(
                    seen_tokens.contains(&(nc, total)),
                    "no block with nC {nc} and {total} coefficients"
                );
            }
        }
        assert_eq!(seen_trailing_ones, [true; 4]);
        assert_eq!(largest, MAX_LEVEL);
        assert!(blocks_with_a_large_first_level > 1000);
    }
}
