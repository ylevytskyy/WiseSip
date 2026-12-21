//! M4, inter pictures: after the first picture, an IDR picture, every picture is a P picture of P_Skip,
//! inter and intra macroblocks, through the one test seam
//! (`oracle::encode_and_decode`).

mod common;

use std::collections::BTreeMap;
use std::sync::OnceLock;

use wisesip_h264::enc::Tools;
use wisesip_h264::headers::{Deblocking, DecRefPicMarking, ParameterSets, Pps, SliceHeader, Sps};
use wisesip_h264::nal::remove_emulation_prevention;
use wisesip_h264::{EncodedFrame, Encoder, EncoderConfig, Frame};

use common::oracle::{self, MotionMap, Run};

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

fn moving() -> Vec<Frame> {
    common::scene::moving(320, 240, 60)
}

/// 60 `moving` pictures at 320x240 and QP 28 through the four decodes, encoded once for every test that
/// reads the stream.
fn moving_run() -> &'static Run {
    static RUN: OnceLock<Run> = OnceLock::new();
    RUN.get_or_init(|| oracle::encode_and_decode(config_for(320, 240, 28), &moving()))
}

fn picture_bytes(encoded: &EncodedFrame) -> usize {
    encoded.nals.iter().map(Vec::len).sum()
}

#[test]
fn sixty_moving_pictures_are_one_idr_picture_and_p_pictures_that_decode_alike_four_ways() {
    let run = moving_run();
    assert_eq!(run.decoder.len(), 60);
    assert_eq!(run.jm.len(), 60);
    assert!(run.encoded[0].keyframe);
    assert!(run.encoded[1..].iter().all(|e| !e.keyframe));
    assert!(run.encoded.iter().all(|e| e.qp == 28));

    let histogram = &run.histogram;
    assert_eq!(histogram.idr_pictures, 1);
    assert_eq!(histogram.p_pictures, 59);
    assert_eq!(
        histogram.nal_unit_types,
        BTreeMap::from([(1, 59), (5, 1), (7, 1), (8, 1)]),
        "the parameter sets come with the IDR picture only"
    );
    // The whole background of this scene pans, and a skipped macroblock in the first column of the
    // picture takes the vector (0, 0) (clause 8.4.1.1), which predicts a panning background badly. At
    // this QP no macroblock of the first column is skipped, so no run goes on into the next row; at
    // QP 51 and on the `static` scene runs do (the tests below).
    assert!(histogram.p_skipped_mbs > 0, "P_Skip macroblocks");
    assert_eq!(
        histogram.p_inter_coded_block_patterns.len(),
        48,
        "inter macroblocks with every coded block pattern: {:?}",
        histogram.p_inter_coded_block_patterns
    );
    assert!(
        histogram.p_16x16_with_vector_difference > 0,
        "P_L0_16x16 with a vector difference"
    );
    assert!(
        histogram.p_16x16_vectors_outside_picture > 0,
        "a vector pointing outside the picture"
    );
    assert!(
        histogram.p_mb_types.keys().any(|t| (6..=29).contains(t)),
        "Intra16x16 inside a P picture: {:?}",
        histogram.p_mb_types
    );
    assert!(
        !histogram.p_mb_types.contains_key(&30),
        "no I_PCM: {:?}",
        histogram.p_mb_types
    );
}

#[test]
fn at_qp_51_runs_of_skipped_macroblocks_of_the_moving_scene_cross_macroblock_rows() {
    let run = oracle::encode_and_decode(config_for(320, 240, 51), &moving());
    assert!(
        run.histogram.skip_runs_crossing_a_row > 0,
        "a run of P_Skip macroblocks that crosses a macroblock row"
    );
    assert!(
        run.histogram.p_mb_types.contains_key(&0),
        "between coded macroblocks: {:?}",
        run.histogram.p_mb_types
    );
}

#[test]
fn the_frame_number_wraps_after_255_and_the_decodes_stay_alike() {
    // 260 pictures of one macroblock: frame_num goes 0, 1 to 255, then 0 to 3.
    let source = common::scene::moving(16, 16, 260);
    let run = oracle::encode_and_decode(config_for(16, 16, 28), &source);
    assert_eq!(run.decoder.len(), 260);
    assert_eq!(run.histogram.idr_pictures, 1);
}

#[test]
fn a_static_scene_costs_under_200_bytes_a_picture_from_the_third_p_picture_on() {
    let source = common::scene::static_scene(640, 480, 8);
    let run = oracle::encode_and_decode(config_for(640, 480, 28), &source);
    assert_eq!(run.histogram.p_pictures, 7);
    assert!(
        run.histogram.skip_runs_crossing_a_row > 0,
        "runs of P_Skip macroblocks that cross a macroblock row"
    );
    assert!(
        run.histogram.p_mb_types.contains_key(&0),
        "the first P pictures still code macroblocks between the runs: {:?}",
        run.histogram.p_mb_types
    );
    let sizes: Vec<usize> = run.encoded.iter().map(picture_bytes).collect();
    assert!(
        sizes[3..].iter().all(|&bytes| bytes < 200),
        "bytes per picture: {sizes:?}"
    );
}

#[test]
fn p_pictures_halve_the_all_idr_stream_of_the_moving_scene_for_under_a_decibel_of_luma() {
    let source = moving();
    // The all-IDR stream goes through the four decodes in the intra tests; here its size and the
    // quality of the encoder's reconstruction are enough.
    let mut encoder = Encoder::with_tools(config_for(320, 240, 28), Tools::IntraOnly)
        .expect("the config is valid");
    let mut idr_bytes = 0;
    let mut idr_reconstruction = Vec::new();
    for frame in &source {
        let encoded = encoder.encode(frame).expect("the picture encodes");
        assert!(encoded.keyframe);
        idr_bytes += picture_bytes(&encoded);
        idr_reconstruction.push(encoder.reconstruction().expect("a reconstruction").clone());
    }
    let idr_luma = oracle::psnr(&source, &idr_reconstruction)[0];

    let run = moving_run();
    let bytes: usize = run.encoded.iter().map(picture_bytes).sum();
    let psnr = oracle::psnr(&source, &run.decoder);
    assert!(
        bytes * 2 <= idr_bytes && psnr[0] >= idr_luma - 1.0,
        "{bytes} bytes at {} dB with P pictures, {idr_bytes} bytes at {idr_luma} dB all IDR",
        psnr[0]
    );
    // Measured: 41,391 bytes at 37.54 dB luma and 43.55 dB for each chroma plane, against 573,643 bytes
    // at 36.81 dB all IDR. With the intra quantiser's rounding on the inter residual it was 58,413 bytes
    // at 38.24, 44.17 and 44.29 dB: the wider dead zone of the rate-control slice drops the noise an
    // inter prediction leaves, three tenths of the bytes for 0.7 dB. Frozen just beyond, so a worse
    // search, skip rule or residual shows.
    assert!(bytes <= 41_800, "{bytes} bytes");
    assert!(
        psnr[0] >= 37.4 && psnr[1] >= 43.5 && psnr[2] >= 43.5,
        "PSNR {psnr:?}"
    );
}

#[test]
fn p_pictures_of_the_smallest_sizes_at_the_qp_limits_decode_alike_four_ways() {
    // One macroblock has no neighbour at all; one row has none above, one column none to the left.
    for (width, height) in [(16, 16), (48, 16), (16, 48), (64, 48)] {
        for qp in [10, 28, 51] {
            let source = common::scene::moving(width, height, 4);
            let run = oracle::encode_and_decode(config_for(width, height, qp), &source);
            assert_eq!(run.histogram.p_pictures, 3, "{width}x{height} at QP {qp}");
        }
    }
}

#[test]
fn a_picture_unlike_the_one_before_is_coded_as_intra_macroblocks_of_a_p_picture() {
    // A textured picture, then a smooth ramp with nothing in common with it: the reference predicts
    // no macroblock of the second picture well.
    let mut source = common::scene::moving(64, 48, 1);
    source.push(Frame {
        width: 64,
        height: 48,
        poc: 0,
        y: (0..48u32)
            .flat_map(|y| (0..64u32).map(move |x| (2 * x + 3 * y) as u8))
            .collect(),
        u: vec![90; 32 * 24],
        v: vec![170; 32 * 24],
    });
    let run = oracle::encode_and_decode(config_for(64, 48, 28), &source);
    let histogram = &run.histogram;
    assert_eq!(histogram.p_pictures, 1);
    let intra: usize = histogram
        .p_mb_types
        .range(5..)
        .map(|(_, count)| count)
        .sum();
    assert_eq!(
        (intra, histogram.p_skipped_mbs),
        (12, 0),
        "every macroblock of the P picture is intra: {:?}",
        histogram.p_mb_types
    );
    assert!(
        histogram.p_mb_types.contains_key(&5)
            && histogram.p_mb_types.keys().any(|t| (6..=29).contains(t)),
        "Intra4x4 and Intra16x16 beside each other: {:?}",
        histogram.p_mb_types
    );
    let psnr = oracle::psnr(&source[1..], &run.decoder[1..]);
    assert!(psnr[0] >= 36.0, "PSNR of the P picture {psnr:?}");
}

#[test]
fn a_p_slice_header_carries_the_frame_number_and_refers_to_the_one_picture_before_it() {
    let source = common::scene::moving(32, 32, 3);
    let mut encoder = Encoder::new(config_for(32, 32, 31)).expect("the config is valid");
    let encoded: Vec<EncodedFrame> = source
        .iter()
        .map(|frame| encoder.encode(frame).expect("the picture encodes"))
        .collect();
    assert_eq!(encoded[0].nals.len(), 3, "SPS, PPS and the IDR slice");

    let mut sets = ParameterSets::new();
    let (sps, pps) = encoder.parameter_sets();
    sets.insert_sps(Sps::parse(&remove_emulation_prevention(&sps[1..])).expect("the SPS parses"));
    sets.insert_pps(Pps::parse(&remove_emulation_prevention(&pps[1..])).expect("the PPS parses"));
    for (picture, frame_num) in [(1usize, 1u32), (2, 2)] {
        let nals = &encoded[picture].nals;
        assert_eq!(nals.len(), 1, "a P picture is one slice and nothing else");
        let nal = &nals[0];
        let rbsp = remove_emulation_prevention(&nal[1..]);
        let header = SliceHeader::parse(nal[0] & 0x1f, (nal[0] >> 5) & 3, &rbsp, &sets)
            .expect("the slice header parses");
        let slice_data_bit_offset = header.slice_data_bit_offset;
        assert_eq!(
            header,
            SliceHeader {
                nal_unit_type: 1,
                nal_ref_idc: 2,
                first_mb_in_slice: 0,
                slice_type_code: 5,
                pic_parameter_set_id: 0,
                frame_num,
                idr_pic_id: None,
                pic_order_cnt_lsb: None,
                delta_pic_order_cnt_bottom: None,
                delta_pic_order_cnt: Vec::new(),
                redundant_pic_cnt: None,
                num_ref_idx_active_override: Some(false),
                num_ref_idx_l0_active: 1,
                ref_pic_list_modification_l0: None,
                dec_ref_pic_marking: Some(DecRefPicMarking::SlidingWindow),
                slice_qp_delta: 5,
                deblocking: Some(Deblocking {
                    disable_deblocking_filter_idc: 0,
                    slice_alpha_c0_offset_div2: 0,
                    slice_beta_offset_div2: 0,
                }),
                slice_data_bit_offset,
            }
        );
    }
}

#[test]
fn the_histogram_counts_a_hand_written_p_slice_whose_skip_run_crosses_a_row() {
    let histogram = oracle::hand_p_histogram(|w| {
        // Macroblock 0: a vector two samples to the left, out of the picture.
        w.ue(0); // mb_skip_run
        oracle::hand_p_16x16(w, [-8, 4]);
        // Macroblocks 1 to 3 are skipped: the last of the top row and the first of the bottom row.
        w.ue(3);
        // Macroblock 4: no vector difference. Its neighbours do not move, so neither does it.
        oracle::hand_p_16x16(w, [0, 0]);
        // Macroblock 5: Intra16x16, DC prediction, no residual: I-slice mb_type 3, plus 5.
        w.ue(0); // mb_skip_run
        w.ue(8); // mb_type
        w.ue(0); // intra_chroma_pred_mode
        w.se(0); // mb_qp_delta
        w.flag(true); // the luma DC block: coeff_token for no coefficient at nC 0
    });
    assert_eq!(
        histogram,
        oracle::Histogram {
            nal_unit_types: BTreeMap::from([(1, 1), (7, 1), (8, 1)]),
            p_pictures: 1,
            p_skipped_mbs: 3,
            skip_runs_crossing_a_row: 1,
            p_mb_types: BTreeMap::from([(0, 2), (8, 1)]),
            p_16x16_with_vector_difference: 1,
            p_16x16_without_vector_difference: 1,
            p_16x16_vectors_outside_picture: 1,
            p_inter_coded_block_patterns: BTreeMap::from([(0, 2)]),
            // Macroblock 0 has no neighbour; macroblock 4 has three inter neighbours.
            p_vector_predictors: BTreeMap::from([(oracle::Predictor::Median, 2)]),
            ..oracle::Histogram::default()
        }
    );
}

#[test]
fn the_histogram_counts_a_hand_written_p_slice_whose_skip_runs_stay_in_their_rows() {
    let histogram = oracle::hand_p_histogram(|w| {
        // Macroblocks 0 and 1 are skipped.
        w.ue(2);
        // Macroblock 2, the last of the top row: one sample to the right, out of the picture.
        oracle::hand_p_16x16(w, [4, 0]);
        // Macroblock 3, the first of the bottom row: one sample right and up, inside the picture.
        w.ue(0);
        oracle::hand_p_16x16(w, [4, -4]);
        // Macroblocks 4 and 5 are skipped, and the slice ends with the run.
        w.ue(2);
    });
    assert_eq!(
        histogram,
        oracle::Histogram {
            nal_unit_types: BTreeMap::from([(1, 1), (7, 1), (8, 1)]),
            p_pictures: 1,
            p_skipped_mbs: 4,
            skip_runs_crossing_a_row: 0,
            p_mb_types: BTreeMap::from([(0, 2)]),
            p_16x16_with_vector_difference: 2,
            p_16x16_without_vector_difference: 0,
            p_16x16_vectors_outside_picture: 1,
            p_inter_coded_block_patterns: BTreeMap::from([(0, 2)]),
            // Macroblock 2 has the skipped macroblock to its left alone; macroblock 3 has two above.
            p_vector_predictors: BTreeMap::from([
                (oracle::Predictor::Left, 1),
                (oracle::Predictor::Median, 1),
            ]),
            ..oracle::Histogram::default()
        }
    );
}

#[test]
fn the_histogram_derives_a_vector_from_the_vectors_to_the_left_above_and_above_right() {
    // A picture of 3 x 3 macroblocks.
    let mut map = MotionMap::new(3, 3);
    // Macroblock 0 has no neighbour: the prediction is (0, 0).
    assert_eq!(map.inter_16x16(0, [4, 8]), [4, 8]);
    // Macroblock 1 has one inter neighbour, to the left, and takes its vector.
    assert_eq!(map.predicted(1), [4, 8]);
    assert_eq!(map.inter_16x16(1, [-12, 0]), [-8, 8]);
    assert_eq!(map.inter_16x16(2, [4, 4]), [-4, 12]);
    // Macroblock 3: nothing to the left (0, 0), above (4, 8), above-right (-8, 8): the median.
    assert_eq!(map.predicted(3), [0, 8]);
    assert_eq!(map.inter_16x16(3, [20, -8]), [20, 0]);
    map.intra(4);
    // Macroblock 5, last of its row: intra to the left (0, 0), above (-4, 12), and above-left (-8, 8)
    // standing in for the missing above-right.
    assert_eq!(map.predicted(5), [-4, 8]);
    // Skipped, it takes the predicted vector: an intra neighbour is not one that stands still.
    assert_eq!(map.skip(5), [-4, 8]);
    // Macroblock 6: one inter neighbour, above; skipped without a left neighbour it does not move.
    assert_eq!(map.predicted(6), [20, 0]);
    assert_eq!(map.skip(6), [0, 0]);
    // Macroblock 7: its left neighbour stands still, so skipped it does too.
    assert_eq!(map.skip(7), [0, 0]);
}

#[test]
fn the_histogram_gives_a_skipped_macroblock_no_vector_when_the_one_above_stands_still() {
    let mut map = MotionMap::new(3, 2);
    assert_eq!(map.skip(0), [0, 0]);
    assert_eq!(map.skip(1), [0, 0]);
    assert_eq!(map.inter_16x16(2, [8, 4]), [8, 4]);
    assert_eq!(map.inter_16x16(3, [8, 4]), [8, 4]);
    // Macroblock 4: left (8, 4), above (0, 0), above-right (8, 4). The median moves; the skip does not.
    assert_eq!(map.predicted(4), [8, 4]);
    assert_eq!(map.skip(4), [0, 0]);
}

#[test]
fn the_histogram_knows_when_a_vector_takes_a_block_out_of_the_picture() {
    let leaves = |x0, y0, mv| oracle::leaves_picture(48, 32, x0, y0, 16, mv);
    // A block in the middle column of the bottom row has a macroblock of room to the left, right and up.
    assert!(!leaves(16, 16, [0, 0]));
    assert!(!leaves(16, 16, [-64, -64]));
    assert!(!leaves(16, 16, [64, 0]));
    assert!(leaves(16, 16, [-68, 0]), "left");
    assert!(leaves(16, 16, [0, -68]), "top");
    assert!(leaves(16, 16, [68, 0]), "right");
    assert!(leaves(16, 16, [0, 4]), "bottom");
    // A quarter of a sample past the edge reads the sample beyond it.
    assert!(leaves(16, 16, [65, 0]));
    assert!(leaves(16, 16, [-65, 0]));
    assert!(leaves(16, 16, [0, 1]));
    assert!(leaves(16, 16, [0, -65]));
}
