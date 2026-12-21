//! WiseSip's audio codec plugin interface and its built-in G.711, plus the WAV and tone helpers
//! the headless client uses as audio source, sink and test signal.
//!
//! Sans-IO: samples and bytes in, samples and bytes out.
#![forbid(unsafe_code)]

pub mod g711;
pub mod resample;
pub mod stream;
pub mod tone;
pub mod wav;

pub use g711::{G711, Law};
pub use resample::{Resampler, downmix};

/// An audio codec plugin (ADR 0004): compile-time, implemented by a crate, chosen at
/// construction. Samples are 16-bit signed mono PCM at [`clock_rate`](Self::clock_rate).
pub trait AudioCodec {
    /// The RTP payload type the codec has by default (RFC 3551).
    fn payload_type(&self) -> u8;
    /// The sample rate, which is also the RTP timestamp rate.
    fn clock_rate(&self) -> u32;
    /// Encode `pcm`, appending to `out`.
    fn encode(&mut self, pcm: &[i16], out: &mut Vec<u8>);
    /// Decode one RTP payload, appending to `out`.
    fn decode(&mut self, payload: &[u8], out: &mut Vec<i16>);
}
