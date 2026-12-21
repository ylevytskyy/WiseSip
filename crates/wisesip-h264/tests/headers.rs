//! AC-3: SPS, PPS and slice headers (and POC) parse to the values in JM's trace, for every manifest stream.

mod common;

use common::{Stream, TracePicture, manifest};
use wisesip_h264::headers::{
    DecRefPicMarking, Mmco, ParameterSets, PocType, Pps, RefListMod, SliceHeader, SliceKind, Sps,
};
use wisesip_h264::nal::NalIter;
use wisesip_h264::poc::PocState;

fn stream(name: &str) -> Stream {
    manifest()
        .into_iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("{name} is not in the manifest"))
}

#[test]
fn the_sps_of_nl1_sony_d_parses_to_the_profile_level_size_and_poc_type_of_its_jm_trace() {
    let stream = stream("NL1_Sony_D");
    let bytes = std::fs::read(stream.bitstream_path()).expect("NL1_Sony_D bitstream");
    let nal = NalIter::new(&bytes)
        .find(|n| n.nal_unit_type() == 7)
        .expect("an SPS NAL unit");
    let sps = Sps::parse(&nal.rbsp()).expect("the SPS parses");
    // Values read from .cache/h264-conformance/NL1_Sony_D/trace_dec.txt lines 5-25:
    // profile_idc 66, level_idc 12, pic_width_in_mbs_minus1 10, pic_height_in_map_units_minus1 8,
    // pic_order_cnt_type 0.
    assert_eq!(sps.profile_idc, 66);
    assert_eq!(sps.level_idc, 12);
    assert_eq!((sps.width(), sps.height()), (176, 144));
    assert!(matches!(sps.poc_type, PocType::Lsb { .. }));
}

/// What our parse says, in the order and with the names JM prints them. A `None` or empty field is simply
/// not listed, as JM does not print syntax elements that are not present in the bitstream.
type Fields = Vec<(&'static str, i64)>;

fn sps_fields(sps: &Sps) -> Fields {
    let mut f: Fields = Vec::new();
    f.push(("profile_idc", sps.profile_idc.into()));
    for (i, name) in [
        "constrained_set0_flag",
        "constrained_set1_flag",
        "constrained_set2_flag",
        "constrained_set3_flag",
        "constrained_set4_flag",
        "constrained_set5_flag",
    ]
    .into_iter()
    .enumerate()
    {
        f.push((name, sps.constraint_set_flags[i].into()));
    }
    f.push(("reserved_zero_2bits", sps.reserved_zero_2bits.into()));
    f.push(("level_idc", sps.level_idc.into()));
    f.push(("seq_parameter_set_id", sps.seq_parameter_set_id.into()));
    f.push((
        "log2_max_frame_num_minus4",
        (sps.log2_max_frame_num - 4).into(),
    ));
    match &sps.poc_type {
        PocType::Lsb {
            log2_max_pic_order_cnt_lsb,
        } => {
            f.push(("pic_order_cnt_type", 0));
            f.push((
                "log2_max_pic_order_cnt_lsb_minus4",
                (log2_max_pic_order_cnt_lsb - 4).into(),
            ));
        }
        PocType::Cycle {
            delta_pic_order_always_zero,
            offset_for_non_ref_pic,
            offset_for_top_to_bottom_field,
            offset_for_ref_frame,
        } => {
            f.push(("pic_order_cnt_type", 1));
            f.push((
                "delta_pic_order_always_zero_flag",
                (*delta_pic_order_always_zero).into(),
            ));
            f.push(("offset_for_non_ref_pic", (*offset_for_non_ref_pic).into()));
            f.push((
                "offset_for_top_to_bottom_field",
                (*offset_for_top_to_bottom_field).into(),
            ));
            f.push((
                "num_ref_frames_in_pic_order_cnt_cycle",
                offset_for_ref_frame.len() as i64,
            ));
            for offset in offset_for_ref_frame {
                f.push(("offset_for_ref_frame", (*offset).into()));
            }
        }
        PocType::FrameNum => f.push(("pic_order_cnt_type", 2)),
    }
    f.push(("num_ref_frames", sps.num_ref_frames.into()));
    f.push((
        "gaps_in_frame_num_value_allowed_flag",
        sps.gaps_in_frame_num_value_allowed.into(),
    ));
    f.push(("pic_width_in_mbs_minus1", (sps.pic_width_in_mbs - 1).into()));
    f.push((
        "pic_height_in_map_units_minus1",
        (sps.pic_height_in_mbs - 1).into(),
    ));
    f.push(("frame_mbs_only_flag", 1));
    f.push(("direct_8x8_inference_flag", sps.direct_8x8_inference.into()));
    f.push(("frame_cropping_flag", sps.frame_crop.is_some().into()));
    if let Some(crop) = sps.frame_crop {
        f.push(("frame_crop_left_offset", crop.left.into()));
        f.push(("frame_crop_right_offset", crop.right.into()));
        f.push(("frame_crop_top_offset", crop.top.into()));
        f.push(("frame_crop_bottom_offset", crop.bottom.into()));
    }
    f.push((
        "vui_parameters_present_flag",
        sps.vui_parameters_present.into(),
    ));
    f
}

fn pps_fields(pps: &Pps) -> Fields {
    vec![
        ("pic_parameter_set_id", pps.pic_parameter_set_id.into()),
        ("seq_parameter_set_id", pps.seq_parameter_set_id.into()),
        (
            "entropy_coding_mode_flag",
            pps.entropy_coding_mode_flag.into(),
        ),
        (
            "bottom_field_pic_order_in_frame_present_flag",
            pps.bottom_field_pic_order_in_frame_present.into(),
        ),
        ("num_slice_groups_minus1", 0),
        (
            "num_ref_idx_l0_default_active_minus1",
            (pps.num_ref_idx_l0_default_active - 1).into(),
        ),
        (
            "num_ref_idx_l1_default_active_minus1",
            (pps.num_ref_idx_l1_default_active - 1).into(),
        ),
        ("weighted_pred_flag", pps.weighted_pred_flag.into()),
        ("weighted_bipred_idc", pps.weighted_bipred_idc.into()),
        ("pic_init_qp_minus26", (pps.pic_init_qp - 26).into()),
        ("pic_init_qs_minus26", (pps.pic_init_qs - 26).into()),
        ("chroma_qp_index_offset", pps.chroma_qp_index_offset.into()),
        (
            "deblocking_filter_control_present_flag",
            pps.deblocking_filter_control_present.into(),
        ),
        (
            "constrained_intra_pred_flag",
            pps.constrained_intra_pred.into(),
        ),
        (
            "redundant_pic_cnt_present_flag",
            pps.redundant_pic_cnt_present.into(),
        ),
    ]
}

fn slice_fields(h: &SliceHeader) -> Fields {
    let mut f: Fields = vec![
        ("first_mb_in_slice", h.first_mb_in_slice.into()),
        ("slice_type", h.slice_type_code.into()),
        ("pic_parameter_set_id", h.pic_parameter_set_id.into()),
        ("frame_num", h.frame_num.into()),
    ];
    if let Some(id) = h.idr_pic_id {
        f.push(("idr_pic_id", id.into()));
    }
    if let Some(lsb) = h.pic_order_cnt_lsb {
        f.push(("pic_order_cnt_lsb", lsb.into()));
    }
    if let Some(delta) = h.delta_pic_order_cnt_bottom {
        f.push(("delta_pic_order_cnt_bottom", delta.into()));
    }
    for delta in &h.delta_pic_order_cnt {
        f.push(("delta_pic_order_cnt", (*delta).into()));
    }
    if let Some(count) = h.redundant_pic_cnt {
        f.push(("redundant_pic_cnt", count.into()));
    }
    if let Some(over) = h.num_ref_idx_active_override {
        f.push(("num_ref_idx_override_flag", over.into()));
        if over {
            f.push((
                "num_ref_idx_l0_active_minus1",
                (h.num_ref_idx_l0_active - 1).into(),
            ));
        }
    }
    if h.kind() == SliceKind::P {
        f.push((
            "ref_pic_list_reordering_flag_l0",
            h.ref_pic_list_modification_l0.is_some().into(),
        ));
        for op in h.ref_pic_list_modification_l0.iter().flatten() {
            match op {
                RefListMod::Subtract {
                    abs_diff_pic_num_minus1,
                } => {
                    f.push(("modification_of_pic_nums_idc_l0", 0));
                    f.push((
                        "abs_diff_pic_num_minus1_l0",
                        (*abs_diff_pic_num_minus1).into(),
                    ));
                }
                RefListMod::Add {
                    abs_diff_pic_num_minus1,
                } => {
                    f.push(("modification_of_pic_nums_idc_l0", 1));
                    f.push((
                        "abs_diff_pic_num_minus1_l0",
                        (*abs_diff_pic_num_minus1).into(),
                    ));
                }
                RefListMod::LongTerm { long_term_pic_num } => {
                    f.push(("modification_of_pic_nums_idc_l0", 2));
                    f.push(("long_term_pic_idx_l0", (*long_term_pic_num).into()));
                }
            }
        }
        if h.ref_pic_list_modification_l0.is_some() {
            f.push(("modification_of_pic_nums_idc_l0", 3));
        }
    }
    match &h.dec_ref_pic_marking {
        None => {}
        Some(DecRefPicMarking::Idr {
            no_output_of_prior_pics,
            long_term_reference,
        }) => {
            f.push((
                "no_output_of_prior_pics_flag",
                (*no_output_of_prior_pics).into(),
            ));
            f.push(("long_term_reference_flag", (*long_term_reference).into()));
        }
        Some(DecRefPicMarking::SlidingWindow) => f.push(("adaptive_ref_pic_buffering_flag", 0)),
        Some(DecRefPicMarking::Adaptive(ops)) => {
            f.push(("adaptive_ref_pic_buffering_flag", 1));
            for op in ops {
                let (code, args): (i64, Vec<(&'static str, u32)>) = match *op {
                    Mmco::ShortTermUnused {
                        difference_of_pic_nums_minus1,
                    } => (
                        1,
                        vec![(
                            "difference_of_pic_nums_minus1",
                            difference_of_pic_nums_minus1,
                        )],
                    ),
                    Mmco::LongTermUnused { long_term_pic_num } => {
                        (2, vec![("long_term_pic_num", long_term_pic_num)])
                    }
                    Mmco::ShortToLongTerm {
                        difference_of_pic_nums_minus1,
                        long_term_frame_idx,
                    } => (
                        3,
                        vec![
                            (
                                "difference_of_pic_nums_minus1",
                                difference_of_pic_nums_minus1,
                            ),
                            ("long_term_frame_idx", long_term_frame_idx),
                        ],
                    ),
                    Mmco::MaxLongTermFrameIdx {
                        max_long_term_frame_idx_plus1,
                    } => (
                        4,
                        vec![("max_long_term_pic_idx_plus1", max_long_term_frame_idx_plus1)],
                    ),
                    Mmco::ClearAll => (5, vec![]),
                    Mmco::CurrentToLongTerm {
                        long_term_frame_idx,
                    } => (6, vec![("long_term_frame_idx", long_term_frame_idx)]),
                };
                f.push(("memory_management_control_operation", code));
                f.extend(args.into_iter().map(|(n, v)| (n, i64::from(v))));
            }
            f.push(("memory_management_control_operation", 0));
        }
    }
    f.push(("slice_qp_delta", h.slice_qp_delta.into()));
    if let Some(d) = &h.deblocking {
        f.push((
            "disable_deblocking_filter_idc",
            d.disable_deblocking_filter_idc.into(),
        ));
        if d.disable_deblocking_filter_idc != 1 {
            f.push((
                "slice_alpha_c0_offset_div2",
                d.slice_alpha_c0_offset_div2.into(),
            ));
            f.push(("slice_beta_offset_div2", d.slice_beta_offset_div2.into()));
        }
    }
    f
}

fn compare(what: &str, got: &Fields, trace: &[(String, i64)]) -> Result<(), String> {
    let got: Vec<(String, i64)> = got.iter().map(|(n, v)| (n.to_string(), *v)).collect();
    if got == trace {
        return Ok(());
    }
    let at = got
        .iter()
        .zip(trace)
        .position(|(a, b)| a != b)
        .unwrap_or(got.len().min(trace.len()));
    Err(format!(
        "{what}: first difference at field {at}: ours {:?}, JM {:?} ({} fields ours, {} JM)",
        got.get(at),
        trace.get(at),
        got.len(),
        trace.len()
    ))
}

/// Parses every NAL unit of the stream and compares it with the trace. Returns one message per difference.
fn check_stream(stream: &Stream) -> Vec<String> {
    let bytes = std::fs::read(stream.bitstream_path()).expect("bitstream");
    let header_trace = common::read_trace_headers(&stream.trace_path());
    let trace = header_trace.nals;
    let mut pictures: Vec<TracePicture> = Vec::new();
    let nals: Vec<_> = NalIter::new(&bytes).collect();
    let mut problems = Vec::new();
    let mut sets = ParameterSets::new();
    let mut poc = PocState::new();
    if nals.len() != trace.len() {
        problems.push(format!(
            "{} NAL units, JM traced {}",
            nals.len(),
            trace.len()
        ));
        return problems;
    }
    for (index, (nal, traced)) in nals.iter().zip(&trace).enumerate() {
        let what = format!("NAL {index} (type {})", nal.nal_unit_type());
        let result = match nal.nal_unit_type() {
            7 => Sps::parse(&nal.rbsp())
                .map_err(|e| format!("{what}: {e}"))
                .and_then(|sps| {
                    let same = compare(&what, &sps_fields(&sps), &traced.fields);
                    sets.insert_sps(sps);
                    same
                }),
            8 => Pps::parse(&nal.rbsp())
                .map_err(|e| format!("{what}: {e}"))
                .and_then(|pps| {
                    let same = compare(&what, &pps_fields(&pps), &traced.fields);
                    sets.insert_pps(pps);
                    same
                }),
            1 | 5 => SliceHeader::parse(nal.nal_unit_type(), nal.nal_ref_idc(), &nal.rbsp(), &sets)
                .map_err(|e| format!("{what}: {e}"))
                .and_then(|header| {
                    compare(&what, &slice_fields(&header), &traced.fields)?;
                    let (_, sps) = sets
                        .active_for(header.pic_parameter_set_id)
                        .map_err(|e| format!("{what}: {e}"))?;
                    let ours = poc
                        .picture_order_count(sps, &header)
                        .map_err(|e| format!("{what}: POC: {e}"))?;
                    if ours.new_picture {
                        pictures.push(TracePicture {
                            poc: ours.poc,
                            slices: 0,
                        });
                    }
                    pictures.last_mut().expect("a picture started").slices += 1;
                    Ok(())
                }),
            _ => Ok(()),
        };
        if let Err(message) = result {
            problems.push(message);
            return problems;
        }
    }
    if pictures != header_trace.pictures {
        let at = pictures
            .iter()
            .zip(&header_trace.pictures)
            .position(|(a, b)| a != b)
            .unwrap_or(pictures.len().min(header_trace.pictures.len()));
        problems.push(format!(
            "pictures differ at picture {at}: ours {:?}, JM {:?} ({} pictures ours, {} JM)",
            pictures.get(at),
            header_trace.pictures.get(at),
            pictures.len(),
            header_trace.pictures.len()
        ));
    }
    problems
}

#[test]
fn every_manifest_stream_parses_to_the_fields_of_its_jm_trace() {
    let streams = manifest();
    assert!(
        streams.len() >= 29,
        "the frozen manifest shrank to {} streams",
        streams.len()
    );
    let failures: Vec<String> = streams
        .iter()
        .flat_map(|stream| {
            check_stream(stream)
                .into_iter()
                .map(|p| format!("{}: {p}", stream.name))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} streams differ from JM:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ---------------------------------------------------------------------------------------------------------
// Constructed headers: parameter-set activation, rejected syntax, hostile input and the POC rules the corpus
// does not reach. Expected values are worked by hand from H.264 clauses 7.3 and 8.2.1.
// ---------------------------------------------------------------------------------------------------------

use common::BitWriter;
use wisesip_h264::headers::HeaderError;

/// An SPS RBSP: profile 66, 4:2:0 progressive, `width` x `height` macroblocks, `log2_max_frame_num` bits of
/// frame_num, and the given POC syntax (already written, from `pic_order_cnt_type` on).
fn sps_rbsp(
    id: u32,
    log2_max_frame_num: u32,
    poc: impl FnOnce(&mut BitWriter),
    width: u32,
    height: u32,
) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.bits(66, 8);
    w.bits(0b01_0000, 6); // constraint_set1_flag
    w.bits(0, 2);
    w.bits(30, 8); // level_idc
    w.ue(id);
    w.ue(log2_max_frame_num - 4);
    poc(&mut w);
    w.ue(1); // num_ref_frames
    w.flag(false); // gaps_in_frame_num_value_allowed_flag
    w.ue(width - 1);
    w.ue(height - 1);
    w.flag(true); // frame_mbs_only_flag
    w.flag(true); // direct_8x8_inference_flag
    w.flag(false); // frame_cropping_flag
    w.flag(false); // vui_parameters_present_flag
    w.finish()
}

fn poc_type_0(log2_max_lsb: u32) -> impl FnOnce(&mut BitWriter) {
    move |w| {
        w.ue(0);
        w.ue(log2_max_lsb - 4);
    }
}

fn poc_type_1(non_ref: i32, cycle: &[i32]) -> impl FnOnce(&mut BitWriter) {
    let cycle = cycle.to_vec();
    move |w| {
        w.ue(1);
        w.flag(true); // delta_pic_order_always_zero_flag
        w.se(non_ref);
        w.se(0); // offset_for_top_to_bottom_field
        w.ue(cycle.len() as u32);
        for offset in cycle {
            w.se(offset);
        }
    }
}

fn poc_type_2(w: &mut BitWriter) {
    w.ue(2);
}

/// A PPS RBSP with the given default `num_ref_idx_l0_active` and no deblocking control.
fn pps_rbsp(id: u32, sps_id: u32, l0_default_active: u32) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.ue(id);
    w.ue(sps_id);
    w.flag(false); // entropy_coding_mode_flag
    w.flag(false); // bottom_field_pic_order_in_frame_present_flag
    w.ue(0); // num_slice_groups_minus1
    w.ue(l0_default_active - 1);
    w.ue(0);
    w.flag(false); // weighted_pred_flag
    w.bits(0, 2);
    w.se(0);
    w.se(0);
    w.se(0);
    w.flag(false); // deblocking_filter_control_present_flag
    w.flag(false); // constrained_intra_pred_flag
    w.flag(false); // redundant_pic_cnt_present_flag
    w.finish()
}

/// What a slice header of these tests says; the frame_num width is the SPS's.
struct Slice {
    first_mb: u32,
    slice_type: u32,
    pps_id: u32,
    frame_num: u32,
    log2_max_frame_num: u32,
    idr: bool,
    ref_idc: u8,
    /// pic_order_cnt_lsb (type 0 SPS), else none.
    lsb: Option<(u32, u32)>,
    mmco5: bool,
}

impl Slice {
    fn p(frame_num: u32) -> Slice {
        Slice {
            first_mb: 0,
            slice_type: 0,
            pps_id: 0,
            frame_num,
            log2_max_frame_num: 4,
            idr: false,
            ref_idc: 1,
            lsb: None,
            mmco5: false,
        }
    }

    fn idr() -> Slice {
        Slice {
            slice_type: 2,
            idr: true,
            ..Slice::p(0)
        }
    }

    fn nal_unit_type(&self) -> u8 {
        if self.idr { 5 } else { 1 }
    }

    fn rbsp(&self) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.ue(self.first_mb);
        w.ue(self.slice_type);
        w.ue(self.pps_id);
        w.bits(self.frame_num, self.log2_max_frame_num);
        if self.idr {
            w.ue(0); // idr_pic_id
        }
        if let Some((lsb, bits)) = self.lsb {
            w.bits(lsb, bits);
        }
        if self.slice_type.is_multiple_of(5) {
            w.flag(false); // num_ref_idx_active_override_flag
            w.flag(false); // ref_pic_list_modification_flag_l0
        }
        if self.ref_idc != 0 {
            if self.idr {
                w.flag(false);
                w.flag(false);
            } else if self.mmco5 {
                w.flag(true);
                w.ue(5);
                w.ue(0);
            } else {
                w.flag(false);
            }
        }
        w.se(0); // slice_qp_delta
        w.finish()
    }

    fn parse(&self, sets: &ParameterSets) -> Result<SliceHeader, HeaderError> {
        SliceHeader::parse(self.nal_unit_type(), self.ref_idc, &self.rbsp(), sets)
    }
}

fn sets_with(sps: Vec<u8>, pps: &[Vec<u8>]) -> ParameterSets {
    let mut sets = ParameterSets::new();
    sets.insert_sps(Sps::parse(&sps).expect("test SPS parses"));
    for pps in pps {
        sets.insert_pps(Pps::parse(pps).expect("test PPS parses"));
    }
    sets
}

#[test]
fn a_slice_is_parsed_against_the_pps_it_names_and_a_resent_pps_replaces_the_old_one() {
    let sps = sps_rbsp(0, 4, poc_type_2, 11, 9);
    let mut sets = sets_with(sps, &[pps_rbsp(0, 0, 1), pps_rbsp(1, 0, 3)]);
    let on = |sets: &ParameterSets, pps_id| {
        Slice {
            pps_id,
            ..Slice::p(1)
        }
        .parse(sets)
        .expect("slice parses")
        .num_ref_idx_l0_active
    };
    assert_eq!((on(&sets, 0), on(&sets, 1)), (1, 3));
    sets.insert_pps(Pps::parse(&pps_rbsp(1, 0, 5)).expect("PPS parses"));
    assert_eq!((on(&sets, 0), on(&sets, 1)), (1, 5));
}

#[test]
fn a_slice_naming_a_parameter_set_that_never_arrived_is_an_error() {
    let sets = sets_with(
        sps_rbsp(0, 4, poc_type_2, 11, 9),
        &[pps_rbsp(0, 0, 1), pps_rbsp(3, 7, 1)],
    );
    assert_eq!(
        Slice {
            pps_id: 2,
            ..Slice::p(1)
        }
        .parse(&sets),
        Err(HeaderError::MissingParameterSet { kind: "PPS", id: 2 })
    );
    assert_eq!(
        Slice {
            pps_id: 3,
            ..Slice::p(1)
        }
        .parse(&sets),
        Err(HeaderError::MissingParameterSet { kind: "SPS", id: 7 })
    );
}

#[test]
fn a_resent_sps_changes_what_a_slice_may_say() {
    // first_mb_in_slice 50 is inside 11 x 9 macroblocks, outside 5 x 5.
    let mut sets = sets_with(sps_rbsp(0, 4, poc_type_2, 11, 9), &[pps_rbsp(0, 0, 1)]);
    let slice = Slice {
        first_mb: 50,
        ..Slice::p(1)
    };
    assert!(slice.parse(&sets).is_ok());
    sets.insert_sps(Sps::parse(&sps_rbsp(0, 4, poc_type_2, 5, 5)).expect("SPS parses"));
    assert_eq!(
        slice.parse(&sets),
        Err(HeaderError::OutOfRange("first_mb_in_slice"))
    );
}

#[test]
fn syntax_outside_constrained_baseline_is_rejected_by_name_not_misparsed() {
    let sets = sets_with(sps_rbsp(0, 4, poc_type_2, 11, 9), &[pps_rbsp(0, 0, 1)]);
    // B slice
    assert_eq!(
        Slice {
            slice_type: 1,
            ..Slice::p(1)
        }
        .parse(&sets),
        Err(HeaderError::Unsupported("B slice"))
    );
    // High profile SPS
    let mut high = sps_rbsp(0, 4, poc_type_2, 11, 9);
    high[0] = 100;
    assert_eq!(
        Sps::parse(&high),
        Err(HeaderError::Unsupported("high-profile SPS"))
    );
    // Slice groups
    let mut w = BitWriter::new();
    w.ue(0);
    w.ue(0);
    w.flag(false);
    w.flag(false);
    w.ue(1); // num_slice_groups_minus1
    assert_eq!(
        Pps::parse(&w.finish()),
        Err(HeaderError::Unsupported("slice groups (FMO)"))
    );
    // A parameter-set NAL type is not a slice
    assert_eq!(
        SliceHeader::parse(7, 1, &[0x80], &sets),
        Err(HeaderError::WrongNalUnitType(7))
    );
}

#[test]
fn every_truncation_of_every_header_is_an_error_not_a_panic() {
    let sps = sps_rbsp(0, 4, poc_type_1(-1, &[2, 3]), 11, 9);
    let pps = pps_rbsp(0, 0, 2);
    let sets = sets_with(sps.clone(), std::slice::from_ref(&pps));
    let slice = Slice {
        mmco5: true,
        ..Slice::p(3)
    }
    .rbsp();
    for len in 0..sps.len().saturating_sub(1) {
        assert!(
            Sps::parse(&sps[..len]).is_err(),
            "SPS cut to {len} bytes parsed"
        );
    }
    for len in 0..pps.len().saturating_sub(1) {
        assert!(
            Pps::parse(&pps[..len]).is_err(),
            "PPS cut to {len} bytes parsed"
        );
    }
    for len in 0..slice.len().saturating_sub(1) {
        assert!(
            SliceHeader::parse(1, 1, &slice[..len], &sets).is_err(),
            "slice cut to {len} bytes parsed"
        );
    }
}

#[test]
fn out_of_range_and_overlong_exp_golomb_fields_are_errors() {
    let mut w = BitWriter::new();
    w.bits(66, 8);
    w.bits(0, 8);
    w.bits(30, 8);
    w.ue(0);
    w.ue(13); // log2_max_frame_num_minus4 above 12
    assert_eq!(
        Sps::parse(&w.finish()),
        Err(HeaderError::OutOfRange("log2_max_frame_num_minus4"))
    );
    let mut w = BitWriter::new();
    w.bits(0, 32);
    w.bits(0, 1); // 33 leading zeros where seq_parameter_set_id should start
    assert_eq!(Pps::parse(&w.finish()), Err(HeaderError::ExpGolombOverflow));
}

fn poc_of(state: &mut PocState, sps: &Sps, header: &SliceHeader) -> (i32, bool) {
    let result = state.picture_order_count(sps, header).expect("POC derives");
    (result.poc, result.new_picture)
}

#[test]
fn poc_type_2_numbers_reference_pictures_2n_and_non_reference_pictures_2n_minus_1() {
    // MaxFrameNum 16. IDR, ref fn 1, non-ref fn 2, ref fn 2, ref fn 15, then fn 0 after the wrap.
    let sets = sets_with(sps_rbsp(0, 4, poc_type_2, 11, 9), &[pps_rbsp(0, 0, 1)]);
    let sps = sets.sps(0).expect("SPS 0");
    let mut state = PocState::new();
    let mut next =
        |slice: Slice| poc_of(&mut state, sps, &slice.parse(&sets).expect("slice parses")).0;
    assert_eq!(next(Slice::idr()), 0);
    assert_eq!(next(Slice::p(1)), 2);
    assert_eq!(
        next(Slice {
            ref_idc: 0,
            ..Slice::p(2)
        }),
        3
    );
    assert_eq!(next(Slice::p(2)), 4);
    assert_eq!(next(Slice::p(15)), 30);
    assert_eq!(next(Slice::p(0)), 32); // FrameNumOffset is now 16
}

#[test]
fn poc_type_1_adds_the_cycle_sum_per_wrap_and_the_non_reference_offset() {
    // Cycle of one reference frame with offset 2; non-reference offset -1; delta_pic_order_always_zero.
    let sets = sets_with(
        sps_rbsp(0, 4, poc_type_1(-1, &[2]), 11, 9),
        &[pps_rbsp(0, 0, 1)],
    );
    let sps = sets.sps(0).expect("SPS 0");
    let mut state = PocState::new();
    let mut next =
        |slice: Slice| poc_of(&mut state, sps, &slice.parse(&sets).expect("slice parses")).0;
    assert_eq!(next(Slice::idr()), 0);
    assert_eq!(next(Slice::p(1)), 2); // absFrameNum 1: 0 cycles, in-cycle sum 2
    assert_eq!(
        next(Slice {
            ref_idc: 0,
            ..Slice::p(2)
        }),
        1
    ); // absFrameNum 1: 2, plus -1
    assert_eq!(next(Slice::p(2)), 4); // absFrameNum 2: one full cycle (2) plus 2
    assert_eq!(next(Slice::p(3)), 6);
}

#[test]
fn poc_type_0_carries_the_msb_across_an_lsb_wrap() {
    // log2_max_pic_order_cnt_lsb 4, so MaxLsb 16: lsb 0, 6, 12, then 2 is 18.
    let sets = sets_with(sps_rbsp(0, 4, poc_type_0(4), 11, 9), &[pps_rbsp(0, 0, 1)]);
    let sps = sets.sps(0).expect("SPS 0");
    let mut state = PocState::new();
    let mut next =
        |slice: Slice| poc_of(&mut state, sps, &slice.parse(&sets).expect("slice parses")).0;
    assert_eq!(
        next(Slice {
            lsb: Some((0, 4)),
            ..Slice::idr()
        }),
        0
    );
    assert_eq!(
        next(Slice {
            lsb: Some((6, 4)),
            ..Slice::p(1)
        }),
        6
    );
    assert_eq!(
        next(Slice {
            lsb: Some((12, 4)),
            ..Slice::p(2)
        }),
        12
    );
    assert_eq!(
        next(Slice {
            lsb: Some((2, 4)),
            ..Slice::p(3)
        }),
        18
    );
}

#[test]
fn poc_type_0_restarts_from_zero_after_memory_management_control_operation_5() {
    // MaxLsb 32. lsb 10 carries mmco 5: afterwards prevMsb and prevLsb are 0 (the picture's top POC minus its
    // own POC), so lsb 20 is 20 - 0 > MaxLsb/2 and takes msb -32, giving -12. Without the reset it would be 20.
    let sets = sets_with(sps_rbsp(0, 4, poc_type_0(5), 11, 9), &[pps_rbsp(0, 0, 1)]);
    let sps = sets.sps(0).expect("SPS 0");
    let mut state = PocState::new();
    let mut next =
        |slice: Slice| poc_of(&mut state, sps, &slice.parse(&sets).expect("slice parses")).0;
    assert_eq!(
        next(Slice {
            lsb: Some((0, 5)),
            ..Slice::idr()
        }),
        0
    );
    assert_eq!(
        next(Slice {
            lsb: Some((10, 5)),
            mmco5: true,
            ..Slice::p(1)
        }),
        10
    );
    assert_eq!(
        next(Slice {
            lsb: Some((20, 5)),
            ..Slice::p(1)
        }),
        -12
    );
}

#[test]
fn slices_of_one_picture_share_its_poc_and_only_the_first_starts_it() {
    let sets = sets_with(sps_rbsp(0, 4, poc_type_2, 11, 9), &[pps_rbsp(0, 0, 1)]);
    let sps = sets.sps(0).expect("SPS 0");
    let mut state = PocState::new();
    let mut next =
        |slice: Slice| poc_of(&mut state, sps, &slice.parse(&sets).expect("slice parses"));
    assert_eq!(next(Slice::idr()), (0, true));
    assert_eq!(
        next(Slice {
            first_mb: 10,
            ..Slice::idr()
        }),
        (0, false)
    );
    assert_eq!(next(Slice::p(1)), (2, true));
    assert_eq!(
        next(Slice {
            first_mb: 10,
            ..Slice::p(1)
        }),
        (2, false)
    );
    assert_eq!(
        next(Slice {
            first_mb: 20,
            ..Slice::p(1)
        }),
        (2, false)
    );
    assert_eq!(next(Slice::p(2)), (4, true));
}
