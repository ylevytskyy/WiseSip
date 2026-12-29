//! What the samples of RFC 5769 do not show: damaged, hostile and unusual messages.

use proptest::prelude::*;
use wisesip_ice::stun::attr;
use wisesip_ice::{Builder, Class, IntegrityError, Message, StunError, TransactionId};

const ID: TransactionId = TransactionId([7; 12]);
const KEY: &[u8] = b"a key";

fn response() -> Builder {
    Builder::new(Class::Success, 1, ID)
}

/// Appends an attribute to a finished message and corrects the length in its header.
fn append(message: &mut Vec<u8>, kind: u16, value: &[u8]) {
    assert!(value.len().is_multiple_of(4));
    message.extend(kind.to_be_bytes());
    message.extend((value.len() as u16).to_be_bytes());
    message.extend(value);
    let len = (message.len() - 20) as u16;
    message[2..4].copy_from_slice(&len.to_be_bytes());
}

/// RFC 8489 section 14.5: what follows the integrity attribute is not covered by it, so it must
/// not be believed. Anyone on the way could have added it.
#[test]
fn an_attribute_after_the_integrity_is_not_seen() {
    let mut bytes = response().finish(Some(KEY), false).unwrap();
    append(&mut bytes, attr::USERNAME, b"evil");
    append(
        &mut bytes,
        attr::XOR_MAPPED_ADDRESS,
        &[0, 1, 0, 0, 0, 0, 0, 0],
    );
    let message = Message::parse(&bytes).unwrap();
    assert_eq!(message.check_integrity(KEY), Ok(()));
    assert_eq!(message.attribute(attr::USERNAME), None);
    assert_eq!(message.xor_mapped_address(), None);
}

#[test]
fn a_message_without_integrity_says_so() {
    let bytes = response().finish(None, true).unwrap();
    let message = Message::parse(&bytes).unwrap();
    assert_eq!(message.check_integrity(KEY), Err(IntegrityError::Missing));
}

#[test]
fn an_integrity_or_fingerprint_of_the_wrong_length_is_malformed() {
    for (kind, len) in [
        (attr::MESSAGE_INTEGRITY, 0),
        (attr::MESSAGE_INTEGRITY, 16),
        (attr::MESSAGE_INTEGRITY, 24),
        (attr::FINGERPRINT, 0),
        (attr::FINGERPRINT, 8),
    ] {
        let mut bytes = response().finish(None, false).unwrap();
        append(&mut bytes, kind, &vec![0; len]);
        assert_eq!(
            Message::parse(&bytes).err(),
            Some(StunError::Malformed),
            "{kind:#x} {len}"
        );
    }
}

/// The CRC-32 of RFC 1952 section 8, bit by bit.
fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, b| {
        (0..8).fold(crc ^ u32::from(*b), |c, _| {
            (c >> 1) ^ if c & 1 == 1 { 0xedb8_8320 } else { 0 }
        })
    })
}

/// The fingerprint here is right for the whole length, so only its place is wrong.
#[test]
fn a_fingerprint_that_is_not_last_is_malformed() {
    let mut bytes = response().finish(None, false).unwrap();
    bytes[2..4].copy_from_slice(&16u16.to_be_bytes());
    let fingerprint = crc32(&bytes) ^ 0x5354_554e;
    append(&mut bytes, attr::FINGERPRINT, &fingerprint.to_be_bytes());
    let mut alone = response().finish(None, true).unwrap();
    assert!(Message::parse(&alone).is_ok());
    append(&mut bytes, attr::SOFTWARE, b"late");
    assert_eq!(Message::parse(&bytes).err(), Some(StunError::Malformed));
    append(&mut alone, attr::SOFTWARE, b"late");
    assert_eq!(
        Message::parse(&alone).err(),
        Some(StunError::WrongFingerprint)
    );
}

#[test]
fn an_attribute_that_claims_more_than_there_is_is_malformed() {
    let mut bytes = response().finish(None, false).unwrap();
    append(&mut bytes, attr::SOFTWARE, b"four");
    for claimed in [5u16, 8, 0xfffc, 0xffff] {
        bytes[22..24].copy_from_slice(&claimed.to_be_bytes());
        assert_eq!(
            Message::parse(&bytes).err(),
            Some(StunError::Malformed),
            "{claimed}"
        );
    }
}

#[test]
fn an_address_of_the_wrong_length_or_family_is_none() {
    for value in [
        &[][..],
        &[0, 1, 0, 0],
        &[0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        &[0, 2, 0, 0, 0, 0, 0, 0],
        &[0, 3, 0, 0, 0, 0, 0, 0],
    ] {
        let bytes = response()
            .attribute(attr::XOR_MAPPED_ADDRESS, value)
            .finish(None, false)
            .unwrap();
        assert_eq!(
            Message::parse(&bytes).unwrap().xor_mapped_address(),
            None,
            "{value:?}"
        );
    }
}

/// RFC 8489 section 14.8: the class is 3 to 6 and the number 0 to 99.
#[test]
fn an_error_code_is_read_and_a_bad_one_is_none() {
    let read = |value: &[u8]| {
        let bytes = Builder::new(Class::Error, 1, ID)
            .attribute(attr::ERROR_CODE, value)
            .finish(None, false)
            .unwrap();
        Message::parse(&bytes).unwrap().error_code()
    };
    assert_eq!(
        read(b"\0\0\x04\x01Unauthorized"),
        Some((401, "Unauthorized".to_owned()))
    );
    assert_eq!(read(b"\0\0\x05\x00"), Some((500, String::new())));
    assert_eq!(
        read(b"\0\0\x04\x01\xff"),
        Some((401, "\u{fffd}".to_owned()))
    );
    for bad in [
        &b""[..],
        b"\0\0\x04",
        b"\0\0\x02\x01",
        b"\0\0\x07\x01",
        b"\0\0\x04\x64",
    ] {
        assert_eq!(read(bad), None, "{bad:?}");
    }
}

#[test]
fn unknown_attributes_that_must_be_understood_are_listed() {
    let bytes = response()
        .attribute(0x7fff, b"")
        .attribute(0x8000, b"")
        .attribute(attr::REALM, b"r")
        .finish(Some(KEY), true)
        .unwrap();
    let message = Message::parse(&bytes).unwrap();
    assert_eq!(message.unknown_required(&[attr::REALM]), [0x7fff]);
    assert_eq!(message.unknown_required(&[attr::REALM, 0x7fff]), []);
}

#[test]
fn a_message_too_long_for_its_length_field_is_not_written() {
    let long = vec![0; 0xffff];
    assert_eq!(
        response()
            .attribute(attr::SOFTWARE, &long)
            .finish(None, false),
        Err(StunError::TooLong)
    );
    assert_eq!(
        response()
            .attribute(attr::SOFTWARE, &vec![0; 0x1_0004])
            .finish(None, false),
        Err(StunError::TooLong)
    );
    // The longest that fits, 65532 bytes after the header.
    let bytes = response()
        .attribute(attr::SOFTWARE, &long[..65528])
        .finish(None, false)
        .unwrap();
    assert_eq!(bytes.len(), 20 + 65532);
    assert!(Message::parse(&bytes).is_ok());
}

/// RTP, RTCP and DTLS share the port with STUN (RFC 7983): none of them may pass for it. The
/// first two bits tell RTP and RTCP, and the cookie tells DTLS.
#[test]
fn other_protocols_are_not_stun() {
    for first in [0x40u8, 0x80, 0x81, 0xc8] {
        let mut bytes = response().finish(None, false).unwrap();
        bytes[0] = first;
        assert_eq!(
            Message::parse(&bytes).err(),
            Some(StunError::NotStun),
            "{first:#x}"
        );
    }
    let mut no_cookie = response().finish(None, false).unwrap();
    no_cookie[4] ^= 1;
    assert_eq!(Message::parse(&no_cookie).err(), Some(StunError::NotStun));
}

proptest! {
    #[test]
    fn what_is_written_reads_back(
        class in prop_oneof![
            Just(Class::Request), Just(Class::Indication), Just(Class::Success), Just(Class::Error)
        ],
        method in 0u16..0x1000,
        id in any::<[u8; 12]>(),
        value in proptest::collection::vec(any::<u8>(), 0..40),
        address in any::<std::net::SocketAddr>(),
        signed in any::<bool>(),
        fingerprint in any::<bool>(),
    ) {
        let bytes = Builder::new(class, method, TransactionId(id))
            .attribute(attr::NONCE, &value)
            .xor_address(attr::XOR_MAPPED_ADDRESS, address)
            .finish(signed.then_some(KEY), fingerprint)
            .unwrap();
        let message = Message::parse(&bytes).unwrap();
        prop_assert_eq!((message.class(), message.method()), (class, method));
        prop_assert_eq!(message.transaction(), TransactionId(id));
        prop_assert_eq!(message.attribute(attr::NONCE), Some(&value[..]));
        let read = message.xor_mapped_address().unwrap();
        prop_assert_eq!((read.ip(), read.port()), (address.ip(), address.port()));
        prop_assert_eq!(message.check_integrity(KEY).is_ok(), signed);
        prop_assert_eq!(message.has_fingerprint(), fingerprint);
    }

    #[test]
    fn random_bytes_do_no_harm(mut bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
        // Half of them with a right header, so that the attributes are reached.
        if bytes.len() >= 20 && bytes[0] & 1 == 0 {
            bytes[0] &= 0x3f;
            let len = (bytes.len() - 20) & !3;
            bytes.truncate(20 + len);
            bytes[2..4].copy_from_slice(&(len as u16).to_be_bytes());
            bytes[4..8].copy_from_slice(&0x2112_a442u32.to_be_bytes());
        }
        if let Ok(message) = Message::parse(&bytes) {
            let _ = message.check_integrity(KEY);
            let _ = message.xor_mapped_address();
            let _ = message.error_code();
            let _ = message.unknown_required(&[]);
        }
    }
}
