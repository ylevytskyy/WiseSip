//! The public decoder: NAL units in, cropped I420 frames out in output order.

use std::collections::VecDeque;
use std::fmt;

use crate::deblock::{SliceFilter, deblock_picture};
use crate::dpb::Dpb;
use crate::headers::{HeaderError, ParameterSets, PocType, Pps, SliceHeader, SliceKind, Sps};
use crate::nal::remove_emulation_prevention;
use crate::poc::PocState;
use crate::recon::{CodedSlice, Picture, ReconError, reconstruct_for_deblocking};

/// `profile_idc` of the Baseline profile.
const BASELINE_PROFILE_IDC: u32 = 66;

/// One decoded picture, cropped, 8-bit I420 with tightly packed planes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub poc: i32,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
}

/// Why a NAL unit was not decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// A parameter set, slice header or macroblock ended before its syntax did.
    Truncated,
    /// Valid syntax this decoder does not decode (yet); names the feature.
    Unsupported(&'static str),
    /// A parameter set or slice header failed to parse.
    Header(HeaderError),
    /// The slice data of a picture failed to decode.
    Picture(ReconError),
    /// The NAL unit itself is malformed; names how.
    InvalidNal(&'static str),
    /// A slice arrived while the decoder waits for an IDR picture: at the start, or after an error.
    AwaitingIdr,
    /// An SPS describes a picture larger than the decoder's limit; nothing of it is decoded.
    PictureTooLarge { width: u32, height: u32 },
}

impl From<HeaderError> for DecodeError {
    fn from(e: HeaderError) -> Self {
        match e {
            HeaderError::Truncated => DecodeError::Truncated,
            HeaderError::Unsupported(what) => DecodeError::Unsupported(what),
            other => DecodeError::Header(other),
        }
    }
}

impl From<ReconError> for DecodeError {
    fn from(e: ReconError) -> Self {
        match e {
            ReconError::Macroblock(crate::mb::intra::MbError::Truncated) => DecodeError::Truncated,
            ReconError::Unsupported(what) => DecodeError::Unsupported(what),
            other => DecodeError::Picture(other),
        }
    }
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::Truncated => write!(f, "truncated NAL unit"),
            DecodeError::Unsupported(what) => write!(f, "unsupported: {what}"),
            DecodeError::Header(e) => write!(f, "header: {e}"),
            DecodeError::Picture(e) => write!(f, "picture: {e}"),
            DecodeError::InvalidNal(what) => write!(f, "invalid NAL unit: {what}"),
            DecodeError::AwaitingIdr => write!(f, "waiting for an IDR picture"),
            DecodeError::PictureTooLarge { width, height } => {
                write!(f, "picture size {width}x{height} is above the limit")
            }
        }
    }
}

impl std::error::Error for DecodeError {}

/// A slice kept until its picture is complete.
struct PendingSlice {
    header: SliceHeader,
    rbsp: Vec<u8>,
}

/// The picture being assembled from slices.
struct PendingPicture {
    sps: Sps,
    pps: Pps,
    poc: i32,
    slices: Vec<PendingSlice>,
}

/// An H.264 Constrained Baseline decoder.
///
/// Feed it NAL units with [`decode_nal`](Decoder::decode_nal) and take frames with
/// [`next_frame`](Decoder::next_frame). A picture is decoded once the next picture's first NAL unit (or an
/// access-unit delimiter, a parameter set, SEI or end-of-sequence NAL unit) shows that no more slices follow,
/// so a picture's error is reported by the call that completes it, and the last picture needs
/// [`flush`](Decoder::flush) or [`end_picture`](Decoder::end_picture). A caller that knows a picture is
/// complete (RTP's marker bit) calls `end_picture` to decode it at once. With picture order count type 2,
/// output order is decoding order, so the frame is then available from `next_frame` straight away, and so
/// it is when the SPS's VUI says `max_num_reorder_frames` 0 (or, after
/// [`releasing_baseline_at_once`](Decoder::releasing_baseline_at_once), for a Baseline stream without a
/// VUI); other streams hold frames for reordering until the picture buffer needs the room.
///
/// After any error the decoder drops slices until the next IDR picture. No concealment is attempted.
pub struct Decoder {
    sets: ParameterSets,
    active_sps: Option<Sps>,
    poc: PocState,
    pending: Option<PendingPicture>,
    awaiting_idr: bool,
    dpb: Dpb,
    ready: VecDeque<Frame>,
    max_width: u32,
    max_height: u32,
    baseline_at_once: bool,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder {
            sets: ParameterSets::new(),
            active_sps: None,
            poc: PocState::new(),
            pending: None,
            awaiting_idr: true,
            dpb: Dpb::new(),
            ready: VecDeque::new(),
            max_width: u32::MAX,
            max_height: u32::MAX,
            baseline_at_once: false,
        }
    }

    /// Releases the pictures of a Baseline stream (profile_idc 66) of picture order count type 0 as they are
    /// decoded, when its SPS has no VUI to say how many pictures may be reordered; for a live call that
    /// cannot wait out a whole picture buffer. The trade-off: a legal Baseline stream that shows its P
    /// pictures out of decoding order then comes out in decoding order, not in picture order count order.
    pub fn releasing_baseline_at_once(mut self) -> Decoder {
        self.baseline_at_once = true;
        self
    }

    /// A decoder that refuses any SPS whose coded picture is wider than `max_width` or taller than
    /// `max_height` samples with [`DecodeError::PictureTooLarge`]. The refusal comes before any picture of
    /// that SPS is allocated, so a peer cannot make the decoder allocate more than the limit allows.
    pub fn with_max_picture_size(max_width: u32, max_height: u32) -> Decoder {
        Decoder {
            max_width,
            max_height,
            ..Decoder::new()
        }
    }

    /// Decodes one NAL unit (header byte included, no start code, still escaped).
    pub fn decode_nal(&mut self, nal: &[u8]) -> Result<(), DecodeError> {
        let Some(&header_byte) = nal.first() else {
            return Err(DecodeError::InvalidNal("empty"));
        };
        if header_byte & 0x80 != 0 {
            return Err(DecodeError::InvalidNal("forbidden_zero_bit is set"));
        }
        let nal_ref_idc = (header_byte >> 5) & 3;
        let nal_unit_type = header_byte & 0x1f;
        match nal_unit_type {
            1 | 5 => {
                let rbsp = remove_emulation_prevention(&nal[1..]);
                self.slice(nal_unit_type, nal_ref_idc, rbsp)
            }
            // SEI, SPS, PPS, access unit delimiter, end of sequence and end of stream NAL units end the
            // picture before them (clause 7.4.1.2.3).
            6..=11 => {
                let finished = self.finish_picture();
                let rbsp = remove_emulation_prevention(&nal[1..]);
                let parsed = match nal_unit_type {
                    7 => Sps::parse(&rbsp)
                        .map_err(DecodeError::from)
                        .and_then(|sps| {
                            let (width, height) = (
                                sps.pic_width_in_mbs.saturating_mul(16),
                                sps.pic_height_in_mbs.saturating_mul(16),
                            );
                            if width > self.max_width || height > self.max_height {
                                return Err(DecodeError::PictureTooLarge { width, height });
                            }
                            self.sets.insert_sps(sps);
                            Ok(())
                        }),
                    8 => Pps::parse(&rbsp)
                        .map(|pps| self.sets.insert_pps(pps))
                        .map_err(DecodeError::from),
                    _ => Ok(()),
                };
                if parsed.is_err() {
                    self.awaiting_idr = true;
                }
                finished.and(parsed)
            }
            2..=4 => Err(DecodeError::Unsupported("slice data partitioning")),
            _ => Ok(()),
        }
    }

    /// The picture in progress is complete (the RTP marker bit, say): decodes it now instead of when the next
    /// picture's first NAL unit arrives. Returns that picture's error, if any; a call with no picture in
    /// progress does nothing.
    pub fn end_picture(&mut self) -> Result<(), DecodeError> {
        self.finish_picture()
    }

    /// The next frame in output order, if one is ready.
    pub fn next_frame(&mut self) -> Option<Frame> {
        self.ready.pop_front()
    }

    /// End of stream: decodes the picture in progress and releases every held frame to
    /// [`next_frame`](Decoder::next_frame). Its error, if any, is dropped with the picture.
    pub fn flush(&mut self) {
        let _ = self.finish_picture();
        self.dpb.flush(&mut self.ready);
    }

    fn slice(
        &mut self,
        nal_unit_type: u8,
        nal_ref_idc: u8,
        rbsp: Vec<u8>,
    ) -> Result<(), DecodeError> {
        // The picture this slice completes can fail on its own; that error belongs to that picture, not to
        // this slice, which is then judged by itself (an IDR slice starts decoding again).
        let mut completed = Ok(());
        let result = self.accept_slice(nal_unit_type, nal_ref_idc, rbsp, &mut completed);
        if result.is_err() {
            // Whatever the slice was part of cannot be trusted; a complete picture before it still decodes.
            let finished = self.finish_picture();
            self.awaiting_idr = true;
            return completed.and(finished).and(result);
        }
        completed
    }

    fn accept_slice(
        &mut self,
        nal_unit_type: u8,
        nal_ref_idc: u8,
        rbsp: Vec<u8>,
        completed: &mut Result<(), DecodeError>,
    ) -> Result<(), DecodeError> {
        let header = SliceHeader::parse(nal_unit_type, nal_ref_idc, &rbsp, &self.sets)?;
        if header.is_idr() && header.kind() != SliceKind::I {
            return Err(DecodeError::Picture(ReconError::InvalidStream(
                "an IDR picture carries a slice that is not an I slice",
            )));
        }
        if self.awaiting_idr && !header.is_idr() {
            return Err(DecodeError::AwaitingIdr);
        }
        let (pps, sps) = self.sets.active_for(header.pic_parameter_set_id)?;
        let (pps, sps) = (pps.clone(), sps.clone());
        let poc = self.poc.picture_order_count(&sps, &header)?;
        if poc.new_picture || self.pending.is_none() {
            *completed = self.finish_picture();
            // The picture just finished may have failed, which sets `awaiting_idr` again: only an IDR slice
            // may start the next picture.
            if self.awaiting_idr && !header.is_idr() {
                return Err(DecodeError::AwaitingIdr);
            }
            if header.is_idr() {
                if self.active_sps.as_ref().is_some_and(|prev| {
                    prev.pic_width_in_mbs != sps.pic_width_in_mbs
                        || prev.pic_height_in_mbs != sps.pic_height_in_mbs
                }) {
                    self.dpb.flush(&mut self.ready);
                }
                self.active_sps = Some(sps.clone());
            } else if self.active_sps.as_ref().is_none_or(|prev| {
                prev.pic_width_in_mbs != sps.pic_width_in_mbs
                    || prev.pic_height_in_mbs != sps.pic_height_in_mbs
            }) {
                return Err(DecodeError::Picture(ReconError::InvalidStream(
                    "non-IDR slice changes picture dimensions without an IDR",
                )));
            }
            self.awaiting_idr = false;
            self.pending = Some(PendingPicture {
                sps,
                pps,
                poc: poc.poc,
                slices: Vec::new(),
            });
        } else if let Some(pending) = &self.pending {
            if pending.sps.pic_width_in_mbs != sps.pic_width_in_mbs
                || pending.sps.pic_height_in_mbs != sps.pic_height_in_mbs
            {
                return Err(DecodeError::Picture(ReconError::InvalidStream(
                    "slices within one picture have different dimensions",
                )));
            }
            // Constrained Baseline has no arbitrary slice order, so each slice starts after the one before it.
            // This also bounds the slices a picture buffers by its macroblock count.
            if pending
                .slices
                .last()
                .is_some_and(|prev| header.first_mb_in_slice <= prev.header.first_mb_in_slice)
            {
                return Err(DecodeError::Picture(ReconError::InvalidStream(
                    "first_mb_in_slice does not increase within a picture",
                )));
            }
        }
        if let Some(pending) = &mut self.pending {
            pending.slices.push(PendingSlice { header, rbsp });
        }
        Ok(())
    }

    /// Decodes the pending picture, if any, updates the reference buffer, and queues its frame.
    fn finish_picture(&mut self) -> Result<(), DecodeError> {
        let Some(pending) = self.pending.take() else {
            return Ok(());
        };
        let first = &pending.slices[0].header;
        if !first.is_idr()
            && let Err(e) =
                self.dpb
                    .fill_frame_num_gap(&pending.sps, first.frame_num, &mut self.ready)
        {
            self.fail_picture();
            return Err(DecodeError::from(e));
        }
        let ref_lists_0: Result<Vec<_>, _> = pending
            .slices
            .iter()
            .map(|s| self.dpb.build_ref_list_0(&pending.sps, &s.header))
            .collect();
        let ref_lists_0 = match ref_lists_0 {
            Ok(lists) => lists,
            Err(e) => {
                self.fail_picture();
                return Err(DecodeError::from(e));
            }
        };

        match decode_picture(&pending, &ref_lists_0) {
            Ok((frame, picture)) => {
                let stored = self.dpb.store_picture(
                    &pending.sps,
                    &pending.slices[0].header,
                    frame,
                    picture,
                    &mut self.ready,
                );
                if let Err(e) = stored {
                    self.fail_picture();
                    return Err(DecodeError::from(e));
                }
                // Nothing can follow that this picture must wait for when picture order count type 2 puts
                // pictures in output order as they are decoded, or the SPS's VUI says no picture is
                // reordered (`max_num_reorder_frames` 0), or the caller opted in for a Baseline stream
                // (profile 66: no B slices) without a VUI: the encoder of `sip_cli` sends type 0 and
                // would otherwise wait out a whole picture buffer (six pictures at level 3.0).
                let in_output_order = matches!(pending.sps.poc_type, PocType::FrameNum)
                    || pending.sps.max_num_reorder_frames == Some(0)
                    || (self.baseline_at_once
                        && pending.sps.profile_idc == BASELINE_PROFILE_IDC
                        && !pending.sps.vui_parameters_present);
                if in_output_order {
                    self.dpb.release_waiting(&mut self.ready);
                }
                Ok(())
            }
            Err(e) => {
                self.fail_picture();
                Err(e)
            }
        }
    }

    /// A picture could not be decoded: its references are no longer trustworthy, so only an IDR picture can
    /// restart decoding. The frames already decoded and still waiting for output are correct and are
    /// delivered first, in output order.
    fn fail_picture(&mut self) {
        self.awaiting_idr = true;
        self.dpb.flush(&mut self.ready);
        self.dpb.clear();
    }
}

/// Reconstructs, deblocks and crops one picture, returning both the cropped output frame and the uncropped
/// deblocked picture (for the reference buffer).
fn decode_picture(
    pending: &PendingPicture,
    ref_lists_0: &[Vec<&Picture>],
) -> Result<(Frame, Picture), DecodeError> {
    let slices: Vec<CodedSlice> = pending
        .slices
        .iter()
        .map(|s| CodedSlice {
            header: &s.header,
            rbsp: &s.rbsp,
        })
        .collect();
    let mut recon = reconstruct_for_deblocking(&pending.sps, &pending.pps, &slices, ref_lists_0)?;
    let filters: Vec<SliceFilter> = pending
        .slices
        .iter()
        .map(|s| match s.header.deblocking {
            Some(d) => SliceFilter {
                disable_deblocking_filter_idc: d.disable_deblocking_filter_idc,
                alpha_c0_offset: d.slice_alpha_c0_offset_div2 * 2,
                beta_offset: d.slice_beta_offset_div2 * 2,
            },
            None => SliceFilter {
                disable_deblocking_filter_idc: 0,
                alpha_c0_offset: 0,
                beta_offset: 0,
            },
        })
        .collect();
    deblock_picture(
        &mut recon.picture,
        pending.pps.chroma_qp_index_offset,
        &recon.macroblocks,
        &filters,
    );
    let frame = crop(&recon.picture, &pending.sps, pending.poc);
    Ok((frame, recon.picture))
}

/// Cuts the picture to the SPS's frame cropping rectangle (one crop unit is 2 samples in 4:2:0 frames).
fn crop(picture: &Picture, sps: &Sps, poc: i32) -> Frame {
    let c = sps.frame_crop.map_or((0, 0, 0, 0), |c| {
        (
            c.left as usize * 2,
            c.right as usize * 2,
            c.top as usize * 2,
            c.bottom as usize * 2,
        )
    });
    let (left, right, top, bottom) = c;
    let width = picture.width - left - right;
    let height = picture.height - top - bottom;
    let plane = |data: &[u8], stride: usize, x0: usize, y0: usize, w: usize, h: usize| {
        let mut out = Vec::with_capacity(w * h);
        for y in y0..y0 + h {
            out.extend_from_slice(&data[y * stride + x0..y * stride + x0 + w]);
        }
        out
    };
    Frame {
        width: width as u32,
        height: height as u32,
        poc,
        y: plane(&picture.y, picture.width, left, top, width, height),
        u: plane(
            &picture.cb,
            picture.width / 2,
            left / 2,
            top / 2,
            width / 2,
            height / 2,
        ),
        v: plane(
            &picture.cr,
            picture.width / 2,
            left / 2,
            top / 2,
            width / 2,
            height / 2,
        ),
    }
}
