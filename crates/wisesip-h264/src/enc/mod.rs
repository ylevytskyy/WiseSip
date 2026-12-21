//! WiseSip's own H.264 Constrained Baseline encoder (milestone M4, ADR 0002: no codec crate).
//!
//! The stream shape is fixed: one SPS and one PPS (profile-level-id `42C01E`), one slice per picture,
//! loop filter on, picture order count type 2, an IDR picture followed by P pictures that each predict
//! from the picture before. The public entry point is [`Encoder`].

pub mod bitwriter;
mod cavlc;
mod headers;
mod inter;
mod interpolate;
mod intra;
mod motion;
mod rate;
mod transform;

use std::fmt;

use crate::Frame;
use crate::cavlc::ResidualBlock;
use crate::deblock::{SliceFilter, deblock_picture};
use crate::mb::intra::{IntraMacroblock, IntraPrediction, MB_TYPE_I_PCM, PcmSamples};
use crate::recon::{Picture, PictureBuilder};
use bitwriter::{BitWriter, nal_unit};
use rate::RateControl;

/// Level 3 limits (Table A-1): macroblocks per picture, per picture dimension (`sqrt(8 * MaxFS)`) and per
/// second, and the bit rate.
const MAX_FRAME_MBS: u32 = 1620;
const MAX_DIMENSION_MBS: u32 = 113;
const MAX_MBS_PER_SECOND: u32 = 40_500;
const MAX_BITRATE_BPS: u32 = 10_000_000;
/// The range of a fixed QP.
const MIN_QP: u8 = 10;
const MAX_QP: u8 = 51;
/// A macroblock that takes more bits than this is written as I_PCM instead. An I_PCM macroblock takes
/// 3088 bits at most (`mb_type`, alignment, 384 bytes), plus the skip run before it in a P slice.
const MAX_MACROBLOCK_BITS: usize = 3200;

/// What to encode and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderConfig {
    /// Picture width in samples: a multiple of 16.
    pub width: u32,
    /// Picture height in samples: a multiple of 16.
    pub height: u32,
    /// Pictures per second, at least 1.
    pub fps: u32,
    /// Target average bit rate over all NAL units; ignored when `fixed_qp` is set.
    pub bitrate_bps: u32,
    /// Encode every picture at this QP (10 to 51) instead of controlling the rate.
    pub fixed_qp: Option<u8>,
    /// A keyframe every this many pictures, counted from the last keyframe whether it was due or
    /// requested; 0: only the first picture and on request.
    pub keyframe_interval: u32,
    /// Largest keyframe in bytes over all its NAL units; 0: no cap. Ignored when `fixed_qp` is set, and
    /// exceeded by a picture that does not fit even at QP 51.
    pub max_keyframe_bytes: u32,
}

/// Why the encoder refused a config or a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodeError {
    /// The picture size is not a multiple of 16 in both directions or is outside level 3.
    UnsupportedSize { width: u32, height: u32 },
    /// A frame's dimensions or plane lengths differ from the config.
    FrameSizeMismatch,
    /// A config value other than the size is out of range; names it.
    InvalidConfig(&'static str),
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EncodeError::UnsupportedSize { width, height } => {
                write!(f, "unsupported picture size {width}x{height}")
            }
            EncodeError::FrameSizeMismatch => write!(f, "the frame does not match the config"),
            EncodeError::InvalidConfig(what) => write!(f, "invalid config: {what}"),
        }
    }
}

impl std::error::Error for EncodeError {}

/// One encoded picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedFrame {
    /// The picture's NAL units in decoding order, each in the form [`crate::Decoder::decode_nal`] takes
    /// (header byte first, escaped, no start code). A keyframe starts with the SPS and the PPS.
    pub nals: Vec<Vec<u8>>,
    /// Whether the picture is an IDR picture: decodable without any picture before it.
    pub keyframe: bool,
    /// The picture's QP.
    pub qp: u8,
}

/// Which macroblock tools an encoder may use. Tests compare tool sets with it; a caller wants
/// [`Encoder::new`], which allows all of them.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tools {
    /// I_PCM macroblocks only: a lossless stream.
    PcmOnly,
    /// Intra16x16 macroblocks only.
    Intra16x16Only,
    /// Intra16x16 and Intra4x4 macroblocks, every picture an IDR picture.
    IntraOnly,
    /// Every tool but the refinement of motion vectors to half and quarter samples: an IDR picture
    /// followed by P pictures whose vectors point at whole samples.
    WholeSampleMotion,
    /// Every tool but the partitions of a P macroblock: every inter macroblock is P_L0_16x16.
    NoPartitions,
    /// Every tool the encoder has, in an IDR picture followed by P pictures.
    All,
}

/// An H.264 Constrained Baseline encoder.
///
/// The first picture is an IDR picture of Intra16x16 and Intra4x4 macroblocks; every later one is a P
/// picture of P_Skip, inter macroblocks of every partition shape from 16x16 to 4x4 (vectors to a
/// quarter sample) and intra macroblocks. Without a fixed QP the QP of each picture follows
/// `bitrate_bps`, and a keyframe's QP is raised until the picture fits `max_keyframe_bytes`. A keyframe
/// follows every `keyframe_interval` pictures and on [`Encoder::request_keyframe`]. A macroblock that
/// would take more than 3200 bits is written as I_PCM instead, which takes 3088 at most.
pub struct Encoder {
    config: EncoderConfig,
    tools: Tools,
    width_mbs: u32,
    height_mbs: u32,
    /// `idr_pic_id` of the next IDR picture. The decoder tells two consecutive IDR pictures apart only
    /// by it, so it changes on every one.
    idr_pic_id: u16,
    /// `frame_num` of the next picture if it is a P picture.
    frame_num: u32,
    /// The picture the next P picture predicts from: the last picture as a decoder outputs it.
    reference: Option<Picture>,
    reconstruction: Option<Frame>,
    /// Whether a keyframe was requested for the next picture.
    keyframe_requested: bool,
    /// The pictures encoded since the last keyframe, counting it.
    since_keyframe: u32,
    /// The virtual buffer the QP follows; `None` with a fixed QP.
    rate: Option<RateControl>,
}

impl Encoder {
    /// An encoder for `config`, or why the config cannot be encoded at level 3.
    pub fn new(config: EncoderConfig) -> Result<Encoder, EncodeError> {
        Encoder::with_tools(config, Tools::All)
    }

    /// [`Encoder::new`] with the macroblock tools limited to `tools`, for tests.
    #[doc(hidden)]
    pub fn with_tools(config: EncoderConfig, tools: Tools) -> Result<Encoder, EncodeError> {
        let EncoderConfig { width, height, .. } = config;
        let (width_mbs, height_mbs) = (width / 16, height / 16);
        if width % 16 != 0
            || height % 16 != 0
            || !(1..=MAX_DIMENSION_MBS).contains(&width_mbs)
            || !(1..=MAX_DIMENSION_MBS).contains(&height_mbs)
            || width_mbs * height_mbs > MAX_FRAME_MBS
        {
            return Err(EncodeError::UnsupportedSize { width, height });
        }
        if config.fps == 0 {
            return Err(EncodeError::InvalidConfig("fps is 0"));
        }
        if u64::from(config.fps) * u64::from(width_mbs * height_mbs) > u64::from(MAX_MBS_PER_SECOND)
        {
            return Err(EncodeError::InvalidConfig(
                "more than 40500 macroblocks per second",
            ));
        }
        match config.fixed_qp {
            Some(qp) if !(MIN_QP..=MAX_QP).contains(&qp) => {
                return Err(EncodeError::InvalidConfig("fixed_qp is outside 10..=51"));
            }
            None if !(1..=MAX_BITRATE_BPS).contains(&config.bitrate_bps) => {
                return Err(EncodeError::InvalidConfig(
                    "bitrate_bps is outside 1..=10000000",
                ));
            }
            _ => {}
        }
        Ok(Encoder {
            rate: config
                .fixed_qp
                .is_none()
                .then(|| RateControl::new(config.bitrate_bps, config.fps)),
            config,
            tools,
            width_mbs,
            height_mbs,
            idr_pic_id: 0,
            frame_num: 0,
            reference: None,
            reconstruction: None,
            keyframe_requested: false,
            since_keyframe: 0,
        })
    }

    /// The SPS and PPS NAL units, in the form [`crate::Decoder::decode_nal`] takes. They never change
    /// and are also sent before every keyframe.
    pub fn parameter_sets(&self) -> (Vec<u8>, Vec<u8>) {
        (
            nal_unit(3, 7, &headers::sps_rbsp(self.width_mbs, self.height_mbs)),
            nal_unit(3, 8, &headers::pps_rbsp()),
        )
    }

    /// `profile_idc`, the constraint flags and `level_idc`, for the SDP `profile-level-id`: `42C01E`.
    pub fn profile_level_id(&self) -> [u8; 3] {
        headers::PROFILE_LEVEL_ID
    }

    /// Encodes one picture. `frame` is I420 of the configured size; its `poc` is ignored.
    pub fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, EncodeError> {
        let (width, height) = (self.config.width as usize, self.config.height as usize);
        if frame.width != self.config.width
            || frame.height != self.config.height
            || frame.y.len() != width * height
            || frame.u.len() != width * height / 4
            || frame.v.len() != width * height / 4
        {
            return Err(EncodeError::FrameSizeMismatch);
        }
        // Only the tool sets with motion have P pictures; they predict from the picture before, unless
        // a keyframe is due.
        let interval = self.config.keyframe_interval;
        let due = std::mem::take(&mut self.keyframe_requested)
            || (interval > 0 && self.since_keyframe >= interval);
        let reference = self.reference.take().filter(|_| {
            !due && matches!(
                self.tools,
                Tools::All | Tools::WholeSampleMotion | Tools::NoPartitions
            )
        });
        let keyframe = reference.is_none();
        let (sps, pps) = self.parameter_sets();
        let nals_of = |slice: Vec<u8>| {
            if keyframe {
                vec![sps.clone(), pps.clone(), nal_unit(3, 5, &slice)]
            } else {
                vec![nal_unit(2, 1, &slice)]
            }
        };
        let mut qp = match (&self.rate, self.config.fixed_qp) {
            (Some(rate), None) => rate.qp(),
            (_, fixed_qp) => fixed_qp.unwrap_or(rate::FIRST_PICTURE_QP),
        };
        let (mut slice, mut picture) = self.encode_picture(frame, qp, reference.as_ref());
        let mut nals = nals_of(slice);
        // A keyframe over its cap is encoded again at a higher QP until it fits or the QP is at its
        // limit. A fixed QP stands whatever the picture's size.
        let cap = self.config.max_keyframe_bytes as usize;
        if keyframe && cap > 0 && self.rate.is_some() {
            loop {
                let bytes: usize = nals.iter().map(Vec::len).sum();
                if bytes <= cap || qp == MAX_QP {
                    break;
                }
                qp = (qp + rate::qp_steps_to_shrink(bytes, cap)).min(MAX_QP);
                (slice, picture) = self.encode_picture(frame, qp, None);
                nals = nals_of(slice);
            }
        }

        self.reconstruction = Some(Frame {
            width: self.config.width,
            height: self.config.height,
            poc: 0,
            y: picture.y.clone(),
            u: picture.cb.clone(),
            v: picture.cr.clone(),
        });
        self.reference = Some(picture);
        if keyframe {
            self.idr_pic_id = self.idr_pic_id.wrapping_add(1);
            // An IDR picture has frame_num 0.
            self.frame_num = 1;
            self.since_keyframe = 1;
        } else {
            self.since_keyframe = self.since_keyframe.saturating_add(1);
            self.frame_num = (self.frame_num + 1) % (1 << headers::LOG2_MAX_FRAME_NUM);
        }
        if let Some(rate) = &mut self.rate {
            rate.picture_written(nals.iter().map(Vec::len).sum());
        }
        Ok(EncodedFrame { nals, keyframe, qp })
    }

    /// Encodes `frame` at `qp` as a P picture predicting from `reference`, or as an IDR picture without
    /// one: the slice's RBSP and the picture as a decoder outputs it. Changes nothing in the encoder.
    fn encode_picture(
        &self,
        frame: &Frame,
        qp: u8,
        reference: Option<&Picture>,
    ) -> (Vec<u8>, Picture) {
        let (width_mbs, height_mbs) = (self.width_mbs as usize, self.height_mbs as usize);
        let ref_lists_0: Vec<Vec<&Picture>> = reference.iter().map(|r| vec![*r]).collect();
        let mut w = BitWriter::new();
        match reference {
            Some(_) => headers::write_p_slice_header(&mut w, self.frame_num, i32::from(qp)),
            None => headers::write_idr_slice_header(&mut w, self.idr_pic_id, i32::from(qp)),
        }
        let mut builder = PictureBuilder::new(
            width_mbs,
            height_mbs,
            headers::CHROMA_QP_INDEX_OFFSET,
            false,
            &ref_lists_0,
        );
        // The P_Skip macroblocks since the last coded one (clause 7.3.4).
        let mut skip_run = 0;
        let padded = reference.map(motion::pad);
        for addr in 0..width_mbs * height_mbs {
            let pcm = pcm_samples(frame, addr % width_mbs, addr / width_mbs);
            let start = (w.checkpoint(), skip_run);
            if let (Some(reference), Some(padded)) = (reference, &padded) {
                let slice = inter::PSlice {
                    reference,
                    padded,
                    qp: i32::from(qp),
                    subsample: self.tools != Tools::WholeSampleMotion,
                    partitions: self.tools != Tools::NoPartitions,
                };
                inter::encode_p_macroblock(&mut w, &mut builder, &slice, &pcm, addr, &mut skip_run);
            } else if self.tools != Tools::PcmOnly {
                let allow_4x4 = self.tools != Tools::Intra16x16Only;
                intra::encode_intra(&mut w, &mut builder, &pcm, addr, i32::from(qp), allow_4x4);
            } else {
                write_pcm_macroblock(&mut w, &mut builder, pcm, addr, i32::from(qp), 0);
                continue;
            }
            // A macroblock over the limit is taken back and written as I_PCM, which is always valid.
            // What it left in `builder` (its reconstruction, its coefficient counts) is overwritten.
            if w.bit_len() - start.0.bit_len() > MAX_MACROBLOCK_BITS {
                w.rollback(start.0);
                skip_run = start.1;
                let mb_type_offset = if reference.is_some() {
                    inter::end_skip_run(&mut w, &mut skip_run);
                    inter::INTRA_MB_TYPE_OFFSET
                } else {
                    0
                };
                write_pcm_macroblock(
                    &mut w,
                    &mut builder,
                    pcm,
                    addr,
                    i32::from(qp),
                    mb_type_offset,
                );
            }
        }
        if skip_run > 0 {
            // The slice ends in skipped macroblocks: the run stands alone.
            w.put_ue(skip_run);
        }
        let mut recon = builder
            .finish()
            .expect("every macroblock was reconstructed");
        deblock_picture(
            &mut recon.picture,
            headers::CHROMA_QP_INDEX_OFFSET,
            &recon.macroblocks,
            &[SliceFilter {
                disable_deblocking_filter_idc: 0,
                alpha_c0_offset: 0,
                beta_offset: 0,
            }],
        );
        (w.finish_rbsp(), recon.picture)
    }

    /// Makes the next picture a keyframe.
    pub fn request_keyframe(&mut self) {
        self.keyframe_requested = true;
    }

    /// What a conforming decoder outputs for the last encoded picture; `None` before the first.
    pub fn reconstruction(&self) -> Option<&Frame> {
        self.reconstruction.as_ref()
    }
}

/// The samples of the macroblock at `(mx, my)` (in macroblocks) of `frame`.
fn pcm_samples(frame: &Frame, mx: usize, my: usize) -> PcmSamples {
    let mut pcm = PcmSamples {
        luma: [0; 256],
        cb: [0; 64],
        cr: [0; 64],
    };
    let width = frame.width as usize;
    for (y, row) in pcm.luma.as_chunks_mut::<16>().0.iter_mut().enumerate() {
        let at = (my * 16 + y) * width + mx * 16;
        row.copy_from_slice(&frame.y[at..at + 16]);
    }
    for (plane, samples) in [(&frame.u, &mut pcm.cb), (&frame.v, &mut pcm.cr)] {
        for (y, row) in samples.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            let at = (my * 8 + y) * (width / 2) + mx * 8;
            row.copy_from_slice(&plane[at..at + 8]);
        }
    }
    pcm
}

/// The syntax structure of an I_PCM macroblock, as the reconstruction takes it.
fn pcm_macroblock(pcm: PcmSamples) -> IntraMacroblock {
    IntraMacroblock {
        mb_type: MB_TYPE_I_PCM,
        prediction: IntraPrediction::Pcm(Box::new(pcm)),
        intra_chroma_pred_mode: 0,
        coded_block_pattern: 0,
        mb_qp_delta: 0,
        luma_dc: ResidualBlock::EMPTY,
        luma: [ResidualBlock::EMPTY; 16],
        chroma_dc: [ResidualBlock::EMPTY; 2],
        chroma_ac: [[ResidualBlock::EMPTY; 4]; 2],
    }
}

/// Writes the macroblock at `addr` as I_PCM (clause 7.3.5): `mb_type` (`mb_type_offset` more in a P
/// slice), the alignment bits, the samples; and reconstructs it in `builder`. An I_PCM macroblock has no
/// `mb_qp_delta`, so QPY goes on as it was; only the loop filter takes the macroblock as QPY 0. A sample
/// of 0 is written as 1.
fn write_pcm_macroblock(
    w: &mut BitWriter,
    builder: &mut PictureBuilder,
    mut pcm: PcmSamples,
    addr: usize,
    qp: i32,
    mb_type_offset: u32,
) {
    // The Baseline profile forbids a PCM sample of 0 (Annex A; JM's encoder raises it to 1 too). No
    // decoder objects to one, so only a test that reads the stream holds this.
    for sample in pcm.luma.iter_mut().chain(&mut pcm.cb).chain(&mut pcm.cr) {
        *sample = (*sample).max(1);
    }
    w.put_ue(mb_type_offset + MB_TYPE_I_PCM);
    w.align_with_zeros();
    w.put_bytes(&pcm.luma);
    w.put_bytes(&pcm.cb);
    w.put_bytes(&pcm.cr);
    // Clause 9.2.1: a neighbour reads every block of an I_PCM macroblock as 16 coefficients.
    builder
        .coeff_counts()
        .record(addr, 0, [16; 16], [[16; 4]; 2]);
    builder
        .reconstruct_intra(addr, 0, &pcm_macroblock(pcm), qp)
        .expect("an I_PCM macroblock always reconstructs");
}
