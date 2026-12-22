//! Known-answer tests through the public provider. Every expected byte comes from a source
//! outside this crate, cited per test.

use wisesip_core::{SrtpKeys, SrtpProvider, SrtpSuite};
use wisesip_srtp_rustcrypto::RustCryptoSrtp;

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// RFC 3711 Appendix B.3 master key and salt (https://www.rfc-editor.org/rfc/rfc3711, B.3).
/// libsrtp's `test_key` (test/srtp_driver.c:7465-7472) starts with the same 30 bytes.
fn b3_master() -> SrtpKeys {
    SrtpKeys {
        suite: SrtpSuite::AesCm128HmacSha1_80,
        master_key: hex("E1F97A0D3E018BE0D64FA32C06DE4139").try_into().unwrap(),
        master_salt: hex("0EC675AD498AFEEBB6960B3AABE6").try_into().unwrap(),
    }
}

/// libsrtp `srtp_validate()`, test/srtp_driver.c:2589-2607 at commit
/// c671cd8d0fba6b984e890e3ce1b150c8daccf364 (https://github.com/cisco/libsrtp):
/// `srtp_plaintext_ref` and `srtp_ciphertext`, profile aes128_cm_sha1_80, SSRC 0xcafebabe,
/// key `test_key` (srtp_driver.c:7465-7472), which is the RFC 3711 B.3 master key and salt.
const LIBSRTP_RTP_PLAIN: &str = "800f1234 decafbad cafebabe abababab abababab abababab abababab";
const LIBSRTP_RTP_CIPHER: &str = "800f1234 decafbad cafebabe 4e55dc4c e79978d8 8ca4d215 949d2402 \
                                  b78d6acc 99ea179b 8dbb";

#[test]
fn libsrtp_rtp_vector() {
    let mut tx = RustCryptoSrtp.session(&b3_master());
    let mut packet = hex(LIBSRTP_RTP_PLAIN);
    tx.protect_rtp(&mut packet).unwrap();
    assert_eq!(packet, hex(LIBSRTP_RTP_CIPHER));

    let mut rx = RustCryptoSrtp.session(&b3_master());
    rx.unprotect_rtp(&mut packet).unwrap();
    assert_eq!(packet, hex(LIBSRTP_RTP_PLAIN));
}

// The vectors below come from `tests/reference/srtp_ref.py`, an RFC 3711 reference written
// apart from this crate (AES from the openssl CLI, HMAC-SHA1 from Python's stdlib). It first
// reproduces libsrtp's SRTP and SRTCP vectors and prints nothing else if they do not match.
// Reproduce: `python3 -I crates/wisesip-srtp-rustcrypto/tests/reference/srtp_ref.py`. A second,
// separately written reference gave the same ROC 1 packets. Same key as `b3_master`, SSRC
// cafebabe, payload 16 x AB as in libsrtp's packet.

/// srtp-ref.py "roc0 seq ffff", "roc1 seq 0000", "roc1 seq 0005": the sequence wraps, so the
/// last two carry ROC 1 in the IV (RFC 3711 §4.1.1) and big-endian in the tag input (§4.2).
const REF_ROC: [(&str, &str); 3] = [
    (
        "800fffff decafbad cafebabe abababab abababab abababab abababab",
        "800fffff decafbad cafebabe f36e96fc 87ac0175 8cea5f94 ba171db8 1149c9c4 9efa93c1 b483",
    ),
    (
        "800f0000 decafbad cafebabe abababab abababab abababab abababab",
        "800f0000 decafbad cafebabe 24ecf92d 9c97bf2a c679b796 fdfd365a 267beecd c5645659 0e62",
    ),
    (
        "800f0005 decafbad cafebabe abababab abababab abababab abababab",
        "800f0005 decafbad cafebabe 6d7b4b63 e747c44c 69723400 4307164b 6d1715d4 5a17678d 4bf6",
    ),
];

#[test]
fn roc_1_packets_match_the_reference() {
    let mut tx = RustCryptoSrtp.session(&b3_master());
    let mut rx = RustCryptoSrtp.session(&b3_master());
    for (plain, cipher) in REF_ROC {
        let mut packet = hex(plain);
        tx.protect_rtp(&mut packet).unwrap();
        assert_eq!(packet, hex(cipher), "protect {plain}");
        rx.unprotect_rtp(&mut packet).unwrap();
        assert_eq!(packet, hex(plain), "unprotect {cipher}");
    }
}

/// srtp-ref.py "srtcp E=0 index 2": an SRTCP packet sent unencrypted (E=0, RFC 3711 §3.4) and
/// authenticated. The receiver must hand back the body as it is, not decrypt it.
const REF_SRTCP_E0: &str = "81c8000b cafebabe abababab abababab abababab abababab \
                            00000002 93973c07 6d2fff84 95e4";

#[test]
fn srtcp_with_e_bit_clear_is_not_decrypted() {
    let mut rx = RustCryptoSrtp.session(&b3_master());
    let mut packet = hex(REF_SRTCP_E0);
    rx.unprotect_rtcp(&mut packet).unwrap();
    assert_eq!(
        packet,
        hex("81c8000b cafebabe abababab abababab abababab abababab")
    );
}

/// srtp-ref.py "x+csrc roc0 seq 1234": V=2, X=1, CC=1, CSRC 11111111, header extension BEDE
/// with one word 22222222. The CSRC and the extension are header (RFC 3711 §3.1): plaintext
/// but authenticated; only the 16 payload bytes are encrypted.
const REF_X_CSRC_PLAIN: &str = "910f1234 decafbad cafebabe 11111111 bede0001 22222222 \
                                abababab abababab abababab abababab";
const REF_X_CSRC_CIPHER: &str = "910f1234 decafbad cafebabe 11111111 bede0001 22222222 \
                                 4e55dc4c e79978d8 8ca4d215 949d2402 71e15531 d9613c9e 3921";

#[test]
fn csrc_and_header_extension_stay_plaintext() {
    let mut tx = RustCryptoSrtp.session(&b3_master());
    let mut packet = hex(REF_X_CSRC_PLAIN);
    tx.protect_rtp(&mut packet).unwrap();
    assert_eq!(packet, hex(REF_X_CSRC_CIPHER));
    assert_eq!(
        packet[..24],
        hex(REF_X_CSRC_PLAIN)[..24],
        "header unchanged"
    );

    let mut rx = RustCryptoSrtp.session(&b3_master());
    rx.unprotect_rtp(&mut packet).unwrap();
    assert_eq!(packet, hex(REF_X_CSRC_PLAIN));
}
