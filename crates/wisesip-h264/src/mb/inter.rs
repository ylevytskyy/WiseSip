//! Slice data and macroblock layer of a P slice (clauses 7.3.4, 7.3.5 and 7.4.5).
//!
//! This parses syntax only: motion vectors stay as the differences `mvd_l0` that were sent, and no
//! prediction happens here. Intra macroblocks in a P slice share H3's parser and its `nC` bookkeeping, so a
//! slice that mixes intra and inter macroblocks sees one consistent set of neighbour counts.

pub use super::intra::MbError;
use super::intra::{IntraMacroblock, TotalCoeffMap, parse_i_macroblock_body, read_residual};
use crate::bits::BitReader;
use crate::cavlc::ResidualBlock;

/// `coded_block_pattern` for an inter macroblock: Table 9-4, `chroma_format_idc` 1, the Inter column,
/// indexed by `codeNum`. Bits 0 to 3 are the luma 8x8 blocks, bits 4 and 5 the chroma pattern.
pub(crate) const INTER_CODED_BLOCK_PATTERN: [u8; 48] = [
    0, 16, 1, 2, 4, 8, 32, 3, 5, 10, 12, 15, 47, 7, 11, 13, 14, 6, 9, 31, 35, 37, 42, 44, 33, 34,
    36, 40, 39, 43, 45, 46, 17, 18, 20, 24, 19, 21, 26, 28, 23, 27, 29, 30, 22, 25, 38, 41,
];

/// The first `mb_type` of an intra macroblock in a P slice (Table 7-13): 5 is I_NxN.
const FIRST_INTRA_MB_TYPE: u32 = 5;
const LAST_INTRA_MB_TYPE: u32 = 30;
/// `mb_type` 3 is P_8x8 and 4 is P_8x8ref0, which sends no `ref_idx_l0`.
const MB_TYPE_P_8X8: u32 = 3;
const MB_TYPE_P_8X8_REF0: u32 = 4;
/// Motion vectors per sub-macroblock type (Table 7-17): 8x8, 8x4, 4x8, 4x4.
const SUB_MB_MOTION_VECTORS: [usize; 4] = [1, 2, 2, 4];
/// The bounds of a motion vector difference component, in quarter samples (clause 7.4.5.1).
const MVD_RANGE: std::ops::RangeInclusive<i32> = -32768..=32767;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterMacroblock {
    /// `mb_type` 0 to 4: P_L0_16x16, P_L0_L0_16x8, P_L0_L0_8x16, P_8x8, P_8x8ref0.
    pub mb_type: u32,
    /// `sub_mb_type` of the four 8x8 blocks for `mb_type` 3 and 4, else all 0.
    pub sub_mb_type: [u8; 4],
    /// `ref_idx_l0` per partition (one, two or four of them); 0 where the syntax element is absent.
    pub ref_idx: [u32; 4],
    /// Every `mvd_l0` as `[x, y]`, in syntax order; only the first `mvd_count` are used.
    pub mvd: [[i32; 2]; 16],
    pub mvd_count: usize,
    /// `CodedBlockPattern`: luma bits 0 to 3, chroma pattern (0 to 2) in bits 4 and 5.
    pub coded_block_pattern: u8,
    /// 0 when the syntax element is absent.
    pub mb_qp_delta: i32,
    /// Luma 4x4 blocks by `blkIdx`, 16 scan positions each; blocks that are not coded are empty.
    pub luma: [ResidualBlock; 16],
    pub chroma_dc: [ResidualBlock; 2],
    pub chroma_ac: [[ResidualBlock; 4]; 2],
}

impl InterMacroblock {
    /// The motion vector differences that were sent.
    pub fn mvds(&self) -> &[[i32; 2]] {
        &self.mvd[..self.mvd_count]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PMacroblock {
    /// `mb_type` 0 to 4.
    Inter(InterMacroblock),
    /// `mb_type` 5 to 30, with the I-slice `mb_type` (0 to 25) inside.
    Intra(IntraMacroblock),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PSliceMbKind {
    /// P_Skip: sends nothing, so it has no coefficients and no `mvd_l0`.
    Skipped,
    Coded(Box<PMacroblock>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PSliceMb {
    pub mb_addr: usize,
    /// The `mb_skip_run` read at this macroblock: the run's length at its first macroblock, or 0 when a
    /// coded macroblock follows a zero run; `None` for the rest of a run and for the coded macroblock
    /// that ends a run.
    pub skip_run: Option<u32>,
    pub kind: PSliceMbKind,
    /// Bits of the syntax elements read at this macroblock, `mb_skip_run` included.
    pub bits: usize,
}

/// `te(v)` for `ref_idx_l0` with `max` (`num_ref_idx_active - 1`) as the largest value (clause 9.1).
fn read_ref_idx(r: &mut BitReader, max: u32) -> Result<u32, MbError> {
    if max == 1 {
        return Ok(u32::from(!r.read_bit()?));
    }
    let value = r.read_ue()?;
    if value > max {
        return Err(MbError::OutOfRange("ref_idx_l0"));
    }
    Ok(value)
}

/// Parses `macroblock_layer()` of one coded macroblock of a P slice (clause 7.3.5), with `r` at its
/// `mb_type`; a preceding `mb_skip_run` is the caller's.
///
/// `num_ref_idx_active` is the slice's `num_ref_idx_l0_active_minus1 + 1`. `slice` and `map` are as for
/// [`super::intra::parse_i_macroblock`].
pub fn parse_p_macroblock(
    r: &mut BitReader,
    map: &mut TotalCoeffMap,
    mb_addr: usize,
    slice: u32,
    num_ref_idx_active: u32,
) -> Result<PMacroblock, MbError> {
    if mb_addr >= map.mb_count() {
        return Err(MbError::AddressOutOfRange);
    }
    let mb_type = r.read_ue()?;
    if mb_type > LAST_INTRA_MB_TYPE {
        return Err(MbError::OutOfRange("mb_type"));
    }
    if mb_type >= FIRST_INTRA_MB_TYPE {
        let mb = parse_i_macroblock_body(r, map, mb_addr, slice, mb_type - FIRST_INTRA_MB_TYPE)?;
        return Ok(PMacroblock::Intra(mb));
    }

    let mut sub_mb_type = [0u8; 4];
    let partitions = match mb_type {
        0 => 1,
        1 | 2 => 2,
        _ => 4,
    };
    if mb_type >= MB_TYPE_P_8X8 {
        for sub in &mut sub_mb_type {
            let code = r.read_ue()?;
            if code > 3 {
                return Err(MbError::OutOfRange("sub_mb_type"));
            }
            *sub = code as u8;
        }
    }
    let mut ref_idx = [0u32; 4];
    if num_ref_idx_active > 1 && mb_type != MB_TYPE_P_8X8_REF0 {
        for slot in &mut ref_idx[..partitions] {
            *slot = read_ref_idx(r, num_ref_idx_active - 1)?;
        }
    }
    let mut mvd = [[0i32; 2]; 16];
    let mvd_count = if mb_type >= MB_TYPE_P_8X8 {
        sub_mb_type
            .iter()
            .map(|&s| SUB_MB_MOTION_VECTORS[usize::from(s)])
            .sum()
    } else {
        partitions
    };
    for vector in &mut mvd[..mvd_count] {
        for component in vector.iter_mut() {
            *component = r.read_se()?;
            if !MVD_RANGE.contains(component) {
                return Err(MbError::OutOfRange("mvd_l0"));
            }
        }
    }

    let code_num = r.read_ue()?;
    let coded_block_pattern = *INTER_CODED_BLOCK_PATTERN
        .get(code_num as usize)
        .ok_or(MbError::OutOfRange("coded_block_pattern"))?;
    let mut mb_qp_delta = 0;
    if coded_block_pattern != 0 {
        mb_qp_delta = r.read_se()?;
        if !(-26..=25).contains(&mb_qp_delta) {
            return Err(MbError::OutOfRange("mb_qp_delta"));
        }
    }
    let residual = read_residual(r, map, mb_addr, slice, coded_block_pattern, false)?;
    Ok(PMacroblock::Inter(InterMacroblock {
        mb_type,
        sub_mb_type,
        ref_idx,
        mvd,
        mvd_count,
        coded_block_pattern,
        mb_qp_delta,
        luma: residual.luma,
        chroma_dc: residual.chroma_dc,
        chroma_ac: residual.chroma_ac,
    }))
}

/// Parses `slice_data()` of a P slice (clause 7.3.4) up to the end of the RBSP, with `r` at its first
/// bit and `first_mb` the slice's `first_mb_in_slice`: skip runs and coded macroblocks, in order.
pub fn parse_p_slice_data(
    r: &mut BitReader,
    map: &mut TotalCoeffMap,
    first_mb: usize,
    slice: u32,
    num_ref_idx_active: u32,
) -> Result<Vec<PSliceMb>, MbError> {
    let mb_count = map.mb_count();
    if first_mb >= mb_count {
        return Err(MbError::AddressOutOfRange);
    }
    let mut out = Vec::new();
    let mut addr = first_mb;
    loop {
        let start = r.position();
        let run = r.read_ue()? as usize;
        let run_bits = r.position() - start;
        let mut coded_skip_run = Some(0);
        let mut coded_bits_before = run_bits;
        if run > 0 {
            if run > mb_count - addr {
                return Err(MbError::AddressOutOfRange);
            }
            for i in 0..run {
                map.mark_skipped(addr, slice);
                out.push(PSliceMb {
                    mb_addr: addr,
                    skip_run: (i == 0).then_some(run as u32),
                    kind: PSliceMbKind::Skipped,
                    bits: if i == 0 { run_bits } else { 0 },
                });
                addr += 1;
            }
            if !r.more_rbsp_data() {
                return Ok(out);
            }
            coded_skip_run = None;
            coded_bits_before = 0;
        }
        let mb_start = r.position();
        let mb = parse_p_macroblock(r, map, addr, slice, num_ref_idx_active)?;
        out.push(PSliceMb {
            mb_addr: addr,
            skip_run: coded_skip_run,
            kind: PSliceMbKind::Coded(Box::new(mb)),
            bits: coded_bits_before + r.position() - mb_start,
        });
        addr += 1;
        if !r.more_rbsp_data() {
            return Ok(out);
        }
    }
}
