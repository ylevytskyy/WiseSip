//! The one test seam of the encoder milestone: pictures go into `Encoder::encode`; out come four decodes
//! (the encoder's own reconstruction, `Decoder`, the ffmpeg command-line tool, the JM reference decoder),
//! PSNR against the source, and a histogram of what the stream contains.
//!
//! ffmpeg and JM are dev-only oracles run as processes. A missing oracle is an error, never a skip.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A directory for one test's temporary files, removed when dropped unless the test is failing.
pub struct Scratch {
    path: PathBuf,
}

impl Scratch {
    pub fn new(tag: &str) -> Scratch {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "wisesip-h264-enc-{}-{}-{tag}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path)
            .unwrap_or_else(|e| panic!("cannot create {}: {e}", path.display()));
        Scratch { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

use std::collections::BTreeMap;
use std::process::Command;

use wisesip_h264::bits::BitReader;
use wisesip_h264::cavlc::ResidualBlock;
use wisesip_h264::headers::{ParameterSets, Pps, SliceHeader, SliceKind, Sps};
use wisesip_h264::mb::inter::{PMacroblock, PSliceMbKind, parse_p_slice_data};
use wisesip_h264::mb::intra::{Intra4x4Mode, IntraPrediction, TotalCoeffMap, parse_i_macroblock};
use wisesip_h264::nal::remove_emulation_prevention;
use wisesip_h264::{Decoder, EncodedFrame, Encoder, EncoderConfig, Frame};

use super::BitWriter;

/// JM is slow and writes a syntax trace, so it decodes at most this many pictures of a stream.
pub const JM_MAX_PICTURES: usize = 60;

/// What a stream contains, read back with the decoder's own parsers.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Histogram {
    /// NAL units by `nal_unit_type`.
    pub nal_unit_types: BTreeMap<u8, usize>,
    pub idr_pictures: usize,
    /// Macroblocks of I slices by `mb_type` (0 Intra4x4, 1 to 24 Intra16x16, 25 I_PCM).
    pub i_mb_types: BTreeMap<u32, usize>,
    /// Intra16x16 macroblocks by `Intra16x16PredMode` (0 vertical, 1 horizontal, 2 DC, 3 plane).
    pub intra16x16_pred_modes: BTreeMap<u8, usize>,
    /// Intra macroblocks other than I_PCM by `intra_chroma_pred_mode` (0 DC, 1 horizontal, 2 vertical,
    /// 3 plane).
    pub chroma_pred_modes: BTreeMap<u8, usize>,
    /// Intra16x16 macroblocks whose luma AC blocks are coded, and those with the luma DC block alone.
    pub intra16x16_with_luma_ac: usize,
    pub intra16x16_without_luma_ac: usize,
    /// Macroblocks by chroma coded block pattern: 0 nothing, 1 DC only, 2 DC and AC.
    pub chroma_patterns: BTreeMap<u8, usize>,
    /// Levels coded with the escape: `level_prefix` 15 and a 12-bit suffix.
    pub escape_coded_levels: usize,
    /// Blocks of Intra4x4 macroblocks by `Intra4x4PredMode` (0 vertical, 1 horizontal, 2 DC, 3 diagonal
    /// down-left, 4 diagonal down-right, 5 vertical-right, 6 horizontal-down, 7 vertical-left,
    /// 8 horizontal-up): the mode derived from the syntax, not the syntax.
    pub intra4x4_pred_modes: BTreeMap<u8, usize>,
    /// Intra4x4 blocks whose mode is the predicted one (`prev_intra4x4_pred_mode_flag` 1), and the others.
    pub intra4x4_modes_predicted: usize,
    pub intra4x4_modes_not_predicted: usize,
    /// Intra4x4 blocks, by mode, whose mode reads the samples above and to the right (3 diagonal
    /// down-left, 7 vertical-left) while the block has no available top-right neighbour, so the last
    /// sample above stands in for them.
    pub intra4x4_top_right_substituted: BTreeMap<u8, usize>,
    /// Intra4x4 macroblocks by coded block pattern: bit `b` of the low four is luma 8x8 block `b`, the
    /// chroma pattern is in bits 4 and 5. Pattern 0 is a macroblock without residual, which sends no
    /// `mb_qp_delta`.
    pub intra4x4_coded_block_patterns: BTreeMap<u8, usize>,
    /// Pictures that hold both Intra16x16 and Intra4x4 macroblocks.
    pub pictures_with_intra4x4_and_intra16x16: usize,
    /// Pictures whose slice is a P slice. Every counter above reads I slices only; the ones below read
    /// P slices only.
    pub p_pictures: usize,
    /// P_Skip macroblocks.
    pub p_skipped_mbs: usize,
    /// Runs of P_Skip macroblocks (one `mb_skip_run` above 0) that begin in one macroblock row and end
    /// in another.
    pub skip_runs_crossing_a_row: usize,
    /// Coded macroblocks of P slices by `mb_type`: 0 P_L0_16x16, 1 P_L0_L0_16x8, 2 P_L0_L0_8x16, 3 P_8x8,
    /// 4 P_8x8ref0; 5 to 30 an intra macroblock, the I-slice `mb_type` plus 5 (5 Intra4x4, 6 to 29
    /// Intra16x16, 30 I_PCM).
    pub p_mb_types: BTreeMap<u32, usize>,
    /// P_L0_16x16 macroblocks whose vector difference is not (0, 0), and those whose is.
    pub p_16x16_with_vector_difference: usize,
    pub p_16x16_without_vector_difference: usize,
    /// P_L0_16x16 macroblocks whose vector takes the block at least partly outside the picture.
    pub p_16x16_vectors_outside_picture: usize,
    /// Inter macroblocks by coded block pattern (luma 8x8 blocks in the low four bits, the chroma pattern
    /// in bits 4 and 5). Pattern 0 sends no `mb_qp_delta`.
    pub p_inter_coded_block_patterns: BTreeMap<u8, usize>,
    /// P_L0_16x16 macroblocks whose vector points between whole samples: with a component at a quarter
    /// or three quarters of a sample; and, of the others, with a component at half a sample.
    pub p_16x16_vectors_at_quarter_samples: usize,
    pub p_16x16_vectors_at_half_samples: usize,
    /// Partitions and sub-partitions of inter macroblocks whose vector is outside the range of level 3.
    pub p_vectors_outside_level_3: usize,
    /// The 8x8 blocks of P_8x8 macroblocks by `sub_mb_type`: 0 one 8x8, 1 two 8x4, 2 two 4x8, 3 four
    /// 4x4.
    pub p_sub_mb_types: BTreeMap<u8, usize>,
    /// The partitions and sub-partitions of inter macroblocks, one vector difference each, by what
    /// the difference is coded against.
    pub p_vector_predictors: BTreeMap<Predictor, usize>,
}

/// What a vector difference is coded against (clause 8.4.1.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Predictor {
    /// The vector to the left, the only inter neighbour of the three.
    Left,
    /// The vector above, the only inter neighbour.
    Above,
    /// The vector above and to the right (or above and to the left, standing in for it), the only
    /// inter neighbour.
    AboveRight,
    /// The median of the three, an intra or missing neighbour counting as (0, 0).
    Median,
    /// The upper 16x8 partition takes the vector above it and the lower one the vector to its left,
    /// when that neighbour is inter.
    Directional16x8,
    /// The left 8x16 partition takes the vector to its left and the right one the vector above and to
    /// its right, when that neighbour is inter.
    Directional8x16,
}

/// `(x, y, width, height)` of a partition in luma samples, relative to its macroblock.
pub type Rect = (usize, usize, usize, usize);

/// One partition or sub-partition of an inter macroblock, as the stream codes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartitionVector {
    pub rect: Rect,
    /// In quarter samples.
    pub mv: [i32; 2],
    pub predictor: Predictor,
}

/// The partitions of an inter macroblock in the order their vector differences are sent (clauses
/// 7.3.5.1 and 7.3.5.2): the macroblock partitions, or the sub-partitions of each 8x8 block in turn.
pub fn partition_rects(mb_type: u32, sub_mb_type: [u8; 4]) -> Vec<Rect> {
    match mb_type {
        0 => vec![(0, 0, 16, 16)],
        1 => vec![(0, 0, 16, 8), (0, 8, 16, 8)],
        2 => vec![(0, 0, 8, 16), (8, 0, 8, 16)],
        3 | 4 => (0..4)
            .flat_map(|b8| {
                let (x, y) = ((b8 % 2) * 8, (b8 / 2) * 8);
                match sub_mb_type[b8] {
                    0 => vec![(x, y, 8, 8)],
                    1 => vec![(x, y, 8, 4), (x, y + 4, 8, 4)],
                    2 => vec![(x, y, 4, 8), (x + 4, y, 4, 8)],
                    3 => vec![
                        (x, y, 4, 4),
                        (x + 4, y, 4, 4),
                        (x, y + 4, 4, 4),
                        (x + 4, y + 4, 4, 4),
                    ],
                    other => panic!("sub_mb_type {other}"),
                }
            })
            .collect(),
        other => panic!("inter mb_type {other}"),
    }
}

/// The motion vectors of one P picture of one slice and one reference picture, derived from the syntax
/// by clauses 8.4.1.1 and 8.4.1.3, apart from the decoder's own derivation: one vector for every 4x4
/// block.
pub struct MotionMap {
    width_mbs: usize,
    height_mbs: usize,
    /// By macroblock address, once the macroblock is parsed: the vector in quarter samples of each of
    /// its 4x4 blocks in raster order (`y * 4 + x`), or `None` in every block of an intra macroblock.
    mbs: Vec<Option<Blocks>>,
}

/// The vectors of the 4x4 blocks of one macroblock in raster order; `None` for a block without one.
type Blocks = [Option<[i32; 2]>; 16];

impl MotionMap {
    pub fn new(width_mbs: usize, height_mbs: usize) -> Self {
        MotionMap {
            width_mbs,
            height_mbs,
            mbs: vec![None; width_mbs * height_mbs],
        }
    }

    /// The 4x4 block at `(x4, y4)`, in blocks relative to the macroblock at `addr`, as a neighbour sees
    /// it. The outer `None` is a block that is not available: outside the picture, in a macroblock that
    /// is not parsed yet, or in this macroblock (`current`) without a vector so far. The inner `None`
    /// is a block of an intra macroblock.
    fn block(&self, addr: usize, current: &Blocks, x4: i32, y4: i32) -> Option<Option<[i32; 2]>> {
        let mx = (addr % self.width_mbs) as i32 + x4.div_euclid(4);
        let my = (addr / self.width_mbs) as i32 + y4.div_euclid(4);
        let at = (y4.rem_euclid(4) * 4 + x4.rem_euclid(4)) as usize;
        if mx < 0 || my < 0 || mx >= self.width_mbs as i32 || my >= self.height_mbs as i32 {
            return None;
        }
        let neighbour = my as usize * self.width_mbs + mx as usize;
        if neighbour == addr {
            return current[at].map(Some);
        }
        self.mbs[neighbour].map(|blocks| blocks[at])
    }

    /// The predicted vector of the partition `rect` of the macroblock at `addr`, whose earlier
    /// partitions are in `current`, and what kind of prediction it is (clause 8.4.1.3). A is the block
    /// to the left of the partition's first row, B the one above its first column, C the one above
    /// and to the right of its last column or, where that is not available, D above and to the left.
    fn predict(&self, addr: usize, current: &Blocks, rect: Rect) -> ([i32; 2], Predictor) {
        let (x, y, width, height) = rect;
        let (x4, y4) = ((x / 4) as i32, (y / 4) as i32);
        let a = self.block(addr, current, x4 - 1, y4);
        let b = self.block(addr, current, x4, y4 - 1);
        let c = self
            .block(addr, current, x4 + (width / 4) as i32, y4 - 1)
            .or_else(|| self.block(addr, current, x4 - 1, y4 - 1));
        // The two halves of a macroblock cut in two look first at the neighbour on their far side.
        let directional = match (width, height, x, y) {
            (16, 8, _, 0) => b.flatten().map(|mv| (mv, Predictor::Directional16x8)),
            (16, 8, _, _) => a.flatten().map(|mv| (mv, Predictor::Directional16x8)),
            (8, 16, 0, _) => a.flatten().map(|mv| (mv, Predictor::Directional8x16)),
            (8, 16, _, _) => c.flatten().map(|mv| (mv, Predictor::Directional8x16)),
            _ => None,
        };
        if let Some(found) = directional {
            return found;
        }
        // With nothing available above, an available left neighbour stands in for B and C: the median
        // of three times its vector, counted here as the vector to the left.
        if let (Some(Some(left)), None, None) = (a, b, c) {
            return (left, Predictor::Left);
        }
        let inter: Vec<([i32; 2], Predictor)> = [
            (a, Predictor::Left),
            (b, Predictor::Above),
            (c, Predictor::AboveRight),
        ]
        .into_iter()
        .filter_map(|(n, kind)| n.flatten().map(|mv| (mv, kind)))
        .collect();
        if let [only] = inter[..] {
            return only;
        }
        let vectors = [a, b, c].map(|n| n.flatten().unwrap_or([0, 0]));
        let median = std::array::from_fn(|i| {
            let mut component = vectors.map(|v| v[i]);
            component.sort_unstable();
            component[1]
        });
        (median, Predictor::Median)
    }

    /// The predicted vector of a 16x16 partition at `addr`.
    pub fn predicted(&self, addr: usize) -> [i32; 2] {
        self.predict(addr, &[None; 16], (0, 0, 16, 16)).0
    }

    /// Records the macroblock at `addr` as P_Skip and returns its vector (clause 8.4.1.1): (0, 0) when
    /// the picture has no macroblock to the left or above, or when the block there does not move;
    /// else the predicted vector.
    pub fn skip(&mut self, addr: usize) -> [i32; 2] {
        let a = self.block(addr, &[None; 16], -1, 0);
        let b = self.block(addr, &[None; 16], 0, -1);
        let still = |n: Option<Option<[i32; 2]>>| matches!(n, None | Some(Some([0, 0])));
        let mv = if still(a) || still(b) {
            [0, 0]
        } else {
            self.predicted(addr)
        };
        self.mbs[addr] = Some([Some(mv); 16]);
        mv
    }

    /// Records the macroblock at `addr` as an inter macroblock of `mb_type` (0 to 4) with the
    /// `sub_mb_type` of its 8x8 blocks and its vector differences `mvds` in the order they are sent, and
    /// returns its partitions in that order.
    pub fn inter(
        &mut self,
        addr: usize,
        mb_type: u32,
        sub_mb_type: [u8; 4],
        mvds: &[[i32; 2]],
    ) -> Vec<PartitionVector> {
        let rects = partition_rects(mb_type, sub_mb_type);
        assert_eq!(rects.len(), mvds.len(), "one vector difference a partition");
        let mut current: Blocks = [None; 16];
        let mut partitions = Vec::new();
        for (&rect, mvd) in rects.iter().zip(mvds) {
            let (predicted, predictor) = self.predict(addr, &current, rect);
            let mv = [predicted[0] + mvd[0], predicted[1] + mvd[1]];
            let (x, y, width, height) = rect;
            for by in y / 4..(y + height) / 4 {
                for bx in x / 4..(x + width) / 4 {
                    current[by * 4 + bx] = Some(mv);
                }
            }
            partitions.push(PartitionVector {
                rect,
                mv,
                predictor,
            });
        }
        self.mbs[addr] = Some(current);
        partitions
    }

    /// Records the macroblock at `addr` as P_L0_16x16 with the vector difference `mvd` and returns its
    /// vector.
    pub fn inter_16x16(&mut self, addr: usize, mvd: [i32; 2]) -> [i32; 2] {
        self.inter(addr, 0, [0; 4], &[mvd])[0].mv
    }

    /// Records the macroblock at `addr` as an intra macroblock.
    pub fn intra(&mut self, addr: usize) {
        self.mbs[addr] = Some([None; 16]);
    }
}

/// Whether the `size` x `size` block at `(x0, y0)` of a `width` x `height` picture, moved by the vector
/// `mv` in quarter samples, covers a sample position outside the picture.
pub fn leaves_picture(width: i32, height: i32, x0: i32, y0: i32, size: i32, mv: [i32; 2]) -> bool {
    // A vector between two whole positions reads both.
    let (left, top) = (x0 + mv[0].div_euclid(4), y0 + mv[1].div_euclid(4));
    let right = x0 + size - 1 + (mv[0] + 3).div_euclid(4);
    let bottom = y0 + size - 1 + (mv[1] + 3).div_euclid(4);
    left < 0 || top < 0 || right >= width || bottom >= height
}

/// Whether the vector `mv` in quarter samples is outside what level 3 allows: -2048 to 2047.75 samples
/// horizontally (clause 7.4.5.1) and -256 to 255.75 vertically (Table A-1).
pub fn outside_level_3(mv: [i32; 2]) -> bool {
    !(-8192..=8191).contains(&mv[0]) || !(-1024..=1023).contains(&mv[1])
}

/// `(x, y)` in units of 4x4 blocks of every luma block, by `blkIdx` (clause 6.4.3, Figure 6-10).
const LUMA_BLOCK_POSITIONS: [(usize, usize); 16] = [
    (0, 0),
    (1, 0),
    (0, 1),
    (1, 1),
    (2, 0),
    (3, 0),
    (2, 1),
    (3, 1),
    (0, 2),
    (1, 2),
    (0, 3),
    (1, 3),
    (2, 2),
    (3, 2),
    (2, 3),
    (3, 3),
];

/// The `Intra4x4PredMode` of the blocks of one picture of one slice, derived from the mode syntax by
/// clause 8.3.1.1, apart from the decoder's own derivation.
pub struct Intra4x4ModeMap {
    width_mbs: usize,
    /// By macroblock address: the modes of its blocks in raster order (`y * 4 + x`) once it is parsed. A
    /// macroblock that is not Intra4x4 reads as DC (2) in every block.
    mbs: Vec<Option<[u8; 16]>>,
}

impl Intra4x4ModeMap {
    pub fn new(width_mbs: usize, height_mbs: usize) -> Self {
        Intra4x4ModeMap {
            width_mbs,
            mbs: vec![None; width_mbs * height_mbs],
        }
    }

    /// Records the macroblock at `addr` as one that is not Intra4x4.
    pub fn record_other(&mut self, addr: usize) {
        self.mbs[addr] = Some([2; 16]);
    }

    /// Records the Intra4x4 macroblock at `addr` with the mode syntax `syntax` of its blocks by `blkIdx`,
    /// and returns the modes of those blocks, also by `blkIdx`.
    pub fn derive(&mut self, addr: usize, syntax: &[Intra4x4Mode; 16]) -> [u8; 16] {
        let left = (!addr.is_multiple_of(self.width_mbs))
            .then(|| self.mbs[addr - 1])
            .flatten();
        let above = addr
            .checked_sub(self.width_mbs)
            .and_then(|above| self.mbs[above]);
        let mut raster = [2u8; 16];
        let mut by_blk_idx = [2u8; 16];
        for (blk_idx, &(x, y)) in LUMA_BLOCK_POSITIONS.iter().enumerate() {
            let a = if x > 0 {
                Some(raster[y * 4 + x - 1])
            } else {
                left.map(|m| m[y * 4 + 3])
            };
            let b = if y > 0 {
                Some(raster[(y - 1) * 4 + x])
            } else {
                above.map(|m| m[12 + x])
            };
            // A missing neighbour makes the prediction DC whatever the other one is.
            let predicted = match (a, b) {
                (Some(a), Some(b)) => a.min(b),
                _ => 2,
            };
            let mode = match syntax[blk_idx] {
                Intra4x4Mode::Predicted => predicted,
                Intra4x4Mode::Remainder(r) => r + u8::from(r >= predicted),
            };
            raster[y * 4 + x] = mode;
            by_blk_idx[blk_idx] = mode;
        }
        self.mbs[addr] = Some(raster);
        by_blk_idx
    }
}

/// Whether the samples above and to the right of luma block `blk_idx` of the macroblock at `addr` are
/// available for Intra4x4 prediction in a picture of one slice, `width_mbs` macroblocks wide (clause
/// 6.4.11.4 with the decoding order of the blocks): inside the macroblock they are when the block holding
/// them comes earlier in the order; blocks 3, 7, 11, 13 and 15 never have them.
pub fn top_right_available(width_mbs: usize, addr: usize, blk_idx: usize) -> bool {
    let has_above = addr >= width_mbs;
    match blk_idx {
        0 | 1 | 4 => has_above,
        5 => has_above && !(addr + 1).is_multiple_of(width_mbs),
        3 | 7 | 11 | 13 | 15 => false,
        _ => true,
    }
}

/// How many levels of `block` are coded with the escape (`level_prefix` 15), by clause 9.2.2.1: the levels
/// run from the highest frequency down, the trailing ones carry a sign only, and `suffixLength` grows
/// with the magnitudes already coded.
pub fn escape_coded_levels(block: &ResidualBlock) -> usize {
    let levels: Vec<i32> = block
        .coeffs
        .iter()
        .rev()
        .copied()
        .filter(|&c| c != 0)
        .collect();
    let trailing_ones = usize::from(block.trailing_ones);
    let mut suffix_length = u32::from(levels.len() > 10 && trailing_ones < 3);
    let mut escapes = 0;
    for (i, &level) in levels.iter().enumerate().skip(trailing_ones) {
        let mut level_code = 2 * level.unsigned_abs() - if level > 0 { 2 } else { 1 };
        if i == trailing_ones && trailing_ones < 3 {
            level_code -= 2;
        }
        let first_escape = if suffix_length == 0 {
            30
        } else {
            15 << suffix_length
        };
        if level_code >= first_escape {
            escapes += 1;
        }
        if suffix_length == 0 {
            suffix_length = 1;
        }
        if level.unsigned_abs() > (3 << (suffix_length - 1)) && suffix_length < 6 {
            suffix_length += 1;
        }
    }
    escapes
}

/// Everything one encoder run produced.
pub struct Run {
    pub encoded: Vec<EncodedFrame>,
    /// The four decodes. `jm` holds the first [`JM_MAX_PICTURES`] pictures only.
    pub reconstruction: Vec<Frame>,
    pub decoder: Vec<Frame>,
    pub ffmpeg: Vec<Frame>,
    pub jm: Vec<Frame>,
    pub histogram: Histogram,
}

/// Encodes `source` with `config` and decodes the stream four ways. Panics unless every decode ran clean,
/// has one frame per picture (JM: per picture it was given) and all four are byte-identical.
pub fn encode_and_decode(config: EncoderConfig, source: &[Frame]) -> Run {
    encode_and_decode_with(Encoder::new(config).expect("the config is valid"), source)
}

/// [`encode_and_decode`] with an encoder the caller made, for the test-only constructors.
pub fn encode_and_decode_with(mut encoder: Encoder, source: &[Frame]) -> Run {
    let (width, height) = (source[0].width, source[0].height);
    let mut encoded = Vec::new();
    let mut reconstruction = Vec::new();
    for (i, frame) in source.iter().enumerate() {
        encoded.push(
            encoder
                .encode(frame)
                .unwrap_or_else(|e| panic!("picture {i} does not encode: {e}")),
        );
        reconstruction.push(
            encoder
                .reconstruction()
                .expect("a reconstruction after encode")
                .clone(),
        );
    }
    let decoder = decode_with_decoder(&encoded).unwrap_or_else(|e| panic!("{e}"));
    let ffmpeg = decode_with_ffmpeg(&ffmpeg_path(), &annex_b(&encoded), width, height)
        .unwrap_or_else(|e| panic!("{e}"));
    let jm_pictures = encoded.len().min(JM_MAX_PICTURES);
    let jm = decode_with_jm(&jm_path(), &annex_b(&encoded[..jm_pictures]), width, height)
        .unwrap_or_else(|e| panic!("{e}"));
    compare_four(&reconstruction, &decoder, &ffmpeg, &jm).unwrap_or_else(|e| panic!("{e}"));
    let histogram = histogram(&encoded);
    Run {
        encoded,
        reconstruction,
        decoder,
        ffmpeg,
        jm,
        histogram,
    }
}

/// The NAL units of `encoded` as an Annex B byte stream.
pub fn annex_b(encoded: &[EncodedFrame]) -> Vec<u8> {
    let mut stream = Vec::new();
    for nal in encoded.iter().flat_map(|e| &e.nals) {
        stream.extend_from_slice(&[0, 0, 0, 1]);
        stream.extend_from_slice(nal);
    }
    stream
}

/// Decodes with WiseSip's `Decoder`, NAL unit by NAL unit, and flushes.
pub fn decode_with_decoder(encoded: &[EncodedFrame]) -> Result<Vec<Frame>, String> {
    let mut decoder = Decoder::new();
    let mut frames = Vec::new();
    for (picture, e) in encoded.iter().enumerate() {
        for (i, nal) in e.nals.iter().enumerate() {
            decoder.decode_nal(nal).map_err(|err| {
                format!("Decoder failed on picture {picture}, NAL unit {i}: {err}")
            })?;
            frames.extend(std::iter::from_fn(|| decoder.next_frame()));
        }
    }
    decoder.flush();
    frames.extend(std::iter::from_fn(|| decoder.next_frame()));
    Ok(frames)
}

/// Where the ffmpeg command-line tool is.
pub fn ffmpeg_path() -> PathBuf {
    let homebrew = Path::new("/opt/homebrew/bin/ffmpeg");
    if homebrew.exists() {
        homebrew.to_path_buf()
    } else {
        PathBuf::from("ffmpeg")
    }
}

/// Where `scripts/h264/build-jm.sh` puts the JM reference decoder.
pub fn jm_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.cache/jm/work/bin/umake/ldecod")
}

/// Decodes an Annex B `stream` of `width` x `height` pictures with the ffmpeg at `ffmpeg`. ffmpeg exits 0
/// on a damaged stream and only prints to stderr, so anything on stderr is an error.
pub fn decode_with_ffmpeg(
    ffmpeg: &Path,
    stream: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<Frame>, String> {
    let scratch = Scratch::new("ffmpeg");
    let input = scratch.path().join("stream.264");
    let out = scratch.path().join("out.yuv");
    std::fs::write(&input, stream).map_err(|e| format!("cannot write the stream: {e}"))?;
    let output = Command::new(ffmpeg)
        .args(["-loglevel", "error", "-f", "h264", "-i"])
        .arg(&input)
        .args([
            "-fps_mode",
            "passthrough",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&out)
        .output()
        .map_err(|e| format!("cannot run ffmpeg at {}: {e}", ffmpeg.display()))?;
    if !output.stderr.is_empty() {
        return Err(format!(
            "ffmpeg complained: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let bytes = std::fs::read(&out).map_err(|e| format!("ffmpeg wrote no output: {e}"))?;
    split_i420(&bytes, width, height).map_err(|e| format!("ffmpeg output: {e}"))
}

/// Decodes an Annex B `stream` of `width` x `height` pictures with the JM `ldecod` at `ldecod`.
pub fn decode_with_jm(
    ldecod: &Path,
    stream: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<Frame>, String> {
    let scratch = Scratch::new("jm");
    let input = scratch.path().join("stream.264");
    let out = scratch.path().join("out.yuv");
    std::fs::write(&input, stream).map_err(|e| format!("cannot write the stream: {e}"))?;
    // ldecod writes its trace and logs into the working directory.
    let output = Command::new(ldecod)
        .current_dir(scratch.path())
        .arg("-i")
        .arg(&input)
        .arg("-o")
        .arg(&out)
        .output()
        .map_err(|e| {
            format!(
                "cannot run JM at {} (build it with scripts/h264/build-jm.sh): {e}",
                ldecod.display()
            )
        })?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let tail: Vec<&str> = stdout.lines().rev().take(5).collect();
        return Err(format!(
            "JM failed ({}): {} {}",
            output.status,
            tail.into_iter().rev().collect::<Vec<_>>().join(" | "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let bytes = std::fs::read(&out).map_err(|e| format!("JM wrote no output: {e}"))?;
    split_i420(&bytes, width, height).map_err(|e| format!("JM output: {e}"))
}

/// Cuts raw I420 `bytes` into frames; a partial frame is an error.
pub fn split_i420(bytes: &[u8], width: u32, height: u32) -> Result<Vec<Frame>, String> {
    let luma = (width * height) as usize;
    let chroma = luma / 4;
    let frame_len = luma + 2 * chroma;
    if !bytes.len().is_multiple_of(frame_len) {
        return Err(format!(
            "{} bytes are not whole {width}x{height} frames of {frame_len} bytes",
            bytes.len()
        ));
    }
    Ok(bytes
        .chunks_exact(frame_len)
        .map(|f| Frame {
            width,
            height,
            poc: 0,
            y: f[..luma].to_vec(),
            u: f[luma..luma + chroma].to_vec(),
            v: f[luma + chroma..].to_vec(),
        })
        .collect())
}

/// Where `a` and `b` first differ in frame count, size or samples; `None` when they are equal. The picture
/// order count is not compared: the external decoders do not report it.
pub fn first_difference(a: &[Frame], b: &[Frame]) -> Option<String> {
    if a.len() != b.len() {
        return Some(format!("{} frames against {} frames", a.len(), b.len()));
    }
    for (i, (fa, fb)) in a.iter().zip(b).enumerate() {
        if (fa.width, fa.height) != (fb.width, fb.height) {
            return Some(format!(
                "frame {i}: {}x{} against {}x{}",
                fa.width, fa.height, fb.width, fb.height
            ));
        }
        for (plane, pa, pb) in [
            ("luma", &fa.y, &fb.y),
            ("Cb", &fa.u, &fb.u),
            ("Cr", &fa.v, &fb.v),
        ] {
            if pa.len() != pb.len() {
                return Some(format!(
                    "frame {i}, {plane}: {} samples against {}",
                    pa.len(),
                    pb.len()
                ));
            }
            if let Some(at) = pa.iter().zip(pb.iter()).position(|(x, y)| x != y) {
                return Some(format!(
                    "frame {i}, {plane}, sample {at}: {} against {}",
                    pa[at], pb[at]
                ));
            }
        }
    }
    None
}

/// Checks that every named decode has `expected_frames` frames and that all are byte-identical.
pub fn compare(expected_frames: usize, decodes: &[(&str, Vec<Frame>)]) -> Result<(), String> {
    for (name, frames) in decodes {
        if frames.len() != expected_frames {
            return Err(format!(
                "{name} has {} frames, expected {expected_frames}",
                frames.len()
            ));
        }
    }
    let (first_name, first) = &decodes[0];
    for (name, frames) in &decodes[1..] {
        if let Some(difference) = first_difference(first, frames) {
            return Err(format!("{first_name} and {name} differ: {difference}"));
        }
    }
    Ok(())
}

/// Checks the four decodes of one stream: the reconstruction, `Decoder` and ffmpeg have the same frames, and
/// JM has the first [`JM_MAX_PICTURES`] of them (all of a shorter stream).
pub fn compare_four(
    reconstruction: &[Frame],
    decoder: &[Frame],
    ffmpeg: &[Frame],
    jm: &[Frame],
) -> Result<(), String> {
    let pictures = reconstruction.len();
    compare(
        pictures,
        &[
            ("the encoder's reconstruction", reconstruction.to_vec()),
            ("Decoder", decoder.to_vec()),
            ("ffmpeg", ffmpeg.to_vec()),
        ],
    )?;
    let jm_pictures = pictures.min(JM_MAX_PICTURES);
    compare(
        jm_pictures,
        &[
            (
                "the encoder's reconstruction",
                reconstruction[..jm_pictures].to_vec(),
            ),
            ("JM", jm.to_vec()),
        ],
    )
}

/// PSNR in dB of luma, Cb and Cr over all frames of `decoded` against `source`; infinite for a plane
/// without any error.
pub fn psnr(source: &[Frame], decoded: &[Frame]) -> [f64; 3] {
    assert_eq!(
        source.len(),
        decoded.len(),
        "PSNR needs the same number of frames"
    );
    let mut squared = [0u64; 3];
    let mut samples = [0u64; 3];
    for (s, d) in source.iter().zip(decoded) {
        for (plane, (a, b)) in [(&s.y, &d.y), (&s.u, &d.u), (&s.v, &d.v)]
            .into_iter()
            .enumerate()
        {
            assert_eq!(a.len(), b.len(), "PSNR needs planes of the same size");
            squared[plane] += a
                .iter()
                .zip(b.iter())
                .map(|(&x, &y)| u64::from(x.abs_diff(y)).pow(2))
                .sum::<u64>();
            samples[plane] += a.len() as u64;
        }
    }
    std::array::from_fn(|plane| {
        if squared[plane] == 0 {
            f64::INFINITY
        } else {
            let mse = squared[plane] as f64 / samples[plane] as f64;
            10.0 * (255.0 * 255.0 / mse).log10()
        }
    })
}

/// Counts what the P slice `rbsp`, the only slice of its picture, contains.
fn count_p_slice(
    histogram: &mut Histogram,
    largest_macroblock_bits: &mut usize,
    rbsp: &[u8],
    header: &SliceHeader,
    width_mbs: usize,
    height_mbs: usize,
) {
    histogram.p_pictures += 1;
    let mut map = TotalCoeffMap::new(width_mbs, height_mbs);
    let mut motion = MotionMap::new(width_mbs, height_mbs);
    let mut r = BitReader::from_bit_offset(rbsp, header.slice_data_bit_offset);
    let mbs = parse_p_slice_data(&mut r, &mut map, 0, 0, header.num_ref_idx_l0_active)
        .unwrap_or_else(|e| panic!("the P slice does not parse: {e}"));
    assert_eq!(
        mbs.len(),
        width_mbs * height_mbs,
        "the slice covers the picture"
    );
    for mb in &mbs {
        let addr = mb.mb_addr;
        *largest_macroblock_bits = (*largest_macroblock_bits).max(mb.bits);
        match &mb.kind {
            PSliceMbKind::Skipped => {
                histogram.p_skipped_mbs += 1;
                motion.skip(addr);
                if let Some(run) = mb.skip_run {
                    let last = addr + run as usize - 1;
                    if addr / width_mbs != last / width_mbs {
                        histogram.skip_runs_crossing_a_row += 1;
                    }
                }
            }
            PSliceMbKind::Coded(coded) => match &**coded {
                PMacroblock::Intra(intra) => {
                    *histogram.p_mb_types.entry(intra.mb_type + 5).or_default() += 1;
                    motion.intra(addr);
                }
                PMacroblock::Inter(inter) => {
                    *histogram.p_mb_types.entry(inter.mb_type).or_default() += 1;
                    *histogram
                        .p_inter_coded_block_patterns
                        .entry(inter.coded_block_pattern)
                        .or_default() += 1;
                    if inter.mb_type >= 3 {
                        for &sub in &inter.sub_mb_type {
                            *histogram.p_sub_mb_types.entry(sub).or_default() += 1;
                        }
                    }
                    let partitions =
                        motion.inter(addr, inter.mb_type, inter.sub_mb_type, inter.mvds());
                    for partition in &partitions {
                        *histogram
                            .p_vector_predictors
                            .entry(partition.predictor)
                            .or_default() += 1;
                        if outside_level_3(partition.mv) {
                            histogram.p_vectors_outside_level_3 += 1;
                        }
                    }
                    if inter.mb_type != 0 {
                        continue;
                    }
                    let (mvd, mv) = (inter.mvd[0], partitions[0].mv);
                    if mvd == [0, 0] {
                        histogram.p_16x16_without_vector_difference += 1;
                    } else {
                        histogram.p_16x16_with_vector_difference += 1;
                    }
                    if mv.iter().any(|component| component & 1 != 0) {
                        histogram.p_16x16_vectors_at_quarter_samples += 1;
                    } else if mv.iter().any(|component| component & 3 != 0) {
                        histogram.p_16x16_vectors_at_half_samples += 1;
                    }
                    let (x0, y0) = ((addr % width_mbs) * 16, (addr / width_mbs) * 16);
                    if leaves_picture(
                        width_mbs as i32 * 16,
                        height_mbs as i32 * 16,
                        x0 as i32,
                        y0 as i32,
                        16,
                        mv,
                    ) {
                        histogram.p_16x16_vectors_outside_picture += 1;
                    }
                }
            },
        }
    }
}

/// Reads `encoded` back with the decoder's parsers and counts what it contains. Panics on anything that
/// does not parse.
pub fn histogram(encoded: &[EncodedFrame]) -> Histogram {
    read_stream(encoded).0
}

/// The most bits any macroblock of `encoded` takes, read from the parsers' positions: all the syntax
/// elements of one macroblock. In a P slice a `mb_skip_run` of 0 counts with the macroblock after it and
/// a longer run with its first skipped macroblock, so the encoder's own count, which always includes
/// the run, is never the smaller one.
pub fn largest_macroblock_bits(encoded: &[EncodedFrame]) -> usize {
    read_stream(encoded).1
}

/// [`histogram`] and [`largest_macroblock_bits`] in one pass.
fn read_stream(encoded: &[EncodedFrame]) -> (Histogram, usize) {
    let mut histogram = Histogram::default();
    let mut largest = 0;
    let mut sets = ParameterSets::new();
    for nal in encoded.iter().flat_map(|e| &e.nals) {
        let nal_unit_type = nal[0] & 0x1f;
        *histogram.nal_unit_types.entry(nal_unit_type).or_default() += 1;
        let rbsp = remove_emulation_prevention(&nal[1..]);
        match nal_unit_type {
            7 => sets.insert_sps(Sps::parse(&rbsp).expect("the SPS parses")),
            8 => sets.insert_pps(Pps::parse(&rbsp).expect("the PPS parses")),
            1 | 5 => {
                let header = SliceHeader::parse(nal_unit_type, (nal[0] >> 5) & 3, &rbsp, &sets)
                    .expect("the slice header parses");
                let (_, sps) = sets
                    .active_for(header.pic_parameter_set_id)
                    .expect("the slice's parameter sets");
                let (width_mbs, height_mbs) = (
                    sps.pic_width_in_mbs as usize,
                    sps.pic_height_in_mbs as usize,
                );
                assert_eq!(header.first_mb_in_slice, 0, "one slice per picture");
                if header.is_idr() {
                    histogram.idr_pictures += 1;
                }
                if header.kind() == SliceKind::P {
                    count_p_slice(
                        &mut histogram,
                        &mut largest,
                        &rbsp,
                        &header,
                        width_mbs,
                        height_mbs,
                    );
                    continue;
                }
                let mut map = TotalCoeffMap::new(width_mbs, height_mbs);
                let mut modes = Intra4x4ModeMap::new(width_mbs, height_mbs);
                let (mut intra4x4_mbs, mut intra16x16_mbs) = (0usize, 0usize);
                let mut r = BitReader::from_bit_offset(&rbsp, header.slice_data_bit_offset);
                for addr in 0..width_mbs * height_mbs {
                    let start = r.position();
                    let mb = parse_i_macroblock(&mut r, &mut map, addr, 0)
                        .unwrap_or_else(|e| panic!("macroblock {addr} does not parse: {e}"));
                    largest = largest.max(r.position() - start);
                    *histogram.i_mb_types.entry(mb.mb_type).or_default() += 1;
                    if let IntraPrediction::Intra4x4 { modes: syntax } = &mb.prediction {
                        intra4x4_mbs += 1;
                        let derived = modes.derive(addr, syntax);
                        for (blk_idx, (&mode, &sent)) in derived.iter().zip(syntax).enumerate() {
                            *histogram.intra4x4_pred_modes.entry(mode).or_default() += 1;
                            if sent == Intra4x4Mode::Predicted {
                                histogram.intra4x4_modes_predicted += 1;
                            } else {
                                histogram.intra4x4_modes_not_predicted += 1;
                            }
                            if matches!(mode, 3 | 7)
                                && !top_right_available(width_mbs, addr, blk_idx)
                            {
                                *histogram
                                    .intra4x4_top_right_substituted
                                    .entry(mode)
                                    .or_default() += 1;
                            }
                        }
                        *histogram
                            .intra4x4_coded_block_patterns
                            .entry(mb.coded_block_pattern)
                            .or_default() += 1;
                    } else {
                        modes.record_other(addr);
                    }
                    if let IntraPrediction::Pcm(_) = mb.prediction {
                        continue;
                    }
                    if let IntraPrediction::Intra16x16 { pred_mode } = mb.prediction {
                        intra16x16_mbs += 1;
                        *histogram
                            .intra16x16_pred_modes
                            .entry(pred_mode)
                            .or_default() += 1;
                        if mb.coded_block_pattern & 15 != 0 {
                            histogram.intra16x16_with_luma_ac += 1;
                        } else {
                            histogram.intra16x16_without_luma_ac += 1;
                        }
                    }
                    *histogram
                        .chroma_pred_modes
                        .entry(mb.intra_chroma_pred_mode)
                        .or_default() += 1;
                    *histogram
                        .chroma_patterns
                        .entry(mb.coded_block_pattern >> 4)
                        .or_default() += 1;
                    histogram.escape_coded_levels += std::iter::once(&mb.luma_dc)
                        .chain(&mb.luma)
                        .chain(&mb.chroma_dc)
                        .chain(mb.chroma_ac.iter().flatten())
                        .map(escape_coded_levels)
                        .sum::<usize>();
                }
                if intra4x4_mbs > 0 && intra16x16_mbs > 0 {
                    histogram.pictures_with_intra4x4_and_intra16x16 += 1;
                }
                assert!(
                    !r.more_rbsp_data(),
                    "the slice ends after its last macroblock"
                );
            }
            other => panic!("unexpected NAL unit type {other}"),
        }
    }
    (histogram, largest)
}

/// A P slice NAL unit for a picture of the encoder's stream shape, its header written by hand (clause
/// 7.3.3) with `frame_num` 1 and `slice_data` writing the macroblocks.
pub fn hand_p_slice(slice_data: impl Fn(&mut BitWriter)) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.ue(0); // first_mb_in_slice
    w.ue(5); // slice_type: P
    w.ue(0); // pic_parameter_set_id
    w.bits(1, 8); // frame_num
    w.flag(false); // num_ref_idx_active_override_flag
    w.flag(false); // ref_pic_list_modification_flag_l0
    w.flag(false); // adaptive_ref_pic_marking_mode_flag
    w.se(2); // slice_qp_delta
    w.ue(0); // disable_deblocking_filter_idc
    w.se(0); // slice_alpha_c0_offset_div2
    w.se(0); // slice_beta_offset_div2
    slice_data(&mut w);
    let rbsp = w.finish();
    assert!(
        rbsp.windows(2).all(|pair| pair != [0, 0]),
        "the hand-written slice needs no emulation prevention"
    );
    let mut nal = vec![0x41]; // nal_ref_idc 2, nal_unit_type 1
    nal.extend(rbsp);
    nal
}

/// The histogram of one hand-written P slice of a 48x32 picture (3 x 2 macroblocks).
pub fn hand_p_histogram(slice_data: impl Fn(&mut BitWriter)) -> Histogram {
    let encoder = Encoder::new(EncoderConfig {
        width: 48,
        height: 32,
        fps: 15,
        bitrate_bps: 0,
        fixed_qp: Some(28),
        keyframe_interval: 0,
        max_keyframe_bytes: 0,
    })
    .expect("the config is valid");
    let (sps, pps) = encoder.parameter_sets();
    histogram(&[EncodedFrame {
        nals: vec![sps, pps, hand_p_slice(slice_data)],
        keyframe: false,
        qp: 28,
    }])
}

/// A P_L0_16x16 macroblock without residual: `mb_type` 0, the vector difference, coded block pattern 0.
pub fn hand_p_16x16(w: &mut BitWriter, mvd: [i32; 2]) {
    w.ue(0); // mb_type: P_L0_16x16
    w.se(mvd[0]);
    w.se(mvd[1]);
    w.ue(0); // coded_block_pattern 0, which is codeNum 0 for an inter macroblock
}

/// An inter macroblock without residual: `mb_type` (1 P_L0_L0_16x8, 2 P_L0_L0_8x16, 3 P_8x8), for P_8x8
/// the `sub_mb_type` of its four 8x8 blocks, the vector differences in order, coded block pattern 0.
pub fn hand_p_partitions(
    w: &mut BitWriter,
    mb_type: u32,
    sub_mb_type: [u32; 4],
    mvds: &[[i32; 2]],
) {
    w.ue(mb_type);
    if mb_type == 3 {
        for sub in sub_mb_type {
            w.ue(sub);
        }
    }
    for mvd in mvds {
        w.se(mvd[0]);
        w.se(mvd[1]);
    }
    w.ue(0); // coded_block_pattern 0
}
