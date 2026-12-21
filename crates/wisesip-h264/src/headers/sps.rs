//! Sequence parameter set (clause 7.3.2.1.1).

use super::{HeaderError, bounded};
use crate::bits::BitReader;

/// How picture order count is derived (`pic_order_cnt_type`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PocType {
    /// Type 0: from `pic_order_cnt_lsb` in each slice header.
    Lsb { log2_max_pic_order_cnt_lsb: u32 },
    /// Type 1: from frame_num and a cycle of reference-frame offsets.
    Cycle {
        delta_pic_order_always_zero: bool,
        offset_for_non_ref_pic: i32,
        offset_for_top_to_bottom_field: i32,
        offset_for_ref_frame: Vec<i32>,
    },
    /// Type 2: from frame_num alone (output order equals decoding order).
    FrameNum,
}

/// `frame_crop_*_offset`, in crop units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameCrop {
    pub left: u32,
    pub right: u32,
    pub top: u32,
    pub bottom: u32,
}

/// `profile_idc` values whose SPS carries the high-profile extension (Table A-1 and Annex G/H).
const HIGH_PROFILES: [u32; 13] = [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135];

/// Largest width or height in macroblocks accepted (4096 pixels).
const MAX_DIMENSION_MBS: u32 = 256;
/// Largest frame area in macroblocks accepted (Table A-1 Level 5.2 MaxFS: 36,864 macroblocks).
const MAX_FRAME_MBS: u32 = 36_864;

/// A sequence parameter set. Only progressive 4:2:0 8-bit streams parse (`frame_mbs_only_flag` 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sps {
    pub profile_idc: u32,
    /// `constraint_set0_flag` to `constraint_set5_flag`, in that order.
    pub constraint_set_flags: [bool; 6],
    pub reserved_zero_2bits: u32,
    pub level_idc: u32,
    pub seq_parameter_set_id: u32,
    /// `log2_max_frame_num_minus4 + 4`.
    pub log2_max_frame_num: u32,
    pub poc_type: PocType,
    pub num_ref_frames: u32,
    pub gaps_in_frame_num_value_allowed: bool,
    pub pic_width_in_mbs: u32,
    /// Equals the height in macroblocks because `frame_mbs_only_flag` is 1.
    pub pic_height_in_mbs: u32,
    pub direct_8x8_inference: bool,
    pub frame_crop: Option<FrameCrop>,
    pub vui_parameters_present: bool,
    /// `max_num_reorder_frames` of the VUI `bitstream_restriction`, when the SPS carries one.
    pub max_num_reorder_frames: Option<u32>,
}

impl Sps {
    /// Parses an SPS RBSP (the NAL payload after the header byte, emulation prevention removed).
    /// Of the VUI, which ends the SPS, only `max_num_reorder_frames` is kept.
    pub fn parse(rbsp: &[u8]) -> Result<Sps, HeaderError> {
        let mut r = BitReader::new(rbsp);
        let profile_idc = r.read_bits(8)?;
        if HIGH_PROFILES.contains(&profile_idc) {
            // These add chroma_format_idc, bit depths and scaling lists before log2_max_frame_num.
            return Err(HeaderError::Unsupported("high-profile SPS"));
        }
        let mut constraint_set_flags = [false; 6];
        for flag in &mut constraint_set_flags {
            *flag = r.read_bit()?;
        }
        let reserved_zero_2bits = r.read_bits(2)?;
        let level_idc = r.read_bits(8)?;
        let seq_parameter_set_id = bounded(r.read_ue()?, 31, "seq_parameter_set_id")?;
        let log2_max_frame_num = bounded(r.read_ue()?, 12, "log2_max_frame_num_minus4")? + 4;
        let poc_type = match bounded(r.read_ue()?, 2, "pic_order_cnt_type")? {
            0 => PocType::Lsb {
                log2_max_pic_order_cnt_lsb: bounded(
                    r.read_ue()?,
                    12,
                    "log2_max_pic_order_cnt_lsb_minus4",
                )? + 4,
            },
            1 => {
                let delta_pic_order_always_zero = r.read_bit()?;
                let offset_for_non_ref_pic = r.read_se()?;
                let offset_for_top_to_bottom_field = r.read_se()?;
                let cycle_len =
                    bounded(r.read_ue()?, 255, "num_ref_frames_in_pic_order_cnt_cycle")?;
                let mut offset_for_ref_frame = Vec::with_capacity(cycle_len as usize);
                for _ in 0..cycle_len {
                    offset_for_ref_frame.push(r.read_se()?);
                }
                PocType::Cycle {
                    delta_pic_order_always_zero,
                    offset_for_non_ref_pic,
                    offset_for_top_to_bottom_field,
                    offset_for_ref_frame,
                }
            }
            _ => PocType::FrameNum,
        };
        let num_ref_frames = bounded(r.read_ue()?, 16, "num_ref_frames")?;
        let gaps_in_frame_num_value_allowed = r.read_bit()?;
        // Hostile-input guard (Level 5.2 MaxFS): bounds both single dimension and total macroblocks so
        // corrupt streams cannot allocate gigabytes per frame.
        let pic_width_in_mbs = bounded(
            r.read_ue()?,
            MAX_DIMENSION_MBS - 1,
            "pic_width_in_mbs_minus1",
        )? + 1;
        let pic_height_in_mbs = bounded(
            r.read_ue()?,
            MAX_DIMENSION_MBS - 1,
            "pic_height_in_map_units_minus1",
        )? + 1;
        if pic_width_in_mbs.saturating_mul(pic_height_in_mbs) > MAX_FRAME_MBS {
            return Err(HeaderError::OutOfRange("frame macroblock count"));
        }
        if !r.read_bit()? {
            return Err(HeaderError::Unsupported(
                "frame_mbs_only_flag 0 (interlace)",
            ));
        }
        let direct_8x8_inference = r.read_bit()?;
        let frame_crop = if r.read_bit()? {
            let crop = FrameCrop {
                left: r.read_ue()?,
                right: r.read_ue()?,
                top: r.read_ue()?,
                bottom: r.read_ue()?,
            };
            // 4:2:0 progressive: one crop unit is 2 luma samples in each direction.
            let horizontal = u64::from(crop.left) + u64::from(crop.right);
            let vertical = u64::from(crop.top) + u64::from(crop.bottom);
            if horizontal * 2 >= u64::from(pic_width_in_mbs) * 16
                || vertical * 2 >= u64::from(pic_height_in_mbs) * 16
            {
                return Err(HeaderError::OutOfRange("frame_crop offsets"));
            }
            Some(crop)
        } else {
            None
        };
        let vui_parameters_present = r.read_bit()?;
        let max_num_reorder_frames = if vui_parameters_present {
            vui_max_num_reorder_frames(&mut r)
        } else {
            None
        };
        Ok(Sps {
            profile_idc,
            constraint_set_flags,
            reserved_zero_2bits,
            level_idc,
            seq_parameter_set_id,
            log2_max_frame_num,
            poc_type,
            num_ref_frames,
            gaps_in_frame_num_value_allowed,
            pic_width_in_mbs,
            pic_height_in_mbs,
            direct_8x8_inference,
            frame_crop,
            vui_parameters_present,
            max_num_reorder_frames,
        })
    }

    pub fn width(&self) -> u32 {
        self.pic_width_in_mbs * 16
    }

    pub fn height(&self) -> u32 {
        self.pic_height_in_mbs * 16
    }

    pub fn max_frame_num(&self) -> u32 {
        1 << self.log2_max_frame_num
    }
}

/// `max_num_reorder_frames` of the VUI (Annex E.1.1) that follows `vui_parameters_present_flag`, when its
/// `bitstream_restriction` is present. A VUI that ends early or is malformed gives `None`: the SPS stays
/// valid, it just states no limit.
fn vui_max_num_reorder_frames(r: &mut BitReader<'_>) -> Option<u32> {
    read_vui(r).ok().flatten()
}

fn read_vui(r: &mut BitReader<'_>) -> Result<Option<u32>, HeaderError> {
    if r.read_bit()? {
        // aspect_ratio_idc 255 is Extended_SAR: sar_width and sar_height follow.
        if r.read_bits(8)? == 255 {
            r.read_bits(32)?;
        }
    }
    if r.read_bit()? {
        r.read_bit()?; // overscan_appropriate_flag
    }
    if r.read_bit()? {
        r.read_bits(4)?; // video_format, video_full_range_flag
        if r.read_bit()? {
            r.read_bits(24)?; // colour_primaries, transfer_characteristics, matrix_coefficients
        }
    }
    if r.read_bit()? {
        r.read_ue()?;
        r.read_ue()?; // chroma_sample_loc_type_top_field and bottom_field
    }
    if r.read_bit()? {
        r.read_bits(32)?; // num_units_in_tick
        r.read_bits(32)?; // time_scale
        r.read_bit()?; // fixed_frame_rate_flag
    }
    let nal_hrd = r.read_bit()?;
    if nal_hrd {
        skip_hrd(r)?;
    }
    let vcl_hrd = r.read_bit()?;
    if vcl_hrd {
        skip_hrd(r)?;
    }
    if nal_hrd || vcl_hrd {
        r.read_bit()?; // low_delay_hrd_flag
    }
    r.read_bit()?; // pic_struct_present_flag
    if !r.read_bit()? {
        return Ok(None);
    }
    r.read_bit()?; // motion_vectors_over_pic_boundaries_flag
    for _ in 0..4 {
        r.read_ue()?; // max_bytes_per_pic_denom .. log2_max_mv_length_vertical
    }
    Ok(Some(r.read_ue()?))
}

/// `hrd_parameters()` (Annex E.1.2), read past.
fn skip_hrd(r: &mut BitReader<'_>) -> Result<(), HeaderError> {
    let cpb_cnt = bounded(r.read_ue()?, 31, "cpb_cnt_minus1")? + 1;
    r.read_bits(8)?; // bit_rate_scale, cpb_size_scale
    for _ in 0..cpb_cnt {
        r.read_ue()?;
        r.read_ue()?;
        r.read_bit()?; // cbr_flag
    }
    r.read_bits(20)?; // the four delay and offset lengths
    Ok(())
}
