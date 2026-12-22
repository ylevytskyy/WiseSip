//! Known-answer tests on private items: the B.2 keystream, B.3 key derivation, the SRTCP index
//! start libsrtp's vector needs, and SRTCP index exhaustion. Every expected byte is typed in from
//! a published source, cited per test.

use super::*;

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// RFC 3711 Appendix B.3 master key and salt (https://www.rfc-editor.org/rfc/rfc3711, B.3).
/// libsrtp's `test_key` (test/srtp_driver.c:7465-7472) starts with the same 30 bytes.
fn b3_master(suite: SrtpSuite) -> SrtpKeys {
    SrtpKeys {
        suite,
        master_key: hex("E1F97A0D3E018BE0D64FA32C06DE4139").try_into().unwrap(),
        master_salt: hex("0EC675AD498AFEEBB6960B3AABE6").try_into().unwrap(),
    }
}

/// RFC 3711 Appendix B.3 (https://www.rfc-editor.org/rfc/rfc3711#appendix-B.3): cipher key,
/// cipher salt, and the first 20 octets of the auth key (HMAC-SHA1 takes a 160-bit key,
/// RFC 4568 §6.2.1).
#[test]
fn b3_key_derivation() {
    let k = DerivedKeys::rtp(&b3_master(SrtpSuite::AesCm128HmacSha1_80));
    assert_eq!(
        k.cipher_key.to_vec(),
        hex("C61E7A93744F39EE10734AFE3FF7A087")
    );
    assert_eq!(k.cipher_salt.to_vec(), hex("30CBBC08863D8C85D49DB34A9AE1"));
    assert_eq!(
        k.auth_key.to_vec(),
        hex("CEBE321F6FF7716B6FD4AB49AF256A15 6D38BAA4")
    );
}

/// RFC 3711 Appendix B.2 (https://www.rfc-editor.org/rfc/rfc3711#appendix-B.2): AES-CM
/// keystream, 65282 blocks from offset F0F1..FCFD0000; the first and last three blocks.
#[test]
fn b2_keystream() {
    let key: [u8; 16] = hex("2B7E151628AED2A6ABF7158809CF4F3C").try_into().unwrap();
    let iv: [u8; 16] = hex("F0F1F2F3F4F5F6F7F8F9FAFBFCFD0000").try_into().unwrap();
    let mut ks = vec![0u8; 1_044_512];
    aes_cm_keystream(&key, &iv, &mut ks);
    let block = |n: usize| ks[n * 16..n * 16 + 16].to_vec();
    assert_eq!(block(0), hex("E03EAD0935C95E80E166B16DD92B4EB4"));
    assert_eq!(block(1), hex("D23513162B02D0F72A43A2FE4A5F97AB"));
    assert_eq!(block(2), hex("41E95B3BB0A2E8DD477901E4FCA894C0"));
    assert_eq!(block(0xFEFF), hex("EC8CDF7398607CB0F2D21675EA9EA1E4"));
    assert_eq!(block(0xFF00), hex("362B7C3C6773516318A077D7FC5073AE"));
    assert_eq!(block(0xFF01), hex("6A2CC3787889374FBEB4C81B17BA6C44"));
}

/// libsrtp `srtp_validate()`, test/srtp_driver.c:2589-2626 at commit
/// c671cd8d0fba6b984e890e3ce1b150c8daccf364 (https://github.com/cisco/libsrtp).
const LIBSRTP_RTP_PLAIN: &str = "800f1234 decafbad cafebabe abababab abababab abababab abababab";
const LIBSRTP_RTP_CIPHER: &str = "800f1234 decafbad cafebabe 4e55dc4c e79978d8 8ca4d215 949d2402 \
                                  b78d6acc 99ea179b 8dbb";
/// `rtcp_plaintext_ref` and `srtcp_ciphertext`. The sender's first SRTCP index is 1
/// (`srtp_policy_set_srtcp_index(policy, 1)`, srtp_driver.c:2643), so the trailer is 80000001.
const LIBSRTP_RTCP_PLAIN: &str = "81c8000b cafebabe abababab abababab abababab abababab";
const LIBSRTP_SRTCP_CIPHER: &str = "81c8000b cafebabe 7128035b e487b9bd bef89041 f977a5a8 \
                                    80000001 993e08cd 54d6c123 0798";

#[test]
fn libsrtp_srtcp_vector() {
    let mut tx =
        SrtpContext::new(&b3_master(SrtpSuite::AesCm128HmacSha1_80)).with_first_srtcp_index(1);
    let mut packet = hex(LIBSRTP_RTCP_PLAIN);
    tx.protect_rtcp(&mut packet).unwrap();
    assert_eq!(packet, hex(LIBSRTP_SRTCP_CIPHER));

    let mut rx = SrtpContext::new(&b3_master(SrtpSuite::AesCm128HmacSha1_80));
    rx.unprotect_rtcp(&mut packet).unwrap();
    assert_eq!(packet, hex(LIBSRTP_RTCP_PLAIN));
}

/// Not an independent _32 vector: derived from libsrtp's _80 vectors by the rule that _32
/// differs from _80 only in the RTP tag length (RFC 4568 §6.2.2), which is the leftmost bits of
/// the HMAC (RFC 3711 §4.2), while SRTCP keeps the 80-bit tag (RFC 5764 §4.1.2). So the RTP
/// output is libsrtp's _80 vector with the tag cut to 4 bytes, and the SRTCP output is unchanged.
#[test]
fn libsrtp_vectors_under_the_32_suite() {
    let mut tx =
        SrtpContext::new(&b3_master(SrtpSuite::AesCm128HmacSha1_32)).with_first_srtcp_index(1);

    let mut rtp = hex(LIBSRTP_RTP_PLAIN);
    tx.protect_rtp(&mut rtp).unwrap();
    assert_eq!(rtp, hex(LIBSRTP_RTP_CIPHER)[..28 + 4]);

    let mut rtcp = hex(LIBSRTP_RTCP_PLAIN);
    tx.protect_rtcp(&mut rtcp).unwrap();
    assert_eq!(rtcp, hex(LIBSRTP_SRTCP_CIPHER));
}

/// The SRTCP index is 31 bits (RFC 3711 §3.4): after 2^31 - 1 the sender must stop, not wrap
/// into the E-bit.
#[test]
fn srtcp_index_exhaustion_is_refused() {
    let mut tx = SrtpContext::new(&b3_master(SrtpSuite::AesCm128HmacSha1_80))
        .with_first_srtcp_index(0x7fff_ffff);
    let mut last = hex(LIBSRTP_RTCP_PLAIN);
    tx.protect_rtcp(&mut last).unwrap();
    assert_eq!(
        &last[24..28],
        &[0xff, 0xff, 0xff, 0xff],
        "E=1, index 2^31 - 1"
    );

    let mut next = hex(LIBSRTP_RTCP_PLAIN);
    assert_eq!(tx.protect_rtcp(&mut next), Err(SrtpError::IndexExhausted));
    assert_eq!(
        next,
        hex(LIBSRTP_RTCP_PLAIN),
        "a refused packet is left as it was"
    );
}
