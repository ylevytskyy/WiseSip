//! Luma interpolation (clause 8.4.2.2.1) for the refinement of one block's vector, where sixteen
//! vectors a quarter or half sample apart are tried for the same block. Every position between whole
//! samples is one plane of the half-sample lattice (the whole samples G, the horizontal half samples b,
//! the vertical half samples h, the centre half samples j) or the average of two of them (Table 8-12);
//! each plane is filtered once for the block, and the next vector that needs it takes it from here.
//! The samples are those of `predict_luma` in the reconstruction, which the tests hold this to.

use crate::recon::Picture;

use super::motion::PAD;

/// The widest and tallest block.
const MAX_BLOCK: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lattice {
    /// G: the whole samples.
    Whole,
    /// b: half way between a sample and the one to its right.
    Horizontal,
    /// h: half way between a sample and the one below it.
    Vertical,
    /// j: half way both ways.
    Centre,
}

/// One block of the picture whose `padded` luma is given, with the lattice planes filtered for it so far.
pub(super) struct Interpolation<'a> {
    padded: &'a Picture,
    /// The block's top-left sample in the picture, and its size.
    origin: (i32, i32),
    size: (usize, usize),
    /// Each filtered plane, with the plane's kind and the whole sample it starts at (the sample the
    /// plane's top-left sample is at or right of or below).
    planes: Vec<(Lattice, i32, i32, [u8; MAX_BLOCK * MAX_BLOCK])>,
}

/// The six-tap filter of clause 8.4.2.2.1 before rounding, along a run of samples: `out[i]` is filtered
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

/// `sums` rounded to the sample range as a half-sample plane that one filter pass made: `(sum + 16) / 32`.
fn round_once(sums: &[i32], out: &mut [u8]) {
    for (o, &sum) in out.iter_mut().zip(sums) {
        *o = ((sum + 16) >> 5).clamp(0, 255) as u8;
    }
}

impl<'a> Interpolation<'a> {
    /// The planes of the `w` x `h` block at `origin`; `padded` is [`super::motion::pad`] of the
    /// reference picture, and no vector may reach further than the padding allows.
    pub(super) fn new(padded: &'a Picture, origin: (i32, i32), (w, h): (usize, usize)) -> Self {
        Interpolation {
            padded,
            origin,
            size: (w, h),
            planes: Vec::with_capacity(24),
        }
    }

    /// The luma samples of the block moved by `mv` (quarter samples), `w * h` of them in raster order,
    /// written to `out`.
    pub(super) fn predict(&mut self, mv: [i32; 2], out: &mut [u8]) {
        let (x, y) = (self.origin.0 + (mv[0] >> 2), self.origin.1 + (mv[1] >> 2));
        let (xf, yf) = ((mv[0] & 3) as usize, (mv[1] & 3) as usize);
        // Positions at three quarters average with the whole or half sample one further on.
        let (ox, oy) = (i32::from(xf == 3), i32::from(yf == 3));
        let (first, second) = match (xf, yf) {
            (0, 0) => (self.plane(Lattice::Whole, x, y), None),
            (2, 0) => (self.plane(Lattice::Horizontal, x, y), None),
            (0, 2) => (self.plane(Lattice::Vertical, x, y), None),
            (2, 2) => (self.plane(Lattice::Centre, x, y), None),
            (_, 0) => (
                self.plane(Lattice::Whole, x + ox, y),
                Some(self.plane(Lattice::Horizontal, x, y)),
            ),
            (0, _) => (
                self.plane(Lattice::Whole, x, y + oy),
                Some(self.plane(Lattice::Vertical, x, y)),
            ),
            (2, _) => (
                self.plane(Lattice::Horizontal, x, y + oy),
                Some(self.plane(Lattice::Centre, x, y)),
            ),
            (_, 2) => (
                self.plane(Lattice::Vertical, x + ox, y),
                Some(self.plane(Lattice::Centre, x, y)),
            ),
            _ => (
                self.plane(Lattice::Horizontal, x, y + oy),
                Some(self.plane(Lattice::Vertical, x + ox, y)),
            ),
        };
        let n = self.size.0 * self.size.1;
        let first = &self.planes[first].3[..n];
        match second {
            None => out[..n].copy_from_slice(first),
            Some(second) => {
                let second = &self.planes[second].3[..n];
                for ((o, &a), &b) in out[..n].iter_mut().zip(first).zip(second) {
                    *o = ((u16::from(a) + u16::from(b) + 1) >> 1) as u8;
                }
            }
        }
    }

    /// The index in `planes` of the plane of `kind` that starts at the whole sample `(x, y)`, filtered
    /// now if it is not there yet.
    fn plane(&mut self, kind: Lattice, x: i32, y: i32) -> usize {
        if let Some(at) = self
            .planes
            .iter()
            .position(|&(k, px, py, _)| k == kind && px == x && py == y)
        {
            return at;
        }
        let (w, h) = self.size;
        let stride = self.padded.width;
        let luma = &self.padded.y[..];
        // The index in `luma` of the whole sample `(x, y)` of the picture.
        let at = |x: i32, y: i32| (y + PAD as i32) as usize * stride + (x + PAD as i32) as usize;
        let mut samples = [0u8; MAX_BLOCK * MAX_BLOCK];
        match kind {
            Lattice::Whole => {
                for (r, row) in samples.chunks_exact_mut(w).take(h).enumerate() {
                    row.copy_from_slice(&luma[at(x, y + r as i32)..][..w]);
                }
            }
            Lattice::Horizontal => {
                for (r, row) in samples.chunks_exact_mut(w).take(h).enumerate() {
                    let from = at(x - 2, y + r as i32);
                    let mut sums = [0i32; MAX_BLOCK];
                    let sums = &mut sums[..w];
                    six_tap(std::array::from_fn(|k| &luma[from + k..from + k + w]), sums);
                    round_once(sums, row);
                }
            }
            Lattice::Vertical => {
                for (r, row) in samples.chunks_exact_mut(w).take(h).enumerate() {
                    let from = at(x, y + r as i32 - 2);
                    let mut sums = [0i32; MAX_BLOCK];
                    let sums = &mut sums[..w];
                    six_tap(
                        std::array::from_fn(|k| &luma[from + k * stride..from + k * stride + w]),
                        sums,
                    );
                    round_once(sums, row);
                }
            }
            Lattice::Centre => {
                // The unrounded horizontal sums of the h + 5 rows the vertical filter reads.
                let mut sums = [0i32; MAX_BLOCK * (MAX_BLOCK + 5)];
                for (r, row) in sums.chunks_exact_mut(w).take(h + 5).enumerate() {
                    let from = at(x - 2, y + r as i32 - 2);
                    six_tap(std::array::from_fn(|k| &luma[from + k..from + k + w]), row);
                }
                let mut centre = [0i32; MAX_BLOCK];
                for (r, row) in samples.chunks_exact_mut(w).take(h).enumerate() {
                    let centre = &mut centre[..w];
                    six_tap(
                        std::array::from_fn(|k| &sums[(r + k) * w..(r + k + 1) * w]),
                        centre,
                    );
                    for (o, &sum) in row.iter_mut().zip(centre.iter()) {
                        *o = ((sum + 512) >> 10).clamp(0, 255) as u8;
                    }
                }
            }
        }
        self.planes.push((kind, x, y, samples));
        self.planes.len() - 1
    }
}

#[cfg(test)]
mod tests {
    use super::super::motion::pad;
    use super::*;
    use crate::recon::inter_pred::predict_luma;

    #[test]
    fn every_position_of_every_block_size_is_the_sample_the_reconstruction_predicts() {
        // Noise as a function of position, so that a wrong sample anywhere shows. Two macroblocks wide
        // and high: every block of every macroblock is at an edge, and vectors reach outside.
        let reference = Picture {
            width: 32,
            height: 32,
            y: (0..32 * 32)
                .map(|i: u32| (i.wrapping_mul(2_654_435_761).rotate_left(13) >> 7) as u8)
                .collect(),
            cb: vec![128; 256],
            cr: vec![128; 256],
        };
        let padded = pad(&reference);
        let sizes = [(16, 16), (16, 8), (8, 16), (8, 8), (8, 4), (4, 8), (4, 4)];
        for (mx, my) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            for (w, h) in sizes {
                for (px, py) in [(0, 0), (16 - w, 16 - h)] {
                    let (x0, y0) = (mx * 16 + px as i32, my * 16 + py as i32);
                    // One planes cache serves every vector, as it serves a whole refinement.
                    let mut planes = Interpolation::new(&padded, (x0, y0), (w, h));
                    for mv_x in (-64..=64).step_by(3) {
                        for mv_y in (-64..=64).step_by(5) {
                            let mut direct = [0u8; 256];
                            let mut shared = [0u8; 256];
                            predict_luma(&reference, x0, y0, w, h, [mv_x, mv_y], &mut direct);
                            planes.predict([mv_x, mv_y], &mut shared);
                            assert_eq!(
                                direct[..w * h],
                                shared[..w * h],
                                "{w}x{h} at ({x0}, {y0}) moved by ({mv_x}, {mv_y})"
                            );
                        }
                    }
                }
            }
        }
    }
}
