//! Picture order count (clause 8.2.1), frames only.

use crate::headers::{DecRefPicMarking, HeaderError, Mmco, PocType, SliceHeader, Sps};

/// What the derivation remembers about the previous picture.
#[derive(Debug, Clone, Copy, Default)]
struct Previous {
    /// `prevPicOrderCntMsb` and `prevPicOrderCntLsb`: the previous reference picture (type 0).
    poc_msb: i64,
    poc_lsb: i64,
    /// `prevFrameNumOffset` and `prevFrameNum`: the previous picture (types 1 and 2).
    frame_num_offset: i64,
    frame_num: i64,
}

/// The picture being decoded: its first slice header, its POC, and the state it leaves behind.
#[derive(Debug, Clone)]
struct Current {
    first_slice: SliceHeader,
    poc: i32,
    leaves: Previous,
}

/// The result for one slice: the picture's POC, and whether this slice begins that picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PicturePoc {
    pub poc: i32,
    pub new_picture: bool,
}

/// Derives the POC of each picture from its slice headers, in decoding order.
#[derive(Debug, Clone, Default)]
pub struct PocState {
    previous: Previous,
    current: Option<Current>,
}

impl PocState {
    pub fn new() -> Self {
        Self::default()
    }

    /// The POC of the picture this slice belongs to. Call it for every slice in decoding order: the first
    /// slice of a new picture (clause 7.4.1.2.4) derives it, later slices of that picture get the same value.
    pub fn picture_order_count(
        &mut self,
        sps: &Sps,
        header: &SliceHeader,
    ) -> Result<PicturePoc, HeaderError> {
        if let Some(current) = &self.current
            && !starts_new_picture(&current.first_slice, header)
        {
            return Ok(PicturePoc {
                poc: current.poc,
                new_picture: false,
            });
        }
        if let Some(finished) = self.current.take() {
            self.previous = finished.leaves;
        }
        let (poc, leaves) = derive(&self.previous, sps, header)?;
        self.current = Some(Current {
            first_slice: header.clone(),
            poc,
            leaves,
        });
        Ok(PicturePoc {
            poc,
            new_picture: true,
        })
    }
}

/// Clause 7.4.1.2.4: does `next` begin a different picture from the one `first` began?
fn starts_new_picture(first: &SliceHeader, next: &SliceHeader) -> bool {
    first.frame_num != next.frame_num
        || first.pic_parameter_set_id != next.pic_parameter_set_id
        || (first.nal_ref_idc != next.nal_ref_idc
            && (first.nal_ref_idc == 0 || next.nal_ref_idc == 0))
        || first.pic_order_cnt_lsb != next.pic_order_cnt_lsb
        || first.delta_pic_order_cnt_bottom != next.delta_pic_order_cnt_bottom
        || first.delta_pic_order_cnt != next.delta_pic_order_cnt
        || first.is_idr() != next.is_idr()
        || first.idr_pic_id != next.idr_pic_id
}

fn has_mmco5(header: &SliceHeader) -> bool {
    matches!(&header.dec_ref_pic_marking,
        Some(DecRefPicMarking::Adaptive(ops)) if ops.contains(&Mmco::ClearAll))
}

fn narrow(value: i64) -> Result<i32, HeaderError> {
    i32::try_from(value).map_err(|_| HeaderError::OutOfRange("picture order count"))
}

/// The POC of a frame whose first slice is `header`, and the state it leaves for the next picture.
fn derive(
    previous: &Previous,
    sps: &Sps,
    header: &SliceHeader,
) -> Result<(i32, Previous), HeaderError> {
    let idr = header.is_idr();
    let reference = header.nal_ref_idc != 0;
    let mmco5 = has_mmco5(header);
    let frame_num = i64::from(header.frame_num);
    let mut leaves = *previous;

    // Clause 8.2.1.2 and 8.2.1.3: FrameNumOffset, shared by types 1 and 2.
    let frame_num_offset = if idr {
        0
    } else if previous.frame_num > frame_num {
        previous
            .frame_num_offset
            .saturating_add(i64::from(sps.max_frame_num()))
    } else {
        previous.frame_num_offset
    };
    // A picture with memory_management_control_operation 5 is treated as frame_num 0 afterwards.
    leaves.frame_num_offset = if mmco5 { 0 } else { frame_num_offset };
    leaves.frame_num = if mmco5 { 0 } else { frame_num };

    let (top, bottom) = match &sps.poc_type {
        PocType::Lsb {
            log2_max_pic_order_cnt_lsb,
        } => {
            let max_lsb = 1i64 << log2_max_pic_order_cnt_lsb;
            let lsb = i64::from(header.pic_order_cnt_lsb.unwrap_or(0));
            let (prev_msb, prev_lsb) = if idr {
                (0, 0)
            } else {
                (previous.poc_msb, previous.poc_lsb)
            };
            let msb = if lsb < prev_lsb && prev_lsb - lsb >= max_lsb / 2 {
                prev_msb.saturating_add(max_lsb)
            } else if lsb > prev_lsb && lsb - prev_lsb > max_lsb / 2 {
                prev_msb.saturating_sub(max_lsb)
            } else {
                prev_msb
            };
            let top = msb.saturating_add(lsb);
            let bottom =
                top.saturating_add(i64::from(header.delta_pic_order_cnt_bottom.unwrap_or(0)));
            if reference {
                if mmco5 {
                    leaves.poc_msb = 0;
                    leaves.poc_lsb = top.saturating_sub(top.min(bottom));
                } else {
                    leaves.poc_msb = msb;
                    leaves.poc_lsb = lsb;
                }
            }
            (top, bottom)
        }
        PocType::Cycle {
            offset_for_non_ref_pic,
            offset_for_top_to_bottom_field,
            offset_for_ref_frame,
            ..
        } => {
            let cycle_len = offset_for_ref_frame.len() as i64;
            let mut abs_frame_num = if cycle_len != 0 {
                frame_num_offset.saturating_add(frame_num)
            } else {
                0
            };
            if !reference && abs_frame_num > 0 {
                abs_frame_num -= 1;
            }
            let mut expected = 0i64;
            if abs_frame_num > 0 {
                let cycle_count = (abs_frame_num - 1) / cycle_len;
                let in_cycle = ((abs_frame_num - 1) % cycle_len) as usize;
                let delta_per_cycle: i64 = offset_for_ref_frame
                    .iter()
                    .fold(0i64, |acc, &o| acc.saturating_add(i64::from(o)));
                expected = cycle_count.saturating_mul(delta_per_cycle);
                let in_cycle_sum = offset_for_ref_frame[..=in_cycle]
                    .iter()
                    .fold(0i64, |acc, &o| acc.saturating_add(i64::from(o)));
                expected = expected.saturating_add(in_cycle_sum);
            }
            if !reference {
                expected = expected.saturating_add(i64::from(*offset_for_non_ref_pic));
            }
            let delta =
                |i: usize| i64::from(header.delta_pic_order_cnt.get(i).copied().unwrap_or(0));
            let top = expected.saturating_add(delta(0));
            let bottom = top
                .saturating_add(i64::from(*offset_for_top_to_bottom_field))
                .saturating_add(delta(1));
            (top, bottom)
        }
        PocType::FrameNum => {
            let sum = frame_num_offset.saturating_add(frame_num);
            let temp = if idr {
                0
            } else if reference {
                sum.saturating_mul(2)
            } else {
                sum.saturating_mul(2).saturating_sub(1)
            };
            (temp, temp)
        }
    };
    Ok((narrow(top.min(bottom))?, leaves))
}
