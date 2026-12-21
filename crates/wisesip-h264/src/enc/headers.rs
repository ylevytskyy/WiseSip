//! Writers for the parameter sets and the slice header (clauses 7.3.2.1, 7.3.2.2 and 7.3.3) of the one
//! stream shape the encoder produces. Every value is fixed here; [`crate::headers`] reads them back.

use super::bitwriter::BitWriter;

/// `log2_max_frame_num_minus4 + 4`: frame numbers wrap at 256.
pub(crate) const LOG2_MAX_FRAME_NUM: u32 = 8;
/// `26 + pic_init_qp_minus26` of the PPS.
pub(crate) const PIC_INIT_QP: i32 = 26;
/// `chroma_qp_index_offset` of the PPS.
pub(crate) const CHROMA_QP_INDEX_OFFSET: i32 = 0;
/// `profile_idc` 66 (Baseline), `constraint_set0_flag` and `constraint_set1_flag` (Constrained Baseline),
/// `level_idc` 30: the first three bytes of the SPS and the SDP `profile-level-id`.
pub(crate) const PROFILE_LEVEL_ID: [u8; 3] = [0x42, 0xC0, 0x1E];

/// The SPS RBSP for a picture of `width_mbs` x `height_mbs` macroblocks.
pub(crate) fn sps_rbsp(width_mbs: u32, height_mbs: u32) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.put_bytes(&PROFILE_LEVEL_ID);
    w.put_ue(0); // seq_parameter_set_id
    w.put_ue(LOG2_MAX_FRAME_NUM - 4);
    w.put_ue(2); // pic_order_cnt_type: output order is decoding order
    w.put_ue(1); // max_num_ref_frames
    w.put_bit(false); // gaps_in_frame_num_value_allowed_flag
    w.put_ue(width_mbs - 1);
    w.put_ue(height_mbs - 1);
    w.put_bit(true); // frame_mbs_only_flag
    w.put_bit(true); // direct_8x8_inference_flag
    w.put_bit(false); // frame_cropping_flag
    w.put_bit(false); // vui_parameters_present_flag
    w.finish_rbsp()
}

/// The PPS RBSP.
pub(crate) fn pps_rbsp() -> Vec<u8> {
    let mut w = BitWriter::new();
    w.put_ue(0); // pic_parameter_set_id
    w.put_ue(0); // seq_parameter_set_id
    w.put_bit(false); // entropy_coding_mode_flag: CAVLC
    w.put_bit(false); // bottom_field_pic_order_in_frame_present_flag
    w.put_ue(0); // num_slice_groups_minus1
    w.put_ue(0); // num_ref_idx_l0_default_active_minus1
    w.put_ue(0); // num_ref_idx_l1_default_active_minus1
    w.put_bit(false); // weighted_pred_flag
    w.put_bits(0, 2); // weighted_bipred_idc
    w.put_se(PIC_INIT_QP - 26);
    w.put_se(0); // pic_init_qs_minus26
    w.put_se(CHROMA_QP_INDEX_OFFSET);
    w.put_bit(true); // deblocking_filter_control_present_flag
    w.put_bit(false); // constrained_intra_pred_flag
    w.put_bit(false); // redundant_pic_cnt_present_flag
    w.finish_rbsp()
}

/// Writes the slice header of the single slice of an IDR picture: an I slice covering the picture, loop
/// filter on with both offsets 0. `idr_pic_id` must differ between consecutive IDR pictures.
pub(crate) fn write_idr_slice_header(w: &mut BitWriter, idr_pic_id: u16, slice_qp: i32) {
    w.put_ue(0); // first_mb_in_slice
    w.put_ue(7); // slice_type: I, and every slice of the picture is
    w.put_ue(0); // pic_parameter_set_id
    w.put_bits(0, LOG2_MAX_FRAME_NUM); // frame_num
    w.put_ue(u32::from(idr_pic_id));
    w.put_bit(false); // no_output_of_prior_pics_flag
    w.put_bit(false); // long_term_reference_flag
    w.put_se(slice_qp - PIC_INIT_QP); // slice_qp_delta
    w.put_ue(0); // disable_deblocking_filter_idc
    w.put_se(0); // slice_alpha_c0_offset_div2
    w.put_se(0); // slice_beta_offset_div2
}

/// Writes the slice header of the single slice of a P picture: a P slice covering the picture that
/// predicts from the one picture before it (the default list of one reference, sliding-window marking),
/// loop filter on with both offsets 0. `frame_num` counts the pictures since the IDR picture, modulo
/// `2^LOG2_MAX_FRAME_NUM`.
pub(crate) fn write_p_slice_header(w: &mut BitWriter, frame_num: u32, slice_qp: i32) {
    w.put_ue(0); // first_mb_in_slice
    w.put_ue(5); // slice_type: P, and every slice of the picture is
    w.put_ue(0); // pic_parameter_set_id
    w.put_bits(frame_num, LOG2_MAX_FRAME_NUM);
    w.put_bit(false); // num_ref_idx_active_override_flag
    w.put_bit(false); // ref_pic_list_modification_flag_l0
    w.put_bit(false); // adaptive_ref_pic_marking_mode_flag
    w.put_se(slice_qp - PIC_INIT_QP); // slice_qp_delta
    w.put_ue(0); // disable_deblocking_filter_idc
    w.put_se(0); // slice_alpha_c0_offset_div2
    w.put_se(0); // slice_beta_offset_div2
}
