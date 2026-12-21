//! The RFC 4733 section 2.3 event payload, against hand-built bytes.
use wisesip_rtp::dtmf::{DtmfError, DtmfEvent, code_digit, digit_code};

#[test]
fn bytes_give_event_end_bit_volume_and_duration() {
    // event 5; E=1, R=0, volume 10 (0b001010) -> 0b1000_1010; duration 0x0123.
    let e = DtmfEvent::parse(&[0x05, 0x8a, 0x01, 0x23]).unwrap();
    assert_eq!(
        e,
        DtmfEvent {
            event: 5,
            end: true,
            volume: 10,
            duration: 0x0123
        }
    );
}

#[test]
fn the_reserved_bit_is_not_the_end_bit_and_not_part_of_the_volume() {
    // R=1, E=0, volume 0: only bit 6 set.
    let e = DtmfEvent::parse(&[0x01, 0x40, 0x00, 0xa0]).unwrap();
    assert!(!e.end);
    assert_eq!(e.volume, 0);
    // E=1, R=0, volume 0: only bit 7 set.
    let e = DtmfEvent::parse(&[0x01, 0x80, 0x00, 0xa0]).unwrap();
    assert!(e.end);
    assert_eq!(e.volume, 0);
    // Every volume bit set, E and R clear.
    let e = DtmfEvent::parse(&[0x01, 0x3f, 0x00, 0xa0]).unwrap();
    assert!(!e.end);
    assert_eq!(e.volume, 63);
}

#[test]
fn the_duration_is_read_in_network_order() {
    let e = DtmfEvent::parse(&[0x00, 0x00, 0x00, 0xa0]).unwrap();
    assert_eq!(e.duration, 160);
    let e = DtmfEvent::parse(&[0x00, 0x00, 0xff, 0x01]).unwrap();
    assert_eq!(e.duration, 0xff01);
}

#[test]
fn a_payload_shorter_than_four_bytes_is_an_error() {
    for len in 0..4 {
        assert_eq!(
            DtmfEvent::parse(&[0x05, 0x8a, 0x01, 0x23][..len]),
            Err(DtmfError::TooShort),
            "length {len}"
        );
    }
}

#[test]
fn bytes_after_the_first_four_are_ignored() {
    let e = DtmfEvent::parse(&[0x05, 0x8a, 0x01, 0x23, 0xff, 0xff]).unwrap();
    assert_eq!(e.event, 5);
    assert_eq!(e.duration, 0x0123);
}

#[test]
fn an_event_serializes_to_the_hand_built_bytes() {
    let e = DtmfEvent {
        event: 5,
        end: true,
        volume: 10,
        duration: 0x0123,
    };
    assert_eq!(e.write(), [0x05, 0x8a, 0x01, 0x23]);
    let e = DtmfEvent {
        event: 11,
        end: false,
        volume: 63,
        duration: 0xff01,
    };
    assert_eq!(e.write(), [0x0b, 0x3f, 0xff, 0x01]);
}

#[test]
fn a_volume_above_six_bits_cannot_reach_the_end_or_reserved_bits() {
    let e = DtmfEvent {
        event: 1,
        end: false,
        volume: 0xff,
        duration: 0,
    };
    assert_eq!(e.write(), [0x01, 0x3f, 0x00, 0x00]);
}

#[test]
fn serializing_clears_the_reserved_bit_that_parsing_ignored() {
    let e = DtmfEvent::parse(&[0x01, 0xc5, 0x00, 0xa0]).unwrap();
    assert_eq!(e.write(), [0x01, 0x85, 0x00, 0xa0]);
}

#[test]
fn hand_built_bytes_survive_parse_then_write() {
    for bytes in [
        [0x00, 0x00, 0x00, 0x00],
        [0x0f, 0xbf, 0xff, 0xff],
        [0x0a, 0x0a, 0x00, 0xa0],
        [0x10, 0x80, 0x12, 0x34],
    ] {
        assert_eq!(DtmfEvent::parse(&bytes).unwrap().write(), bytes);
    }
}

#[test]
fn the_sixteen_digits_map_to_codes_0_to_15_and_back() {
    let table = [
        ('0', 0u8),
        ('1', 1),
        ('2', 2),
        ('3', 3),
        ('4', 4),
        ('5', 5),
        ('6', 6),
        ('7', 7),
        ('8', 8),
        ('9', 9),
        ('*', 10),
        ('#', 11),
        ('A', 12),
        ('B', 13),
        ('C', 14),
        ('D', 15),
    ];
    for (digit, code) in table {
        assert_eq!(digit_code(digit), Some(code), "digit {digit}");
        assert_eq!(code_digit(code), Some(digit), "code {code}");
    }
}

#[test]
fn a_character_that_is_not_a_digit_has_no_code() {
    for c in ['a', 'E', ' ', 'x', '\u{660}', '\0'] {
        assert_eq!(digit_code(c), None, "char {c:?}");
    }
}

#[test]
fn an_event_code_above_15_parses_as_not_a_digit_without_an_error() {
    let e = DtmfEvent::parse(&[16, 0x00, 0x00, 0xa0]).unwrap();
    assert_eq!(e.event, 16);
    assert_eq!(e.digit(), None);
    assert_eq!(code_digit(16), None);
    assert_eq!(code_digit(255), None);
    let e = DtmfEvent::parse(&[255, 0x80, 0x00, 0xa0]).unwrap();
    assert_eq!(e.digit(), None);
}

#[test]
fn a_parsed_event_names_its_digit() {
    assert_eq!(DtmfEvent::parse(&[11, 0, 0, 0]).unwrap().digit(), Some('#'));
    assert_eq!(DtmfEvent::parse(&[10, 0, 0, 0]).unwrap().digit(), Some('*'));
}
