use std::fs;
use std::path::PathBuf;

use wisesip_crypto::{Md5, Sha256, md5, sha256};

fn vector_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors")
        .join(name)
}

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "odd hex length");
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).expect("hex"))
        .collect()
}

/// Parses a CAVP `.rsp` file into (message, digest) pairs. The message length
/// comes from `Len` (bits), because the `Len = 0` record carries a dummy `Msg = 00`.
fn parse_rsp(name: &str) -> Vec<(Vec<u8>, Vec<u8>)> {
    let text = fs::read_to_string(vector_path(name)).expect("read rsp");
    let mut out = Vec::new();
    let (mut len, mut msg): (Option<usize>, Option<Vec<u8>>) = (None, None);
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("Len = ") {
            len = Some(v.trim().parse().expect("Len"));
        } else if let Some(v) = line.strip_prefix("Msg = ") {
            msg = Some(unhex(v.trim()));
        } else if let Some(v) = line.strip_prefix("MD = ") {
            let bytes = len.take().expect("Len before MD") / 8;
            let mut m = msg.take().expect("Msg before MD");
            m.truncate(bytes);
            assert_eq!(m.len(), bytes, "message shorter than Len");
            out.push((m, unhex(v.trim())));
        }
    }
    out
}

/// Parses RFC 1321 A.5 lines of the form `MD5 ("msg") = hex`, which the RFC wraps.
fn parse_rfc1321() -> Vec<(Vec<u8>, Vec<u8>)> {
    let text = fs::read_to_string(vector_path("rfc1321-a5.txt")).expect("read rfc");
    let mut records: Vec<String> = Vec::new();
    for line in text.lines() {
        if line.starts_with("MD5 (\"") {
            records.push(line.to_string());
        } else if let Some(last) = records.last_mut() {
            last.push_str(line.trim_end());
        }
    }
    records
        .iter()
        .map(|r| {
            let rest = r.strip_prefix("MD5 (\"").unwrap();
            let (msg, digest) = rest.split_once("\") =").expect("record shape");
            (msg.as_bytes().to_vec(), unhex(digest.trim()))
        })
        .collect()
}

#[test]
fn md5_matches_every_rfc1321_test_suite_digest() {
    let vectors = parse_rfc1321();
    assert_eq!(vectors.len(), 7);
    for (msg, digest) in vectors {
        assert_eq!(
            md5(&msg).to_vec(),
            digest,
            "msg {:?}",
            String::from_utf8_lossy(&msg)
        );
    }
}

#[test]
fn sha256_matches_every_cavp_short_message_digest() {
    let vectors = parse_rsp("SHA256ShortMsg.rsp");
    assert_eq!(vectors.len(), 65);
    for (msg, digest) in vectors {
        assert_eq!(sha256(&msg).to_vec(), digest, "len {}", msg.len());
    }
}

#[test]
fn sha256_matches_every_cavp_long_message_digest() {
    let vectors = parse_rsp("SHA256LongMsg.rsp");
    assert_eq!(vectors.len(), 64);
    for (msg, digest) in vectors {
        assert_eq!(sha256(&msg).to_vec(), digest, "len {}", msg.len());
    }
}

#[test]
fn streaming_hashers_match_vectors_when_fed_byte_by_byte() {
    for (msg, digest) in parse_rfc1321() {
        let mut h = Md5::new();
        msg.iter().for_each(|b| h.update(&[*b]));
        assert_eq!(h.finalize().to_vec(), digest);
    }
    for (msg, digest) in parse_rsp("SHA256ShortMsg.rsp") {
        let mut h = Sha256::new();
        msg.iter().for_each(|b| h.update(&[*b]));
        assert_eq!(h.finalize().to_vec(), digest);
    }
}

/// Digests of N bytes of `a` around the 55/56 and 64-byte padding boundaries (see the file header).
fn boundary_vectors() -> Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    let text = fs::read_to_string(vector_path("padding-boundaries.txt")).expect("read boundaries");
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (
                vec![b'a'; f[0].parse().expect("N")],
                unhex(f[1]),
                unhex(f[2]),
            )
        })
        .collect()
}

#[test]
fn md5_matches_digests_at_every_padding_boundary_length() {
    let vectors = boundary_vectors();
    assert_eq!(vectors.len(), 8);
    for (msg, md5_digest, _) in vectors {
        assert_eq!(md5(&msg).to_vec(), md5_digest, "len {}", msg.len());
    }
}

#[test]
fn sha256_matches_digests_at_every_padding_boundary_length() {
    for (msg, _, sha_digest) in boundary_vectors() {
        assert_eq!(sha256(&msg).to_vec(), sha_digest, "len {}", msg.len());
    }
}
