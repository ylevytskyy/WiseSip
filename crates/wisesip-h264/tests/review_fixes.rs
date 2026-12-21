//! Regression tests for the defects the independent M3 review confirmed. Streams are hand-built from I_PCM
//! macroblocks and skip runs so that every expected sample value is known from the stream, not from the decoder.

mod common;

use common::BitWriter;
use wisesip_h264::headers::{HeaderError, ParameterSets, Pps, SliceHeader, Sps};
use wisesip_h264::{DecodeError, Decoder, Frame};

/// Inserts emulation prevention bytes.
fn escape(rbsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut zeros = 0;
    for &b in rbsp {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        out.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    out
}

fn nal(header: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut v = vec![header];
    v.extend(escape(rbsp));
    v
}

const LOG2_MAX_FRAME_NUM: u32 = 8;

/// Constrained Baseline SPS, POC type 2, level 3.0, `w` x `h` macroblocks.
fn sps_rbsp(w: u32, h: u32, num_ref: u32, gaps: bool) -> Vec<u8> {
    let mut b = BitWriter::new();
    b.bits(66, 8);
    b.bits(0b010000, 6);
    b.bits(0, 2);
    b.bits(30, 8);
    b.ue(0);
    b.ue(LOG2_MAX_FRAME_NUM - 4);
    b.ue(2);
    b.ue(num_ref);
    b.flag(gaps);
    b.ue(w - 1);
    b.ue(h - 1);
    b.flag(true);
    b.flag(true);
    b.flag(false);
    b.flag(false);
    b.finish()
}

fn pps_rbsp(default_active: u32) -> Vec<u8> {
    let mut b = BitWriter::new();
    b.ue(0);
    b.ue(0);
    b.flag(false);
    b.flag(false);
    b.ue(0);
    b.ue(default_active - 1);
    b.ue(0);
    b.flag(false);
    b.bits(0, 2);
    b.se(0);
    b.se(0);
    b.se(0);
    b.flag(true); // deblocking_filter_control_present
    b.flag(false);
    b.flag(false);
    b.finish()
}

fn sps_nal(w: u32, h: u32, num_ref: u32, gaps: bool) -> Vec<u8> {
    nal(0x67, &sps_rbsp(w, h, num_ref, gaps))
}

fn pps_nal(default_active: u32) -> Vec<u8> {
    nal(0x68, &pps_rbsp(default_active))
}

/// What the test controls in a slice header.
#[derive(Clone)]
struct Opts {
    first_mb: u32,
    idr: bool,
    p: bool,
    frame_num: u32,
    /// `(modification_of_pic_nums_idc, value)`
    mods: Option<Vec<(u32, u32)>>,
    /// `(operation, a, b)`; `Some` selects adaptive marking.
    mmco: Option<Vec<(u32, u32, u32)>>,
    ref_idc: u8,
    active_override: Option<u32>,
    qp_delta: i32,
    /// The loop filter runs on this slice (`disable_deblocking_filter_idc` 0, zero offsets).
    deblock: bool,
}

fn p(frame_num: u32) -> Opts {
    Opts {
        first_mb: 0,
        idr: false,
        p: true,
        frame_num,
        mods: None,
        mmco: None,
        ref_idc: 1,
        active_override: None,
        qp_delta: 0,
        deblock: false,
    }
}

fn idr() -> Opts {
    Opts {
        idr: true,
        p: false,
        ref_idc: 3,
        ..p(0)
    }
}

fn header(b: &mut BitWriter, o: &Opts) {
    b.ue(o.first_mb);
    b.ue(if o.p { 0 } else { 2 });
    b.ue(0);
    b.bits(o.frame_num, LOG2_MAX_FRAME_NUM);
    if o.idr {
        b.ue(0);
    }
    if o.p {
        match o.active_override {
            Some(n) => {
                b.flag(true);
                b.ue(n - 1);
            }
            None => b.flag(false),
        }
        match &o.mods {
            Some(m) => {
                b.flag(true);
                for &(idc, v) in m {
                    b.ue(idc);
                    b.ue(v);
                }
                b.ue(3);
            }
            None => b.flag(false),
        }
    }
    if o.ref_idc != 0 {
        if o.idr {
            b.flag(false);
            b.flag(false);
        } else if let Some(ops) = &o.mmco {
            b.flag(true);
            for &(op, a, c) in ops {
                b.ue(op);
                if op == 1 || op == 3 {
                    b.ue(a);
                }
                if op == 3 {
                    b.ue(c);
                }
            }
            b.ue(0);
        } else {
            b.flag(false);
        }
    }
    b.se(o.qp_delta);
    if o.deblock {
        b.ue(0); // disable_deblocking_filter_idc
        b.se(0);
        b.se(0);
    } else {
        b.ue(1);
    }
}

fn nal_header(o: &Opts) -> u8 {
    (o.ref_idc << 5) | if o.idr { 5 } else { 1 }
}

/// A slice of I_PCM macroblocks, one luma value per macroblock (I slice) or I_PCM in a P slice.
fn pcm_slice(o: &Opts, values: &[u8]) -> Vec<u8> {
    let mut b = BitWriter::new();
    header(&mut b, o);
    for &v in values {
        if o.p {
            b.ue(0); // mb_skip_run
            b.ue(30); // I_PCM in a P slice
        } else {
            b.ue(25);
        }
        while !b.is_aligned() {
            b.flag(false);
        }
        for _ in 0..384 {
            b.bits(u32::from(v), 8);
        }
    }
    nal(nal_header(o), &b.finish())
}

/// A P slice that skips `n` macroblocks.
fn skip_slice(o: &Opts, n: u32) -> Vec<u8> {
    let mut b = BitWriter::new();
    header(&mut b, o);
    b.ue(n);
    nal(nal_header(o), &b.finish())
}

const AUD: [u8; 2] = [0x09, 0x10];

type Results = Vec<Result<(), DecodeError>>;

fn feed(d: &mut Decoder, nals: &[Vec<u8>]) -> (Results, Vec<Frame>) {
    let mut res = Vec::new();
    let mut frames = Vec::new();
    for n in nals {
        res.push(d.decode_nal(n));
        frames.extend(std::iter::from_fn(|| d.next_frame()));
    }
    (res, frames)
}

fn flush(d: &mut Decoder, frames: &mut Vec<Frame>) {
    d.flush();
    frames.extend(std::iter::from_fn(|| d.next_frame()));
}

// ---------------------------------------------------------------------------------------------------------
// 1. slice_qp_delta overflow

#[test]
fn a_huge_slice_qp_delta_is_an_out_of_range_error_not_an_overflow_panic() {
    let mut sets = ParameterSets::new();
    sets.insert_sps(Sps::parse(&sps_rbsp(1, 1, 1, false)).unwrap());
    sets.insert_pps(Pps::parse(&pps_rbsp(1)).unwrap());
    for delta in [i32::MAX, i32::MIN + 1] {
        let rbsp = {
            let mut b = BitWriter::new();
            header(
                &mut b,
                &Opts {
                    qp_delta: delta,
                    ..idr()
                },
            );
            b.finish()
        };
        assert_eq!(
            SliceHeader::parse(5, 3, &rbsp, &sets).map(|_| ()),
            Err(HeaderError::OutOfRange("SliceQPY")),
            "slice_qp_delta {delta}"
        );
    }
}

// ---------------------------------------------------------------------------------------------------------
// 2. more_rbsp_data is not quadratic in a long zero tail

#[test]
fn a_slice_with_a_600_kb_zero_tail_decodes_in_well_under_a_second() {
    let (w, h) = (96u32, 96u32);
    let mut b = BitWriter::new();
    header(&mut b, &idr());
    for _ in 0..w * h {
        b.ue(3); // I_16x16_2_0_0: DC prediction, no coded residual
        b.ue(0); // intra_chroma_pred_mode
        b.se(0); // mb_qp_delta
        b.flag(true); // coeff_token: no DC coefficients
    }
    let mut slice = vec![0x65];
    slice.extend(escape(&b.finish()));
    for _ in 0..200_000 {
        slice.extend([0, 0, 3]); // cabac_zero_words: 00 00 after unescaping
    }
    assert!(slice.len() > 600_000);

    let mut d = Decoder::new();
    d.decode_nal(&sps_nal(w, h, 1, false)).unwrap();
    d.decode_nal(&pps_nal(1)).unwrap();
    let start = std::time::Instant::now();
    d.decode_nal(&slice).unwrap();
    d.flush();
    let elapsed = start.elapsed();
    assert_eq!(std::iter::from_fn(|| d.next_frame()).count(), 1);
    assert!(
        elapsed < std::time::Duration::from_secs(1),
        "decoding took {elapsed:?}"
    );
}

// ---------------------------------------------------------------------------------------------------------
// 3. Slices of one picture arrive in increasing first_mb_in_slice order

fn two_mb_stream_up_to_first_p_slice() -> (Decoder, Results) {
    let mut d = Decoder::new();
    let (res, _) = feed(
        &mut d,
        &[
            sps_nal(2, 1, 1, false),
            pps_nal(1),
            pcm_slice(&idr(), &[0x40, 0x40]),
        ],
    );
    (d, res)
}

#[test]
fn a_slice_repeated_within_one_picture_is_rejected_instead_of_buffered() {
    let (mut d, res) = two_mb_stream_up_to_first_p_slice();
    assert!(res.iter().all(Result::is_ok));
    let first = skip_slice(&p(1), 1);
    assert_eq!(d.decode_nal(&first), Ok(()));
    // The same slice again would cover macroblock 0 twice. Every repeat must be refused on arrival; a decoder
    // that buffers them holds one copy per call.
    let mut accepted = 0;
    for _ in 0..10_000 {
        if d.decode_nal(&first).is_ok() {
            accepted += 1;
        }
    }
    assert_eq!(accepted, 0, "repeated slices of one picture were accepted");
}

#[test]
fn a_slice_that_starts_before_the_previous_slice_of_its_picture_is_rejected() {
    let (mut d, _) = two_mb_stream_up_to_first_p_slice();
    let second_mb = Opts {
        first_mb: 1,
        ..p(1)
    };
    assert_eq!(d.decode_nal(&skip_slice(&second_mb, 1)), Ok(()));
    assert!(matches!(
        d.decode_nal(&skip_slice(&p(1), 1)),
        Err(DecodeError::Picture(_))
    ));
}

#[test]
fn the_slices_of_a_picture_in_increasing_order_decode() {
    let (mut d, _) = two_mb_stream_up_to_first_p_slice();
    let second_mb = Opts {
        first_mb: 1,
        ..p(1)
    };
    let (res, mut frames) = feed(
        &mut d,
        &[
            skip_slice(&p(1), 1),
            skip_slice(&second_mb, 1),
            AUD.to_vec(),
        ],
    );
    assert!(res.iter().all(Result::is_ok), "{res:?}");
    flush(&mut d, &mut frames);
    assert_eq!(frames.len(), 2);
    assert!(frames[1].y.iter().all(|&s| s == 0x40));
}

// ---------------------------------------------------------------------------------------------------------
// 4. An IDR picture is intra only

#[test]
fn a_p_slice_in_an_idr_nal_unit_is_an_invalid_stream() {
    let mut d = Decoder::new();
    let idr_with_p = Opts {
        idr: true,
        p: true,
        ..idr()
    };
    let (res, mut frames) = feed(
        &mut d,
        &[
            sps_nal(1, 1, 1, false),
            pps_nal(1),
            skip_slice(&idr_with_p, 1),
        ],
    );
    assert!(res[..2].iter().all(Result::is_ok));
    assert!(
        matches!(res[2], Err(DecodeError::Picture(_))),
        "{:?}",
        res[2]
    );
    flush(&mut d, &mut frames);
    assert!(frames.is_empty(), "an IDR P slice produced a frame");
}

// ---------------------------------------------------------------------------------------------------------
// 5. RefPicList0 is built per slice

/// A P slice with one coded P_L0_16x16 macroblock: reference index `ref_idx`, zero motion, no residual.
/// `active` is the slice's `num_ref_idx_active` (it decides how `ref_idx` is coded).
fn inter_slice(o: &Opts, ref_idx: u32) -> Vec<u8> {
    let mut b = BitWriter::new();
    header(&mut b, o);
    b.ue(0); // mb_skip_run
    b.ue(0); // mb_type P_L0_16x16
    b.ue(ref_idx); // te(v) with more than two active references is ue(v)
    b.se(0);
    b.se(0);
    b.ue(0); // coded_block_pattern 0
    nal(nal_header(o), &b.finish())
}

/// Three 16x32 reference pictures (frame_num 0, 1, 2) whose luma is 0x40, 0x80, 0xC0 everywhere.
fn three_references() -> (Decoder, Vec<Frame>) {
    let mut d = Decoder::new();
    let (res, frames) = feed(
        &mut d,
        &[
            sps_nal(1, 2, 3, false),
            pps_nal(1),
            pcm_slice(&idr(), &[0x40, 0x40]),
            pcm_slice(&p(1), &[0x80, 0x80]),
            pcm_slice(&p(2), &[0xC0, 0xC0]),
        ],
    );
    assert!(res.iter().all(Result::is_ok), "{res:?}");
    (d, frames)
}

fn last_two_macroblocks(frames: &[Frame]) -> (u8, u8) {
    let f = frames.last().expect("a frame");
    (f.y[0], f.y[16 * 16])
}

#[test]
fn each_slice_reorders_its_own_reference_list() {
    let (mut d, mut frames) = three_references();
    // Picture frame_num 3. Slice 1 (macroblock 0): default list [fn2, fn1, fn0]. Slice 2 (macroblock 1):
    // ref_pic_list_modification moves picNum 0 (frame_num 0, 0x40) to index 0.
    let slice_1 = Opts {
        active_override: Some(3),
        ..p(3)
    };
    let slice_2 = Opts {
        first_mb: 1,
        active_override: Some(3),
        mods: Some(vec![(0, 2)]), // picNumPred 3 - 3 = 0
        ..p(3)
    };
    let (res, more) = feed(
        &mut d,
        &[
            skip_slice(&slice_1, 1),
            skip_slice(&slice_2, 1),
            AUD.to_vec(),
        ],
    );
    assert!(res.iter().all(Result::is_ok), "{res:?}");
    frames.extend(more);
    flush(&mut d, &mut frames);
    assert_eq!(frames.len(), 4);
    assert_eq!(last_two_macroblocks(&frames), (0xC0, 0x40));
}

#[test]
fn a_later_slice_may_have_more_active_references_than_the_first() {
    let (mut d, mut frames) = three_references();
    // Slice 1 has one active reference, [fn2]. Slice 2 has three and codes ref_idx 2 = frame_num 0.
    let slice_1 = Opts {
        active_override: Some(1),
        ..p(3)
    };
    let slice_2 = Opts {
        first_mb: 1,
        active_override: Some(3),
        ..p(3)
    };
    let (res, more) = feed(
        &mut d,
        &[
            skip_slice(&slice_1, 1),
            inter_slice(&slice_2, 2),
            AUD.to_vec(),
        ],
    );
    assert!(res.iter().all(Result::is_ok), "{res:?}");
    frames.extend(more);
    flush(&mut d, &mut frames);
    assert_eq!(frames.len(), 4);
    assert_eq!(last_two_macroblocks(&frames), (0xC0, 0x40));
}

/// The luma samples of column 0 on both sides of the edge between the two macroblocks (rows 12 to 19).
fn samples_across_the_macroblock_edge(frames: &[Frame]) -> Vec<u8> {
    let f = frames.last().expect("a frame");
    (12..20).map(|row| f.y[row * 16]).collect()
}

/// References frame_num 0 (0x40), 1 (0x60 above 0xA0) and 2 (0xC0), then a P picture of two slices at QP 51
/// with the loop filter on. Both macroblocks copy frame_num 1 with zero motion; `second_ref_idx` and
/// `second_mods` say how the second slice reaches its reference.
fn two_slices_with_the_loop_filter_on(
    second_mods: Option<Vec<(u32, u32)>>,
    second_ref_idx: u32,
) -> Vec<u8> {
    let mut d = Decoder::new();
    let (res, mut frames) = feed(
        &mut d,
        &[
            sps_nal(1, 2, 3, false),
            pps_nal(1),
            pcm_slice(&idr(), &[0x40, 0x40]),
            pcm_slice(&p(1), &[0x60, 0xA0]),
            pcm_slice(&p(2), &[0xC0, 0xC0]),
        ],
    );
    assert!(res.iter().all(Result::is_ok), "{res:?}");
    let slice_1 = Opts {
        active_override: Some(3),
        qp_delta: 25,
        deblock: true,
        ..p(3)
    };
    let slice_2 = Opts {
        first_mb: 1,
        mods: second_mods,
        ..slice_1.clone()
    };
    let (res, more) = feed(
        &mut d,
        &[
            inter_slice(&slice_1, 1), // default list [fn2, fn1, fn0]: index 1 is frame_num 1
            inter_slice(&slice_2, second_ref_idx),
            AUD.to_vec(),
        ],
    );
    assert!(res.iter().all(Result::is_ok), "{res:?}");
    frames.extend(more);
    flush(&mut d, &mut frames);
    assert_eq!(frames.len(), 4);
    samples_across_the_macroblock_edge(&frames)
}

#[test]
fn the_loop_filter_compares_reference_pictures_not_list_indices_across_slices() {
    // Slice 2 moves picNum 1 (frame_num 1) to index 0 and uses index 0: the same picture and motion as slice 1's
    // index 1, so the edge has boundary strength 0 and stays unfiltered.
    let same_picture = two_slices_with_the_loop_filter_on(Some(vec![(0, 1)]), 0);
    assert_eq!(
        same_picture,
        [0x60, 0x60, 0x60, 0x60, 0xA0, 0xA0, 0xA0, 0xA0]
    );

    // Control: with the same modification, index 1 is frame_num 2 (0xC0): a different picture under the same
    // index as slice 1, so the edge is filtered.
    let other_picture = two_slices_with_the_loop_filter_on(Some(vec![(0, 1)]), 1);
    assert_ne!(
        other_picture,
        [0x60, 0x60, 0x60, 0x60, 0xC0, 0xC0, 0xC0, 0xC0]
    );
}

// ---------------------------------------------------------------------------------------------------------
// 6. and 7. Recovery after a failed picture

/// A P slice whose I_PCM samples are cut off: its header parses, its picture fails when it is decoded.
fn truncated_p_slice(frame_num: u32, values: &[u8]) -> Vec<u8> {
    let mut bad = pcm_slice(&p(frame_num), values);
    bad.truncate(bad.len() / 2);
    bad
}

fn luma_of_first_sample(frames: &[Frame]) -> Vec<u8> {
    frames.iter().map(|f| f.y[0]).collect()
}

#[test]
fn after_a_failed_picture_p_pictures_are_refused_and_the_next_multi_slice_idr_decodes_completely() {
    let mut d = Decoder::new();
    let second_idr_slice = Opts {
        first_mb: 1,
        ..idr()
    };
    let (res, mut frames) = feed(
        &mut d,
        &[
            sps_nal(1, 2, 1, false),               // 0
            pps_nal(1),                            // 1
            pcm_slice(&idr(), &[0x40, 0x40]),      // 2
            pcm_slice(&p(1), &[0x50, 0x50]),       // 3
            truncated_p_slice(2, &[0x60, 0x60]),   // 4: fails once decoded
            pcm_slice(&p(3), &[0x61, 0x61]), // 5: completes 4, which fails; this P is not decoded
            pcm_slice(&p(4), &[0x62, 0x62]), // 6
            pcm_slice(&idr(), &[0x70]),      // 7: first slice of the recovering IDR
            pcm_slice(&second_idr_slice, &[0x71]), // 8
            pcm_slice(&p(1), &[0x72, 0x72]), // 9
            pcm_slice(&p(2), &[0x73, 0x73]), // 10
        ],
    );
    flush(&mut d, &mut frames);
    assert_eq!(res[4], Ok(()));
    assert!(res[5].is_err(), "{:?}", res[5]);
    assert_ne!(
        res[5],
        Err(DecodeError::AwaitingIdr),
        "the lost picture is reported once"
    );
    assert_eq!(res[6], Err(DecodeError::AwaitingIdr));
    assert_eq!(res[7], Ok(()));
    assert_eq!(res[8], Ok(()));
    assert_eq!(res[9], Ok(()));
    assert_eq!(res[10], Ok(()));
    // The pictures before the failure, then every slice of the IDR, then the P pictures after it.
    assert_eq!(
        luma_of_first_sample(&frames),
        [0x40, 0x50, 0x70, 0x72, 0x73]
    );
    assert_eq!(frames[2].y[16 * 16], 0x71, "the second slice of the IDR");
}

#[test]
fn an_idr_right_after_a_failed_picture_decodes_in_full_and_the_p_pictures_after_it_decode() {
    let mut d = Decoder::new();
    let (res, mut frames) = feed(
        &mut d,
        &[
            sps_nal(1, 1, 1, false),
            pps_nal(1),
            pcm_slice(&idr(), &[0x40]),
            pcm_slice(&p(1), &[0x50]),
            truncated_p_slice(2, &[0x60]),
            pcm_slice(&idr(), &[0x70]), // reports the failure above and still starts the new IDR picture
            pcm_slice(&p(1), &[0x71]),
            pcm_slice(&p(2), &[0x72]),
        ],
    );
    flush(&mut d, &mut frames);
    assert!(res[5].is_err(), "the failed picture is reported");
    assert_eq!(res[6], Ok(()));
    assert_eq!(res[7], Ok(()));
    assert_eq!(
        luma_of_first_sample(&frames),
        [0x40, 0x50, 0x70, 0x71, 0x72]
    );
}

#[test]
fn frames_decoded_before_a_failed_picture_are_still_delivered_in_output_order() {
    let mut d = Decoder::new();
    let (res, mut frames) = feed(
        &mut d,
        &[
            sps_nal(1, 1, 1, false),
            pps_nal(1),
            pcm_slice(&idr(), &[0x40]),
            pcm_slice(&p(1), &[0x50]),
            pcm_slice(&p(2), &[0x51]),
            truncated_p_slice(3, &[0x60]),
            AUD.to_vec(), // completes the failed picture
        ],
    );
    assert!(res[6].is_err());
    flush(&mut d, &mut frames);
    assert_eq!(luma_of_first_sample(&frames), [0x40, 0x50, 0x51]);
    let pocs: Vec<i32> = frames.iter().map(|f| f.poc).collect();
    assert!(pocs.windows(2).all(|w| w[0] < w[1]), "{pocs:?}");
}

// ---------------------------------------------------------------------------------------------------------
// 8. A frame_num jump without gaps allowed is a lost reference picture

#[test]
fn a_frame_num_jump_without_gaps_allowed_is_a_lost_reference_and_awaits_an_idr() {
    let mut d = Decoder::new();
    let (res, mut frames) = feed(
        &mut d,
        &[
            sps_nal(1, 1, 3, false),
            pps_nal(1),
            pcm_slice(&idr(), &[0x40]), // 2
            pcm_slice(&p(1), &[0x50]),  // 3
            pcm_slice(&p(3), &[0x60]),  // 4: frame_num 2 was lost
            pcm_slice(&p(4), &[0x61]),  // 5: completes picture 4, which is refused
            pcm_slice(&p(5), &[0x62]),  // 6
            pcm_slice(&idr(), &[0x70]), // 7
            pcm_slice(&p(1), &[0x71]),  // 8
        ],
    );
    flush(&mut d, &mut frames);
    assert_eq!(res[4], Ok(()));
    assert!(
        matches!(res[5], Err(DecodeError::Picture(_))),
        "{:?}",
        res[5]
    );
    assert_eq!(res[6], Err(DecodeError::AwaitingIdr));
    assert_eq!(res[7], Ok(()));
    assert_eq!(res[8], Ok(()));
    assert_eq!(luma_of_first_sample(&frames), [0x40, 0x50, 0x70, 0x71]);
}

#[test]
fn a_repeated_or_next_frame_num_is_not_a_gap() {
    // Non-reference pictures leave PrevRefFrameNum alone, so the picture after one repeats the next frame_num.
    let mut d = Decoder::new();
    let non_ref = |frame_num| Opts {
        ref_idc: 0,
        ..p(frame_num)
    };
    let (res, mut frames) = feed(
        &mut d,
        &[
            sps_nal(1, 1, 1, false),
            pps_nal(1),
            pcm_slice(&idr(), &[0x40]),
            pcm_slice(&non_ref(1), &[0x50]),
            pcm_slice(&p(1), &[0x51]),
            pcm_slice(&p(2), &[0x52]),
        ],
    );
    flush(&mut d, &mut frames);
    assert!(res.iter().all(Result::is_ok), "{res:?}");
    assert_eq!(luma_of_first_sample(&frames), [0x40, 0x50, 0x51, 0x52]);
}

// ---------------------------------------------------------------------------------------------------------
// 9. The reference frames stay within num_ref_frames

#[test]
fn adaptive_marking_that_unmarks_nothing_is_refused_once_it_exceeds_num_ref_frames() {
    // num_ref_frames = 1: the IDR is the one reference. A reference picture with adaptive marking and no
    // operation leaves it marked, so two frames would be references, and so on without bound.
    let mut d = Decoder::new();
    let mut nals = vec![
        sps_nal(1, 1, 1, false),
        pps_nal(1),
        pcm_slice(&idr(), &[0x40]),
    ];
    for frame_num in 1..=100 {
        let o = Opts {
            mmco: Some(vec![]),
            ..p(frame_num)
        };
        nals.push(skip_slice(&o, 1));
    }
    let (res, _) = feed(&mut d, &nals);
    let first_error = res.iter().position(Result::is_err).expect("an error");
    assert_eq!(
        first_error, 4,
        "reported when the first such picture is completed: {res:?}"
    );
    assert!(matches!(res[first_error], Err(DecodeError::Picture(_))));
    assert!(
        res[first_error + 1..]
            .iter()
            .all(|r| *r == Err(DecodeError::AwaitingIdr))
    );
}

#[test]
fn adaptive_marking_that_unmarks_the_previous_reference_keeps_decoding() {
    let mut d = Decoder::new();
    let mut nals = vec![
        sps_nal(1, 1, 1, false),
        pps_nal(1),
        pcm_slice(&idr(), &[0x40]),
    ];
    for frame_num in 1..=20 {
        let o = Opts {
            mmco: Some(vec![(1, 0, 0)]), // the picture before this one is no longer a reference
            ..p(frame_num)
        };
        nals.push(skip_slice(&o, 1));
    }
    let (res, mut frames) = feed(&mut d, &nals);
    flush(&mut d, &mut frames);
    assert!(res.iter().all(Result::is_ok), "{res:?}");
    assert_eq!(frames.len(), 21);
}
