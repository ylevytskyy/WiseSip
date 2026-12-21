//! H.264 RTP payload format (RFC 6184, packetization mode 1): layouts against hand-built bytes,
//! round trips, and malformed payloads.
use proptest::prelude::*;
use wisesip_h264::{Encoder, EncoderConfig, Frame};
use wisesip_rtp::h264::{Depacketizer, H264PayloadError, packetize, packetize_nal};

/// Feed every payload; the NAL units that come out, in order.
fn depacketize_all(payloads: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut d = Depacketizer::new();
    let mut out = Vec::new();
    for p in payloads {
        out.extend(d.push(p).expect("a well-formed payload"));
    }
    out
}

// --- layouts ---

#[test]
fn a_nal_unit_that_fits_is_one_single_nal_unit_packet() {
    let nal = [0x67, 1, 2, 3];
    assert_eq!(packetize_nal(&nal, 1200).unwrap(), vec![nal.to_vec()]);
}

#[test]
fn a_nal_unit_exactly_as_long_as_the_limit_is_not_fragmented() {
    let nal = [0x41, 1, 2, 3, 4];
    assert_eq!(packetize_nal(&nal, 5).unwrap(), vec![nal.to_vec()]);
}

#[test]
fn a_nal_unit_one_byte_over_the_limit_becomes_two_fu_a_packets() {
    // Type 1, NRI 2: indicator 0x40 | 28 = 0x5c; start 0x81, end 0x41. Limit 5 leaves 3 body bytes.
    let nal = [0x41, 1, 2, 3, 4, 5];
    assert_eq!(
        packetize_nal(&nal, 5).unwrap(),
        vec![vec![0x5c, 0x81, 1, 2, 3], vec![0x5c, 0x41, 4, 5]]
    );
}

#[test]
fn fu_a_packets_carry_nri_in_the_indicator_and_the_type_in_the_fragment_header() {
    // IDR (type 5, NRI 3), 10 body bytes, 4 per packet: start, middle, end.
    let nal = [0x65, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19];
    assert_eq!(
        packetize_nal(&nal, 6).unwrap(),
        vec![
            vec![0x7c, 0x85, 10, 11, 12, 13],
            vec![0x7c, 0x05, 14, 15, 16, 17],
            vec![0x7c, 0x45, 18, 19],
        ]
    );
}

#[test]
fn packetize_keeps_the_order_of_the_nal_units() {
    let nals = [vec![0x67, 1], vec![0x68, 2], vec![0x65, 3, 4, 5, 6]];
    assert_eq!(
        packetize(&nals, 4).unwrap(),
        vec![
            vec![0x67, 1],
            vec![0x68, 2],
            vec![0x7c, 0x85, 3, 4],
            vec![0x7c, 0x45, 5, 6],
        ]
    );
}

#[test]
fn a_stap_a_payload_gives_its_nal_units_in_order() {
    // Header: NRI 3, type 24; then (size, NAL) pairs.
    let payload = [0x78, 0, 3, 0x67, 1, 2, 0, 2, 0x68, 3];
    let mut d = Depacketizer::new();
    assert_eq!(
        d.push(&payload).unwrap(),
        vec![vec![0x67, 1, 2], vec![0x68, 3]]
    );
}

#[test]
fn a_single_nal_unit_payload_gives_that_nal_unit() {
    let mut d = Depacketizer::new();
    assert_eq!(d.push(&[0x41, 9, 8]).unwrap(), vec![vec![0x41, 9, 8]]);
}

#[test]
fn fu_a_packets_reassemble_the_nal_unit_at_the_end_bit() {
    let mut d = Depacketizer::new();
    assert_eq!(
        d.push(&[0x7c, 0x85, 10, 11]).unwrap(),
        Vec::<Vec<u8>>::new()
    );
    assert_eq!(d.push(&[0x7c, 0x05, 12]).unwrap(), Vec::<Vec<u8>>::new());
    assert_eq!(
        d.push(&[0x7c, 0x45, 13]).unwrap(),
        vec![vec![0x65, 10, 11, 12, 13]]
    );
}

#[test]
fn the_reassembled_header_takes_nri_from_the_indicator_and_type_from_the_fragment_header() {
    // Indicator NRI 1 (0x3c), fragment type 7: header 0x27.
    let mut d = Depacketizer::new();
    d.push(&[0x3c, 0x87, 1]).unwrap();
    assert_eq!(d.push(&[0x3c, 0x47, 2]).unwrap(), vec![vec![0x27, 1, 2]]);
}

#[test]
fn a_new_fu_a_start_while_one_is_open_is_an_error_and_leaves_nothing_behind() {
    let mut d = Depacketizer::new();
    d.push(&[0x7c, 0x85, 1]).unwrap();
    assert_eq!(
        d.push(&[0x5c, 0x81, 7]),
        Err(H264PayloadError::FuInterrupted)
    );
    // Neither unit is kept: the end of the second one has no start.
    assert_eq!(
        d.push(&[0x5c, 0x41, 8]),
        Err(H264PayloadError::FuWithoutStart)
    );
    // The depacketizer reads on from a clean state.
    d.push(&[0x5c, 0x81, 7]).unwrap();
    assert_eq!(d.push(&[0x5c, 0x41, 8]).unwrap(), vec![vec![0x41, 7, 8]]);
}

#[test]
fn a_single_nal_unit_or_a_stap_a_while_an_fu_a_is_open_is_an_error() {
    let stap_a: &[u8] = &[24, 0, 2, 0x41, 9];
    for interrupting in [&[0x41u8, 5][..], stap_a] {
        let mut d = Depacketizer::new();
        d.push(&[0x7c, 0x85, 1]).unwrap();
        assert_eq!(d.push(interrupting), Err(H264PayloadError::FuInterrupted));
        assert_eq!(
            d.push(&[0x7c, 0x45, 2]),
            Err(H264PayloadError::FuWithoutStart)
        );
    }
}

#[test]
fn single_nal_units_and_stap_a_between_complete_fu_a_units_are_fine() {
    let mut d = Depacketizer::new();
    d.push(&[0x7c, 0x85, 1]).unwrap();
    assert_eq!(d.push(&[0x7c, 0x45, 2]).unwrap(), vec![vec![0x65, 1, 2]]);
    assert_eq!(d.push(&[0x41, 5]).unwrap(), vec![vec![0x41, 5]]);
    assert_eq!(d.push(&[24, 0, 2, 0x41, 9]).unwrap(), vec![vec![0x41, 9]]);
}

// --- malformed payloads ---

fn last_error(payloads: &[&[u8]]) -> H264PayloadError {
    let mut d = Depacketizer::new();
    let mut last = None;
    for p in payloads {
        last = Some(d.push(p));
    }
    last.unwrap().expect_err("the last payload is malformed")
}

#[test]
fn an_fu_a_without_a_start_is_an_error() {
    assert_eq!(
        last_error(&[&[0x7c, 0x05, 1]]),
        H264PayloadError::FuWithoutStart
    );
    assert_eq!(
        last_error(&[&[0x7c, 0x45, 1]]),
        H264PayloadError::FuWithoutStart
    );
}

#[test]
fn an_fu_a_after_a_single_nal_unit_interrupted_it_is_an_error() {
    assert_eq!(
        last_error(&[&[0x7c, 0x85, 1], &[0x41, 5], &[0x7c, 0x45, 2]]),
        H264PayloadError::FuWithoutStart
    );
}

#[test]
fn an_fu_a_after_a_reset_is_an_error() {
    let mut d = Depacketizer::new();
    d.push(&[0x7c, 0x85, 1]).unwrap();
    d.reset();
    assert_eq!(
        d.push(&[0x7c, 0x45, 2]),
        Err(H264PayloadError::FuWithoutStart)
    );
}

#[test]
fn an_fu_a_with_start_and_end_bits_together_is_an_error() {
    assert_eq!(
        last_error(&[&[0x7c, 0xc5, 1]]),
        H264PayloadError::BadFragment
    );
}

#[test]
fn an_fu_a_without_a_fragment_or_with_a_forbidden_inner_type_is_an_error() {
    assert_eq!(last_error(&[&[0x7c]]), H264PayloadError::Truncated);
    assert_eq!(last_error(&[&[0x7c, 0x85]]), H264PayloadError::BadFragment);
    assert_eq!(
        last_error(&[&[0x7c, 0x80, 1]]),
        H264PayloadError::ForbiddenType(0)
    );
    assert_eq!(
        last_error(&[&[0x7c, 0x98, 1]]),
        H264PayloadError::ForbiddenType(24)
    );
}

#[test]
fn a_truncated_stap_a_is_an_error() {
    assert_eq!(last_error(&[&[0x78]]), H264PayloadError::Truncated);
    assert_eq!(last_error(&[&[0x78, 0]]), H264PayloadError::Truncated);
    assert_eq!(
        last_error(&[&[0x78, 0, 3, 0x67, 1]]),
        H264PayloadError::Truncated
    );
    assert_eq!(
        last_error(&[&[0x78, 0, 2, 0x67, 1, 0, 2, 0x68]]),
        H264PayloadError::Truncated
    );
}

#[test]
fn a_stap_a_with_an_empty_unit_or_a_forbidden_unit_type_is_an_error() {
    assert_eq!(last_error(&[&[0x78, 0, 0]]), H264PayloadError::EmptyNal);
    assert_eq!(
        last_error(&[&[0x78, 0, 1, 0x00]]),
        H264PayloadError::ForbiddenType(0)
    );
    assert_eq!(
        last_error(&[&[0x78, 0, 1, 0x7c]]),
        H264PayloadError::ForbiddenType(28)
    );
}

#[test]
fn a_bad_stap_a_gives_no_nal_units_at_all() {
    let mut d = Depacketizer::new();
    assert!(d.push(&[0x78, 0, 2, 0x67, 1, 0, 5, 0x68]).is_err());
}

#[test]
fn types_this_receiver_does_not_take_are_forbidden() {
    for t in [0u8, 25, 26, 27, 29, 30, 31] {
        assert_eq!(
            last_error(&[&[0x60 | t, 1, 2, 3]]),
            H264PayloadError::ForbiddenType(t)
        );
    }
}

#[test]
fn a_payload_with_the_forbidden_zero_bit_set_is_an_error() {
    assert_eq!(last_error(&[&[0xc1, 1]]), H264PayloadError::ForbiddenBit);
    assert_eq!(
        last_error(&[&[0x80 | 28, 0x85, 1]]),
        H264PayloadError::ForbiddenBit
    );
}

#[test]
fn an_empty_payload_is_an_error_and_not_a_panic() {
    assert_eq!(last_error(&[&[]]), H264PayloadError::EmptyNal);
}

#[test]
fn packetize_refuses_an_empty_nal_unit_a_forbidden_type_and_a_limit_too_small_for_fu_a() {
    assert_eq!(packetize_nal(&[], 1200), Err(H264PayloadError::EmptyNal));
    assert_eq!(
        packetize_nal(&[0x00, 1], 1200),
        Err(H264PayloadError::ForbiddenType(0))
    );
    assert_eq!(
        packetize_nal(&[0x78, 1], 1200),
        Err(H264PayloadError::ForbiddenType(24))
    );
    assert_eq!(
        packetize_nal(&[0x80 | 0x41, 1], 1200),
        Err(H264PayloadError::ForbiddenBit)
    );
    assert_eq!(
        packetize_nal(&[0x41, 1, 2, 3], 2),
        Err(H264PayloadError::LimitTooSmall)
    );
    // A NAL unit that fits needs no fragment header, so a small limit is fine for it.
    assert_eq!(packetize_nal(&[0x41, 1], 2).unwrap(), vec![vec![0x41, 1]]);
}

// --- round trips ---

fn nal_strategy() -> impl Strategy<Value = Vec<u8>> {
    // Header byte: NRI 0..3, type 1..23; then 0..3000 body bytes.
    (
        0u8..4,
        1u8..24,
        proptest::collection::vec(any::<u8>(), 0..3000),
    )
        .prop_map(|(nri, t, body)| {
            let mut nal = vec![(nri << 5) | t];
            nal.extend(body);
            nal
        })
}

proptest! {
    #[test]
    fn random_nal_unit_lists_round_trip_at_any_payload_size(
        nals in proptest::collection::vec(nal_strategy(), 1..8),
        limit in 100usize..=1400,
    ) {
        let payloads = packetize(&nals, limit).unwrap();
        prop_assert!(payloads.iter().all(|p| !p.is_empty() && p.len() <= limit));
        prop_assert_eq!(depacketize_all(&payloads), nals);
    }
}

/// A 640x480 picture with a moving gradient and some noise from a fixed generator.
fn picture(n: u32) -> Frame {
    let (width, height) = (640u32, 480u32);
    let mut seed = 0x1234_5678u32 ^ n;
    let mut y = Vec::new();
    for row in 0..height {
        for col in 0..width {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = seed >> 28;
            y.push(((row + col + n * 7) % 220 + noise) as u8);
        }
    }
    let chroma = vec![128u8; (width * height / 4) as usize];
    Frame {
        width,
        height,
        poc: 0,
        y,
        u: chroma.clone(),
        v: chroma,
    }
}

#[test]
fn every_stream_the_encoder_produces_for_30_pictures_round_trips() {
    let mut encoder = Encoder::new(EncoderConfig {
        width: 640,
        height: 480,
        fps: 15,
        bitrate_bps: 0,
        fixed_qp: Some(24),
        keyframe_interval: 10,
        max_keyframe_bytes: 0,
    })
    .unwrap();
    let mut fragmented = 0;
    for n in 0..30 {
        let encoded = encoder.encode(&picture(n)).unwrap();
        let payloads = packetize(&encoded.nals, 1200).unwrap();
        fragmented += payloads.iter().filter(|p| p[0] & 0x1f == 28).count();
        assert!(payloads.iter().all(|p| p.len() <= 1200));
        assert_eq!(depacketize_all(&payloads), encoded.nals, "picture {n}");
    }
    assert!(fragmented > 0, "the stream must exercise FU-A");
}
