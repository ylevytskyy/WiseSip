//! The four sample messages of RFC 5769 section 2. All bytes are typed in from there.

use wisesip_ice::stun::attr;
use wisesip_ice::{Builder, Class, IntegrityError, Message, StunError, long_term_key};

const PASSWORD: &[u8] = b"VOkJxbRl1RmTxUk/WvJxBt";
const TRANSACTION: &str = "b7e7a701 bc34d686 fa87dfae";

const REQUEST: &str = "
    00010058 2112a442 b7e7a701 bc34d686 fa87dfae
    80220010 5354554e 20746573 7420636c 69656e74
    00240004 6e0001ff
    80290008 932ff9b1 51263b36
    00060009 6576746a 3a683676 59202020
    00080014 9aeaa70c bfd8cb56 781ef2b5 b2d3f249 c1b571a2
    80280004 e57a3bcf";

const RESPONSE_IPV4: &str = "
    0101003c 2112a442 b7e7a701 bc34d686 fa87dfae
    8022000b 74657374 20766563 746f7220
    00200008 0001a147 e112a643
    00080014 2b91f599 fd9e90c3 8c7489f9 2af9ba53 f06be7d7
    80280004 c07d4c96";

const RESPONSE_IPV6: &str = "
    01010048 2112a442 b7e7a701 bc34d686 fa87dfae
    8022000b 74657374 20766563 746f7220
    00200014 0002a147 0113a9fa a5d3f179 bc25f4b5 bed2b9d9
    00080014 a382954e 4be67bf1 1784c97c 8292c275 bfe3ed41
    80280004 c8fb0b4c";

const LONG_TERM_REQUEST: &str = "
    00010060 2112a442 78ad3433 c6ad72c0 29da412e
    00060012 e3839ee3 8388e383 aae38383 e382afe3 82b90000
    0015001c 662f2f34 39396b39 35346436 4f4c3334 6f4c3946 53547679 36347341
    0014000b 6578616d 706c652e 6f726700
    00080014 f6702465 6dd64a3e 02b8e071 2e85c9a2 8ca89666";

const MATRIX_USER: &str = "\u{30DE}\u{30C8}\u{30EA}\u{30C3}\u{30AF}\u{30B9}";

fn unhex(text: &str) -> Vec<u8> {
    let digits: String = text.split_whitespace().collect();
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn section_2_1_the_request() {
    let bytes = unhex(REQUEST);
    let message = Message::parse(&bytes).unwrap();
    assert_eq!((message.class(), message.method()), (Class::Request, 1));
    assert_eq!(message.transaction().0[..], unhex(TRANSACTION));
    assert_eq!(
        message.attribute(attr::SOFTWARE),
        Some(&b"STUN test client"[..])
    );
    assert_eq!(
        message.attribute(attr::PRIORITY),
        Some(&unhex("6e0001ff")[..])
    );
    assert_eq!(
        message.attribute(attr::ICE_CONTROLLED),
        Some(&unhex("932ff9b1 51263b36")[..])
    );
    assert_eq!(message.attribute(attr::USERNAME), Some(&b"evtj:h6vY"[..]));
    assert!(message.has_fingerprint());
    assert_eq!(message.check_integrity(PASSWORD), Ok(()));
}

#[test]
fn section_2_2_the_ipv4_response() {
    let bytes = unhex(RESPONSE_IPV4);
    let message = Message::parse(&bytes).unwrap();
    assert_eq!((message.class(), message.method()), (Class::Success, 1));
    assert_eq!(message.attribute(attr::SOFTWARE), Some(&b"test vector"[..]));
    assert_eq!(
        message.xor_mapped_address(),
        Some("192.0.2.1:32853".parse().unwrap())
    );
    assert!(message.has_fingerprint());
    assert_eq!(message.check_integrity(PASSWORD), Ok(()));
}

#[test]
fn section_2_3_the_ipv6_response() {
    let bytes = unhex(RESPONSE_IPV6);
    let message = Message::parse(&bytes).unwrap();
    assert_eq!(
        message.xor_mapped_address(),
        Some(
            "[2001:db8:1234:5678:11:2233:4455:6677]:32853"
                .parse()
                .unwrap()
        )
    );
    assert!(message.has_fingerprint());
    assert_eq!(message.check_integrity(PASSWORD), Ok(()));
}

#[test]
fn section_2_4_the_request_with_long_term_credentials() {
    let bytes = unhex(LONG_TERM_REQUEST);
    let message = Message::parse(&bytes).unwrap();
    assert_eq!(
        message.attribute(attr::USERNAME),
        Some(MATRIX_USER.as_bytes())
    );
    assert_eq!(message.attribute(attr::REALM), Some(&b"example.org"[..]));
    assert!(!message.has_fingerprint());
    // The password as it is after SASLprep, which we leave to the caller.
    let key = long_term_key(MATRIX_USER, "example.org", "TheMatrIX");
    assert_eq!(message.check_integrity(&key), Ok(()));
}

/// The fourth sample pads with zero bytes, as we do, so our writer must make the same bytes.
#[test]
fn our_writer_makes_the_fourth_sample_byte_for_byte() {
    let expected = unhex(LONG_TERM_REQUEST);
    let transaction = Message::parse(&expected).unwrap().transaction();
    let written = Builder::new(Class::Request, 1, transaction)
        .attribute(attr::USERNAME, MATRIX_USER.as_bytes())
        .attribute(attr::NONCE, b"f//499k954d6OL34oL9FSTvy64sA")
        .attribute(attr::REALM, b"example.org")
        .finish(
            Some(&long_term_key(MATRIX_USER, "example.org", "TheMatrIX")),
            false,
        );
    assert_eq!(written, Ok(expected));
}

/// The fingerprint covers every byte of the first three samples. A change can also hide it (a
/// longer username that swallows it), so what must never happen is a changed message that has one.
#[test]
fn a_message_with_any_changed_bit_does_not_pass_for_one_with_a_fingerprint() {
    for sample in [REQUEST, RESPONSE_IPV4, RESPONSE_IPV6] {
        let good = unhex(sample);
        for bit in 0..good.len() * 8 {
            let mut bad = good.clone();
            bad[bit / 8] ^= 1 << (bit % 8);
            assert!(
                !Message::parse(&bad).is_ok_and(|message| message.has_fingerprint()),
                "bit {bit}"
            );
        }
    }
}

/// The fourth sample has no fingerprint, so the integrity check alone must find the change.
#[test]
fn any_changed_bit_fails_the_integrity_check() {
    let good = unhex(LONG_TERM_REQUEST);
    let key = long_term_key(MATRIX_USER, "example.org", "TheMatrIX");
    for bit in 0..good.len() * 8 {
        let mut bad = good.clone();
        bad[bit / 8] ^= 1 << (bit % 8);
        if let Ok(message) = Message::parse(&bad) {
            assert!(message.check_integrity(&key).is_err(), "bit {bit}");
        }
    }
}

#[test]
fn a_wrong_password_fails_the_integrity_check() {
    let bytes = unhex(REQUEST);
    let message = Message::parse(&bytes).unwrap();
    assert_eq!(
        message.check_integrity(b"VOkJxbRl1RmTxUk/WvJxBT"),
        Err(IntegrityError::Wrong)
    );
}

#[test]
fn every_shortened_sample_is_refused() {
    for sample in [REQUEST, RESPONSE_IPV4, RESPONSE_IPV6, LONG_TERM_REQUEST] {
        let bytes = unhex(sample);
        for len in 0..bytes.len() {
            assert!(
                matches!(
                    Message::parse(&bytes[..len]),
                    Err(StunError::NotStun | StunError::Malformed)
                ),
                "{len} bytes"
            );
        }
    }
}
