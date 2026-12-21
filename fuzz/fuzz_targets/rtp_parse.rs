#![no_main]

use libfuzzer_sys::fuzz_target;
use wisesip_rtp::dtmf::{DtmfEvent, code_digit, digit_code};
use wisesip_rtp::{RtcpPacket, RtpHeader, RtpPacket, parse_rtcp, write_rtcp, write_rtp};

fuzz_target!(|data: &[u8]| {
    // Each input is tried as an RTP packet, an RTCP datagram and an RFC 4733 event payload.
    if let Ok(event) = DtmfEvent::parse(data) {
        assert!(data.len() >= 4);
        assert!(event.volume <= 63);
        assert_eq!(event.digit(), code_digit(event.event));
        // Writing clears the reserved bit, so a second parse sees the same event.
        let bytes = event.write();
        assert_eq!(DtmfEvent::parse(&bytes), Ok(event));
        assert_eq!(bytes[..2], [data[0], data[1] & 0xbf]);
        assert_eq!(bytes[2..], data[2..4]);
        if let Some(digit) = event.digit() {
            assert_eq!(digit_code(digit), Some(event.event));
        }
    } else {
        assert!(data.len() < 4);
    }
    if let Ok(first) = RtpPacket::parse(data) {
        assert!(first.payload.len() <= data.len());
        // What we write from a parsed packet must read back the same (we write no CSRC,
        // extension or padding).
        let header = RtpHeader {
            marker: first.marker,
            payload_type: first.payload_type,
            sequence: first.sequence,
            timestamp: first.timestamp,
            ssrc: first.ssrc,
        };
        let bytes = write_rtp(&header, first.payload);
        let second = RtpPacket::parse(&bytes).expect("a written packet must parse");
        assert_eq!(
            (second.marker, second.payload_type, second.sequence),
            (first.marker, first.payload_type, first.sequence)
        );
        assert_eq!((second.timestamp, second.ssrc), (first.timestamp, first.ssrc));
        assert_eq!(second.payload, first.payload);
    }
    if let Ok(first) = parse_rtcp(data) {
        // Packets we interpret must survive write and parse, when they fit our writer: a
        // CNAME that is valid UTF-8 of at most 255 bytes without a NUL.
        let ours: Vec<RtcpPacket> = first
            .into_iter()
            .filter(|p| match p {
                RtcpPacket::Other { .. } => false,
                RtcpPacket::Sdes { cname, .. } => {
                    !cname.contains('\u{fffd}') && !cname.contains('\0') && cname.len() <= 255
                }
                _ => true,
            })
            .collect();
        // A feedback packet is written as exactly one fixed-size packet.
        for p in &ours {
            match p {
                RtcpPacket::PictureLossIndication { .. } => {
                    assert_eq!(write_rtcp(std::slice::from_ref(p)).len(), 12);
                }
                RtcpPacket::FullIntraRequest { .. } => {
                    assert_eq!(write_rtcp(std::slice::from_ref(p)).len(), 20);
                }
                _ => {}
            }
        }
        if !ours.is_empty() {
            let second = parse_rtcp(&write_rtcp(&ours)).expect("written RTCP must parse");
            assert_eq!(ours, second);
        }
    }
});
