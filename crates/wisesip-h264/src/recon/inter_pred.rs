//! Inter prediction (clause 8.4): motion-vector prediction (8.4.1), luma 6-tap half-sample and quarter-sample
//! interpolation (8.4.2.2.1), and chroma 1/8-sample bilinear interpolation (8.4.2.2.2).

use super::Picture;

/// Motion information of a neighbouring 4x4 block: `(ref_idx_l0, mv)`, with `ref_idx_l0 == -1` and
/// `mv == [0, 0]` when the neighbour was coded in an intra mode. `None` when the neighbour is unavailable.
pub type Neighbour = Option<(i8, [i32; 2])>;

fn median(a: i32, b: i32, c: i32) -> i32 {
    let (a, b, c) = (i64::from(a), i64::from(b), i64::from(c));
    (a + b + c - a.min(b).min(c) - a.max(b).max(c)) as i32
}

#[derive(Clone, Copy)]
enum PredKind {
    Median,
    Left,
    Up,
    UpRight,
}

/// Motion-vector predictor `mvpLX` (clause 8.4.1.3) for a partition or sub-partition at `(px, py)` of size
/// `(pw, ph)` (in luma samples, relative to the macroblock) referencing `ref_idx`.
#[allow(clippy::too_many_arguments)]
pub fn predict_mv(
    a: Neighbour,
    b: Neighbour,
    c: Neighbour,
    ref_idx: i8,
    px: usize,
    py: usize,
    pw: usize,
    ph: usize,
) -> [i32; 2] {
    let (ra, mva) = a.unwrap_or((-1, [0, 0]));
    let (rb, mvb) = b.unwrap_or((-1, [0, 0]));
    let (rc, mvc) = c.unwrap_or((-1, [0, 0]));

    let mut kind = if ra == ref_idx && rb != ref_idx && rc != ref_idx {
        PredKind::Left
    } else if ra != ref_idx && rb == ref_idx && rc != ref_idx {
        PredKind::Up
    } else if ra != ref_idx && rb != ref_idx && rc == ref_idx {
        PredKind::UpRight
    } else {
        PredKind::Median
    };

    if (pw, ph) == (8, 16) {
        if px == 0 && ra == ref_idx {
            kind = PredKind::Left;
        } else if px != 0 && rc == ref_idx {
            kind = PredKind::UpRight;
        }
    } else if (pw, ph) == (16, 8) {
        if py == 0 && rb == ref_idx {
            kind = PredKind::Up;
        } else if py != 0 && ra == ref_idx {
            kind = PredKind::Left;
        }
    }

    match kind {
        PredKind::Left => mva,
        PredKind::Up => mvb,
        PredKind::UpRight => mvc,
        PredKind::Median => {
            if b.is_none() && c.is_none() {
                mva
            } else {
                [
                    median(mva[0], mvb[0], mvc[0]),
                    median(mva[1], mvb[1], mvc[1]),
                ]
            }
        }
    }
}

/// Motion vector of a `P_Skip` macroblock (clause 8.4.1.1).
pub fn predict_pskip_mv(a: Neighbour, b: Neighbour, c: Neighbour) -> [i32; 2] {
    let zero_left = a.is_none_or(|(r, mv)| r == 0 && mv == [0, 0]);
    let zero_above = b.is_none_or(|(r, mv)| r == 0 && mv == [0, 0]);
    if zero_left || zero_above {
        [0, 0]
    } else {
        predict_mv(a, b, c, 0, 0, 0, 16, 16)
    }
}

fn sample(plane: &[u8], width: usize, height: usize, x: i32, y: i32) -> i32 {
    let cx = x.clamp(0, width as i32 - 1) as usize;
    let cy = y.clamp(0, height as i32 - 1) as usize;
    i32::from(plane[cy * width + cx])
}

fn h_raw(ref_pic: &Picture, x: i32, y: i32) -> i32 {
    let s = |dx: i32| {
        sample(
            &ref_pic.y,
            ref_pic.width,
            ref_pic.height,
            x.saturating_add(dx),
            y,
        )
    };
    s(-2) - 5 * s(-1) + 20 * s(0) + 20 * s(1) - 5 * s(2) + s(3)
}

fn v_raw(ref_pic: &Picture, x: i32, y: i32) -> i32 {
    let s = |dy: i32| {
        sample(
            &ref_pic.y,
            ref_pic.width,
            ref_pic.height,
            x,
            y.saturating_add(dy),
        )
    };
    s(-2) - 5 * s(-1) + 20 * s(0) + 20 * s(1) - 5 * s(2) + s(3)
}

fn h_pel(ref_pic: &Picture, x: i32, y: i32) -> i32 {
    ((h_raw(ref_pic, x, y) + 16) >> 5).clamp(0, 255)
}

fn v_pel(ref_pic: &Picture, x: i32, y: i32) -> i32 {
    ((v_raw(ref_pic, x, y) + 16) >> 5).clamp(0, 255)
}

fn c_pel(ref_pic: &Picture, x: i32, y: i32) -> i32 {
    let h = |dy: i32| h_raw(ref_pic, x, y.saturating_add(dy));
    let raw = h(-2) - 5 * h(-1) + 20 * h(0) + 20 * h(1) - 5 * h(2) + h(3);
    ((raw + 512) >> 10).clamp(0, 255)
}

/// Luma sample interpolation (clause 8.4.2.2.1) for a `w` x `h` block at full-sample position `(x0, y0)`
/// with motion vector `mv` in quarter-sample units. Writes `w * h` samples in raster order to `out`.
pub fn predict_luma(
    ref_pic: &Picture,
    x0: i32,
    y0: i32,
    w: usize,
    h: usize,
    mv: [i32; 2],
    out: &mut [u8],
) {
    // The block's top-left whole sample in the reference.
    let x = i64::from(x0) + i64::from(mv[0] >> 2);
    let y = i64::from(y0) + i64::from(mv[1] >> 2);
    if w > MAX_BLOCK || h > MAX_BLOCK {
        return predict_luma_per_sample(ref_pic, x0, y0, w, h, mv, out);
    }
    let fraction = ((mv[0] & 3) as usize, (mv[1] & 3) as usize);
    let (width, height) = (ref_pic.width as i64, ref_pic.height as i64);
    // A block that the filters can read without leaving the picture (two samples before it, three
    // after) is filtered where it lies.
    if x >= 2 && y >= 2 && x + w as i64 + 3 <= width && y + h as i64 + 3 <= height {
        return predict_luma_inside(
            &ref_pic.y,
            ref_pic.width,
            (x as usize, y as usize),
            (w, h),
            fraction,
            out,
        );
    }
    // Any other block is filtered in a copy of what the filters read, where a position outside the
    // picture holds the nearest sample inside it.
    let stride = w + 5;
    let mut window = [0u8; (MAX_BLOCK + 5) * (MAX_BLOCK + 5)];
    for (row, line) in window.chunks_exact_mut(stride).take(h + 5).enumerate() {
        let from = (y - 2 + row as i64).clamp(0, height - 1) as usize * ref_pic.width;
        for (column, sample) in line.iter_mut().enumerate() {
            *sample = ref_pic.y[from + (x - 2 + column as i64).clamp(0, width - 1) as usize];
        }
    }
    predict_luma_inside(&window, stride, (2, 2), (w, h), fraction, out);
}

/// The widest and tallest block [`predict_luma_inside`] takes.
const MAX_BLOCK: usize = 16;

/// The six-tap filter of clause 8.4.2.2.1 before rounding, for a run of samples: `out[i]` is filtered
/// from the `i`th sample of each of the six `taps`, which are rows or columns one sample apart.
fn six_tap<T: Copy + Into<i32>>(taps: [&[T]; 6], out: &mut [i32]) {
    let n = out.len();
    let [a, b, c, d, e, f] = taps.map(|tap| &tap[..n]);
    for i in 0..n {
        out[i] = a[i].into() - 5 * b[i].into() + 20 * c[i].into() + 20 * d[i].into()
            - 5 * e[i].into()
            + f[i].into();
    }
}

/// [`predict_luma`] for a `w` x `h` block whose top-left whole sample is `(x, y)` in `plane`, which is
/// `stride` samples wide, with the vector's fractions `(xf, yf)` in quarter samples, when every sample
/// the filters read is inside `plane`: each half-sample plane the position needs is filtered once for
/// the whole block, row by row, and the quarter-sample positions average two of them.
fn predict_luma_inside(
    plane: &[u8],
    stride: usize,
    (x, y): (usize, usize),
    (w, h): (usize, usize),
    (xf, yf): (usize, usize),
    out: &mut [u8],
) {
    // Positions at three quarters average with the whole or half sample one further on.
    let (ox, oy) = (usize::from(xf == 3), usize::from(yf == 3));

    // The whole samples G, at `(x + ox, y + oy)`.
    let whole = |out: &mut [i32]| {
        for (r, row) in out.chunks_exact_mut(w).take(h).enumerate() {
            let at = (y + oy + r) * stride + x + ox;
            for (o, &s) in row.iter_mut().zip(&plane[at..at + w]) {
                *o = i32::from(s);
            }
        }
    };
    // The six runs of `w` samples of `row` that the horizontal filter reads, `row` starting two
    // samples before the block.
    let across =
        |row: usize| -> [&[u8]; 6] { std::array::from_fn(|k| &plane[row + k..row + k + w]) };
    let round = |row: &mut [i32]| {
        for o in row {
            *o = ((*o + 16) >> 5).clamp(0, 255);
        }
    };
    // The horizontal half samples b, at `(x, y + oy)`.
    let horizontal = |out: &mut [i32]| {
        for (r, row) in out.chunks_exact_mut(w).take(h).enumerate() {
            six_tap(across((y + oy + r) * stride + x - 2), row);
            round(row);
        }
    };
    // The vertical half samples h, at `(x + ox, y)`.
    let vertical = |out: &mut [i32]| {
        for (r, row) in out.chunks_exact_mut(w).take(h).enumerate() {
            let at = (y + r - 2) * stride + x + ox;
            six_tap(
                std::array::from_fn(|k| &plane[at + k * stride..at + k * stride + w]),
                row,
            );
            round(row);
        }
    };
    // The centre half samples j, at `(x, y)`: the vertical filter over unrounded horizontal sums.
    let centre = |out: &mut [i32]| {
        let mut sums = [0i32; MAX_BLOCK * (MAX_BLOCK + 5)];
        for (r, row) in sums.chunks_exact_mut(w).take(h + 5).enumerate() {
            six_tap(across((y + r - 2) * stride + x - 2), row);
        }
        for (r, row) in out.chunks_exact_mut(w).take(h).enumerate() {
            six_tap(
                std::array::from_fn(|k| &sums[(r + k) * w..(r + k + 1) * w]),
                row,
            );
            for o in row {
                *o = ((*o + 512) >> 10).clamp(0, 255);
            }
        }
    };

    let mut first = [0i32; MAX_BLOCK * MAX_BLOCK];
    let mut second = [0i32; MAX_BLOCK * MAX_BLOCK];
    // The position is one plane, or the average of two (Table 8-12).
    let two = match (xf, yf) {
        (0, 0) => {
            whole(&mut first);
            false
        }
        (2, 0) => {
            horizontal(&mut first);
            false
        }
        (0, 2) => {
            vertical(&mut first);
            false
        }
        (2, 2) => {
            centre(&mut first);
            false
        }
        (_, 0) => {
            whole(&mut first);
            horizontal(&mut second);
            true
        }
        (0, _) => {
            whole(&mut first);
            vertical(&mut second);
            true
        }
        (2, _) => {
            horizontal(&mut first);
            centre(&mut second);
            true
        }
        (_, 2) => {
            vertical(&mut first);
            centre(&mut second);
            true
        }
        _ => {
            horizontal(&mut first);
            vertical(&mut second);
            true
        }
    };
    for (i, o) in out[..w * h].iter_mut().enumerate() {
        *o = if two {
            ((first[i] + second[i] + 1) >> 1) as u8
        } else {
            first[i] as u8
        };
    }
}

/// [`predict_luma`] sample by sample, for a block of any size: a position outside the picture reads the
/// nearest sample inside it. The tests hold the plane-wise filter to it.
fn predict_luma_per_sample(
    ref_pic: &Picture,
    x0: i32,
    y0: i32,
    w: usize,
    h: usize,
    mv: [i32; 2],
    out: &mut [u8],
) {
    let (dx_int, dy_int) = (mv[0] >> 2, mv[1] >> 2);
    let (xf, yf) = (mv[0] & 3, mv[1] & 3);
    let g = |x: i32, y: i32| sample(&ref_pic.y, ref_pic.width, ref_pic.height, x, y);
    for dy in 0..h {
        let y = y0.saturating_add(dy as i32).saturating_add(dy_int);
        for dx in 0..w {
            let x = x0.saturating_add(dx as i32).saturating_add(dx_int);
            let xp1 = x.saturating_add(1);
            let yp1 = y.saturating_add(1);
            let v = match (xf, yf) {
                (0, 0) => g(x, y),
                (1, 0) => (g(x, y) + h_pel(ref_pic, x, y) + 1) >> 1,
                (2, 0) => h_pel(ref_pic, x, y),
                (3, 0) => (h_pel(ref_pic, x, y) + g(xp1, y) + 1) >> 1,
                (0, 1) => (g(x, y) + v_pel(ref_pic, x, y) + 1) >> 1,
                (0, 2) => v_pel(ref_pic, x, y),
                (0, 3) => (v_pel(ref_pic, x, y) + g(x, yp1) + 1) >> 1,
                (2, 1) => (h_pel(ref_pic, x, y) + c_pel(ref_pic, x, y) + 1) >> 1,
                (2, 2) => c_pel(ref_pic, x, y),
                (2, 3) => (c_pel(ref_pic, x, y) + h_pel(ref_pic, x, yp1) + 1) >> 1,
                (1, 2) => (v_pel(ref_pic, x, y) + c_pel(ref_pic, x, y) + 1) >> 1,
                (3, 2) => (c_pel(ref_pic, x, y) + v_pel(ref_pic, xp1, y) + 1) >> 1,
                (1, 1) => (h_pel(ref_pic, x, y) + v_pel(ref_pic, x, y) + 1) >> 1,
                (3, 1) => (h_pel(ref_pic, x, y) + v_pel(ref_pic, xp1, y) + 1) >> 1,
                (1, 3) => (h_pel(ref_pic, x, yp1) + v_pel(ref_pic, x, y) + 1) >> 1,
                (3, 3) => (h_pel(ref_pic, x, yp1) + v_pel(ref_pic, xp1, y) + 1) >> 1,
                _ => unreachable!(),
            };
            out[dy * w + dx] = v as u8;
        }
    }
}

/// Chroma 1/8-sample bilinear interpolation (clause 8.4.2.2.2) for a `cw` x `ch` block at chroma position
/// `(cx0, cy0)` with luma motion vector `mv` in quarter-luma-sample (= eighth-chroma-sample) units.
#[allow(clippy::too_many_arguments)]
pub fn predict_chroma(
    plane: &[u8],
    width: usize,
    height: usize,
    cx0: i32,
    cy0: i32,
    cw: usize,
    ch: usize,
    mv: [i32; 2],
    out: &mut [u8],
) {
    let (dx_int, dy_int) = (mv[0] >> 3, mv[1] >> 3);
    let (xf, yf) = (mv[0] & 7, mv[1] & 7);
    let (w00, w10, w01, w11) = ((8 - xf) * (8 - yf), xf * (8 - yf), (8 - xf) * yf, xf * yf);
    for dy in 0..ch {
        let y = cy0.saturating_add(dy as i32).saturating_add(dy_int);
        let yp1 = y.saturating_add(1);
        for dx in 0..cw {
            let x = cx0.saturating_add(dx as i32).saturating_add(dx_int);
            let xp1 = x.saturating_add(1);
            let a = sample(plane, width, height, x, y);
            let b = sample(plane, width, height, xp1, y);
            let c = sample(plane, width, height, x, yp1);
            let d = sample(plane, width, height, xp1, yp1);
            out[dy * cw + dx] = ((w00 * a + w10 * b + w01 * c + w11 * d + 32) >> 6) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture of seeded noise, the hardest input for a filter: every tap matters and the sums reach
    /// both clamps.
    fn noise(width: usize, height: usize, seed: u32) -> Picture {
        let mut seed = seed;
        let mut next = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345) & 0x7FFF_FFFF;
            // Mostly extremes, so that the six-tap sums overshoot 0 and 255.
            match (seed >> 16) & 3 {
                0 => 0,
                1 => 255,
                _ => (seed >> 20) as u8,
            }
        };
        Picture {
            width,
            height,
            y: (0..width * height).map(|_| next()).collect(),
            cb: vec![128; width * height / 4],
            cr: vec![128; width * height / 4],
        }
    }

    #[test]
    fn a_block_inside_the_picture_is_predicted_as_sample_by_sample_at_every_quarter_position() {
        let mut inside = 0;
        for seed in [2024, 7, 99] {
            let reference = noise(48, 40, seed);
            for (w, h) in [(16, 16), (16, 8), (8, 16), (8, 8), (8, 4), (4, 8), (4, 4)] {
                // Blocks in a corner, in the middle and against the far edges, moved by nothing, by a few
                // samples and out of the picture.
                for (x0, y0) in [(0, 0), (16, 12), (48 - w as i32, 40 - h as i32)] {
                    for (whole_x, whole_y) in [(0, 0), (2, 2), (-3, 1), (5, -4), (-60, 9), (7, 50)]
                    {
                        for fraction in 0..16 {
                            let mv = [4 * whole_x + fraction % 4, 4 * whole_y + fraction / 4];
                            // 0xAA where nothing is written: neither path may write beyond the block.
                            let mut fast = [0xAAu8; 300];
                            let mut slow = [0xAAu8; 300];
                            predict_luma(&reference, x0, y0, w, h, mv, &mut fast);
                            predict_luma_per_sample(&reference, x0, y0, w, h, mv, &mut slow);
                            assert_eq!(fast, slow, "{w}x{h} block at ({x0}, {y0}), vector {mv:?}");
                            assert!(fast[w * h..].iter().all(|&s| s == 0xAA));
                            let (x, y) = (x0 + whole_x, y0 + whole_y);
                            if x >= 2 && y >= 2 && x + w as i32 + 3 <= 48 && y + h as i32 + 3 <= 40
                            {
                                inside += 1;
                            }
                        }
                    }
                }
            }
        }
        // 3 pictures, 7 block sizes, 16 positions each, at (16, 12) with four of the moves, and more
        // at the corners for the small blocks.
        assert!(
            inside >= 3 * 7 * 16 * 4,
            "{inside} blocks took the fast path"
        );
    }

    #[test]
    fn a_block_whose_filters_end_on_the_last_sample_of_the_picture_is_predicted_as_sample_by_sample()
     {
        // The filters read two samples before the block and three after: this block's reach is the
        // picture exactly, and one sample further any way it is not.
        let reference = noise(21, 21, 2024);
        for (x0, y0) in [(2, 2), (1, 2), (2, 1), (3, 2), (2, 3)] {
            for fraction in 0..16 {
                let mv = [fraction % 4, fraction / 4];
                let mut fast = [0u8; 256];
                let mut slow = [0u8; 256];
                predict_luma(&reference, x0, y0, 16, 16, mv, &mut fast);
                predict_luma_per_sample(&reference, x0, y0, 16, 16, mv, &mut slow);
                assert_eq!(fast, slow, "block at ({x0}, {y0}), vector {mv:?}");
            }
        }
    }

    #[test]
    fn a_centre_half_sample_whose_sum_is_half_way_rounds_up() {
        // The centre sample between (2, 2) and (3, 3) weighs the samples around it with the products
        // of 1, -5, 20, 20, -5, 1 each way: 400 for (2, 2), 25 for (1, 1), 1 for (0, 0). These three
        // sum to 400 + 4 * 25 + 12 = 512, half of the divisor 1024, which rounds up to 1.
        let mut reference = Picture {
            width: 21,
            height: 21,
            y: vec![0; 21 * 21],
            cb: vec![128; 100],
            cr: vec![128; 100],
        };
        reference.y[2 * 21 + 2] = 1;
        reference.y[21 + 1] = 4;
        reference.y[0] = 12;
        let mut fast = [0u8; 256];
        predict_luma(&reference, 2, 2, 16, 16, [2, 2], &mut fast);
        assert_eq!(fast[0], 1);
        let mut slow = [0u8; 256];
        predict_luma_per_sample(&reference, 2, 2, 16, 16, [2, 2], &mut slow);
        assert_eq!(fast, slow);
    }
}
