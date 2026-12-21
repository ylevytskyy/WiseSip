//! Frame assembly: RTP packets of one H.264 stream in, whole pictures or "picture lost" out.

use wisesip_rtp::RtpPacket;
use wisesip_rtp::video_assembly::{Assembled, Picture, VideoAssembly};

const SSRC: u32 = 0x1234_5678;

/// A packet whose payload is a single NAL unit packet (type 1) carrying `tag`.
fn nal(tag: u8) -> Vec<u8> {
    vec![0x41, tag]
}

fn push(a: &mut VideoAssembly, seq: u16, ts: u32, marker: bool, payload: &[u8]) -> Vec<Assembled> {
    a.push(&RtpPacket {
        marker,
        payload_type: 96,
        sequence: seq,
        timestamp: ts,
        ssrc: SSRC,
        csrc: Vec::new(),
        payload,
    })
}

fn picture(ts: u32, nals: Vec<Vec<u8>>) -> Assembled {
    Assembled::Picture(Picture {
        timestamp: ts,
        nals,
    })
}

#[test]
fn three_packets_of_one_timestamp_pushed_out_of_order_yield_one_picture_when_the_marker_is_in() {
    let mut a = VideoAssembly::new();
    assert!(push(&mut a, 11, 9000, false, &nal(2)).is_empty());
    assert!(push(&mut a, 10, 9000, false, &nal(1)).is_empty());
    let out = push(&mut a, 12, 9000, true, &nal(3));
    assert_eq!(out, vec![picture(9000, vec![nal(1), nal(2), nal(3)])]);
}

#[test]
fn a_missing_middle_packet_is_lost_once_when_the_next_picture_arrives_and_never_delivered() {
    let mut a = VideoAssembly::new();
    assert!(push(&mut a, 10, 9000, false, &nal(1)).is_empty());
    assert!(push(&mut a, 12, 9000, true, &nal(3)).is_empty());
    let out = push(&mut a, 13, 12000, true, &nal(4));
    assert_eq!(
        out,
        vec![
            Assembled::Lost { timestamp: 9000 },
            picture(12000, vec![nal(4)])
        ]
    );
    // Nothing more is said about the lost picture, even when its stragglers come.
    assert!(push(&mut a, 11, 9000, false, &nal(2)).is_empty());
    assert!(push(&mut a, 14, 15000, true, &nal(5)).len() == 1);
}

#[test]
fn a_lost_marker_packet_does_not_stall_the_next_picture_settles_the_previous_one() {
    let mut a = VideoAssembly::new();
    assert!(push(&mut a, 10, 9000, false, &nal(1)).is_empty());
    assert!(push(&mut a, 11, 9000, false, &nal(2)).is_empty());
    // The marker packet (12) never arrives.
    // The picture after the lost-marker one starts at an unknown place: lost too.
    assert_eq!(
        push(&mut a, 13, 12000, true, &nal(4)),
        vec![
            Assembled::Lost { timestamp: 9000 },
            Assembled::Lost { timestamp: 12000 }
        ]
    );
    // The one after that is judged from the marker of the one before.
    assert_eq!(
        push(&mut a, 14, 15000, true, &nal(5)),
        vec![picture(15000, vec![nal(5)])]
    );
}

#[test]
fn pictures_in_order_are_delivered_one_by_one() {
    let mut a = VideoAssembly::new();
    assert!(push(&mut a, 1, 3000, false, &nal(1)).is_empty());
    assert_eq!(
        push(&mut a, 2, 3000, true, &nal(2)),
        vec![picture(3000, vec![nal(1), nal(2)])]
    );
    assert_eq!(
        push(&mut a, 3, 6000, true, &nal(3)),
        vec![picture(6000, vec![nal(3)])]
    );
}

#[test]
fn sequence_numbers_wrapping_inside_a_picture_and_between_pictures_are_ordered() {
    let mut a = VideoAssembly::new();
    assert!(push(&mut a, 0, 3000, false, &nal(3)).is_empty());
    assert!(push(&mut a, 65534, 3000, false, &nal(1)).is_empty());
    assert!(push(&mut a, 1, 3000, true, &nal(4)).is_empty());
    assert_eq!(
        push(&mut a, 65535, 3000, false, &nal(2)),
        vec![picture(3000, vec![nal(1), nal(2), nal(3), nal(4)])]
    );
    // The next picture starts right after the wrap-around marker packet: no gap.
    assert_eq!(
        push(&mut a, 2, 6000, true, &nal(5)),
        vec![picture(6000, vec![nal(5)])]
    );
}

#[test]
fn timestamps_wrapping_past_the_32_bit_range_count_as_newer() {
    let mut a = VideoAssembly::new();
    let before = u32::MAX - 1000;
    let after = before.wrapping_add(3000);
    assert!(after < before);
    assert_eq!(
        push(&mut a, 1, before, true, &nal(1)),
        vec![picture(before, vec![nal(1)])]
    );
    assert!(push(&mut a, 2, after, false, &nal(2)).is_empty());
    assert_eq!(
        push(&mut a, 3, after, true, &nal(3)),
        vec![picture(after, vec![nal(2), nal(3)])]
    );
    // A straggler of the earlier picture is old, not new.
    assert!(push(&mut a, 1, before, true, &nal(1)).is_empty());
}

#[test]
fn duplicates_are_ignored_before_and_after_a_picture_is_delivered() {
    let mut a = VideoAssembly::new();
    assert!(push(&mut a, 1, 3000, false, &nal(1)).is_empty());
    assert!(push(&mut a, 1, 3000, false, &nal(1)).is_empty());
    let done = push(&mut a, 2, 3000, true, &nal(2));
    assert_eq!(done, vec![picture(3000, vec![nal(1), nal(2)])]);
    assert!(push(&mut a, 1, 3000, false, &nal(1)).is_empty());
    assert!(push(&mut a, 2, 3000, true, &nal(2)).is_empty());
    assert_eq!(
        push(&mut a, 3, 6000, true, &nal(3)),
        vec![picture(6000, vec![nal(3)])]
    );
}

#[test]
fn a_lost_picture_is_reported_once_even_when_its_packets_keep_coming() {
    let mut a = VideoAssembly::new();
    assert!(push(&mut a, 1, 3000, false, &nal(1)).is_empty());
    assert_eq!(
        push(&mut a, 5, 6000, false, &nal(5)),
        vec![Assembled::Lost { timestamp: 3000 }]
    );
    assert!(push(&mut a, 1, 3000, false, &nal(1)).is_empty());
    assert!(push(&mut a, 2, 3000, true, &nal(2)).is_empty());
    assert!(push(&mut a, 5, 6000, false, &nal(5)).is_empty());
    assert_eq!(
        push(&mut a, 6, 9000, true, &nal(6)),
        vec![
            Assembled::Lost { timestamp: 6000 },
            Assembled::Lost { timestamp: 9000 }
        ]
    );
}

#[test]
fn a_picture_that_starts_after_a_sequence_gap_from_the_previous_marker_is_lost() {
    let mut a = VideoAssembly::new();
    assert_eq!(
        push(&mut a, 10, 3000, true, &nal(1)),
        vec![picture(3000, vec![nal(1)])]
    );
    // Packet 11 is missing: it may have been the start of this picture.
    assert_eq!(
        push(&mut a, 12, 6000, true, &nal(2)),
        vec![Assembled::Lost { timestamp: 6000 }]
    );
}

const SPS: [u8; 3] = [0x67, 0x42, 0x01];
const PPS: [u8; 2] = [0x68, 0xce];
const IDR_SLICE: [u8; 3] = [0x65, 0x88, 0x04];
const P_SLICE: [u8; 3] = [0x41, 0x9a, 0x02];

/// A STAP-A packet payload holding `nals`.
fn stap_a(nals: &[&[u8]]) -> Vec<u8> {
    let mut out = vec![0x18];
    for nal in nals {
        out.extend_from_slice(&(nal.len() as u16).to_be_bytes());
        out.extend_from_slice(nal);
    }
    out
}

#[test]
fn a_keyframe_that_opens_with_its_parameter_sets_is_delivered_after_a_sequence_gap() {
    let mut a = VideoAssembly::new();
    assert_eq!(
        push(&mut a, 10, 3000, true, &nal(1)),
        vec![picture(3000, vec![nal(1)])]
    );
    // Packets 11 to 13 are a whole picture that never arrived; this one starts at 14 with an SPS,
    // which nothing of an earlier packet can precede, so none of its own packets is missing.
    assert!(push(&mut a, 14, 9000, false, &SPS).is_empty());
    assert!(push(&mut a, 15, 9000, false, &PPS).is_empty());
    assert_eq!(
        push(&mut a, 16, 9000, true, &IDR_SLICE),
        vec![picture(
            9000,
            vec![SPS.to_vec(), PPS.to_vec(), IDR_SLICE.to_vec()]
        )]
    );
    // The picture after it follows a known boundary.
    assert_eq!(
        push(&mut a, 17, 12000, true, &nal(2)),
        vec![picture(12000, vec![nal(2)])]
    );
}

#[test]
fn a_keyframe_in_one_aggregation_packet_after_a_sequence_gap_is_delivered_too() {
    let mut a = VideoAssembly::new();
    assert_eq!(
        push(&mut a, 10, 3000, true, &nal(1)),
        vec![picture(3000, vec![nal(1)])]
    );
    let payload = stap_a(&[&SPS, &PPS, &IDR_SLICE]);
    assert_eq!(
        push(&mut a, 12, 9000, true, &payload),
        vec![picture(
            9000,
            vec![SPS.to_vec(), PPS.to_vec(), IDR_SLICE.to_vec()]
        )]
    );
}

#[test]
fn a_picture_that_opens_with_an_sps_but_has_no_idr_slice_is_lost_after_a_sequence_gap() {
    let mut a = VideoAssembly::new();
    assert_eq!(
        push(&mut a, 10, 3000, true, &nal(1)),
        vec![picture(3000, vec![nal(1)])]
    );
    // It is predicted from the picture that never arrived.
    assert!(push(&mut a, 12, 9000, false, &SPS).is_empty());
    assert_eq!(
        push(&mut a, 13, 9000, true, &P_SLICE),
        vec![Assembled::Lost { timestamp: 9000 }]
    );
}

#[test]
fn a_keyframe_that_does_not_open_with_an_sps_is_lost_after_a_sequence_gap() {
    let mut a = VideoAssembly::new();
    assert_eq!(
        push(&mut a, 10, 3000, true, &nal(1)),
        vec![picture(3000, vec![nal(1)])]
    );
    // Its parameter sets may be the packets that are missing.
    assert!(push(&mut a, 12, 9000, false, &PPS).is_empty());
    assert_eq!(
        push(&mut a, 13, 9000, true, &IDR_SLICE),
        vec![Assembled::Lost { timestamp: 9000 }]
    );
}

#[test]
fn ten_thousand_packets_of_one_timestamp_that_never_complete_are_capped_and_lost_once() {
    let mut a = VideoAssembly::new();
    let payload = [0x41u8; 1000];
    let mut lost = 0;
    let mut held_until_lost = 0;
    for i in 0..10_000u32 {
        let out = push(&mut a, i as u16, 3000, false, &payload);
        if out.is_empty() && lost == 0 {
            held_until_lost += 1;
        }
        lost += out.len();
        for o in &out {
            assert_eq!(o, &Assembled::Lost { timestamp: 3000 });
        }
    }
    assert_eq!(lost, 1);
    // 256 KiB of 1,000-byte payloads: far fewer than the 10,000 pushed were ever held.
    assert!(held_until_lost <= 262, "held {held_until_lost} packets");
    // The picture after it starts at an unknown place, so it is lost; the next one is delivered.
    assert_eq!(
        push(&mut a, 10_000, 6000, true, &nal(1)),
        vec![Assembled::Lost { timestamp: 6000 }]
    );
    assert_eq!(
        push(&mut a, 10_001, 9000, true, &nal(2)),
        vec![picture(9000, vec![nal(2)])]
    );
}

#[test]
fn ten_thousand_packets_each_of_a_new_picture_that_never_completes_hold_one_picture() {
    let mut a = VideoAssembly::new();
    let mut lost = Vec::new();
    for i in 0..10_000u32 {
        for o in push(&mut a, (i * 2) as u16, i * 3000, false, &nal(1)) {
            let Assembled::Lost { timestamp } = o else {
                panic!("a picture without a marker was delivered");
            };
            lost.push(timestamp);
        }
    }
    // Each picture settles once, when the next arrives; the last one still waits.
    assert_eq!(lost.len(), 9_999);
    assert!(lost.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn a_picture_with_more_packets_than_the_cap_is_lost_whatever_their_size() {
    let mut a = VideoAssembly::new();
    let mut lost = 0;
    for i in 0..1_000u16 {
        lost += push(&mut a, i, 3000, false, &nal(1)).len();
    }
    assert_eq!(lost, 1);
}

#[test]
fn a_payload_the_depacketizer_rejects_makes_the_picture_lost() {
    // An FU-A continuation with no start; then a payload with the forbidden bit; then an empty one.
    for bad in [&[0x7c, 0x01, 0xaa][..], &[0xc1, 0x00][..], &[][..]] {
        let mut a = VideoAssembly::new();
        assert!(push(&mut a, 1, 3000, false, &nal(1)).is_empty());
        assert_eq!(
            push(&mut a, 2, 3000, true, bad),
            vec![Assembled::Lost { timestamp: 3000 }]
        );
    }
}

#[test]
fn a_picture_whose_last_fragment_never_ends_is_lost_not_delivered_in_part() {
    let mut a = VideoAssembly::new();
    let start = [0x7c, 0x81, 1, 2, 3]; // FU-A, start bit, type 1
    assert!(push(&mut a, 1, 3000, false, &nal(1)).is_empty());
    assert_eq!(
        push(&mut a, 2, 3000, true, &start),
        vec![Assembled::Lost { timestamp: 3000 }]
    );
}

#[test]
fn pictures_packetized_at_1200_bytes_come_back_as_the_same_nal_units() {
    let big_idr: Vec<u8> = std::iter::once(0x65)
        .chain((0..5000u32).map(|i| (i * 7 % 251) as u8))
        .collect();
    let small_sps = vec![0x67, 0x42, 0xc0, 0x1e];
    let big_p: Vec<u8> = std::iter::once(0x41)
        .chain((0..2500u32).map(|i| (i * 13 % 241) as u8))
        .collect();
    let pictures = [
        vec![small_sps.clone(), big_idr.clone()],
        vec![big_p.clone()],
        vec![nal(9)],
    ];
    let mut a = VideoAssembly::new();
    let mut seq = 65_530u16; // wraps during the first picture
    let mut got = Vec::new();
    for (n, nals) in pictures.iter().enumerate() {
        let payloads = wisesip_rtp::h264::packetize(nals, 1200).unwrap();
        assert!(payloads.iter().all(|p| p.len() <= 1200));
        let last = payloads.len() - 1;
        for (i, p) in payloads.iter().enumerate() {
            got.extend(push(&mut a, seq, 90_000 * (n as u32 + 1), i == last, p));
            seq = seq.wrapping_add(1);
        }
    }
    let expected: Vec<Assembled> = pictures
        .iter()
        .enumerate()
        .map(|(n, nals)| picture(90_000 * (n as u32 + 1), nals.clone()))
        .collect();
    assert_eq!(got, expected);
}

#[test]
fn a_picture_after_one_that_lost_its_marker_is_lost_even_if_its_own_packets_are_contiguous() {
    let mut a = VideoAssembly::new();
    assert!(push(&mut a, 10, 3000, false, &nal(1)).is_empty());
    assert!(push(&mut a, 11, 3000, false, &nal(2)).is_empty());
    // Marker 12 is lost. Picture B lost its first packet (13) and nothing says so by itself.
    assert_eq!(
        push(&mut a, 14, 6000, false, &nal(4)),
        vec![Assembled::Lost { timestamp: 3000 }]
    );
    assert_eq!(
        push(&mut a, 15, 6000, true, &nal(5)),
        vec![Assembled::Lost { timestamp: 6000 }]
    );
    // The picture after that is judged from B's marker.
    assert_eq!(
        push(&mut a, 16, 9000, true, &nal(6)),
        vec![picture(9000, vec![nal(6)])]
    );
}

#[test]
fn a_picture_after_an_oversized_one_is_lost_and_the_next_is_delivered() {
    let mut a = VideoAssembly::new();
    let mut seq = 0u16;
    let mut lost = 0;
    for _ in 0..1_000 {
        lost += push(&mut a, seq, 3000, false, &nal(1)).len();
        seq = seq.wrapping_add(1);
    }
    assert_eq!(lost, 1);
    assert_eq!(
        push(&mut a, seq, 6000, true, &nal(2)),
        vec![Assembled::Lost { timestamp: 6000 }]
    );
    assert_eq!(
        push(&mut a, seq.wrapping_add(1), 9000, true, &nal(3)),
        vec![picture(9000, vec![nal(3)])]
    );
}

/// Ten seconds on the 90 kHz clock.
const TEN_SECONDS: u32 = 900_000;

#[test]
fn one_packet_more_than_ten_seconds_away_from_the_newest_changes_nothing_in_either_direction() {
    for far in [
        5_000_000u32,                    // a minute ahead
        9000u32.wrapping_sub(2_000_000), // twenty seconds behind
        9000 + TEN_SECONDS + 1,          // just over the limit ahead
    ] {
        let mut a = VideoAssembly::new();
        assert_eq!(
            push(&mut a, 1, 9000, true, &nal(1)),
            vec![picture(9000, vec![nal(1)])]
        );
        // The stray, then the real stream goes on: no loss, no picture shown twice.
        assert!(push(&mut a, 900, far, true, &nal(9)).is_empty(), "{far}");
        assert_eq!(
            push(&mut a, 2, 12000, true, &nal(2)),
            vec![picture(12000, vec![nal(2)])],
            "{far}"
        );
        assert_eq!(
            push(&mut a, 3, 15000, true, &nal(3)),
            vec![picture(15000, vec![nal(3)])],
            "{far}"
        );
    }
}

#[test]
fn a_timestamp_just_inside_ten_seconds_is_an_ordinary_newer_picture() {
    let mut a = VideoAssembly::new();
    push(&mut a, 1, 9000, true, &nal(1));
    let near = 9000 + TEN_SECONDS;
    assert_eq!(
        push(&mut a, 2, near, true, &nal(2)),
        vec![Assembled::Picture(Picture {
            timestamp: near,
            nals: vec![nal(2)]
        })]
    );
}

#[test]
fn three_packets_in_a_row_far_from_the_newest_restart_the_stream_and_the_pending_picture_is_lost() {
    for restart in [100_000_000u32, 20_000_000u32.wrapping_sub(30_000_000)] {
        let mut a = VideoAssembly::new();
        push(&mut a, 1, 20_000_000, true, &nal(1));
        // A picture of two packets, the second not yet arrived.
        assert!(push(&mut a, 2, 20_006_000, false, &nal(2)).is_empty());
        // The clock restarts: the first two packets of it are held back, the third restarts.
        assert!(
            push(&mut a, 500, restart, true, &nal(5)).is_empty(),
            "{restart}"
        );
        assert!(push(&mut a, 501, restart + 6000, true, &nal(6)).is_empty());
        assert_eq!(
            push(&mut a, 502, restart + 12000, true, &nal(7)),
            vec![
                Assembled::Lost {
                    timestamp: 20_006_000
                },
                // Where the restarted stream began is not known: its first picture is lost too.
                Assembled::Lost {
                    timestamp: restart + 12000
                },
            ],
            "{restart}"
        );
        assert_eq!(
            push(&mut a, 503, restart + 18000, true, &nal(8)),
            vec![picture(restart + 18000, vec![nal(8)])]
        );
    }
}

#[test]
fn far_packets_that_a_real_packet_interrupts_do_not_add_up_to_a_restart() {
    let mut a = VideoAssembly::new();
    push(&mut a, 1, 9000, true, &nal(1));
    for step in 0..10u16 {
        let (seq, ts) = (2 + step, 12000 + 3000 * u32::from(step));
        // Two strays, then a real picture: never three in a row.
        assert!(push(&mut a, 900, 50_000_000, true, &nal(9)).is_empty());
        assert!(push(&mut a, 901, 50_006_000, true, &nal(9)).is_empty());
        assert_eq!(
            push(&mut a, seq, ts, true, &nal(2)),
            vec![picture(ts, vec![nal(2)])]
        );
    }
}

#[test]
fn an_fu_a_restart_inside_a_picture_makes_it_lost_not_delivered_without_the_unfinished_unit() {
    let mut a = VideoAssembly::new();
    // Start A, start B (the first never ended), end B: the marker packet completes the picture.
    assert!(push(&mut a, 1, 100, false, &[0x7c, 0x85, b'A', b'A']).is_empty());
    assert!(push(&mut a, 2, 100, false, &[0x7c, 0x85, b'B']).is_empty());
    assert_eq!(
        push(&mut a, 3, 100, true, &[0x7c, 0x45, b'C']),
        vec![Assembled::Lost { timestamp: 100 }]
    );
}

#[test]
fn a_single_nal_unit_inside_an_open_fu_a_makes_the_picture_lost() {
    let mut a = VideoAssembly::new();
    assert!(push(&mut a, 1, 100, false, &[0x7c, 0x85, 1]).is_empty());
    assert_eq!(
        push(&mut a, 2, 100, true, &nal(2)),
        vec![Assembled::Lost { timestamp: 100 }]
    );
}
