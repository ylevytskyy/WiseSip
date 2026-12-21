//! RTP packets (RFC 3550 section 5.1), against hand-built bytes.
use wisesip_rtp::{RtpError, RtpHeader, RtpPacket, write_rtp};

/// version 2, no padding, no extension, no CSRC; PT 0; sequence 1; timestamp 160;
/// SSRC 0xdeadbeef.
const HEADER: [u8; 12] = [
    0x80, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0xa0, 0xde, 0xad, 0xbe, 0xef,
];

fn packet(first: u8, second: u8, rest: &[u8]) -> Vec<u8> {
    let mut bytes = HEADER.to_vec();
    bytes[0] = first;
    bytes[1] = second;
    bytes.extend_from_slice(rest);
    bytes
}

#[test]
fn a_plain_packet_gives_its_header_fields_and_payload() {
    let bytes = packet(0x80, 0x00, &[1, 2, 3]);
    let p = RtpPacket::parse(&bytes).unwrap();
    assert!(!p.marker);
    assert_eq!(p.payload_type, 0);
    assert_eq!(p.sequence, 1);
    assert_eq!(p.timestamp, 160);
    assert_eq!(p.ssrc, 0xdead_beef);
    assert_eq!(p.csrc, []);
    assert_eq!(p.payload, [1, 2, 3]);
}

#[test]
fn the_marker_bit_and_the_payload_type_share_the_second_byte() {
    let bytes = packet(0x80, 0x88, &[7]);
    let p = RtpPacket::parse(&bytes).unwrap();
    assert!(p.marker);
    assert_eq!(p.payload_type, 8);
    let bytes = packet(0x80, 0x7f, &[7]);
    let p = RtpPacket::parse(&bytes).unwrap();
    assert!(!p.marker);
    assert_eq!(p.payload_type, 127);
}

#[test]
fn contributing_sources_come_before_the_payload() {
    let bytes = packet(0x82, 0x00, &[0, 0, 0, 1, 0, 0, 0, 2, 9, 9]);
    let p = RtpPacket::parse(&bytes).unwrap();
    assert_eq!(p.csrc, [1, 2]);
    assert_eq!(p.payload, [9, 9]);
}

#[test]
fn a_header_extension_is_skipped() {
    // Profile 0xbede, length 1 word, 4 bytes of extension, then the payload.
    let bytes = packet(
        0x90,
        0x00,
        &[0xbe, 0xde, 0x00, 0x01, 0xaa, 0xbb, 0xcc, 0xdd, 5, 6],
    );
    let p = RtpPacket::parse(&bytes).unwrap();
    assert_eq!(p.payload, [5, 6]);
}

#[test]
fn padding_is_removed_from_the_payload() {
    // The last byte says how many bytes of padding there are, itself included.
    let bytes = packet(0xa0, 0x00, &[9, 9, 0, 0, 3]);
    let p = RtpPacket::parse(&bytes).unwrap();
    assert_eq!(p.payload, [9, 9]);
    // Padding may be all there is.
    let bytes = packet(0xa0, 0x00, &[0, 2]);
    assert_eq!(RtpPacket::parse(&bytes).unwrap().payload, []);
}

#[test]
fn an_empty_payload_is_a_packet() {
    assert_eq!(RtpPacket::parse(&HEADER).unwrap().payload, []);
}

#[test]
fn malformed_packets_are_errors_not_panics() {
    assert_eq!(RtpPacket::parse(&[]), Err(RtpError::TooShort));
    assert_eq!(RtpPacket::parse(&HEADER[..11]), Err(RtpError::TooShort));
    assert_eq!(
        RtpPacket::parse(&packet(0x40, 0x00, &[1])),
        Err(RtpError::BadVersion(1))
    );
    // Two CSRCs announced, one present.
    assert_eq!(
        RtpPacket::parse(&packet(0x82, 0x00, &[0, 0, 0, 1])),
        Err(RtpError::TooShort)
    );
    // An extension header cut short, and one whose length runs past the end.
    assert_eq!(
        RtpPacket::parse(&packet(0x90, 0x00, &[0xbe, 0xde])),
        Err(RtpError::TooShort)
    );
    assert_eq!(
        RtpPacket::parse(&packet(0x90, 0x00, &[0xbe, 0xde, 0x00, 0x02, 1, 2, 3, 4])),
        Err(RtpError::TooShort)
    );
    // Padding longer than what is there, a zero count, and the bit set on an empty payload.
    assert_eq!(
        RtpPacket::parse(&packet(0xa0, 0x00, &[1, 2, 4])),
        Err(RtpError::BadPadding)
    );
    assert_eq!(
        RtpPacket::parse(&packet(0xa0, 0x00, &[1, 2, 0])),
        Err(RtpError::BadPadding)
    );
    assert_eq!(
        RtpPacket::parse(&packet(0xa0, 0x00, &[])),
        Err(RtpError::BadPadding)
    );
}

#[test]
fn a_written_packet_is_the_same_bytes_and_reads_back() {
    let header = RtpHeader {
        marker: false,
        payload_type: 0,
        sequence: 1,
        timestamp: 160,
        ssrc: 0xdead_beef,
    };
    assert_eq!(
        write_rtp(&header, &[1, 2, 3]),
        packet(0x80, 0x00, &[1, 2, 3])
    );

    let header = RtpHeader {
        marker: true,
        payload_type: 8,
        sequence: 65535,
        timestamp: 0xffff_ff60,
        ssrc: 1,
    };
    let bytes = write_rtp(&header, &[4; 160]);
    let p = RtpPacket::parse(&bytes).unwrap();
    assert_eq!(
        (p.marker, p.payload_type, p.sequence, p.timestamp, p.ssrc),
        (true, 8, 65535, 0xffff_ff60, 1)
    );
    assert_eq!(p.payload, [4; 160]);
    // Only 7 bits of payload type exist.
    let odd = RtpHeader {
        payload_type: 200,
        ..header
    };
    assert_eq!(
        RtpPacket::parse(&write_rtp(&odd, &[]))
            .unwrap()
            .payload_type,
        72
    );
}
