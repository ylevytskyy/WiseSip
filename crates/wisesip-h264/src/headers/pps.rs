//! Picture parameter set (clause 7.3.2.2).

use super::{HeaderError, bounded, bounded_signed};
use crate::bits::BitReader;

/// A picture parameter set. Slice groups (FMO) do not parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pps {
    pub pic_parameter_set_id: u32,
    pub seq_parameter_set_id: u32,
    pub entropy_coding_mode_flag: bool,
    pub bottom_field_pic_order_in_frame_present: bool,
    pub num_ref_idx_l0_default_active: u32,
    pub num_ref_idx_l1_default_active: u32,
    pub weighted_pred_flag: bool,
    pub weighted_bipred_idc: u32,
    /// `26 + pic_init_qp_minus26`.
    pub pic_init_qp: i32,
    /// `26 + pic_init_qs_minus26`.
    pub pic_init_qs: i32,
    pub chroma_qp_index_offset: i32,
    pub deblocking_filter_control_present: bool,
    pub constrained_intra_pred: bool,
    pub redundant_pic_cnt_present: bool,
}

impl Pps {
    /// Parses a PPS RBSP (the NAL payload after the header byte, emulation prevention removed). Syntax after
    /// `redundant_pic_cnt_present_flag` (the High-profile extension) is not read.
    pub fn parse(rbsp: &[u8]) -> Result<Pps, HeaderError> {
        let mut r = BitReader::new(rbsp);
        let pic_parameter_set_id = bounded(r.read_ue()?, 255, "pic_parameter_set_id")?;
        let seq_parameter_set_id = bounded(r.read_ue()?, 31, "seq_parameter_set_id")?;
        let entropy_coding_mode_flag = r.read_bit()?;
        let bottom_field_pic_order_in_frame_present = r.read_bit()?;
        if r.read_ue()? != 0 {
            return Err(HeaderError::Unsupported("slice groups (FMO)"));
        }
        let num_ref_idx_l0_default_active =
            bounded(r.read_ue()?, 31, "num_ref_idx_l0_default_active_minus1")? + 1;
        let num_ref_idx_l1_default_active =
            bounded(r.read_ue()?, 31, "num_ref_idx_l1_default_active_minus1")? + 1;
        let weighted_pred_flag = r.read_bit()?;
        let weighted_bipred_idc = r.read_bits(2)?;
        let pic_init_qp = 26 + bounded_signed(r.read_se()?, -26, 25, "pic_init_qp_minus26")?;
        let pic_init_qs = 26 + bounded_signed(r.read_se()?, -26, 25, "pic_init_qs_minus26")?;
        let chroma_qp_index_offset =
            bounded_signed(r.read_se()?, -12, 12, "chroma_qp_index_offset")?;
        let deblocking_filter_control_present = r.read_bit()?;
        let constrained_intra_pred = r.read_bit()?;
        let redundant_pic_cnt_present = r.read_bit()?;
        Ok(Pps {
            pic_parameter_set_id,
            seq_parameter_set_id,
            entropy_coding_mode_flag,
            bottom_field_pic_order_in_frame_present,
            num_ref_idx_l0_default_active,
            num_ref_idx_l1_default_active,
            weighted_pred_flag,
            weighted_bipred_idc,
            pic_init_qp,
            pic_init_qs,
            chroma_qp_index_offset,
            deblocking_filter_control_present,
            constrained_intra_pred,
            redundant_pic_cnt_present,
        })
    }
}
