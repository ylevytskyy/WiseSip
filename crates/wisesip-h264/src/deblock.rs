//! Deblocking filter (clause 8.7).
//!
//! Runs over a whole picture after reconstruction, macroblock by macroblock in address order, in place.
//! Each macroblock filters its left and top edges and its internal edges (4x4 transform only: Constrained
//! Baseline has no 8x8 transform), vertical edges first, then horizontal. Chroma edges take the strength of
//! the luma edge they sit on.
//!
//! Boundary strengths come from [`boundary_strength`]: intra edges are 3 or 4, inter edges follow
//! `inter_strength` (coded coefficients, different reference pictures or motion vectors).

use crate::recon::{Picture, chroma_qp};

/// What the filter needs to know about one macroblock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MbEdgeInfo {
    /// Index of the slice (in the slices given to [`deblock_picture`]) the macroblock belongs to.
    pub slice: u32,
    /// `QPY` of the macroblock; 0 for I_PCM (clause 8.7.2).
    pub qp_y: i32,
    /// Coded in an intra prediction mode (including I_PCM).
    pub intra: bool,
    /// Bit `k` (raster order `y * 4 + x`) is 1 when 4x4 luma block `k` has non-zero transform coefficients.
    pub non_zero_luma: u16,
    /// Reference picture identifier per 4x4 luma block in raster order (`-1` when intra).
    pub ref_id: [i8; 16],
    /// Motion vector `[x, y]` in quarter-luma-sample units per 4x4 luma block in raster order.
    pub mv: [[i32; 2]; 16],
}

impl MbEdgeInfo {
    /// Edge info for an intra macroblock.
    pub fn intra(slice: u32, qp_y: i32) -> Self {
        MbEdgeInfo {
            slice,
            qp_y,
            intra: true,
            non_zero_luma: 0,
            ref_id: [-1; 16],
            mv: [[0, 0]; 16],
        }
    }
}

/// The deblocking controls of one slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SliceFilter {
    /// 0 filters every edge, 1 none, 2 every edge except those between different slices.
    pub disable_deblocking_filter_idc: u32,
    /// `FilterOffsetA`: `slice_alpha_c0_offset_div2 << 1`.
    pub alpha_c0_offset: i32,
    /// `FilterOffsetB`: `slice_beta_offset_div2 << 1`.
    pub beta_offset: i32,
}

/// `alpha'` of Table 8-16, by `indexA`.
const ALPHA: [u8; 52] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 4, 5, 6, 7, 8, 9, 10, 12, 13, 15, 17, 20,
    22, 25, 28, 32, 36, 40, 45, 50, 56, 63, 71, 80, 90, 101, 113, 127, 144, 162, 182, 203, 226,
    255, 255,
];

/// `beta'` of Table 8-16, by `indexB`.
const BETA: [u8; 52] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 6, 6, 7, 7, 8, 8,
    9, 9, 10, 10, 11, 11, 12, 12, 13, 13, 14, 14, 15, 15, 16, 16, 17, 17, 18, 18,
];

/// `tC0'` of Table 8-17, by `indexA`, for bS 1, 2 and 3.
const TC0: [[u8; 3]; 52] = [
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 1],
    [0, 0, 1],
    [0, 0, 1],
    [0, 0, 1],
    [0, 1, 1],
    [0, 1, 1],
    [1, 1, 1],
    [1, 1, 1],
    [1, 1, 1],
    [1, 1, 1],
    [1, 1, 2],
    [1, 1, 2],
    [1, 1, 2],
    [1, 1, 2],
    [1, 2, 3],
    [1, 2, 3],
    [2, 2, 3],
    [2, 2, 4],
    [2, 3, 4],
    [2, 3, 4],
    [3, 3, 5],
    [3, 4, 6],
    [3, 4, 6],
    [4, 5, 7],
    [4, 5, 8],
    [4, 6, 9],
    [5, 7, 10],
    [6, 8, 11],
    [6, 8, 13],
    [7, 10, 14],
    [8, 11, 16],
    [9, 12, 18],
    [10, 13, 20],
    [11, 15, 23],
    [13, 17, 25],
];

/// The boundary strength `bS` (clause 8.7.2.1) of the edge between block `p_blk` of macroblock `p` and
/// block `q_blk` of macroblock `q`. Blocks are numbered in raster order, `y * 4 + x`. `mb_edge` is true when
/// the two blocks lie in different macroblocks. Frame pictures only, so no mixed-mode edges.
pub fn boundary_strength(
    p: &MbEdgeInfo,
    p_blk: usize,
    q: &MbEdgeInfo,
    q_blk: usize,
    mb_edge: bool,
) -> u8 {
    if p.intra || q.intra {
        if mb_edge { 4 } else { 3 }
    } else {
        inter_strength(p, p_blk, q, q_blk)
    }
}

/// bS 2, 1 or 0 for an edge between two inter blocks (clause 8.7.2.1): 2 when either block has coded
/// transform coefficients, else 1 when the blocks use different reference pictures or the motion vectors
/// differ by 4 or more quarter samples, else 0.
fn inter_strength(p: &MbEdgeInfo, p_blk: usize, q: &MbEdgeInfo, q_blk: usize) -> u8 {
    if (p.non_zero_luma & (1 << p_blk)) != 0 || (q.non_zero_luma & (1 << q_blk)) != 0 {
        2
    } else if p.ref_id[p_blk] != q.ref_id[q_blk]
        || (i64::from(p.mv[p_blk][0]) - i64::from(q.mv[q_blk][0])).abs() >= 4
        || (i64::from(p.mv[p_blk][1]) - i64::from(q.mv[q_blk][1])).abs() >= 4
    {
        1
    } else {
        0
    }
}

#[derive(Clone, Copy)]
enum Direction {
    /// Vertical edges: samples across the edge are left and right.
    Vertical,
    /// Horizontal edges: samples across the edge are above and below.
    Horizontal,
}

/// The alpha, beta and tC0 row for one edge.
struct EdgeParams {
    alpha: i32,
    beta: i32,
    index_a: usize,
}

impl EdgeParams {
    fn new(qp_av: i32, slice: &SliceFilter) -> Self {
        let index_a = (qp_av + slice.alpha_c0_offset).clamp(0, 51) as usize;
        let index_b = (qp_av + slice.beta_offset).clamp(0, 51) as usize;
        EdgeParams {
            alpha: i32::from(ALPHA[index_a]),
            beta: i32::from(BETA[index_b]),
            index_a,
        }
    }
}

/// Filters one line of samples across an edge. `q0` is the index of the first sample after the edge and
/// `step` the distance between neighbouring samples across it.
fn filter_line(data: &mut [u8], q0: usize, step: usize, bs: u8, e: &EdgeParams, chroma: bool) {
    let at = |data: &[u8], i: isize| i32::from(data[(q0 as isize + i * step as isize) as usize]);
    let (p0, p1, q0v, q1) = (at(data, -1), at(data, -2), at(data, 0), at(data, 1));
    if (p0 - q0v).abs() >= e.alpha || (p1 - p0).abs() >= e.beta || (q1 - q0v).abs() >= e.beta {
        return;
    }
    let put = |data: &mut [u8], i: isize, v: i32| {
        data[(q0 as isize + i * step as isize) as usize] = v.clamp(0, 255) as u8;
    };
    if bs < 4 {
        let tc0 = i32::from(TC0[e.index_a][usize::from(bs) - 1]);
        if chroma {
            let tc = tc0 + 1;
            let delta = ((((q0v - p0) << 2) + (p1 - q1) + 4) >> 3).clamp(-tc, tc);
            put(data, -1, p0 + delta);
            put(data, 0, q0v - delta);
            return;
        }
        let (p2, q2) = (at(data, -3), at(data, 2));
        let ap = (p2 - p0).abs();
        let aq = (q2 - q0v).abs();
        let tc = tc0 + i32::from(ap < e.beta) + i32::from(aq < e.beta);
        let delta = ((((q0v - p0) << 2) + (p1 - q1) + 4) >> 3).clamp(-tc, tc);
        put(data, -1, p0 + delta);
        put(data, 0, q0v - delta);
        let avg = (p0 + q0v + 1) >> 1;
        if ap < e.beta {
            put(
                data,
                -2,
                p1 + ((p2 + avg - (p1 << 1)) >> 1).clamp(-tc0, tc0),
            );
        }
        if aq < e.beta {
            put(data, 1, q1 + ((q2 + avg - (q1 << 1)) >> 1).clamp(-tc0, tc0));
        }
    } else if chroma {
        put(data, -1, (2 * p1 + p0 + q1 + 2) >> 2);
        put(data, 0, (2 * q1 + q0v + p1 + 2) >> 2);
    } else {
        let (p2, p3, q2, q3) = (at(data, -3), at(data, -4), at(data, 2), at(data, 3));
        let small_gap = (p0 - q0v).abs() < ((e.alpha >> 2) + 2);
        if small_gap && (p2 - p0).abs() < e.beta {
            put(data, -1, (p2 + 2 * p1 + 2 * p0 + 2 * q0v + q1 + 4) >> 3);
            put(data, -2, (p2 + p1 + p0 + q0v + 2) >> 2);
            put(data, -3, (2 * p3 + 3 * p2 + p1 + p0 + q0v + 4) >> 3);
        } else {
            put(data, -1, (2 * p1 + p0 + q1 + 2) >> 2);
        }
        if small_gap && (q2 - q0v).abs() < e.beta {
            put(data, 0, (p1 + 2 * p0 + 2 * q0v + 2 * q1 + q2 + 4) >> 3);
            put(data, 1, (p0 + q0v + q1 + q2 + 2) >> 2);
            put(data, 2, (p0 + q0v + q1 + 3 * q2 + 2 * q3 + 4) >> 3);
        } else {
            put(data, 0, (2 * q1 + q0v + p1 + 2) >> 2);
        }
    }
}

/// Filters the edge of one plane. The edge starts at sample `(x, y)` (the first sample after the edge on
/// its first line) and runs `length` lines; line `i` takes strength `bs[i / lines_per_bs]`.
#[allow(clippy::too_many_arguments)]
fn filter_edge(
    plane: &mut [u8],
    stride: usize,
    (x, y): (usize, usize),
    dir: Direction,
    length: usize,
    bs: &[u8; 4],
    lines_per_bs: usize,
    params: &EdgeParams,
    chroma: bool,
) {
    let (step, along) = match dir {
        Direction::Vertical => (1, stride),
        Direction::Horizontal => (stride, 1),
    };
    for i in 0..length {
        let strength = bs[i / lines_per_bs];
        if strength != 0 {
            filter_line(
                plane,
                y * stride + x + i * along,
                step,
                strength,
                params,
                chroma,
            );
        }
    }
}

/// Deblocks `picture` in place (clause 8.7). `macroblocks` holds one entry per macroblock in address order
/// and `slices` the controls of each slice that `MbEdgeInfo::slice` indexes; a macroblock naming a slice
/// that is not there is left alone.
pub fn deblock_picture(
    picture: &mut Picture,
    chroma_qp_index_offset: i32,
    macroblocks: &[MbEdgeInfo],
    slices: &[SliceFilter],
) {
    let width_mbs = picture.width / 16;
    if width_mbs == 0 || macroblocks.len() != width_mbs * (picture.height / 16) {
        return;
    }
    let (luma_stride, chroma_stride) = (picture.width, picture.width / 2);
    for (addr, q) in macroblocks.iter().enumerate() {
        let Some(slice) = slices.get(q.slice as usize) else {
            continue;
        };
        if slice.disable_deblocking_filter_idc == 1 {
            continue;
        }
        let (mx, my) = (addr % width_mbs, addr / width_mbs);
        // The macroblock edge to a neighbour in another slice is left alone only under idc 2.
        let neighbour = |present: bool, addr: usize| {
            present
                && (slice.disable_deblocking_filter_idc != 2 || macroblocks[addr].slice == q.slice)
        };
        let left = neighbour(mx > 0, addr.wrapping_sub(1));
        let top = neighbour(my > 0, addr.wrapping_sub(width_mbs));
        for dir in [Direction::Vertical, Direction::Horizontal] {
            let has_mb_edge = match dir {
                Direction::Vertical => left,
                Direction::Horizontal => top,
            };
            for edge in 0..4 {
                if edge == 0 && !has_mb_edge {
                    continue;
                }
                let p = match (edge, dir) {
                    (0, Direction::Vertical) => &macroblocks[addr - 1],
                    (0, Direction::Horizontal) => &macroblocks[addr - width_mbs],
                    _ => q,
                };
                // Raster index of the 4x4 block on each side of the edge, for each of the four 4-sample runs.
                let mut bs = [0u8; 4];
                for (k, strength) in bs.iter_mut().enumerate() {
                    let (p_blk, q_blk) = match dir {
                        Direction::Vertical => (k * 4 + (edge + 3) % 4, k * 4 + edge),
                        Direction::Horizontal => (((edge + 3) % 4) * 4 + k, edge * 4 + k),
                    };
                    *strength = boundary_strength(p, p_blk, q, q_blk, edge == 0);
                }
                if bs == [0; 4] {
                    continue;
                }
                let (x, y) = match dir {
                    Direction::Vertical => (mx * 16 + edge * 4, my * 16),
                    Direction::Horizontal => (mx * 16, my * 16 + edge * 4),
                };
                let params = EdgeParams::new((p.qp_y + q.qp_y + 1) >> 1, slice);
                filter_edge(
                    &mut picture.y,
                    luma_stride,
                    (x, y),
                    dir,
                    16,
                    &bs,
                    4,
                    &params,
                    false,
                );
                // Chroma has edges at luma edges 0 and 2 (chroma samples 0 and 4).
                if edge % 2 == 0 {
                    let qp_av = (chroma_qp(p.qp_y, chroma_qp_index_offset)
                        + chroma_qp(q.qp_y, chroma_qp_index_offset)
                        + 1)
                        >> 1;
                    let params = EdgeParams::new(qp_av, slice);
                    let (cx, cy) = (x / 2, y / 2);
                    for plane in [&mut picture.cb, &mut picture.cr] {
                        filter_edge(
                            plane,
                            chroma_stride,
                            (cx, cy),
                            dir,
                            8,
                            &bs,
                            2,
                            &params,
                            true,
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPEN: SliceFilter = SliceFilter {
        disable_deblocking_filter_idc: 0,
        alpha_c0_offset: 0,
        beta_offset: 0,
    };

    fn intra(slice: u32, qp_y: i32) -> MbEdgeInfo {
        MbEdgeInfo::intra(slice, qp_y)
    }

    /// A picture `mbs` macroblocks wide and one high: luma column `x` holds `luma(x)`, chroma holds `chroma(x)`.
    fn strip(mbs: usize, luma: impl Fn(usize) -> u8, chroma: impl Fn(usize) -> u8) -> Picture {
        let (w, h) = (mbs * 16, 16);
        let plane = |w: usize, h: usize, f: &dyn Fn(usize) -> u8| -> Vec<u8> {
            (0..w * h).map(|i| f(i % w)).collect()
        };
        Picture {
            width: w,
            height: h,
            y: plane(w, h, &luma),
            cb: plane(w / 2, h / 2, &chroma),
            cr: plane(w / 2, h / 2, &chroma),
        }
    }

    fn row(plane: &[u8], stride: usize) -> &[u8] {
        &plane[..stride]
    }

    fn step(left: u8, right: u8) -> Picture {
        strip(2, |x| if x < 16 { left } else { right }, |_| 128)
    }

    /// Luma row of a 100 | 110 step across the macroblock edge at qp 40 (alpha 80, beta 13), worked by hand
    /// from the bS = 4 equations of clause 8.7.2.4: p0' = (p2 + 2p1 + 2p0 + 2q0 + q1 + 4) >> 3 = 104,
    /// p1' = (p2 + p1 + p0 + q0 + 2) >> 2 = 103, p2' = (2p3 + 3p2 + p1 + p0 + q0 + 4) >> 3 = 101, and the
    /// mirrored 106, 108, 109 on the right.
    const STEP_100_110_FILTERED: [u8; 8] = [101, 103, 104, 106, 108, 109, 110, 110];

    fn assert_strong_step(p: &Picture) {
        let r = row(&p.y, 32);
        assert_eq!(&r[..13], &[100; 13]);
        assert_eq!(&r[13..21], &STEP_100_110_FILTERED);
        assert_eq!(&r[21..], &[110; 11]);
    }

    #[test]
    fn a_macroblock_edge_between_intra_macroblocks_gets_the_strong_filter() {
        let mut p = step(100, 110);
        deblock_picture(&mut p, 0, &[intra(0, 40), intra(0, 40)], &[OPEN]);
        assert_strong_step(&p);
    }

    #[test]
    fn an_internal_intra_edge_gets_the_normal_filter_with_tc0_of_bs_3() {
        // One macroblock at qp 30: alpha 25, beta 8, tC0 2 for bS 3. The step 100 | 104 at x = 4 filters to
        // delta 2 (p0, q0 -> 102), p1 -> 101, q1 -> 103; the edge at x = 8 then lowers p1 (x = 6) from 104
        // to 103 because (103 + 104 - 208) >> 1 is -1.
        let mut p = strip(1, |x| if x < 4 { 100 } else { 104 }, |_| 128);
        deblock_picture(&mut p, 0, &[intra(0, 30)], &[OPEN]);
        assert_eq!(
            &row(&p.y, 16)[..10],
            &[100, 100, 101, 102, 102, 103, 103, 104, 104, 104]
        );
    }

    #[test]
    fn an_edge_belongs_to_the_slice_of_the_macroblock_on_its_right() {
        let off = SliceFilter {
            disable_deblocking_filter_idc: 1,
            ..OPEN
        };
        let mut left_off = step(100, 110);
        deblock_picture(
            &mut left_off,
            0,
            &[intra(0, 40), intra(1, 40)],
            &[off, OPEN],
        );
        assert_strong_step(&left_off);

        let mut right_off = step(100, 110);
        deblock_picture(
            &mut right_off,
            0,
            &[intra(0, 40), intra(1, 40)],
            &[OPEN, off],
        );
        assert_eq!(right_off, step(100, 110));
    }

    #[test]
    fn idc_2_skips_the_edge_to_another_slice_but_not_inside_a_slice() {
        let idc2 = SliceFilter {
            disable_deblocking_filter_idc: 2,
            ..OPEN
        };
        let mut across = step(100, 110);
        deblock_picture(&mut across, 0, &[intra(0, 40), intra(1, 40)], &[idc2, idc2]);
        assert_eq!(across, step(100, 110));

        let mut within = step(100, 110);
        deblock_picture(&mut within, 0, &[intra(0, 40), intra(0, 40)], &[idc2]);
        assert_strong_step(&within);
    }

    #[test]
    fn the_slice_offsets_move_alpha_and_beta() {
        // Step 100 | 125 is filtered at qp 40 (alpha 80) but not with slice_alpha_c0_offset -12
        // (indexA 28, alpha 20).
        let mut plain = step(100, 125);
        deblock_picture(&mut plain, 0, &[intra(0, 40), intra(0, 40)], &[OPEN]);
        assert_ne!(plain, step(100, 125));

        let low = SliceFilter {
            alpha_c0_offset: -12,
            ..OPEN
        };
        let mut moved = step(100, 125);
        deblock_picture(&mut moved, 0, &[intra(0, 40), intra(0, 40)], &[low]);
        assert_eq!(moved, step(100, 125));
    }

    #[test]
    fn the_edge_uses_the_average_of_the_two_macroblock_qps() {
        // An I_PCM macroblock (QPY 0) beside qp 40 averages to 20 (alpha 7): a step of 10 stays.
        let mut p = step(100, 110);
        deblock_picture(&mut p, 0, &[intra(0, 0), intra(0, 40)], &[OPEN]);
        assert_eq!(p, step(100, 110));
    }

    #[test]
    fn chroma_edges_use_the_chroma_filter_and_the_chroma_qp() {
        // qp 40 maps to chroma qp 36 (alpha 50, beta 11). With bS 4 only p0 and q0 change:
        // p0' = (2p1 + p0 + q1 + 2) >> 2 = 103 and q0' = (2q1 + q0 + p1 + 2) >> 2 = 108.
        let mut p = strip(2, |_| 128, |x| if x < 8 { 100 } else { 110 });
        deblock_picture(&mut p, 0, &[intra(0, 40), intra(0, 40)], &[OPEN]);
        for plane in [&p.cb, &p.cr] {
            let r = row(plane, 16);
            assert_eq!(&r[..7], &[100; 7]);
            assert_eq!(&r[7..9], &[103, 108]);
            assert_eq!(&r[9..], &[110; 7]);
        }
    }

    #[test]
    fn inter_edges_use_bs_2_for_coded_blocks_1_for_different_ref_or_mv_step_and_0_when_calm() {
        let base = MbEdgeInfo {
            slice: 0,
            qp_y: 30,
            intra: false,
            non_zero_luma: 0,
            ref_id: [0; 16],
            mv: [[0, 0]; 16],
        };
        assert_eq!(boundary_strength(&base, 3, &base, 0, true), 0);

        let mut coded = base;
        coded.non_zero_luma = 1 << 3;
        assert_eq!(boundary_strength(&coded, 3, &base, 0, true), 2);
        assert_eq!(boundary_strength(&base, 3, &coded, 3, false), 2);

        let mut diff_ref = base;
        diff_ref.ref_id[0] = 1;
        assert_eq!(boundary_strength(&base, 3, &diff_ref, 0, true), 1);

        let mut small_mv = base;
        small_mv.mv[0] = [3, -3];
        assert_eq!(boundary_strength(&base, 3, &small_mv, 0, true), 0);

        let mut four_qpel_x = base;
        four_qpel_x.mv[0] = [4, 0];
        assert_eq!(boundary_strength(&base, 3, &four_qpel_x, 0, true), 1);

        let mut four_qpel_y = base;
        four_qpel_y.mv[0] = [0, -4];
        assert_eq!(boundary_strength(&base, 3, &four_qpel_y, 0, true), 1);
    }
}
