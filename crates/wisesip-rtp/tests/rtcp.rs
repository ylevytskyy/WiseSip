//! RTCP packets (RFC 3550 section 6.4), against a compound packet built by hand from the
//! section's layouts.
use wisesip_rtp::{ReportBlock, RtcpError, RtcpPacket, parse_rtcp, write_rtcp};

/// SR (one report block) + SDES (CNAME "a@b") + BYE.
fn compound() -> Vec<u8> {
    let mut b = Vec::new();
    // SR: V=2, RC=1, PT=200, length 12 (13 words).
    b.extend_from_slice(&[0x81, 200, 0x00, 12]);
    b.extend_from_slice(&0x1111_2222u32.to_be_bytes()); // sender SSRC
    b.extend_from_slice(&0x8000_0001_4000_0002u64.to_be_bytes()); // NTP timestamp
    b.extend_from_slice(&48_000u32.to_be_bytes()); // RTP timestamp
    b.extend_from_slice(&300u32.to_be_bytes()); // sender's packet count
    b.extend_from_slice(&48_000u32.to_be_bytes()); // sender's octet count
    // Report block.
    b.extend_from_slice(&0x3333_4444u32.to_be_bytes()); // SSRC of source
    b.push(25); // fraction lost
    b.extend_from_slice(&[0xff, 0xff, 0xfe]); // cumulative lost: -2 in 24 bits
    b.extend_from_slice(&65_541u32.to_be_bytes()); // extended highest sequence
    b.extend_from_slice(&9u32.to_be_bytes()); // jitter
    b.extend_from_slice(&0x0001_4000u32.to_be_bytes()); // last SR
    b.extend_from_slice(&98_304u32.to_be_bytes()); // delay since last SR
    // SDES: SC=1, PT=202, length 3 (4 words): SSRC, CNAME item, end, padding.
    b.extend_from_slice(&[0x81, 202, 0x00, 3]);
    b.extend_from_slice(&0x1111_2222u32.to_be_bytes());
    b.extend_from_slice(&[1, 3, b'a', b'@', b'b', 0, 0, 0]);
    // BYE: SC=1, PT=203, length 1.
    b.extend_from_slice(&[0x81, 203, 0x00, 1]);
    b.extend_from_slice(&0x1111_2222u32.to_be_bytes());
    b
}

fn block() -> ReportBlock {
    ReportBlock {
        ssrc: 0x3333_4444,
        fraction_lost: 25,
        cumulative_lost: -2,
        highest_sequence: 65_541,
        jitter: 9,
        last_sr: 0x0001_4000,
        delay_since_last_sr: 98_304,
    }
}

fn packets() -> Vec<RtcpPacket> {
    vec![
        RtcpPacket::SenderReport {
            ssrc: 0x1111_2222,
            ntp: 0x8000_0001_4000_0002,
            rtp_timestamp: 48_000,
            packets: 300,
            octets: 48_000,
            reports: vec![block()],
        },
        RtcpPacket::Sdes {
            ssrc: 0x1111_2222,
            cname: "a@b".into(),
        },
        RtcpPacket::Bye {
            ssrcs: vec![0x1111_2222],
        },
    ]
}

#[test]
fn a_compound_packet_gives_every_field_of_every_packet() {
    assert_eq!(parse_rtcp(&compound()), Ok(packets()));
}

#[test]
fn written_packets_are_the_same_bytes() {
    assert_eq!(write_rtcp(&packets()), compound());
}

#[test]
fn a_receiver_report_and_unknown_packet_types_are_read() {
    let mut b = vec![0x81, 201, 0x00, 7];
    b.extend_from_slice(&7u32.to_be_bytes());
    b.extend_from_slice(&compound()[28..52]);
    // An APP packet (204) of 3 words that we do not interpret.
    b.extend_from_slice(&[0x80, 204, 0x00, 2, 0, 0, 0, 7, b'n', b'a', b'm', b'e']);
    let rr = RtcpPacket::ReceiverReport {
        ssrc: 7,
        reports: vec![block()],
    };
    assert_eq!(
        parse_rtcp(&b),
        Ok(vec![rr.clone(), RtcpPacket::Other { packet_type: 204 }])
    );
    assert_eq!(write_rtcp(&[rr]), b[..32]);
    // A receiver report with nothing to report is 8 bytes.
    let empty = RtcpPacket::ReceiverReport {
        ssrc: 7,
        reports: vec![],
    };
    assert_eq!(write_rtcp(&[empty]), [0x80, 201, 0, 1, 0, 0, 0, 7]);
}

#[test]
fn a_cname_is_padded_to_a_word_boundary_whatever_its_length() {
    for cname in ["", "a", "ab", "abc", "abcd", "wisesip@192.0.2.1"] {
        let sdes = RtcpPacket::Sdes {
            ssrc: 5,
            cname: cname.into(),
        };
        let bytes = write_rtcp(std::slice::from_ref(&sdes));
        assert_eq!(bytes.len() % 4, 0, "{cname:?}");
        assert_eq!(parse_rtcp(&bytes), Ok(vec![sdes]), "{cname:?}");
    }
}

#[test]
fn malformed_packets_are_errors_not_panics() {
    let good = compound();
    assert_eq!(parse_rtcp(&[]), Err(RtcpError::TooShort));
    assert_eq!(parse_rtcp(&good[..3]), Err(RtcpError::TooShort));
    // The length field runs past the end of the datagram.
    assert_eq!(parse_rtcp(&good[..40]), Err(RtcpError::BadLength));
    let mut version = good.clone();
    version[0] = 0x41;
    assert_eq!(parse_rtcp(&version), Err(RtcpError::BadVersion(1)));
    // Two report blocks announced, room for one.
    let mut count = good.clone();
    count[0] = 0x82;
    assert_eq!(parse_rtcp(&count), Err(RtcpError::BadCount));
    // A BYE that announces more sources than it holds.
    assert_eq!(
        parse_rtcp(&[0x82, 203, 0, 1, 0, 0, 0, 1]),
        Err(RtcpError::BadCount)
    );
    // An SDES item whose length runs past its packet.
    assert_eq!(
        parse_rtcp(&[0x81, 202, 0, 2, 0, 0, 0, 1, 1, 9, b'a', 0]),
        Err(RtcpError::BadLength)
    );
    // A sender report too short for its fixed part.
    assert_eq!(
        parse_rtcp(&[0x80, 200, 0, 1, 0, 0, 0, 1]),
        Err(RtcpError::BadLength)
    );
}
