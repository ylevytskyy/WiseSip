#![no_main]

use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use wisesip_rtp::{RtcpPacket, write_rtcp};
use wisesip_video::{Camera, VideoStream, VideoStreamConfig};

const PAYLOAD_TYPE: u8 = 96;

/// The RTP datagrams of 12 pictures of the synthetic camera, an IDR every 4th, encoded once: the
/// valid packets the input steers (and mutates) so that the stream reaches its decoder.
fn pictures() -> &'static [Vec<u8>] {
    static PICTURES: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    PICTURES.get_or_init(|| {
        let mut config = VideoStreamConfig::new(PAYLOAD_TYPE, 0xfeed_f00d, "fuzz@wisesip");
        config.keyframe_interval = 4;
        let mut sender = VideoStream::new(config, Instant::now()).expect("encoder");
        (0..12)
            .flat_map(|n| sender.send_frame(&Camera::frame(n)).expect("picture"))
            .collect()
    })
}

/// The input as a script: each step starts with an opcode byte.
struct Script<'a>(&'a [u8]);

impl<'a> Script<'a> {
    fn byte(&mut self) -> Option<u8> {
        let (&b, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(b)
    }

    /// A length byte, then that many bytes (fewer at the end of the input).
    fn chunk(&mut self) -> Option<&'a [u8]> {
        let len = usize::from(self.byte()?);
        let (chunk, rest) = self.0.split_at(len.min(self.0.len()));
        self.0 = rest;
        Some(chunk)
    }

    /// A copy of `packet` with up to three bytes changed: each a position and an xor value.
    fn mutated(&mut self, packet: &[u8]) -> Option<Vec<u8>> {
        let mut packet = packet.to_vec();
        for _ in 0..self.byte()? % 4 {
            let at = usize::from(u16::from_be_bytes([self.byte()?, self.byte()?]));
            let xor = self.byte()?;
            if !packet.is_empty() {
                let at = at % packet.len();
                packet[at] ^= xor;
            }
        }
        Some(packet)
    }
}

fuzz_target!(|data: &[u8]| {
    let start = Instant::now();
    let mut now = start;
    let mut config = VideoStreamConfig::new(PAYLOAD_TYPE, 0x1234_5678, "fuzz@wisesip");
    config.keyframe_interval = 3;
    let mut stream = VideoStream::new(config, start).expect("encoder");
    let valid = pictures();
    // The next valid packet to feed unmutated, so that pictures arrive whole and in order.
    let mut next = 0;
    let mut script = Script(data);
    while let Some(op) = script.byte() {
        match op % 8 {
            // Anything as an RTP datagram, or as an RTCP one.
            0 => {
                let Some(datagram) = script.chunk() else { break };
                let _ = stream.handle_rtp(datagram, now);
            }
            1 => {
                let Some(datagram) = script.chunk() else { break };
                let _ = stream.handle_rtcp(datagram, now);
            }
            // The clock moves on, and the stream says what it has to send.
            2 => {
                let Some(ms) = script.byte() else { break };
                now += Duration::from_millis(u64::from(ms) * 8);
                if let Some(report) = stream.poll_rtcp(now) {
                    assert!(!report.is_empty());
                }
            }
            // The next valid packet, as it is, and a valid packet picked by the input.
            3 | 4 => {
                let packet = &valid[next % valid.len()];
                next += 1;
                let _ = stream.handle_rtp(packet, now);
            }
            5 => {
                let Some(pick) = script.byte() else { break };
                let Some(packet) = script.mutated(&valid[usize::from(pick) % valid.len()]) else {
                    break;
                };
                let _ = stream.handle_rtp(&packet, now);
            }
            // A valid feedback message with bytes changed, or a valid report.
            6 => {
                let Some(kind) = script.byte() else { break };
                let message = match kind % 3 {
                    0 => RtcpPacket::PictureLossIndication {
                        sender_ssrc: 7,
                        media_ssrc: 0x1234_5678,
                    },
                    1 => RtcpPacket::FullIntraRequest {
                        sender_ssrc: 7,
                        media_ssrc: 0,
                        entry_ssrc: 0x1234_5678,
                        sequence: kind,
                    },
                    _ => RtcpPacket::ReceiverReport {
                        ssrc: 7,
                        reports: Vec::new(),
                    },
                };
                let Some(datagram) = script.mutated(&write_rtcp(&[message])) else {
                    break;
                };
                let _ = stream.handle_rtcp(&datagram, now);
            }
            // Our own pictures, so that a requested keyframe is made and the encoder is exercised
            // while the receiving side is in any state.
            _ => {
                let Some(n) = script.byte() else { break };
                let _ = stream.send_frame(&Camera::frame(u32::from(n)));
            }
        }
    }
    let _ = stream.take_decoded();
});
