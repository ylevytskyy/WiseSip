//! WiseSip's own H.264 Constrained Baseline decoder (ADR 0002: no codec crate).
//!
//! Scope: profile_idc 66 with constraint_set1_flag 1 (CAVLC, I and P slices, 4:2:0 8-bit, progressive).
//! Milestone M3 builds it slice by slice; the public entry point is [`Decoder`].

#![forbid(unsafe_code)]

pub mod bits;
pub mod cavlc;
pub mod deblock;
mod decoder;
pub mod dpb;
pub mod enc;
pub mod headers;
pub mod mb;
pub mod nal;
pub mod poc;
pub mod recon;

pub use decoder::{DecodeError, Decoder, Frame};
pub use enc::{EncodeError, EncodedFrame, Encoder, EncoderConfig};
