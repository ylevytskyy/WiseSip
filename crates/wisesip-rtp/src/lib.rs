//! Sans-IO RTP and RTCP (RFC 3550): packets, receive statistics and a jitter buffer.
//!
//! No I/O and no async runtime: bytes and arrival times in, typed packets and numbers out.
#![forbid(unsafe_code)]

pub mod dtmf;
pub mod h264;
pub mod jitter;
pub mod packet;
pub mod rtcp;
pub mod stats;
pub mod video_assembly;

pub use jitter::{JitterBuffer, Playout, PushOutcome};
pub use packet::{RtpError, RtpHeader, RtpPacket, write_rtp};
pub use rtcp::{ReportBlock, RtcpError, RtcpPacket, parse_rtcp, write_rtcp};
pub use stats::ReceiveStats;

/// Planted.
pub fn planted(v: &Vec<u8>) -> usize {
    v.len()
}

#[cfg(test)]
mod planted {
    #[test]
    fn planted_fault() {
        assert_eq!(1 + 1, 3);
    }
}
