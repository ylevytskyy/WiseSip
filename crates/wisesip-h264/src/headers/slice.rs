//! Slice header (clause 7.3.3).

use super::{HeaderError, ParameterSets, bounded, bounded_signed};
use crate::bits::BitReader;
use crate::headers::{PocType, Pps, Sps};

/// `slice_type` modulo 5, for the slice types Constrained Baseline uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliceKind {
    P,
    I,
}

/// One `ref_pic_list_modification` operation (`modification_of_pic_nums_idc` 0 to 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefListMod {
    /// idc 0: subtract `abs_diff_pic_num_minus1 + 1` from the predicted picture number.
    Subtract { abs_diff_pic_num_minus1: u32 },
    /// idc 1: add `abs_diff_pic_num_minus1 + 1`.
    Add { abs_diff_pic_num_minus1: u32 },
    /// idc 2: pick the long-term picture `long_term_pic_num`.
    LongTerm { long_term_pic_num: u32 },
}

/// One memory management control operation (1 to 6; 0 ends the list and is not stored).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mmco {
    ShortTermUnused {
        difference_of_pic_nums_minus1: u32,
    },
    LongTermUnused {
        long_term_pic_num: u32,
    },
    ShortToLongTerm {
        difference_of_pic_nums_minus1: u32,
        long_term_frame_idx: u32,
    },
    MaxLongTermFrameIdx {
        max_long_term_frame_idx_plus1: u32,
    },
    ClearAll,
    CurrentToLongTerm {
        long_term_frame_idx: u32,
    },
}

/// `dec_ref_pic_marking`, present when `nal_ref_idc` is not 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecRefPicMarking {
    Idr {
        no_output_of_prior_pics: bool,
        long_term_reference: bool,
    },
    SlidingWindow,
    Adaptive(Vec<Mmco>),
}

/// Deblocking control, present when the PPS has `deblocking_filter_control_present_flag`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deblocking {
    pub disable_deblocking_filter_idc: u32,
    /// 0 when `disable_deblocking_filter_idc` is 1 (not sent).
    pub slice_alpha_c0_offset_div2: i32,
    pub slice_beta_offset_div2: i32,
}

/// A slice header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SliceHeader {
    pub nal_unit_type: u8,
    pub nal_ref_idc: u8,
    pub first_mb_in_slice: u32,
    /// The raw `slice_type`, 0 to 9.
    pub slice_type_code: u32,
    pub pic_parameter_set_id: u32,
    pub frame_num: u32,
    pub idr_pic_id: Option<u32>,
    pub pic_order_cnt_lsb: Option<u32>,
    pub delta_pic_order_cnt_bottom: Option<i32>,
    /// `delta_pic_order_cnt[0]` and `[1]` as sent: empty, one or two entries.
    pub delta_pic_order_cnt: Vec<i32>,
    pub redundant_pic_cnt: Option<u32>,
    /// `num_ref_idx_active_override_flag`; `None` for I slices.
    pub num_ref_idx_active_override: Option<bool>,
    /// Effective `num_ref_idx_l0_active_minus1 + 1`; 0 for I slices.
    pub num_ref_idx_l0_active: u32,
    /// `Some` (possibly empty) when `ref_pic_list_modification_flag_l0` is 1; `None` when it is 0 or the
    /// slice is an I slice.
    pub ref_pic_list_modification_l0: Option<Vec<RefListMod>>,
    pub dec_ref_pic_marking: Option<DecRefPicMarking>,
    pub slice_qp_delta: i32,
    pub deblocking: Option<Deblocking>,
    /// Bit position in the RBSP where `slice_data()` starts, that is, where the header ended.
    pub slice_data_bit_offset: usize,
}

impl SliceHeader {
    /// Parses the slice header of a coded slice NAL unit (type 1 or 5) against the parameter sets held now.
    /// `rbsp` is the NAL payload after the header byte, emulation prevention removed.
    pub fn parse(
        nal_unit_type: u8,
        nal_ref_idc: u8,
        rbsp: &[u8],
        sets: &ParameterSets,
    ) -> Result<SliceHeader, HeaderError> {
        if nal_unit_type != 1 && nal_unit_type != 5 {
            return Err(HeaderError::WrongNalUnitType(nal_unit_type));
        }
        let idr = nal_unit_type == 5;
        let mut r = BitReader::new(rbsp);
        let first_mb_in_slice = r.read_ue()?;
        let slice_type_code = bounded(r.read_ue()?, 9, "slice_type")?;
        let kind = match slice_type_code % 5 {
            0 => SliceKind::P,
            2 => SliceKind::I,
            1 => return Err(HeaderError::Unsupported("B slice")),
            _ => return Err(HeaderError::Unsupported("SP or SI slice")),
        };
        let pic_parameter_set_id = bounded(r.read_ue()?, 255, "pic_parameter_set_id")?;
        let (pps, sps): (&Pps, &Sps) = sets.active_for(pic_parameter_set_id)?;
        if pps.entropy_coding_mode_flag {
            return Err(HeaderError::Unsupported("CABAC"));
        }
        if first_mb_in_slice >= sps.pic_width_in_mbs * sps.pic_height_in_mbs {
            return Err(HeaderError::OutOfRange("first_mb_in_slice"));
        }
        let frame_num = r.read_bits(sps.log2_max_frame_num)?;
        let idr_pic_id = if idr {
            Some(bounded(r.read_ue()?, 65535, "idr_pic_id")?)
        } else {
            None
        };
        let mut pic_order_cnt_lsb = None;
        let mut delta_pic_order_cnt_bottom = None;
        let mut delta_pic_order_cnt = Vec::new();
        match &sps.poc_type {
            PocType::Lsb {
                log2_max_pic_order_cnt_lsb,
            } => {
                pic_order_cnt_lsb = Some(r.read_bits(*log2_max_pic_order_cnt_lsb)?);
                if pps.bottom_field_pic_order_in_frame_present {
                    delta_pic_order_cnt_bottom = Some(r.read_se()?);
                }
            }
            PocType::Cycle {
                delta_pic_order_always_zero: false,
                ..
            } => {
                delta_pic_order_cnt.push(r.read_se()?);
                if pps.bottom_field_pic_order_in_frame_present {
                    delta_pic_order_cnt.push(r.read_se()?);
                }
            }
            PocType::Cycle { .. } | PocType::FrameNum => {}
        }
        let redundant_pic_cnt = if pps.redundant_pic_cnt_present {
            Some(bounded(r.read_ue()?, 127, "redundant_pic_cnt")?)
        } else {
            None
        };
        let mut num_ref_idx_active_override = None;
        let mut num_ref_idx_l0_active = 0;
        let mut ref_pic_list_modification_l0 = None;
        if kind == SliceKind::P {
            let over = r.read_bit()?;
            num_ref_idx_active_override = Some(over);
            num_ref_idx_l0_active = if over {
                bounded(r.read_ue()?, 31, "num_ref_idx_l0_active_minus1")? + 1
            } else {
                pps.num_ref_idx_l0_default_active
            };
            if r.read_bit()? {
                let mut ops = Vec::new();
                loop {
                    match r.read_ue()? {
                        0 => ops.push(RefListMod::Subtract {
                            abs_diff_pic_num_minus1: r.read_ue()?,
                        }),
                        1 => ops.push(RefListMod::Add {
                            abs_diff_pic_num_minus1: r.read_ue()?,
                        }),
                        2 => ops.push(RefListMod::LongTerm {
                            long_term_pic_num: r.read_ue()?,
                        }),
                        3 => break,
                        _ => return Err(HeaderError::OutOfRange("modification_of_pic_nums_idc")),
                    }
                }
                ref_pic_list_modification_l0 = Some(ops);
            }
            if pps.weighted_pred_flag {
                return Err(HeaderError::Unsupported("weighted prediction"));
            }
        }
        let dec_ref_pic_marking = if nal_ref_idc != 0 {
            Some(if idr {
                DecRefPicMarking::Idr {
                    no_output_of_prior_pics: r.read_bit()?,
                    long_term_reference: r.read_bit()?,
                }
            } else if r.read_bit()? {
                let mut ops = Vec::new();
                loop {
                    ops.push(match r.read_ue()? {
                        0 => break,
                        1 => Mmco::ShortTermUnused {
                            difference_of_pic_nums_minus1: r.read_ue()?,
                        },
                        2 => Mmco::LongTermUnused {
                            long_term_pic_num: r.read_ue()?,
                        },
                        3 => Mmco::ShortToLongTerm {
                            difference_of_pic_nums_minus1: r.read_ue()?,
                            long_term_frame_idx: r.read_ue()?,
                        },
                        4 => Mmco::MaxLongTermFrameIdx {
                            max_long_term_frame_idx_plus1: r.read_ue()?,
                        },
                        5 => Mmco::ClearAll,
                        6 => Mmco::CurrentToLongTerm {
                            long_term_frame_idx: r.read_ue()?,
                        },
                        _ => {
                            return Err(HeaderError::OutOfRange(
                                "memory_management_control_operation",
                            ));
                        }
                    });
                }
                DecRefPicMarking::Adaptive(ops)
            } else {
                DecRefPicMarking::SlidingWindow
            })
        } else {
            None
        };
        let slice_qp_delta = r.read_se()?;
        // Checked in 64 bits: se(v) reaches +/-(2^31 - 1), so the i32 sum could overflow before the range check.
        if !(0..=51).contains(&(i64::from(pps.pic_init_qp) + i64::from(slice_qp_delta))) {
            return Err(HeaderError::OutOfRange("SliceQPY"));
        }
        let deblocking = if pps.deblocking_filter_control_present {
            let disable_deblocking_filter_idc =
                bounded(r.read_ue()?, 2, "disable_deblocking_filter_idc")?;
            let (alpha, beta) = if disable_deblocking_filter_idc != 1 {
                (
                    bounded_signed(r.read_se()?, -6, 6, "slice_alpha_c0_offset_div2")?,
                    bounded_signed(r.read_se()?, -6, 6, "slice_beta_offset_div2")?,
                )
            } else {
                (0, 0)
            };
            Some(Deblocking {
                disable_deblocking_filter_idc,
                slice_alpha_c0_offset_div2: alpha,
                slice_beta_offset_div2: beta,
            })
        } else {
            None
        };
        Ok(SliceHeader {
            nal_unit_type,
            nal_ref_idc,
            first_mb_in_slice,
            slice_type_code,
            pic_parameter_set_id,
            frame_num,
            idr_pic_id,
            pic_order_cnt_lsb,
            delta_pic_order_cnt_bottom,
            delta_pic_order_cnt,
            redundant_pic_cnt,
            num_ref_idx_active_override,
            num_ref_idx_l0_active,
            ref_pic_list_modification_l0,
            dec_ref_pic_marking,
            slice_qp_delta,
            deblocking,
            slice_data_bit_offset: r.position(),
        })
    }

    pub fn is_idr(&self) -> bool {
        self.nal_unit_type == 5
    }

    pub fn kind(&self) -> SliceKind {
        if self.slice_type_code.is_multiple_of(5) {
            SliceKind::P
        } else {
            SliceKind::I
        }
    }
}
