//! Feedback packets (RFC 4585 section 6.3.1, RFC 5104 section 4.3.1) against hand-built bytes.

use wisesip_rtp::{RtcpError, RtcpPacket, parse_rtcp, write_rtcp};

/// A picture loss indication from 0xAABBCCDD about source 0x01020304.
const PLI: [u8; 12] = [
    0x81, 206, 0x00, 0x02, 0xAA, 0xBB, 0xCC, 0xDD, 0x01, 0x02, 0x03, 0x04,
];
/// A full intra request from 0x0A0B0C0D, header media source 0, entry 0x05060708, number 0x2A.
const FIR: [u8; 20] = [
    0x84, 206, 0x00, 0x04, 0x0A, 0x0B, 0x0C, 0x0D, 0, 0, 0, 0, 0x05, 0x06, 0x07, 0x08, 0x2A, 0, 0,
    0,
];
/// An empty receiver report from 0x11223344.
const RR: [u8; 8] = [0x80, 201, 0x00, 0x01, 0x11, 0x22, 0x33, 0x44];

fn pli() -> RtcpPacket {
    RtcpPacket::PictureLossIndication {
        sender_ssrc: 0xAABB_CCDD,
        media_ssrc: 0x0102_0304,
    }
}

fn fir() -> RtcpPacket {
    RtcpPacket::FullIntraRequest {
        sender_ssrc: 0x0A0B_0C0D,
        media_ssrc: 0,
        entry_ssrc: 0x0506_0708,
        sequence: 0x2A,
    }
}

fn rr() -> RtcpPacket {
    RtcpPacket::ReceiverReport {
        ssrc: 0x1122_3344,
        reports: vec![],
    }
}

#[test]
fn picture_loss_indication_parses_with_both_ssrcs() {
    assert_eq!(parse_rtcp(&PLI), Ok(vec![pli()]));
}

#[test]
fn picture_loss_indication_serializes_to_the_same_bytes() {
    assert_eq!(write_rtcp(&[pli()]), PLI);
}

#[test]
fn full_intra_request_parses_with_entry_ssrc_and_sequence() {
    assert_eq!(parse_rtcp(&FIR), Ok(vec![fir()]));
}

#[test]
fn full_intra_request_serializes_to_the_same_bytes() {
    assert_eq!(write_rtcp(&[fir()]), FIR);
}

#[test]
fn feedback_after_a_receiver_report_parses_in_a_compound_packet() {
    let mut bytes = RR.to_vec();
    bytes.extend_from_slice(&PLI);
    bytes.extend_from_slice(&FIR);
    assert_eq!(parse_rtcp(&bytes), Ok(vec![rr(), pli(), fir()]));
}

#[test]
fn feedback_after_a_receiver_report_serializes_to_the_same_compound_bytes() {
    let mut bytes = RR.to_vec();
    bytes.extend_from_slice(&PLI);
    bytes.extend_from_slice(&FIR);
    assert_eq!(write_rtcp(&[rr(), pli(), fir()]), bytes);
}

#[test]
fn a_packet_after_feedback_still_parses() {
    let mut bytes = PLI.to_vec();
    bytes.extend_from_slice(&RR);
    assert_eq!(parse_rtcp(&bytes), Ok(vec![pli(), rr()]));
}

#[test]
fn a_length_field_longer_than_the_datagram_is_an_error() {
    let mut bytes = PLI;
    bytes[3] = 0x03;
    assert_eq!(parse_rtcp(&bytes), Err(RtcpError::BadLength));
    let mut bytes = FIR;
    bytes[3] = 0x05;
    assert_eq!(parse_rtcp(&bytes), Err(RtcpError::BadLength));
}

#[test]
fn a_picture_loss_indication_with_a_wrong_length_field_is_an_error() {
    // Length 1 leaves no room for the media source; length 3 carries four stray bytes.
    let mut short = PLI[..8].to_vec();
    short[3] = 0x01;
    assert_eq!(parse_rtcp(&short), Err(RtcpError::BadLength));
    let mut long = PLI.to_vec();
    long.extend_from_slice(&[0; 4]);
    long[3] = 0x03;
    assert_eq!(parse_rtcp(&long), Err(RtcpError::BadLength));
}

#[test]
fn a_full_intra_request_without_an_entry_is_an_error() {
    let mut bytes = FIR[..12].to_vec();
    bytes[3] = 0x02;
    assert_eq!(parse_rtcp(&bytes), Err(RtcpError::BadLength));
}

#[test]
fn a_full_intra_request_with_two_entries_parses_to_two_requests() {
    let mut bytes = FIR.to_vec();
    bytes.extend_from_slice(&[0x09, 0x09, 0x09, 0x09, 0x2B, 0, 0, 0]);
    bytes[3] = 0x06;
    let second = RtcpPacket::FullIntraRequest {
        sender_ssrc: 0x0A0B_0C0D,
        media_ssrc: 0,
        entry_ssrc: 0x0909_0909,
        sequence: 0x2B,
    };
    assert_eq!(parse_rtcp(&bytes), Ok(vec![fir(), second]));
}

#[test]
fn other_feedback_formats_stay_other() {
    // Format 3 (reference picture selection) and a transport feedback packet (type 205).
    let mut psfb = PLI;
    psfb[0] = 0x83;
    assert_eq!(
        parse_rtcp(&psfb),
        Ok(vec![RtcpPacket::Other { packet_type: 206 }])
    );
    let mut rtpfb = PLI;
    rtpfb[1] = 205;
    assert_eq!(
        parse_rtcp(&rtpfb),
        Ok(vec![RtcpPacket::Other { packet_type: 205 }])
    );
}
