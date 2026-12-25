//! SHA-1 and HMAC-SHA1 against published examples. The expected bytes are typed in from the
//! documents named beside them, never taken from our own code.

use proptest::prelude::*;
use wisesip_crypto::{Sha1, hmac_sha1, sha1};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The examples of FIPS 180 for SHA-1, as RFC 3174 section 7.3 repeats them (TEST1 to TEST4).
#[test]
fn sha1_gives_the_published_digests() {
    let cases: [(&[u8], usize, &str); 4] = [
        (b"abc", 1, "a9993e364706816aba3e25717850c26c9cd0d89d"),
        (
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            1,
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1",
        ),
        (b"a", 1_000_000, "34aa973cd4c4daa4f61eeb2bdbad27316534016f"),
        (
            b"0123456701234567012345670123456701234567012345670123456701234567",
            10,
            "dea356a2cddd90c7a7ecedc5ebb563934f460452",
        ),
    ];
    for (piece, times, digest) in cases {
        assert_eq!(hex(&sha1(&piece.repeat(times))), digest);
    }
}

/// RFC 2202 section 3, test cases 1 to 7.
#[test]
fn hmac_sha1_gives_the_published_digests() {
    let counting: Vec<u8> = (0x01..=0x19).collect();
    let cases: [(&[u8], &[u8], &str); 7] = [
        (
            &[0x0b; 20],
            b"Hi There",
            "b617318655057264e28bc0b6fb378c8ef146be00",
        ),
        (
            b"Jefe",
            b"what do ya want for nothing?",
            "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79",
        ),
        (
            &[0xaa; 20],
            &[0xdd; 50],
            "125d7342b9ac11cd91a39af48aa17b4f63f175d3",
        ),
        (
            &counting,
            &[0xcd; 50],
            "4c9007f4026250c6bc8414f9bf50c86c2d7235da",
        ),
        (
            &[0x0c; 20],
            b"Test With Truncation",
            "4c1a03424b55e07fe7f27be1d58bb9324a9a5a04",
        ),
        (
            &[0xaa; 80],
            b"Test Using Larger Than Block-Size Key - Hash Key First",
            "aa4ae5e15272d00e95705637ce8a3b55ed402112",
        ),
        (
            &[0xaa; 80],
            b"Test Using Larger Than Block-Size Key and Larger Than One Block-Size Data",
            "e8e99d0f45237d786d6bbaa7965c7808bbff1a91",
        ),
    ];
    for (key, data, digest) in cases {
        assert_eq!(hex(&hmac_sha1(key, &[data])), digest);
        let (a, b) = data.split_at(data.len() / 3);
        assert_eq!(hex(&hmac_sha1(key, &[a, b])), digest, "in two pieces");
    }
}

proptest! {
    #[test]
    fn sha1_in_pieces_is_sha1_of_the_whole(
        data in proptest::collection::vec(any::<u8>(), 0..300),
        cuts in proptest::collection::vec(0usize..300, 0..4),
    ) {
        let mut cuts: Vec<usize> = cuts.into_iter().map(|c| c.min(data.len())).collect();
        cuts.sort_unstable();
        let mut hash = Sha1::new();
        let mut from = 0;
        for cut in cuts {
            hash.update(&data[from..cut]);
            from = cut;
        }
        hash.update(&data[from..]);
        prop_assert_eq!(hash.finalize(), sha1(&data));
    }
}
