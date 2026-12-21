//! CAVLC residual block parsing (H.264 clause 9.2).
//!
//! The code tables in `tables.rs` are Tables 9-5, 9-7, 9-8, 9-9 (a) and 9-10 of the standard.

pub(crate) mod tables;
mod vlc;

use std::fmt;
use std::sync::OnceLock;

use crate::bits::{BitError, BitReader};
use vlc::{Vlc, VlcError};

/// One parsed `residual_block_cavlc`: the levels placed at their scan positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResidualBlock {
    /// The `nC` the `coeff_token` table was chosen with: -1 for a chroma DC block.
    pub nc: i32,
    pub total_coeff: u8,
    pub trailing_ones: u8,
    pub total_zeros: u8,
    /// `coeffLevel`: index `k` is the `k`-th scan position of the block (for an AC block, scan position
    /// `k + 1`). Positions past the block's `maxNumCoeff` stay 0.
    pub coeffs: [i32; 16],
}

impl ResidualBlock {
    /// A block that was not coded: no coefficients.
    pub const EMPTY: ResidualBlock = ResidualBlock {
        nc: 0,
        total_coeff: 0,
        trailing_ones: 0,
        total_zeros: 0,
        coeffs: [0; 16],
    };
}

/// Why a residual block failed to parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CavlcError {
    /// The data ended inside the block.
    Truncated,
    /// Any other bit-reader failure.
    Bits(BitError),
    /// The bits do not start any `coeff_token` of the chosen table.
    InvalidCoeffToken,
    /// `coeff_token` names more coefficients than the block holds.
    TooManyCoefficients,
    /// `level_prefix` above 15, which Constrained Baseline does not allow.
    LevelPrefixTooLong,
    /// `total_zeros` has no code, or puts a coefficient past the end of the block.
    InvalidTotalZeros,
    /// `run_before` has no code, or is longer than the zeros left.
    InvalidRunBefore,
}

impl From<BitError> for CavlcError {
    fn from(e: BitError) -> Self {
        match e {
            BitError::Truncated => CavlcError::Truncated,
            other => CavlcError::Bits(other),
        }
    }
}

impl fmt::Display for CavlcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CavlcError::Truncated => write!(f, "residual block ends early"),
            CavlcError::Bits(_) => write!(f, "residual block has an unreadable code"),
            CavlcError::InvalidCoeffToken => write!(f, "invalid coeff_token"),
            CavlcError::TooManyCoefficients => write!(f, "more coefficients than the block holds"),
            CavlcError::LevelPrefixTooLong => write!(f, "level_prefix above 15"),
            CavlcError::InvalidTotalZeros => write!(f, "invalid total_zeros"),
            CavlcError::InvalidRunBefore => write!(f, "invalid run_before"),
        }
    }
}

impl std::error::Error for CavlcError {}

/// The decoding trees of every table, built on first use.
struct Tables {
    /// `0 <= nC < 2`, `2 <= nC < 4`, `4 <= nC < 8`; the symbol is `trailing_ones * 17 + total_coeff`.
    coeff_token: [Vlc; 3],
    /// `nC = -1`; the symbol is `trailing_ones * 5 + total_coeff`.
    chroma_dc_coeff_token: Vlc,
    /// Indexed by `total_coeff - 1`; the symbol is `total_zeros`.
    total_zeros: Vec<Vlc>,
    chroma_dc_total_zeros: Vec<Vlc>,
    /// Indexed by `min(zerosLeft, 7) - 1`; the symbol is `run_before`.
    run_before: Vec<Vlc>,
}

/// The tree of the codes in `len` and `code`, in step; an entry's symbol is its index.
fn tree<'a>(len: impl IntoIterator<Item = &'a u8>, code: impl IntoIterator<Item = &'a u8>) -> Vlc {
    Vlc::new(
        len.into_iter()
            .zip(code)
            .enumerate()
            .filter(|(_, (len, _))| **len != 0)
            .map(|(symbol, (&len, &code))| (len, u32::from(code), symbol as u16)),
    )
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| Tables {
        coeff_token: std::array::from_fn(|i| {
            tree(
                tables::COEFF_TOKEN_LEN[i].iter().flatten(),
                tables::COEFF_TOKEN_CODE[i].iter().flatten(),
            )
        }),
        chroma_dc_coeff_token: tree(
            tables::CHROMA_DC_TOKEN_LEN.iter().flatten(),
            tables::CHROMA_DC_TOKEN_CODE.iter().flatten(),
        ),
        total_zeros: std::iter::zip(&tables::TOTAL_ZEROS_LEN, &tables::TOTAL_ZEROS_CODE)
            .map(|(len, code)| tree(len, code))
            .collect(),
        chroma_dc_total_zeros: std::iter::zip(
            &tables::CHROMA_DC_TOTAL_ZEROS_LEN,
            &tables::CHROMA_DC_TOTAL_ZEROS_CODE,
        )
        .map(|(len, code)| tree(len, code))
        .collect(),
        run_before: std::iter::zip(&tables::RUN_BEFORE_LEN, &tables::RUN_BEFORE_CODE)
            .map(|(len, code)| tree(len, code))
            .collect(),
    })
}

/// Reads `coeff_token` for `nc` (clause 9.2.1, Table 9-5): `(total_coeff, trailing_ones)`.
fn read_coeff_token(r: &mut BitReader, nc: i32) -> Result<(usize, usize), CavlcError> {
    let tables = tables();
    let (tree, stride) = match nc {
        -1 => (&tables.chroma_dc_coeff_token, 5),
        0..=1 => (&tables.coeff_token[0], 17),
        2..=3 => (&tables.coeff_token[1], 17),
        4..=7 => (&tables.coeff_token[2], 17),
        _ => {
            // 8 <= nC: a 6-bit fixed-length code, `total_coeff - 1` then `trailing_ones`; 000011 is
            // an empty block.
            let code = r.read_bits(6)?;
            if code == 3 {
                return Ok((0, 0));
            }
            let (total_coeff, trailing_ones) = ((code >> 2) as usize + 1, (code & 3) as usize);
            if trailing_ones > total_coeff {
                return Err(CavlcError::InvalidCoeffToken);
            }
            return Ok((total_coeff, trailing_ones));
        }
    };
    match tree.read(r) {
        Ok(symbol) => Ok((usize::from(symbol) % stride, usize::from(symbol) / stride)),
        Err(VlcError::Bits(e)) => Err(e.into()),
        Err(VlcError::NoSuchCode) => Err(CavlcError::InvalidCoeffToken),
    }
}

/// Reads `level_prefix`: the number of leading zero bits before a one (clause 9.2.2.1).
fn read_level_prefix(r: &mut BitReader) -> Result<u32, CavlcError> {
    let mut prefix = 0;
    while !r.read_bit()? {
        prefix += 1;
        if prefix > 15 {
            return Err(CavlcError::LevelPrefixTooLong);
        }
    }
    Ok(prefix)
}

/// Reads one `residual_block_cavlc(coeffLevel, startIdx, endIdx, maxNumCoeff)` of clause 7.3.5.3.2 with
/// `nc` the `nC` of clause 9.2.1 (-1 for a chroma DC block) and `max_num_coeff` 4 (chroma DC), 15 (AC) or
/// 16.
///
/// # Panics
///
/// When `nc` is below -1, `max_num_coeff` is not 4, 15 or 16, or a chroma DC `nc` is not paired with a
/// `max_num_coeff` of 4. Those come from the caller, never from the bitstream.
pub fn read_residual_block(
    r: &mut BitReader,
    nc: i32,
    max_num_coeff: usize,
) -> Result<ResidualBlock, CavlcError> {
    assert!(nc >= -1, "nC is at least -1");
    assert!(
        matches!(max_num_coeff, 4 | 15 | 16),
        "maxNumCoeff is 4, 15 or 16"
    );
    assert_eq!(nc == -1, max_num_coeff == 4, "chroma DC pairs nC -1 and 4");

    let (total_coeff, trailing_ones) = read_coeff_token(r, nc)?;
    let mut block = ResidualBlock {
        nc,
        total_coeff: total_coeff as u8,
        trailing_ones: trailing_ones as u8,
        ..ResidualBlock::EMPTY
    };
    if total_coeff == 0 {
        return Ok(block);
    }
    if total_coeff > max_num_coeff {
        return Err(CavlcError::TooManyCoefficients);
    }

    // Levels, highest frequency first (clause 9.2.2).
    let mut level_val = [0i32; 16];
    let mut suffix_length: u32 = if total_coeff > 10 && trailing_ones < 3 {
        1
    } else {
        0
    };
    for (i, level) in level_val.iter_mut().enumerate().take(total_coeff) {
        if i < trailing_ones {
            *level = 1 - 2 * i32::from(r.read_bit()?);
            continue;
        }
        let prefix = read_level_prefix(r)?;
        let mut level_code = (prefix.min(15) << suffix_length) as i32;
        let suffix_size = if prefix == 14 && suffix_length == 0 {
            4
        } else if prefix >= 15 {
            prefix - 3
        } else {
            suffix_length
        };
        if suffix_size > 0 {
            level_code += r.read_bits(suffix_size)? as i32;
        }
        if prefix >= 15 && suffix_length == 0 {
            level_code += 15;
        }
        if i == trailing_ones && trailing_ones < 3 {
            level_code += 2;
        }
        *level = if level_code % 2 == 0 {
            (level_code + 2) >> 1
        } else {
            (-level_code - 1) >> 1
        };
        if suffix_length == 0 {
            suffix_length = 1;
        }
        if level.abs() > (3 << (suffix_length - 1)) && suffix_length < 6 {
            suffix_length += 1;
        }
    }

    // total_zeros, then the run of zeros before each coefficient (clauses 9.2.3 and 9.2.4).
    let mut zeros_left = 0usize;
    if total_coeff < max_num_coeff {
        let tables = tables();
        let tree = if max_num_coeff == 4 {
            &tables.chroma_dc_total_zeros[total_coeff - 1]
        } else {
            &tables.total_zeros[total_coeff - 1]
        };
        zeros_left = match tree.read(r) {
            Ok(zeros) => usize::from(zeros),
            Err(VlcError::Bits(e)) => return Err(e.into()),
            Err(VlcError::NoSuchCode) => return Err(CavlcError::InvalidTotalZeros),
        };
        if total_coeff + zeros_left > max_num_coeff {
            return Err(CavlcError::InvalidTotalZeros);
        }
    }
    block.total_zeros = zeros_left as u8;
    let mut run_val = [0usize; 16];
    for run in run_val.iter_mut().take(total_coeff - 1) {
        if zeros_left == 0 {
            break;
        }
        let tree = &tables().run_before[zeros_left.min(7) - 1];
        *run = match tree.read(r) {
            Ok(run) => usize::from(run),
            Err(VlcError::Bits(e)) => return Err(e.into()),
            Err(VlcError::NoSuchCode) => return Err(CavlcError::InvalidRunBefore),
        };
        if *run > zeros_left {
            return Err(CavlcError::InvalidRunBefore);
        }
        zeros_left -= *run;
    }
    run_val[total_coeff - 1] = zeros_left;

    // Place the levels from the lowest frequency up.
    let mut coeff_num = 0usize;
    for i in (0..total_coeff).rev() {
        coeff_num += run_val[i];
        block.coeffs[coeff_num] = level_val[i];
        coeff_num += 1;
    }
    Ok(block)
}
