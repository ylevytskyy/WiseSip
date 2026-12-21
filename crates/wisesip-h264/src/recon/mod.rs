//! Picture reconstruction before deblocking: intra prediction (clause 8.3), inter prediction (clause 8.4),
//! scaling and the inverse transforms (clause 8.5) over the macroblock syntax of [`crate::mb`].
//!
//! The result is the picture as clause 8.7 receives it, so the deblocking stage can run on it unchanged.

pub(crate) mod inter_pred;
pub(crate) mod intra_pred;
#[cfg(test)]
mod macroblock_tests;
pub(crate) mod transform;

use std::fmt;

use crate::bits::BitReader;
use crate::deblock::MbEdgeInfo;
use crate::headers::{Pps, SliceHeader, SliceKind, Sps};
use crate::mb::inter::{InterMacroblock, PMacroblock, PSliceMbKind, parse_p_slice_data};
use crate::mb::intra::{
    Intra4x4Mode, IntraMacroblock, IntraPrediction, MbError, TotalCoeffMap, parse_i_macroblock,
};
use inter_pred::{
    Neighbour, predict_chroma as predict_inter_chroma, predict_luma, predict_mv, predict_pskip_mv,
};
use intra_pred::{Edge, predict_4x4, predict_16x16, predict_chroma};
pub(crate) use transform::chroma_qp;
use transform::{chroma_dc, inverse_4x4, luma_dc, scale_block};

/// One coded slice as the reconstruction reads it: its header and its RBSP.
#[derive(Debug, Clone, Copy)]
pub struct CodedSlice<'a> {
    pub header: &'a SliceHeader,
    /// The NAL payload after the header byte, emulation prevention removed.
    pub rbsp: &'a [u8],
}

/// A reconstructed frame: uncropped 8-bit 4:2:0 planes, tightly packed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub y: Vec<u8>,
    pub cb: Vec<u8>,
    pub cr: Vec<u8>,
}

/// Why a picture could not be reconstructed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconError {
    /// Valid syntax that this stage does not reconstruct; names the feature.
    Unsupported(&'static str),
    /// The slice data contradicts itself or the standard; names what.
    InvalidStream(&'static str),
    /// A macroblock failed to parse.
    Macroblock(MbError),
}

impl From<MbError> for ReconError {
    fn from(e: MbError) -> Self {
        ReconError::Macroblock(e)
    }
}

impl fmt::Display for ReconError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReconError::Unsupported(what) => write!(f, "unsupported: {what}"),
            ReconError::InvalidStream(what) => write!(f, "invalid stream: {what}"),
            ReconError::Macroblock(e) => write!(f, "macroblock: {e}"),
        }
    }
}

impl std::error::Error for ReconError {}

/// A plane of 8-bit samples.
struct Plane {
    data: Vec<u8>,
    stride: usize,
}

impl Plane {
    fn new(width: usize, height: usize) -> Self {
        Plane {
            data: vec![0; width * height],
            stride: width,
        }
    }

    fn at(&self, x: usize, y: usize) -> i32 {
        i32::from(self.data[y * self.stride + x])
    }

    /// Writes `pred + residual` (clipped) for a `w` x `h` block at `(x0, y0)`; `pred` is raster with stride
    /// `w`, `residual` is a raster 4x4 block (so `w` is 4 whenever one is given).
    fn put(
        &mut self,
        x0: usize,
        y0: usize,
        w: usize,
        h: usize,
        pred: &[u8],
        residual: Option<&[i32; 16]>,
    ) {
        for y in 0..h {
            for x in 0..w {
                let mut v = i32::from(pred[y * w + x]);
                if let Some(r) = residual {
                    v += r[y * 4 + x];
                }
                self.data[(y0 + y) * self.stride + x0 + x] = v.clamp(0, 255) as u8;
            }
        }
    }

    /// Adds `residual` (a 4x4 block) to the samples already at `(x0, y0)`.
    fn add_4x4(&mut self, x0: usize, y0: usize, residual: &[i32; 16]) {
        for y in 0..4 {
            for x in 0..4 {
                let s = &mut self.data[(y0 + y) * self.stride + x0 + x];
                *s = (i32::from(*s) + residual[y * 4 + x]).clamp(0, 255) as u8;
            }
        }
    }
}

/// What the macroblocks after a reconstructed one need to know about it; while a macroblock is being
/// reconstructed, also what its own later blocks and partitions need to know about its earlier ones.
#[derive(Clone, Copy)]
pub(crate) struct MbInfo {
    slice: u32,
    intra: bool,
    /// `Intra4x4PredMode` of every 4x4 block in raster order; 2 (DC) for a macroblock that is not
    /// Intra_4x4, which is how clause 8.3.1.1 reads such a neighbour.
    modes: [u8; 16],
    /// `ref_idx_l0` of every 4x4 block in raster order; `-1` when intra or not yet decoded.
    ref_idx: [i8; 16],
    /// Motion vector `[x, y]` in quarter-luma-sample units of every 4x4 block in raster order.
    mv: [[i32; 2]; 16],
}

impl MbInfo {
    /// A macroblock of `slice` with nothing decided yet: every Intra_4x4 mode DC, no motion.
    pub(crate) fn new(slice: u32, intra: bool) -> Self {
        MbInfo {
            slice,
            intra,
            modes: [2; 16],
            ref_idx: [-1; 16],
            mv: [[0, 0]; 16],
        }
    }

    /// Records that the partition `(px, py, pw, ph)` (luma samples, relative to the macroblock) moves by
    /// `mv` from reference picture 0, as reconstructing it would: what [`PictureBuilder::predicted_mv`]
    /// of a later partition reads. For an encoder trying partitions before it writes any.
    pub(crate) fn set_motion(
        &mut self,
        (px, py, pw, ph): (usize, usize, usize, usize),
        mv: [i32; 2],
    ) {
        for by in py / 4..(py + ph) / 4 {
            for bx in px / 4..(px + pw) / 4 {
                self.ref_idx[by * 4 + bx] = 0;
                self.mv[by * 4 + bx] = mv;
            }
        }
    }
}

/// The picture under reconstruction, built one macroblock at a time from macroblock syntax structures and
/// never from a bitstream, so the decoder and the encoder reconstruct through the same code.
///
/// Per macroblock it reconstructs (`reconstruct_intra`, `reconstruct_inter`, `reconstruct_pskip`) and
/// answers the neighbour questions the syntax depends on: the intra edges, the predicted Intra_4x4 mode,
/// the predicted motion vector and P_Skip vector, and the coefficient-count context. A neighbour counts
/// when it was reconstructed with the same `slice` number. `finish` yields the picture before deblocking
/// and the loop-filter inputs.
pub(crate) struct PictureBuilder {
    width_mbs: usize,
    height_mbs: usize,
    y: Plane,
    cb: Plane,
    cr: Plane,
    mbs: Vec<Option<MbInfo>>,
    /// What clause 8.7 needs to know about each macroblock, in address order.
    edges: Vec<MbEdgeInfo>,
    /// `TotalCoeff` of the blocks of the macroblocks coded so far (`nC`, clause 9.2.1).
    coeff_counts: TotalCoeffMap,
    chroma_qp_index_offset: i32,
    constrained_intra_pred: bool,
    /// Identity of every distinct reference picture used by any slice (see `canonical_ref_ids`).
    ref_pictures: Vec<usize>,
}

/// Identity of a reference picture: its address, which no two live pictures share.
fn picture_key(picture: &Picture) -> usize {
    std::ptr::from_ref(picture) as usize
}

/// Index of the 4x4 block at `(bx, by)` (in 4x4 units) in decoding order (clause 6.4.3).
fn blk_idx(bx: usize, by: usize) -> usize {
    ((by / 2) * 2 + bx / 2) * 4 + (by % 2) * 2 + bx % 2
}

/// `(bx, by)` of block `blk_idx` in 4x4 units.
fn blk_pos(blk_idx: usize) -> (usize, usize) {
    let (b8, b4) = (blk_idx / 4, blk_idx % 4);
    ((b8 % 2) * 2 + b4 % 2, (b8 / 2) * 2 + b4 / 2)
}

impl PictureBuilder {
    /// An empty picture of `width_mbs` x `height_mbs` macroblocks. `ref_lists_0` holds the `RefPicList0` of
    /// every slice of the picture, so the loop filter can tell reference pictures apart across slices.
    pub(crate) fn new(
        width_mbs: usize,
        height_mbs: usize,
        chroma_qp_index_offset: i32,
        constrained_intra_pred: bool,
        ref_lists_0: &[Vec<&Picture>],
    ) -> Self {
        let total = width_mbs * height_mbs;
        let mut ref_pictures: Vec<usize> = Vec::new();
        for picture in ref_lists_0.iter().flatten() {
            let key = picture_key(picture);
            if !ref_pictures.contains(&key) {
                ref_pictures.push(key);
            }
        }
        PictureBuilder {
            width_mbs,
            height_mbs,
            y: Plane::new(width_mbs * 16, height_mbs * 16),
            cb: Plane::new(width_mbs * 8, height_mbs * 8),
            cr: Plane::new(width_mbs * 8, height_mbs * 8),
            mbs: vec![None; total],
            edges: vec![MbEdgeInfo::intra(0, 0); total],
            coeff_counts: TotalCoeffMap::new(width_mbs, height_mbs),
            chroma_qp_index_offset,
            constrained_intra_pred,
            ref_pictures,
        }
    }

    /// Whether the macroblock at `addr` has been reconstructed.
    pub(crate) fn is_reconstructed(&self, addr: usize) -> bool {
        self.mbs[addr].is_some()
    }

    /// The coefficient-count context of the picture: `nC` queries for a macroblock's blocks
    /// ([`TotalCoeffMap::neighbours`]) and where a coded macroblock's counts are recorded.
    pub(crate) fn coeff_counts(&mut self) -> &mut TotalCoeffMap {
        &mut self.coeff_counts
    }

    /// The picture before deblocking and the loop-filter inputs of its macroblocks. Every macroblock must
    /// have been reconstructed.
    pub(crate) fn finish(self) -> Result<Reconstruction, ReconError> {
        if self.mbs.iter().any(Option::is_none) {
            return Err(ReconError::InvalidStream(
                "the slices do not cover the picture",
            ));
        }
        Ok(Reconstruction {
            picture: Picture {
                width: self.width_mbs * 16,
                height: self.height_mbs * 16,
                y: self.y.data,
                cb: self.cb.data,
                cr: self.cr.data,
            },
            macroblocks: self.edges,
        })
    }

    /// The macroblock at `(mx, my)` if it exists and was reconstructed in `slice`.
    fn info(&self, mx: isize, my: isize, slice: u32) -> Option<&MbInfo> {
        if mx < 0 || my < 0 || mx >= self.width_mbs as isize || my >= self.height_mbs as isize {
            return None;
        }
        self.mbs[my as usize * self.width_mbs + mx as usize]
            .as_ref()
            .filter(|m| m.slice == slice)
    }

    /// Whether the macroblock at `(mx, my)` is available for intra sample prediction in `slice`
    /// (clauses 8.3.1.2, 8.3.2, 8.3.4): in the same slice, and intra when `constrained_intra_pred_flag` is 1.
    fn intra_available(&self, mx: isize, my: isize, slice: u32) -> bool {
        self.info(mx, my, slice)
            .is_some_and(|m| !self.constrained_intra_pred || m.intra)
    }

    /// Which neighbouring macroblocks of `(mx, my)` intra prediction may read: above, left, above-left.
    fn intra_neighbours(&self, mx: usize, my: usize, slice: u32) -> (bool, bool, bool) {
        let (mx, my) = (mx as isize, my as isize);
        (
            self.intra_available(mx, my - 1, slice),
            self.intra_available(mx - 1, my, slice),
            self.intra_available(mx - 1, my - 1, slice),
        )
    }

    /// The neighbouring samples an Intra_16x16 prediction of the macroblock at `addr` of `slice` reads.
    pub(crate) fn intra_edge_16x16(&self, addr: usize, slice: u32) -> Edge {
        let (mx, my) = (addr % self.width_mbs, addr / self.width_mbs);
        let has = self.intra_neighbours(mx, my, slice);
        Self::edge(&self.y, mx * 16, my * 16, 16, has)
    }

    /// The neighbouring samples an intra chroma prediction of the macroblock at `addr` of `slice` reads in
    /// `component` (0 Cb, 1 Cr).
    pub(crate) fn intra_edge_chroma(&self, addr: usize, slice: u32, component: usize) -> Edge {
        let (mx, my) = (addr % self.width_mbs, addr / self.width_mbs);
        let has = self.intra_neighbours(mx, my, slice);
        let plane = if component == 0 { &self.cb } else { &self.cr };
        Self::edge(plane, mx * 8, my * 8, 8, has)
    }

    /// The neighbouring samples an Intra_4x4 prediction of luma block `blk_idx` of the macroblock at `addr`
    /// of `slice` reads, the top-right ones substituted when they are missing (clause 8.3.1.2). The blocks
    /// of the macroblock before `blk_idx` must already be reconstructed.
    pub(crate) fn intra_edge_4x4(&self, addr: usize, slice: u32, blk_idx: usize) -> Edge {
        let (mx, my) = (addr % self.width_mbs, addr / self.width_mbs);
        let (top_mb, left_mb, corner_mb) = self.intra_neighbours(mx, my, slice);
        let (bx, by) = blk_pos(blk_idx);
        let (x0, y0) = (mx * 16 + bx * 4, my * 16 + by * 4);
        let has_left = bx > 0 || left_mb;
        let has_top = by > 0 || top_mb;
        let has_corner = match (bx > 0, by > 0) {
            (true, true) => true,
            (true, false) => top_mb,
            (false, true) => left_mb,
            (false, false) => corner_mb,
        };
        let has_top_right = if by == 0 {
            if bx < 3 {
                top_mb
            } else {
                self.intra_available(mx as isize + 1, my as isize - 1, slice)
            }
        } else {
            bx < 3 && self::blk_idx(bx + 1, by - 1) < blk_idx
        };
        let mut edge = Self::edge(&self.y, x0, y0, 4, (has_top, has_left, has_corner));
        if has_top {
            for i in 4..8 {
                edge.top[i] = if has_top_right {
                    self.y.at(x0 + i, y0 - 1)
                } else {
                    edge.top[3]
                };
            }
        }
        edge
    }

    /// The edge of the `size` x `size` block at `(x0, y0)` of `plane` (luma or chroma), given which
    /// neighbouring macroblocks exist.
    fn edge(plane: &Plane, x0: usize, y0: usize, size: usize, has: (bool, bool, bool)) -> Edge {
        let (has_top, has_left, has_corner) = has;
        let mut e = Edge {
            top: [0; 16],
            left: [0; 16],
            corner: 0,
            has_top,
            has_left,
            has_corner,
        };
        if has_top {
            for (i, t) in e.top.iter_mut().enumerate().take(size) {
                *t = plane.at(x0 + i, y0 - 1);
            }
        }
        if has_left {
            for (i, l) in e.left.iter_mut().enumerate().take(size) {
                *l = plane.at(x0 - 1, y0 + i);
            }
        }
        if has_corner {
            e.corner = plane.at(x0 - 1, y0 - 1);
        }
        e
    }

    /// The predicted `Intra4x4PredMode` of luma block `blk_idx` of the macroblock at `addr` (clause
    /// 8.3.1.1). `cur` is that macroblock, holding the modes of its blocks before `blk_idx`.
    pub(crate) fn predicted_intra_4x4_mode(&self, addr: usize, blk_idx: usize, cur: &MbInfo) -> u8 {
        let (mx, my) = (
            (addr % self.width_mbs) as isize,
            (addr / self.width_mbs) as isize,
        );
        let (bx, by) = blk_pos(blk_idx);
        let a = if bx > 0 {
            Some(cur.modes[by * 4 + bx - 1])
        } else {
            self.info(mx - 1, my, cur.slice)
                .filter(|m| !self.constrained_intra_pred || m.intra)
                .map(|m| m.modes[by * 4 + 3])
        };
        let b = if by > 0 {
            Some(cur.modes[(by - 1) * 4 + bx])
        } else {
            self.info(mx, my - 1, cur.slice)
                .filter(|m| !self.constrained_intra_pred || m.intra)
                .map(|m| m.modes[12 + bx])
        };
        match (a, b) {
            (Some(a), Some(b)) => a.min(b),
            _ => 2,
        }
    }

    /// Reconstructs the intra macroblock `mb` at `addr` as part of `slice`, with `qp_y` its `QPY`.
    pub(crate) fn reconstruct_intra(
        &mut self,
        addr: usize,
        slice: u32,
        mb: &IntraMacroblock,
        qp_y: i32,
    ) -> Result<(), ReconError> {
        let (mx, my) = (addr % self.width_mbs, addr / self.width_mbs);
        let mut info = MbInfo::new(slice, true);
        // Clause 8.7.2: an I_PCM macroblock filters as if its QPY were 0.
        let mut filter_qp = qp_y;
        match &mb.prediction {
            IntraPrediction::Pcm(pcm) => {
                for y in 0..16 {
                    for x in 0..16 {
                        self.y.data[(my * 16 + y) * self.y.stride + mx * 16 + x] =
                            pcm.luma[y * 16 + x];
                    }
                }
                for (plane, samples) in [(&mut self.cb, &pcm.cb), (&mut self.cr, &pcm.cr)] {
                    for y in 0..8 {
                        for x in 0..8 {
                            plane.data[(my * 8 + y) * plane.stride + mx * 8 + x] =
                                samples[y * 8 + x];
                        }
                    }
                }
                filter_qp = 0;
            }
            IntraPrediction::Intra4x4 { modes } => {
                self.luma_4x4(addr, mb, modes, qp_y, &mut info)?;
                self.chroma(addr, mb, qp_y, slice)?;
            }
            IntraPrediction::Intra16x16 { pred_mode } => {
                self.luma_16x16(addr, mb, *pred_mode, qp_y, slice)?;
                self.chroma(addr, mb, qp_y, slice)?;
            }
        }
        self.mbs[addr] = Some(info);
        self.edges[addr] = MbEdgeInfo::intra(slice, filter_qp);
        Ok(())
    }

    fn luma_4x4(
        &mut self,
        addr: usize,
        mb: &IntraMacroblock,
        modes: &[Intra4x4Mode; 16],
        qp_y: i32,
        info: &mut MbInfo,
    ) -> Result<(), ReconError> {
        for (idx, &mode) in modes.iter().enumerate() {
            let predicted = self.predicted_intra_4x4_mode(addr, idx, info);
            let mode = match mode {
                Intra4x4Mode::Predicted => predicted,
                Intra4x4Mode::Remainder(r) if r < predicted => r,
                Intra4x4Mode::Remainder(r) => r + 1,
            };
            let levels =
                (mb.coded_block_pattern & (1 << (idx / 4)) != 0).then_some(&mb.luma[idx].coeffs);
            self.reconstruct_intra_4x4_block(addr, idx, mode, levels, qp_y, info)?;
        }
        Ok(())
    }

    /// Reconstructs luma block `blk_idx` of the Intra_4x4 macroblock at `addr`: predicts it with
    /// `Intra4x4PredMode` `mode`, adds the residual of `levels` (16 levels in scan order; `None` for a
    /// block of an 8x8 block that is not coded) and records the mode in `cur`, that macroblock. The
    /// blocks before `blk_idx` must already be reconstructed. The decoder goes through this for every
    /// block of a macroblock; the encoder calls it block by block while it chooses the modes, since the
    /// prediction of a block reads the reconstruction of the blocks before it.
    pub(crate) fn reconstruct_intra_4x4_block(
        &mut self,
        addr: usize,
        blk_idx: usize,
        mode: u8,
        levels: Option<&[i32; 16]>,
        qp_y: i32,
        cur: &mut MbInfo,
    ) -> Result<(), ReconError> {
        let (mx, my) = (addr % self.width_mbs, addr / self.width_mbs);
        let (bx, by) = blk_pos(blk_idx);
        cur.modes[by * 4 + bx] = mode;

        let edge = self.intra_edge_4x4(addr, cur.slice, blk_idx);
        let pred = predict_4x4(mode, &edge)?;
        let residual = levels.map(|levels| inverse_4x4(&scale_block(levels, qp_y, None)));
        self.y.put(
            mx * 16 + bx * 4,
            my * 16 + by * 4,
            4,
            4,
            &pred,
            residual.as_ref(),
        );
        Ok(())
    }

    fn luma_16x16(
        &mut self,
        addr: usize,
        mb: &IntraMacroblock,
        pred_mode: u8,
        qp_y: i32,
        slice: u32,
    ) -> Result<(), ReconError> {
        let (mx, my) = (addr % self.width_mbs, addr / self.width_mbs);
        let edge = self.intra_edge_16x16(addr, slice);
        let pred = predict_16x16(pred_mode, &edge)?;
        for y in 0..16 {
            for x in 0..16 {
                self.y.data[(my * 16 + y) * self.y.stride + mx * 16 + x] = pred[y * 16 + x];
            }
        }
        let dc = luma_dc(&mb.luma_dc.coeffs, qp_y);
        for (idx, block) in mb.luma.iter().enumerate() {
            let (bx, by) = blk_pos(idx);
            // Index k of an AC block is scan position k + 1.
            let mut levels = [0i32; 16];
            levels[1..].copy_from_slice(&block.coeffs[..15]);
            let residual = inverse_4x4(&scale_block(&levels, qp_y, Some(dc[by * 4 + bx])));
            self.y
                .add_4x4(mx * 16 + bx * 4, my * 16 + by * 4, &residual);
        }
        Ok(())
    }

    fn chroma(
        &mut self,
        addr: usize,
        mb: &IntraMacroblock,
        qp_y: i32,
        slice: u32,
    ) -> Result<(), ReconError> {
        let (mx, my) = (addr % self.width_mbs, addr / self.width_mbs);
        let qp_c = chroma_qp(qp_y, self.chroma_qp_index_offset);
        for c in 0..2 {
            let edge = self.intra_edge_chroma(addr, slice, c);
            let plane = if c == 0 { &mut self.cb } else { &mut self.cr };
            let pred = predict_chroma(mb.intra_chroma_pred_mode, &edge)?;
            for y in 0..8 {
                for x in 0..8 {
                    plane.data[(my * 8 + y) * plane.stride + mx * 8 + x] = pred[y * 8 + x];
                }
            }
            let dc = chroma_dc(
                &mb.chroma_dc[c].coeffs[..4].try_into().expect("4 values"),
                qp_c,
            );
            for blk in 0..4 {
                let mut levels = [0i32; 16];
                levels[1..].copy_from_slice(&mb.chroma_ac[c][blk].coeffs[..15]);
                let residual = inverse_4x4(&scale_block(&levels, qp_c, Some(dc[blk])));
                plane.add_4x4(mx * 8 + (blk % 2) * 4, my * 8 + (blk / 2) * 4, &residual);
            }
        }
        Ok(())
    }

    /// Motion info of the 4x4 block at `(x4, y4)` relative to macroblock `(mx, my)`.
    fn block_motion(&self, mx: usize, my: usize, x4: isize, y4: isize, cur: &MbInfo) -> Neighbour {
        let gmx = mx as isize + x4.div_euclid(4);
        let gmy = my as isize + y4.div_euclid(4);
        let lx = x4.rem_euclid(4) as usize;
        let ly = y4.rem_euclid(4) as usize;
        let info = if (gmx, gmy) == (mx as isize, my as isize) {
            cur
        } else {
            self.info(gmx, gmy, cur.slice)?
        };
        Some((info.ref_idx[ly * 4 + lx], info.mv[ly * 4 + lx]))
    }

    /// Neighbours A (left), B (above) and C (above-right, falling back to D above-left) of a partition at
    /// `(px, py)` of width `pw` (clause 8.4.1.3.2 and 6.4.8.5).
    fn partition_neighbours(
        &self,
        mx: usize,
        my: usize,
        px: usize,
        py: usize,
        pw: usize,
        cur: &MbInfo,
    ) -> (Neighbour, Neighbour, Neighbour) {
        let (bx, by, bw) = ((px / 4) as isize, (py / 4) as isize, (pw / 4) as isize);
        let a = self.block_motion(mx, my, bx - 1, by, cur);
        let b = self.block_motion(mx, my, bx, by - 1, cur);
        let cx = bx + bw;
        let c_avail = if by == 0 {
            true
        } else {
            cx < 4 && blk_idx(cx as usize, (by - 1) as usize) < blk_idx(bx as usize, by as usize)
        };
        let c = if c_avail {
            self.block_motion(mx, my, cx, by - 1, cur)
        } else {
            None
        }
        .or_else(|| self.block_motion(mx, my, bx - 1, by - 1, cur));
        (a, b, c)
    }

    /// The predicted motion vector `mvpL0` (clause 8.4.1.3) of the partition `(px, py, pw, ph)` (luma
    /// samples, relative to the macroblock) of the inter macroblock at `addr` referencing `ref_idx`. `cur`
    /// is that macroblock, holding the motion of its partitions before this one.
    pub(crate) fn predicted_mv(
        &self,
        addr: usize,
        (px, py, pw, ph): (usize, usize, usize, usize),
        ref_idx: u32,
        cur: &MbInfo,
    ) -> [i32; 2] {
        let (mx, my) = (addr % self.width_mbs, addr / self.width_mbs);
        let (a, b, c) = self.partition_neighbours(mx, my, px, py, pw, cur);
        predict_mv(a, b, c, ref_idx as i8, px, py, pw, ph)
    }

    /// The motion vector of a P_Skip macroblock at `addr` of `slice` (clause 8.4.1.1).
    pub(crate) fn predicted_pskip_mv(&self, addr: usize, slice: u32) -> [i32; 2] {
        let (mx, my) = (addr % self.width_mbs, addr / self.width_mbs);
        let cur = MbInfo::new(slice, false);
        let (a, b, c) = self.partition_neighbours(mx, my, 0, 0, 16, &cur);
        predict_pskip_mv(a, b, c)
    }

    /// Predicts luma and chroma samples for a partition `(px, py, pw, ph)` of macroblock `(mx, my)` from
    /// `ref_list_0[ref_idx]` with `mv`, and records `(ref_idx, mv)` in `info`.
    #[allow(clippy::too_many_arguments)]
    fn motion_compensate(
        &mut self,
        mx: usize,
        my: usize,
        (px, py, pw, ph): (usize, usize, usize, usize),
        ref_idx: u32,
        mv: [i32; 2],
        ref_list_0: &[&Picture],
        info: &mut MbInfo,
    ) -> Result<(), ReconError> {
        let &ref_pic = ref_list_0
            .get(ref_idx as usize)
            .ok_or(ReconError::InvalidStream("ref_idx_l0 out of range"))?;
        let mut luma_pred = [0u8; 256];
        predict_luma(
            ref_pic,
            (mx * 16 + px) as i32,
            (my * 16 + py) as i32,
            pw,
            ph,
            mv,
            &mut luma_pred[..pw * ph],
        );
        self.y.put(
            mx * 16 + px,
            my * 16 + py,
            pw,
            ph,
            &luma_pred[..pw * ph],
            None,
        );

        let (cx0, cy0) = (mx * 8 + px / 2, my * 8 + py / 2);
        let (cw, ch) = (pw / 2, ph / 2);
        let (rw, rh) = (ref_pic.width / 2, ref_pic.height / 2);
        let mut chroma_pred = [0u8; 64];
        for (dst, src) in [(&mut self.cb, &ref_pic.cb), (&mut self.cr, &ref_pic.cr)] {
            predict_inter_chroma(
                src,
                rw,
                rh,
                cx0 as i32,
                cy0 as i32,
                cw,
                ch,
                mv,
                &mut chroma_pred[..cw * ch],
            );
            dst.put(cx0, cy0, cw, ch, &chroma_pred[..cw * ch], None);
        }

        for by in (py / 4)..((py + ph) / 4) {
            for bx in (px / 4)..((px + pw) / 4) {
                info.ref_idx[by * 4 + bx] = ref_idx as i8;
                info.mv[by * 4 + bx] = mv;
            }
        }
        Ok(())
    }

    /// The id of each 4x4 block's reference: the position of its picture among the distinct reference pictures
    /// of the whole picture, so blocks of slices with different lists compare by picture, not by index.
    fn canonical_ref_ids(&self, info: &MbInfo, ref_list_0: &[&Picture]) -> [i8; 16] {
        let mut out = [0i8; 16];
        for (slot, &r) in out.iter_mut().zip(&info.ref_idx) {
            let idx = r as usize;
            let key = picture_key(ref_list_0[idx]);
            *slot = self
                .ref_pictures
                .iter()
                .position(|&k| k == key)
                .unwrap_or(idx) as i8;
        }
        out
    }

    /// Reconstructs a P_Skip macroblock at `addr` as part of `slice`; `qp_y` is the `QPY` it inherits.
    pub(crate) fn reconstruct_pskip(
        &mut self,
        addr: usize,
        slice: u32,
        qp_y: i32,
        ref_list_0: &[&Picture],
    ) -> Result<(), ReconError> {
        let (mx, my) = (addr % self.width_mbs, addr / self.width_mbs);
        let mv = self.predicted_pskip_mv(addr, slice);
        let mut info = MbInfo::new(slice, false);
        self.motion_compensate(mx, my, (0, 0, 16, 16), 0, mv, ref_list_0, &mut info)?;
        let ref_id = self.canonical_ref_ids(&info, ref_list_0);
        self.mbs[addr] = Some(info);
        self.edges[addr] = MbEdgeInfo {
            slice,
            qp_y,
            intra: false,
            non_zero_luma: 0,
            ref_id,
            mv: info.mv,
        };
        Ok(())
    }

    /// Reconstructs the inter macroblock `mb` at `addr` as part of `slice`, with `qp_y` its `QPY` and
    /// `ref_list_0` the `RefPicList0` of the slice.
    pub(crate) fn reconstruct_inter(
        &mut self,
        addr: usize,
        slice: u32,
        mb: &InterMacroblock,
        qp_y: i32,
        ref_list_0: &[&Picture],
    ) -> Result<(), ReconError> {
        let (mx, my) = (addr % self.width_mbs, addr / self.width_mbs);
        let mut info = MbInfo::new(slice, false);
        let mut mvd_idx = 0;
        let mut do_part = |this: &mut Self,
                           (px, py, pw, ph): (usize, usize, usize, usize),
                           ref_idx: u32,
                           info: &mut MbInfo|
         -> Result<(), ReconError> {
            let mvp = this.predicted_mv(addr, (px, py, pw, ph), ref_idx, info);
            let mvd = mb.mvd[mvd_idx];
            mvd_idx += 1;
            let mv = [mvp[0].saturating_add(mvd[0]), mvp[1].saturating_add(mvd[1])];
            this.motion_compensate(mx, my, (px, py, pw, ph), ref_idx, mv, ref_list_0, info)
        };

        match mb.mb_type {
            0 => do_part(self, (0, 0, 16, 16), mb.ref_idx[0], &mut info)?,
            1 => {
                do_part(self, (0, 0, 16, 8), mb.ref_idx[0], &mut info)?;
                do_part(self, (0, 8, 16, 8), mb.ref_idx[1], &mut info)?;
            }
            2 => {
                do_part(self, (0, 0, 8, 16), mb.ref_idx[0], &mut info)?;
                do_part(self, (8, 0, 8, 16), mb.ref_idx[1], &mut info)?;
            }
            3 | 4 => {
                for b8 in 0..4 {
                    let (b8x, b8y) = ((b8 % 2) * 8, (b8 / 2) * 8);
                    let r = mb.ref_idx[b8];
                    match mb.sub_mb_type[b8] {
                        0 => do_part(self, (b8x, b8y, 8, 8), r, &mut info)?,
                        1 => {
                            do_part(self, (b8x, b8y, 8, 4), r, &mut info)?;
                            do_part(self, (b8x, b8y + 4, 8, 4), r, &mut info)?;
                        }
                        2 => {
                            do_part(self, (b8x, b8y, 4, 8), r, &mut info)?;
                            do_part(self, (b8x + 4, b8y, 4, 8), r, &mut info)?;
                        }
                        3 => {
                            for s4 in 0..4 {
                                let (sx, sy) = (b8x + (s4 % 2) * 4, b8y + (s4 / 2) * 4);
                                do_part(self, (sx, sy, 4, 4), r, &mut info)?;
                            }
                        }
                        _ => return Err(ReconError::InvalidStream("sub_mb_type above 3")),
                    }
                }
            }
            _ => return Err(ReconError::InvalidStream("inter mb_type above 4")),
        }

        let mut non_zero_luma = 0u16;
        for (idx, block) in mb.luma.iter().enumerate() {
            if mb.coded_block_pattern & (1 << (idx / 4)) == 0 || block.total_coeff == 0 {
                continue;
            }
            let (bx, by) = blk_pos(idx);
            non_zero_luma |= 1 << (by * 4 + bx);
            let residual = inverse_4x4(&scale_block(&block.coeffs, qp_y, None));
            self.y
                .add_4x4(mx * 16 + bx * 4, my * 16 + by * 4, &residual);
        }

        if mb.coded_block_pattern >> 4 != 0 {
            let qp_c = chroma_qp(qp_y, self.chroma_qp_index_offset);
            for (c, plane) in [&mut self.cb, &mut self.cr].into_iter().enumerate() {
                let dc = chroma_dc(
                    &mb.chroma_dc[c].coeffs[..4].try_into().expect("4 values"),
                    qp_c,
                );
                for blk in 0..4 {
                    let mut levels = [0i32; 16];
                    levels[1..].copy_from_slice(&mb.chroma_ac[c][blk].coeffs[..15]);
                    let residual = inverse_4x4(&scale_block(&levels, qp_c, Some(dc[blk])));
                    plane.add_4x4(mx * 8 + (blk % 2) * 4, my * 8 + (blk / 2) * 4, &residual);
                }
            }
        }

        let ref_id = self.canonical_ref_ids(&info, ref_list_0);
        self.mbs[addr] = Some(info);
        self.edges[addr] = MbEdgeInfo {
            slice,
            qp_y,
            intra: false,
            non_zero_luma,
            ref_id,
            mv: info.mv,
        };
        Ok(())
    }
}

/// A picture before deblocking, with what clause 8.7 needs to know about each macroblock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reconstruction {
    pub picture: Picture,
    /// One entry per macroblock, in address order.
    pub macroblocks: Vec<MbEdgeInfo>,
}

/// Reconstructs one intra picture from its slices, before deblocking. `pps` and `sps` are the parameter sets
/// the slices activate. Every macroblock of the picture must be covered exactly once.
pub fn reconstruct_picture(
    sps: &Sps,
    pps: &Pps,
    slices: &[CodedSlice<'_>],
) -> Result<Picture, ReconError> {
    if slices.iter().any(|s| s.header.kind() != SliceKind::I) {
        return Err(ReconError::Unsupported("P slice"));
    }
    reconstruct_for_deblocking(sps, pps, slices, &[]).map(|r| r.picture)
}

/// Like [`reconstruct_picture`], with `ref_lists_0[i]` the `RefPicList0` of `slices[i]` (a slice without an
/// entry has an empty list), and also returns each macroblock's edge metadata for
/// [`crate::deblock::deblock_picture`]. The `slice` of an entry is the index into `slices`.
pub fn reconstruct_for_deblocking(
    sps: &Sps,
    pps: &Pps,
    slices: &[CodedSlice<'_>],
    ref_lists_0: &[Vec<&Picture>],
) -> Result<Reconstruction, ReconError> {
    let width_mbs = sps.pic_width_in_mbs as usize;
    let height_mbs = sps.pic_height_in_mbs as usize;
    let total = width_mbs * height_mbs;
    let mut builder = PictureBuilder::new(
        width_mbs,
        height_mbs,
        pps.chroma_qp_index_offset,
        pps.constrained_intra_pred,
        ref_lists_0,
    );

    for (slice_no, slice) in slices.iter().enumerate() {
        let ref_list_0: &[&Picture] = ref_lists_0.get(slice_no).map_or(&[], Vec::as_slice);
        let slice_no = slice_no as u32;
        let mut qp = pps.pic_init_qp + slice.header.slice_qp_delta;
        if !(0..=51).contains(&qp) {
            return Err(ReconError::InvalidStream("SliceQPY is outside 0..=51"));
        }
        let mut r = BitReader::from_bit_offset(slice.rbsp, slice.header.slice_data_bit_offset);
        let mut addr = slice.header.first_mb_in_slice as usize;
        match slice.header.kind() {
            SliceKind::I => loop {
                if addr >= total {
                    return Err(ReconError::InvalidStream(
                        "slice runs past the last macroblock",
                    ));
                }
                if builder.is_reconstructed(addr) {
                    return Err(ReconError::InvalidStream("macroblock decoded twice"));
                }
                let mb = parse_i_macroblock(&mut r, builder.coeff_counts(), addr, slice_no)?;
                // An absent mb_qp_delta (and I_PCM) leaves QPY at its predicted value.
                qp = (qp + mb.mb_qp_delta + 52) % 52;
                builder.reconstruct_intra(addr, slice_no, &mb, qp)?;
                addr += 1;
                if !r.more_rbsp_data() {
                    break;
                }
            },
            SliceKind::P => {
                let active = slice.header.num_ref_idx_l0_active;
                let parsed =
                    parse_p_slice_data(&mut r, builder.coeff_counts(), addr, slice_no, active)?;
                for entry in &parsed {
                    let addr = entry.mb_addr;
                    if addr >= total {
                        return Err(ReconError::InvalidStream(
                            "slice runs past the last macroblock",
                        ));
                    }
                    if builder.is_reconstructed(addr) {
                        return Err(ReconError::InvalidStream("macroblock decoded twice"));
                    }
                    match &entry.kind {
                        PSliceMbKind::Skipped => {
                            builder.reconstruct_pskip(addr, slice_no, qp, ref_list_0)?;
                        }
                        PSliceMbKind::Coded(mb) => match &**mb {
                            PMacroblock::Intra(intra_mb) => {
                                qp = (qp + intra_mb.mb_qp_delta + 52) % 52;
                                builder.reconstruct_intra(addr, slice_no, intra_mb, qp)?;
                            }
                            PMacroblock::Inter(inter_mb) => {
                                qp = (qp + inter_mb.mb_qp_delta + 52) % 52;
                                builder
                                    .reconstruct_inter(addr, slice_no, inter_mb, qp, ref_list_0)?;
                            }
                        },
                    }
                }
            }
        }
    }
    builder.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cavlc::ResidualBlock;
    use crate::mb::intra::PcmSamples;

    fn empty_intra(prediction: IntraPrediction, intra_chroma_pred_mode: u8) -> IntraMacroblock {
        IntraMacroblock {
            mb_type: match &prediction {
                IntraPrediction::Intra4x4 { .. } => 0,
                IntraPrediction::Intra16x16 { pred_mode } => 1 + u32::from(*pred_mode),
                IntraPrediction::Pcm(_) => 25,
            },
            prediction,
            intra_chroma_pred_mode,
            coded_block_pattern: 0,
            mb_qp_delta: 0,
            luma_dc: ResidualBlock::EMPTY,
            luma: [ResidualBlock::EMPTY; 16],
            chroma_dc: [ResidualBlock::EMPTY; 2],
            chroma_ac: [[ResidualBlock::EMPTY; 4]; 2],
        }
    }

    fn ref_picture(width_mbs: usize, height_mbs: usize, y_val: u8, c_val: u8) -> Picture {
        let (w, h) = (width_mbs * 16, height_mbs * 16);
        Picture {
            width: w,
            height: h,
            y: vec![y_val; w * h],
            cb: vec![c_val; (w / 2) * (h / 2)],
            cr: vec![c_val; (w / 2) * (h / 2)],
        }
    }

    fn test_canvas(width_mbs: usize, height_mbs: usize, constrained: bool) -> PictureBuilder {
        PictureBuilder::new(width_mbs, height_mbs, 0, constrained, &[])
    }

    #[test]
    fn constrained_intra_marks_inter_neighbours_unavailable_for_intra_samples() {
        let ref_pic = ref_picture(2, 1, 200, 60);
        let refs = [&ref_pic];
        let intra_mb = empty_intra(IntraPrediction::Intra16x16 { pred_mode: 2 }, 0);

        let mut unconstrained = test_canvas(2, 1, false);
        unconstrained.reconstruct_pskip(0, 0, 26, &refs).unwrap();
        unconstrained
            .reconstruct_intra(1, 0, &intra_mb, 26)
            .unwrap();
        assert_eq!(unconstrained.y.at(16, 0), 200);
        assert_eq!(unconstrained.cb.at(8, 0), 60);

        let mut constrained = test_canvas(2, 1, true);
        constrained.reconstruct_pskip(0, 0, 26, &refs).unwrap();
        constrained.reconstruct_intra(1, 0, &intra_mb, 26).unwrap();
        // Clause 8.3.3.3 / 8.3.4.1: when the inter left neighbour is marked unavailable under
        // constrained_intra_pred_flag == 1 and there is no top neighbour, DC predicts 128.
        assert_eq!(constrained.y.at(16, 0), 128);
        assert_eq!(constrained.cb.at(8, 0), 128);
        assert_eq!(constrained.cr.at(8, 0), 128);
    }

    #[test]
    fn constrained_intra_forces_dc_mode_prediction_when_any_neighbour_is_inter() {
        let ref_pic = ref_picture(2, 2, 200, 128);
        let refs = [&ref_pic];
        // MB 0 (0,0) and MB 2 (0,1): Intra_4x4 with all modes = 0 (Vertical, Remainder(0) for block 0
        // where predicted=2, then Predicted for blocks 1..16 where predicted=0).
        let mut modes = [Intra4x4Mode::Predicted; 16];
        modes[0] = Intra4x4Mode::Remainder(0);
        let all_vertical = empty_intra(IntraPrediction::Intra4x4 { modes }, 0);
        let pcm = PcmSamples {
            luma: [40; 256],
            cb: [128; 64],
            cr: [128; 64],
        };
        let pcm_mb = empty_intra(IntraPrediction::Pcm(Box::new(pcm)), 0);

        let all_predicted = empty_intra(
            IntraPrediction::Intra4x4 {
                modes: [Intra4x4Mode::Predicted; 16],
            },
            0,
        );

        let mut unconstrained = test_canvas(2, 2, false);
        unconstrained.reconstruct_intra(0, 0, &pcm_mb, 26).unwrap();
        unconstrained.reconstruct_pskip(1, 0, 26, &refs).unwrap();
        unconstrained
            .reconstruct_intra(2, 0, &all_vertical, 26)
            .unwrap();
        unconstrained
            .reconstruct_intra(3, 0, &all_predicted, 26)
            .unwrap();
        assert_eq!(unconstrained.mbs[3].unwrap().modes[0], 0);
        assert_eq!(unconstrained.y.at(16, 16), 200);

        let mut constrained = test_canvas(2, 2, true);
        constrained.reconstruct_intra(0, 0, &pcm_mb, 26).unwrap();
        constrained.reconstruct_pskip(1, 0, 26, &refs).unwrap();
        constrained
            .reconstruct_intra(2, 0, &all_vertical, 26)
            .unwrap();
        constrained
            .reconstruct_intra(3, 0, &all_predicted, 26)
            .unwrap();
        assert_eq!(constrained.mbs[3].unwrap().modes[0], 2);
        assert_eq!(constrained.y.at(16, 16), 40);
    }

    #[test]
    fn neighbour_in_another_slice_is_unavailable_for_intra_prediction() {
        let mut pcm = PcmSamples {
            luma: [220; 256],
            cb: [90; 64],
            cr: [90; 64],
        };
        pcm.luma.fill(220);
        let pcm_mb = empty_intra(IntraPrediction::Pcm(Box::new(pcm)), 0);
        let dc_mb = empty_intra(IntraPrediction::Intra16x16 { pred_mode: 2 }, 0);

        let mut same_slice = test_canvas(2, 1, false);
        same_slice.reconstruct_intra(0, 0, &pcm_mb, 26).unwrap();
        same_slice.reconstruct_intra(1, 0, &dc_mb, 26).unwrap();
        assert_eq!(same_slice.y.at(16, 0), 220);

        let mut diff_slice = test_canvas(2, 1, false);
        diff_slice.reconstruct_intra(0, 0, &pcm_mb, 26).unwrap();
        diff_slice.reconstruct_intra(1, 1, &dc_mb, 26).unwrap();
        assert_eq!(diff_slice.y.at(16, 0), 128);
    }
}
