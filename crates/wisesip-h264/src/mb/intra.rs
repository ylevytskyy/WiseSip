//! Macroblock layer of an I slice (clauses 7.3.5 and 7.4.5, with `nC` from clause 9.2.1).
//!
//! This parses syntax only. Neither prediction nor the inverse transform happens here, so the intra 4x4
//! modes stay as sent (`prev_intra4x4_pred_mode_flag` or `rem_intra4x4_pred_mode`).

use std::fmt;

use crate::bits::{BitError, BitReader};
use crate::cavlc::{CavlcError, ResidualBlock, read_residual_block};

/// `coded_block_pattern` for `mb_type` I_NxN: Table 9-4, `chroma_format_idc` 1, the Intra_4x4 column,
/// indexed by `codeNum`. Bits 0 to 3 are the luma 8x8 blocks, bits 4 and 5 the chroma pattern.
pub(crate) const INTRA_CODED_BLOCK_PATTERN: [u8; 48] = [
    47, 31, 15, 0, 23, 27, 29, 30, 7, 11, 13, 14, 39, 43, 45, 46, 16, 3, 5, 10, 12, 19, 21, 26, 28,
    35, 37, 42, 44, 1, 2, 4, 8, 17, 18, 20, 24, 6, 9, 22, 25, 32, 33, 34, 36, 40, 38, 41,
];

/// The `mb_type` of an I_PCM macroblock in an I slice.
pub(crate) const MB_TYPE_I_PCM: u32 = 25;

/// How many of the 16 luma 4x4 blocks and 4 chroma 4x4 blocks per component each count `nC` neighbours.
const LUMA_BLOCKS_PER_ROW: usize = 4;
const CHROMA_BLOCKS_PER_ROW: usize = 2;

/// The `TotalCoeff` of every 4x4 block of one parsed macroblock, kept for its neighbours' `nC`.
#[derive(Debug, Clone, Copy)]
struct MbTotals {
    slice: u32,
    /// Raster order, `y * 4 + x`.
    luma: [u8; 16],
    /// Cb then Cr, raster order, `y * 2 + x`.
    chroma: [[u8; 4]; 2],
}

/// The `TotalCoeff` values of the macroblocks parsed so far in the picture: what `nC` of clause 9.2.1
/// reads from the macroblocks to the left and above. A macroblock counts as available when it was parsed
/// in the same slice.
pub struct TotalCoeffMap {
    width_mbs: usize,
    mbs: Vec<Option<MbTotals>>,
}

impl TotalCoeffMap {
    pub fn new(width_mbs: usize, height_mbs: usize) -> Self {
        TotalCoeffMap {
            width_mbs,
            mbs: vec![None; width_mbs * height_mbs],
        }
    }

    /// How many macroblocks the picture holds.
    pub(crate) fn mb_count(&self) -> usize {
        self.mbs.len()
    }

    /// Records a skipped macroblock: available to its neighbours, with no coefficients in any block.
    pub(crate) fn mark_skipped(&mut self, mb_addr: usize, slice: u32) {
        self.record(mb_addr, slice, [0; 16], [[0; 4]; 2]);
    }

    /// Records the `TotalCoeff` of every 4x4 block of the macroblock at `mb_addr` of `slice`, for the `nC` of
    /// the macroblocks after it: `luma` in raster order (`y * 4 + x`), `chroma` as Cb then Cr in raster
    /// order (`y * 2 + x`). An I_PCM macroblock counts 16 in every block (clause 9.2.1).
    pub(crate) fn record(
        &mut self,
        mb_addr: usize,
        slice: u32,
        luma: [u8; 16],
        chroma: [[u8; 4]; 2],
    ) {
        self.mbs[mb_addr] = Some(MbTotals {
            slice,
            luma,
            chroma,
        });
    }

    /// The counts `nC` reads for the macroblock at `mb_addr` of `slice` from the macroblocks to its left
    /// and above it.
    pub(crate) fn neighbours(&self, mb_addr: usize, slice: u32) -> NcNeighbours {
        NcNeighbours {
            left: self.left(mb_addr, slice).copied(),
            above: self.above(mb_addr, slice).copied(),
        }
    }

    /// Forgets every macroblock: the start of a new picture.
    pub fn clear(&mut self) {
        self.mbs.fill(None);
    }

    /// The macroblock to the left of `mb_addr`, if it is available to a macroblock of `slice`.
    fn left(&self, mb_addr: usize, slice: u32) -> Option<&MbTotals> {
        if mb_addr.is_multiple_of(self.width_mbs) {
            return None;
        }
        self.mbs[mb_addr - 1].as_ref().filter(|m| m.slice == slice)
    }

    /// The macroblock above `mb_addr`, if it is available to a macroblock of `slice`.
    fn above(&self, mb_addr: usize, slice: u32) -> Option<&MbTotals> {
        let above = mb_addr.checked_sub(self.width_mbs)?;
        self.mbs[above].as_ref().filter(|m| m.slice == slice)
    }
}

/// `nC` from the counts of the left and above neighbours (clause 9.2.1).
fn combine_nc(left: Option<u8>, above: Option<u8>) -> i32 {
    match (left, above) {
        (Some(a), Some(b)) => (i32::from(a) + i32::from(b) + 1) >> 1,
        (Some(n), None) | (None, Some(n)) => i32::from(n),
        (None, None) => 0,
    }
}

/// The coefficient-count context of one macroblock: the `TotalCoeff` values of the macroblocks to its left
/// and above it, as far as they are available to it. `nC` (clause 9.2.1) of each of its blocks follows
/// from these and from the counts of its own blocks coded so far.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NcNeighbours {
    left: Option<MbTotals>,
    above: Option<MbTotals>,
}

impl NcNeighbours {
    /// `nC` of the luma block at `(bx, by)` in 4x4 units. `counts` holds the `TotalCoeff` of this
    /// macroblock's luma blocks coded so far, in raster order.
    pub(crate) fn luma(&self, counts: &[u8; 16], bx: usize, by: usize) -> i32 {
        let a = if bx > 0 {
            Some(counts[by * LUMA_BLOCKS_PER_ROW + bx - 1])
        } else {
            self.left
                .map(|m| m.luma[by * LUMA_BLOCKS_PER_ROW + LUMA_BLOCKS_PER_ROW - 1])
        };
        let b = if by > 0 {
            Some(counts[(by - 1) * LUMA_BLOCKS_PER_ROW + bx])
        } else {
            self.above
                .map(|m| m.luma[(LUMA_BLOCKS_PER_ROW - 1) * LUMA_BLOCKS_PER_ROW + bx])
        };
        combine_nc(a, b)
    }

    /// `nC` of the chroma AC block at `(bx, by)` in 4x4 units of component `c` (0 Cb, 1 Cr). `counts` holds
    /// the `TotalCoeff` of this macroblock's blocks of that component coded so far, in raster order.
    pub(crate) fn chroma(&self, counts: &[u8; 4], c: usize, bx: usize, by: usize) -> i32 {
        let a = if bx > 0 {
            Some(counts[by * CHROMA_BLOCKS_PER_ROW + bx - 1])
        } else {
            self.left
                .map(|m| m.chroma[c][by * CHROMA_BLOCKS_PER_ROW + CHROMA_BLOCKS_PER_ROW - 1])
        };
        let b = if by > 0 {
            Some(counts[(by - 1) * CHROMA_BLOCKS_PER_ROW + bx])
        } else {
            self.above.map(|m| m.chroma[c][CHROMA_BLOCKS_PER_ROW + bx])
        };
        combine_nc(a, b)
    }
}

/// The `(x, y)` of luma 4x4 block `blk_idx` in units of 4x4 blocks (clause 6.4.3).
pub(crate) fn luma_block_position(blk_idx: usize) -> (usize, usize) {
    let (b8, b4) = (blk_idx / 4, blk_idx % 4);
    ((b8 % 2) * 2 + b4 % 2, (b8 / 2) * 2 + b4 / 2)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intra4x4Mode {
    /// `prev_intra4x4_pred_mode_flag` was 1: the predicted mode is used.
    Predicted,
    /// `rem_intra4x4_pred_mode`.
    Remainder(u8),
}

/// The samples of an I_PCM macroblock, as sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PcmSamples {
    pub luma: [u8; 256],
    pub cb: [u8; 64],
    pub cr: [u8; 64],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntraPrediction {
    /// `mb_type` 0: 16 blocks, each with its mode syntax.
    Intra4x4 { modes: [Intra4x4Mode; 16] },
    /// `mb_type` 1 to 24: `Intra16x16PredMode` 0 to 3.
    Intra16x16 { pred_mode: u8 },
    /// `mb_type` 25.
    Pcm(Box<PcmSamples>),
}

/// An I-slice macroblock's syntax elements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntraMacroblock {
    /// `mb_type` 0 to 25 of an I slice.
    pub mb_type: u32,
    pub prediction: IntraPrediction,
    /// 0 for I_PCM, which does not send it.
    pub intra_chroma_pred_mode: u8,
    /// `CodedBlockPattern`: luma bits 0 to 3, chroma pattern (0 to 2) in bits 4 and 5. For Intra_16x16 it
    /// is derived from `mb_type`; for I_PCM it is 0, as none of its blocks carries coefficients.
    pub coded_block_pattern: u8,
    /// 0 when the syntax element is absent.
    pub mb_qp_delta: i32,
    /// The Intra16x16DCLevel block; empty for the other macroblock types.
    pub luma_dc: ResidualBlock,
    /// Luma 4x4 blocks by `blkIdx`: `Intra4x4` blocks have 16 scan positions, the AC blocks of an
    /// Intra_16x16 macroblock have 15 (index `k` is scan position `k + 1`). Blocks that are not coded
    /// are empty.
    pub luma: [ResidualBlock; 16],
    /// Cb then Cr chroma DC blocks (4 coefficients each).
    pub chroma_dc: [ResidualBlock; 2],
    /// Cb then Cr chroma AC blocks by `blkIdx` (15 scan positions each, index `k` is position `k + 1`).
    pub chroma_ac: [[ResidualBlock; 4]; 2],
}

/// Why an I-slice macroblock failed to parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MbError {
    /// The data ended inside the macroblock.
    Truncated,
    /// An Exp-Golomb code too long for 32 bits.
    ExpGolombOverflow,
    /// A syntax element outside its allowed range; names the element.
    OutOfRange(&'static str),
    /// A residual block failed to parse.
    Residual(CavlcError),
    /// The macroblock address is outside the picture.
    AddressOutOfRange,
}

impl From<BitError> for MbError {
    fn from(e: BitError) -> Self {
        match e {
            BitError::Truncated => MbError::Truncated,
            BitError::ExpGolombOverflow => MbError::ExpGolombOverflow,
        }
    }
}

impl From<CavlcError> for MbError {
    fn from(e: CavlcError) -> Self {
        match e {
            CavlcError::Truncated => MbError::Truncated,
            other => MbError::Residual(other),
        }
    }
}

impl fmt::Display for MbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MbError::Truncated => write!(f, "macroblock ends early"),
            MbError::ExpGolombOverflow => write!(f, "Exp-Golomb code longer than 32 bits"),
            MbError::OutOfRange(what) => write!(f, "{what} is out of range"),
            MbError::Residual(e) => write!(f, "residual: {e}"),
            MbError::AddressOutOfRange => write!(f, "macroblock address is outside the picture"),
        }
    }
}

impl std::error::Error for MbError {}

/// Parses `macroblock_layer()` of one macroblock of an I slice (clause 7.3.5), with `r` at its first bit.
///
/// `slice` identifies the slice within the picture: a neighbour counts for `nC` only when it was parsed
/// with the same value. `map` receives this macroblock's `TotalCoeff` values for the macroblocks after it
/// and must be cleared at the start of each picture.
pub fn parse_i_macroblock(
    r: &mut BitReader,
    map: &mut TotalCoeffMap,
    mb_addr: usize,
    slice: u32,
) -> Result<IntraMacroblock, MbError> {
    if mb_addr >= map.mbs.len() {
        return Err(MbError::AddressOutOfRange);
    }
    let mb_type = r.read_ue()?;
    parse_i_macroblock_body(r, map, mb_addr, slice, mb_type)
}

/// The rest of `macroblock_layer()` of an intra macroblock after `mb_type`, given as its I-slice value
/// (0 to 25). A P slice sends the same macroblocks as `mb_type` 5 to 30. The caller checks `mb_addr`.
pub(crate) fn parse_i_macroblock_body(
    r: &mut BitReader,
    map: &mut TotalCoeffMap,
    mb_addr: usize,
    slice: u32,
    mb_type: u32,
) -> Result<IntraMacroblock, MbError> {
    if mb_type > MB_TYPE_I_PCM {
        return Err(MbError::OutOfRange("mb_type"));
    }
    if mb_type == MB_TYPE_I_PCM {
        return parse_pcm(r, map, mb_addr, slice);
    }

    let prediction = if mb_type == 0 {
        let mut modes = [Intra4x4Mode::Predicted; 16];
        for mode in &mut modes {
            if !r.read_bit()? {
                *mode = Intra4x4Mode::Remainder(r.read_bits(3)? as u8);
            }
        }
        IntraPrediction::Intra4x4 { modes }
    } else {
        IntraPrediction::Intra16x16 {
            pred_mode: ((mb_type - 1) % 4) as u8,
        }
    };
    let intra_chroma_pred_mode = r.read_ue()?;
    if intra_chroma_pred_mode > 3 {
        return Err(MbError::OutOfRange("intra_chroma_pred_mode"));
    }

    let intra16x16 = mb_type != 0;
    let coded_block_pattern = if intra16x16 {
        // Table 7-11: mb_type 1 to 24 are 4 prediction modes x 3 chroma patterns x 2 luma patterns.
        let t = mb_type - 1;
        let luma = if t >= 12 { 15 } else { 0 };
        (luma | ((t / 4) % 3) << 4) as u8
    } else {
        let code_num = r.read_ue()?;
        *INTRA_CODED_BLOCK_PATTERN
            .get(code_num as usize)
            .ok_or(MbError::OutOfRange("coded_block_pattern"))?
    };
    let mut mb_qp_delta = 0;
    if coded_block_pattern != 0 || intra16x16 {
        mb_qp_delta = r.read_se()?;
        if !(-26..=25).contains(&mb_qp_delta) {
            return Err(MbError::OutOfRange("mb_qp_delta"));
        }
    }

    let residual = read_residual(r, map, mb_addr, slice, coded_block_pattern, intra16x16)?;
    Ok(IntraMacroblock {
        mb_type,
        prediction,
        intra_chroma_pred_mode: intra_chroma_pred_mode as u8,
        coded_block_pattern,
        mb_qp_delta,
        luma_dc: residual.luma_dc,
        luma: residual.luma,
        chroma_dc: residual.chroma_dc,
        chroma_ac: residual.chroma_ac,
    })
}

/// The residual blocks of one macroblock, as `read_residual` parses them.
pub(crate) struct Residual {
    pub luma_dc: ResidualBlock,
    pub luma: [ResidualBlock; 16],
    pub chroma_dc: [ResidualBlock; 2],
    pub chroma_ac: [[ResidualBlock; 4]; 2],
}

/// `residual( )` of clause 7.3.5.3 for a non-PCM macroblock, with `nC` from the neighbours in `map`.
/// Records the macroblock's `TotalCoeff` values in `map` once every block has parsed.
pub(crate) fn read_residual(
    r: &mut BitReader,
    map: &mut TotalCoeffMap,
    mb_addr: usize,
    slice: u32,
    coded_block_pattern: u8,
    intra16x16: bool,
) -> Result<Residual, MbError> {
    let mut mb = Residual {
        luma_dc: ResidualBlock::EMPTY,
        luma: [ResidualBlock::EMPTY; 16],
        chroma_dc: [ResidualBlock::EMPTY; 2],
        chroma_ac: [[ResidualBlock::EMPTY; 4]; 2],
    };
    let mut luma_counts = [0u8; 16];
    let mut chroma_counts = [[0u8; 4]; 2];
    let neighbours = map.neighbours(mb_addr, slice);

    // residual( ) of clause 7.3.5.3: luma, then chroma.
    let luma_blocks = if intra16x16 { 15 } else { 16 };
    if intra16x16 {
        let nc = neighbours.luma(&luma_counts, 0, 0);
        mb.luma_dc = read_residual_block(r, nc, 16)?;
    }
    for (blk_idx, slot) in mb.luma.iter_mut().enumerate() {
        if coded_block_pattern & (1 << (blk_idx / 4)) == 0 {
            continue;
        }
        let (bx, by) = luma_block_position(blk_idx);
        let nc = neighbours.luma(&luma_counts, bx, by);
        let block = read_residual_block(r, nc, luma_blocks)?;
        luma_counts[by * LUMA_BLOCKS_PER_ROW + bx] = block.total_coeff;
        *slot = block;
    }

    let chroma_pattern = coded_block_pattern >> 4;
    if chroma_pattern != 0 {
        for dc in &mut mb.chroma_dc {
            *dc = read_residual_block(r, -1, 4)?;
        }
    }
    if chroma_pattern == 2 {
        for c in 0..2 {
            for blk_idx in 0..4 {
                let (bx, by) = (
                    blk_idx % CHROMA_BLOCKS_PER_ROW,
                    blk_idx / CHROMA_BLOCKS_PER_ROW,
                );
                let nc = neighbours.chroma(&chroma_counts[c], c, bx, by);
                let block = read_residual_block(r, nc, 15)?;
                chroma_counts[c][blk_idx] = block.total_coeff;
                mb.chroma_ac[c][blk_idx] = block;
            }
        }
    }

    map.record(mb_addr, slice, luma_counts, chroma_counts);
    Ok(mb)
}

/// `pcm_alignment_zero_bit`s then 256 luma and 2 x 64 chroma samples (clause 7.3.5). A neighbour sees
/// every block of an I_PCM macroblock as holding 16 coefficients (clause 9.2.1).
fn parse_pcm(
    r: &mut BitReader,
    map: &mut TotalCoeffMap,
    mb_addr: usize,
    slice: u32,
) -> Result<IntraMacroblock, MbError> {
    while !r.position().is_multiple_of(8) {
        r.read_bit()?;
    }
    let mut pcm = PcmSamples {
        luma: [0; 256],
        cb: [0; 64],
        cr: [0; 64],
    };
    for sample in pcm
        .luma
        .iter_mut()
        .chain(pcm.cb.iter_mut())
        .chain(pcm.cr.iter_mut())
    {
        *sample = r.read_bits(8)? as u8;
    }
    map.record(mb_addr, slice, [16; 16], [[16; 4]; 2]);
    Ok(IntraMacroblock {
        mb_type: MB_TYPE_I_PCM,
        prediction: IntraPrediction::Pcm(Box::new(pcm)),
        intra_chroma_pred_mode: 0,
        coded_block_pattern: 0,
        mb_qp_delta: 0,
        luma_dc: ResidualBlock::EMPTY,
        luma: [ResidualBlock::EMPTY; 16],
        chroma_dc: [ResidualBlock::EMPTY; 2],
        chroma_ac: [[ResidualBlock::EMPTY; 4]; 2],
    })
}
