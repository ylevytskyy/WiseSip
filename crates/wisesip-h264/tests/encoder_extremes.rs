//! M4, robustness: pictures the mode choice was not tuned for (all black, all white, a checkerboard at
//! one-sample pitch, noise) at the lowest and the highest fixed QP, in IDR and in P pictures; the I_PCM
//! escape that keeps every macroblock within 3200 bits; and a frame of the wrong size. All through the
//! one test seam: the four decodes of `oracle`, with the sizes read back from the stream by the
//! decoder's own parsers, not taken from the encoder.

mod common;

use wisesip_h264::{EncodeError, EncodedFrame, Encoder, EncoderConfig, Frame};

use common::oracle::{self, Run};

/// The most bits one macroblock may take (the milestone's own limit, which no oracle enforces).
const MAX_MACROBLOCK_BITS: usize = 3200;
/// `mb_type` of an I_PCM macroblock in an I slice, and in a P slice (Table 7-13 adds 5).
const I_PCM_IN_I_SLICE: u32 = 25;
const I_PCM_IN_P_SLICE: u32 = 30;

fn config_for(width: u32, height: u32, qp: u8) -> EncoderConfig {
    EncoderConfig {
        width,
        height,
        fps: 15,
        bitrate_bps: 0,
        fixed_qp: Some(qp),
        keyframe_interval: 0,
        max_keyframe_bytes: 0,
    }
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    Black,
    White,
    Checkerboard,
    Noise,
}

const KINDS: [Kind; 4] = [Kind::Black, Kind::White, Kind::Checkerboard, Kind::Noise];

/// A xorshift generator: the same bytes on every machine.
struct Seeded(u32);

impl Seeded {
    fn byte(&mut self) -> u8 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 11) as u8
    }
}

/// One extreme picture. `variant` makes the next picture of a stream differ from this one in every
/// sample: the other level, the other checkerboard phase, other noise.
fn extreme(kind: Kind, width: u32, height: u32, variant: u32) -> Frame {
    let plane = |w: u32, h: u32, rng: &mut Seeded| -> Vec<u8> {
        (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| match kind {
                Kind::Black => 255 * (variant % 2) as u8,
                Kind::White => 255 * ((variant + 1) % 2) as u8,
                Kind::Checkerboard => 255 * ((x + y + variant) % 2) as u8,
                Kind::Noise => rng.byte(),
            })
            .collect()
    };
    let mut rng = Seeded(0x9E37_79B9 ^ variant.wrapping_mul(0x85EB_CA6B) | 1);
    Frame {
        width,
        height,
        poc: 0,
        y: plane(width, height, &mut rng),
        u: plane(width / 2, height / 2, &mut rng),
        v: plane(width / 2, height / 2, &mut rng),
    }
}

/// An IDR picture and two P pictures, each different from the one before in every sample.
fn extreme_stream(kind: Kind, width: u32, height: u32) -> Vec<Frame> {
    (0..3).map(|i| extreme(kind, width, height, i)).collect()
}

fn run_extreme(kind: Kind, qp: u8) -> Run {
    let source = extreme_stream(kind, 64, 48);
    oracle::encode_and_decode(config_for(64, 48, qp), &source)
}

#[test]
fn every_extreme_picture_at_qp_10_and_51_decodes_identically_in_idr_and_p_pictures() {
    for kind in KINDS {
        for qp in [10, 51] {
            let run = run_extreme(kind, qp);
            let label = format!("{kind:?} at QP {qp}");
            // `encode_and_decode` has compared the four decodes; here is what they decoded.
            assert_eq!(run.histogram.idr_pictures, 1, "{label}");
            assert_eq!(run.histogram.p_pictures, 2, "{label}");
            assert_eq!(
                [run.decoder.len(), run.ffmpeg.len(), run.jm.len()],
                [3, 3, 3],
                "{label}"
            );
        }
    }
}

#[test]
fn no_macroblock_of_an_extreme_stream_takes_more_than_3200_bits() {
    for kind in KINDS {
        for qp in [10, 51] {
            let run = run_extreme(kind, qp);
            assert!(
                oracle::largest_macroblock_bits(&run.encoded) <= MAX_MACROBLOCK_BITS,
                "{kind:?} at QP {qp}: a macroblock takes {} bits",
                oracle::largest_macroblock_bits(&run.encoded)
            );
        }
    }
}

#[test]
fn noise_at_qp_10_has_i_pcm_macroblocks_in_the_idr_picture_and_in_the_p_pictures() {
    let run = run_extreme(Kind::Noise, 10);
    let in_idr = run
        .histogram
        .i_mb_types
        .get(&I_PCM_IN_I_SLICE)
        .copied()
        .unwrap_or(0);
    let in_p = run
        .histogram
        .p_mb_types
        .get(&I_PCM_IN_P_SLICE)
        .copied()
        .unwrap_or(0);
    assert!(in_idr > 0, "no I_PCM macroblock in the IDR picture");
    assert!(in_p > 0, "no I_PCM macroblock in the P pictures");
}

/// A picture of 8x4 macroblocks in which every third macroblock (from the one at `phase`) is noise
/// and the others are a smooth ramp, the same in every picture: in a P picture the ramp macroblocks are
/// skipped or cheap, so noise macroblocks sit between skip runs and between coded neighbours.
fn patchwork(variant: u32, phase: usize) -> Frame {
    let (width, height) = (128u32, 64u32);
    let mut rng = Seeded(0xC0FF_EE11 ^ variant.wrapping_mul(0x9E37_79B9) | 1);
    let noisy = |x: u32, y: u32| (x as usize / 16 + y as usize / 16 * 8 + phase).is_multiple_of(3);
    let plane = |w: u32, h: u32, scale: u32, rng: &mut Seeded| -> Vec<u8> {
        (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| {
                if noisy(x * scale, y * scale) {
                    rng.byte()
                } else {
                    (40 + (x * scale * 3 + y * scale) % 160) as u8
                }
            })
            .collect()
    };
    Frame {
        width,
        height,
        poc: 0,
        y: plane(width, height, 1, &mut rng),
        u: plane(width / 2, height / 2, 2, &mut rng),
        v: plane(width / 2, height / 2, 2, &mut rng),
    }
}

#[test]
fn escaped_macroblocks_between_skipped_and_coded_ones_keep_the_four_decodes_identical() {
    // The picture after the IDR picture keeps the ramp and changes the noise; the one after that moves
    // the noise to other macroblocks, so an escaped macroblock follows a skip run and a coded one.
    let source = [patchwork(0, 0), patchwork(1, 0), patchwork(2, 1)];
    for qp in [10, 28, 51] {
        let run = oracle::encode_and_decode(config_for(128, 64, qp), &source);
        let label = format!("QP {qp}");
        assert!(
            oracle::largest_macroblock_bits(&run.encoded) <= MAX_MACROBLOCK_BITS,
            "{label}"
        );
        if qp == 10 {
            assert!(run.histogram.i_mb_types.contains_key(&I_PCM_IN_I_SLICE));
            assert!(run.histogram.p_mb_types.contains_key(&I_PCM_IN_P_SLICE));
            assert!(
                run.histogram.p_skipped_mbs > 0,
                "{label}: the ramp must be skipped somewhere"
            );
        }
    }
}

/// Decodes `encoded` (whose encoder reconstructions are `reconstruction`) four ways and compares.
fn decode_four(encoded: &[EncodedFrame], reconstruction: &[Frame], width: u32, height: u32) -> Run {
    let decoder = oracle::decode_with_decoder(encoded).unwrap_or_else(|e| panic!("{e}"));
    let ffmpeg = oracle::decode_with_ffmpeg(
        &oracle::ffmpeg_path(),
        &oracle::annex_b(encoded),
        width,
        height,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let jm_pictures = encoded.len().min(oracle::JM_MAX_PICTURES);
    let jm = oracle::decode_with_jm(
        &oracle::jm_path(),
        &oracle::annex_b(&encoded[..jm_pictures]),
        width,
        height,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    oracle::compare_four(reconstruction, &decoder, &ffmpeg, &jm).unwrap_or_else(|e| panic!("{e}"));
    Run {
        histogram: oracle::histogram(encoded),
        encoded: encoded.to_vec(),
        reconstruction: reconstruction.to_vec(),
        decoder,
        ffmpeg,
        jm,
    }
}

/// Frames that do not fit a 64x48 config: other width, other height, a plane of the wrong length in
/// each of the three, and an empty frame.
fn mismatched_frames() -> Vec<(&'static str, Frame)> {
    let good = common::scene::moving(64, 48, 1).remove(0);
    let other_size = common::scene::moving(48, 64, 1).remove(0);
    let mut wide = good.clone();
    wide.width = 80;
    let mut tall = good.clone();
    tall.height = 64;
    let mut short_y = good.clone();
    short_y.y.pop();
    let mut long_u = good.clone();
    long_u.u.push(0);
    let mut short_v = good.clone();
    short_v.v.truncate(10);
    vec![
        ("another size", other_size),
        ("width field", wide),
        ("height field", tall),
        ("short luma", short_y),
        ("long Cb", long_u),
        ("short Cr", short_v),
        (
            "empty",
            Frame {
                width: 64,
                height: 48,
                poc: 0,
                y: vec![],
                u: vec![],
                v: vec![],
            },
        ),
    ]
}

#[test]
fn a_frame_of_the_wrong_size_is_refused_and_the_next_correct_frame_still_encodes_and_decodes() {
    let source = common::scene::moving(64, 48, 6);
    // The control never sees a bad frame.
    let mut control = Encoder::new(config_for(64, 48, 28)).expect("the config is valid");
    let control_nals: Vec<Vec<Vec<u8>>> = source
        .iter()
        .map(|frame| control.encode(frame).expect("encodes").nals)
        .collect();

    let mut encoder = Encoder::new(config_for(64, 48, 28)).expect("the config is valid");
    let mut encoded = Vec::new();
    let mut reconstruction = Vec::new();
    let bad = mismatched_frames();
    // A bad frame before the first picture, then after every picture, each a different kind.
    for (i, frame) in std::iter::once(None)
        .chain(source.iter().map(Some))
        .enumerate()
    {
        let (name, bad_frame) = &bad[i % bad.len()];
        let before = encoder.reconstruction().cloned();
        assert_eq!(
            encoder.encode(bad_frame),
            Err(EncodeError::FrameSizeMismatch),
            "{name}"
        );
        assert_eq!(
            encoder.reconstruction().cloned(),
            before,
            "{name}: a refused frame leaves the reconstruction alone"
        );
        if let Some(frame) = frame {
            encoded.push(encoder.encode(frame).expect("the correct frame encodes"));
            reconstruction.push(encoder.reconstruction().expect("a reconstruction").clone());
        }
    }
    let nals: Vec<Vec<Vec<u8>>> = encoded.iter().map(|e| e.nals.clone()).collect();
    assert_eq!(
        nals, control_nals,
        "the refused frames changed nothing in the stream"
    );
    assert_eq!(
        encoded.iter().map(|e| e.keyframe).collect::<Vec<_>>(),
        [true, false, false, false, false, false]
    );
    let run = decode_four(&encoded, &reconstruction, 64, 48);
    assert_eq!(run.decoder.len(), 6);
    assert_eq!(run.histogram.idr_pictures, 1);
}
