//! The envelope for non-text message bodies, and its base64 codec (RFC 4648).
use wisesip_sip::{
    envelope::{base64_decode, base64_encode, unwrap, wrap},
    pager::MediaType,
};

#[test]
fn base64_matches_the_rfc_4648_test_vectors() {
    let vectors: [(&str, &str); 7] = [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ];
    for (plain, encoded) in vectors {
        assert_eq!(base64_encode(plain.as_bytes()), encoded, "{plain:?}");
    }
}

#[test]
fn base64_round_trips_every_byte_value_at_every_length_mod_3() {
    // The last two characters of the alphabet, from a literal worked by hand.
    assert_eq!(base64_encode(&[0xfb, 0xff, 0xfe]), "+//+");
    assert_eq!(base64_decode("+//+").unwrap(), [0xfb, 0xff, 0xfe]);
    assert_eq!(base64_decode("Zm9vYmE=").unwrap(), b"fooba");
    let all: Vec<u8> = (0..=255).collect();
    for len in 0..=all.len() {
        let slice = &all[..len];
        let encoded = base64_encode(slice);
        assert_eq!(encoded.len() % 4, 0, "length {len}");
        assert_eq!(base64_decode(&encoded).unwrap(), slice, "length {len}");
    }
}

#[test]
fn wrap_writes_the_envelope_format_and_unwrap_reads_it_back() {
    let ct = MediaType::parse("Application/JSON").unwrap();
    let wrapped = wrap(&ct, b"{\"a\":1}");
    assert_eq!(
        wrapped,
        b"WSENV/1\nContent-Type: application/json\n\neyJhIjoxfQ==".to_vec()
    );
    let (inner, bytes) = unwrap(&wrapped).unwrap().unwrap();
    assert_eq!(inner.essence(), "application/json");
    assert_eq!(bytes, b"{\"a\":1}");
}

#[test]
fn unwrap_is_none_for_a_body_that_is_not_an_envelope_and_takes_crlf_line_ends() {
    assert!(unwrap(b"hello").is_none());
    assert!(unwrap(b"").is_none());
    assert!(unwrap(b"WSENV/2\nContent-Type: a/b\n\nAA==").is_none());
    assert!(unwrap(b"WSENV/1x\nContent-Type: a/b\n\nAA==").is_none());
    let (inner, bytes) =
        unwrap(b"WSENV/1\r\nContent-Type: application/json\r\n\r\neyJhIjoxfQ==\r\n")
            .unwrap()
            .unwrap();
    assert_eq!(inner.essence(), "application/json");
    assert_eq!(bytes, b"{\"a\":1}");
}

#[test]
fn unwrap_reports_broken_base64_and_a_missing_content_type_line() {
    let broken: [&[u8]; 6] = [
        b"WSENV/1\nContent-Type: a/b\n\nAA=",
        b"WSENV/1\nContent-Type: a/b\n\nA*==",
        b"WSENV/1\nContent-Type: a/b\n\nAA==AAAA",
        b"WSENV/1\n\nAA==",
        b"WSENV/1\nX-Other: a/b\n\nAA==",
        b"WSENV/1\nContent-Type: nonsense\n\nAA==",
    ];
    for body in broken {
        let result = unwrap(body).expect("starts with the magic line");
        assert!(result.is_err(), "{:?}", String::from_utf8_lossy(body));
    }
}
