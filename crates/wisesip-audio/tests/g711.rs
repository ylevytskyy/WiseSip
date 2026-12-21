//! G.711 µ-law and A-law, exhaustively: every code decoded and every 16-bit sample encoded,
//! against vectors made with the ffmpeg CLI by `scripts/audio/make-g711-vectors.sh`.
use wisesip_audio::g711::{decode_sample, encode_sample};
use wisesip_audio::{AudioCodec, G711, Law};

fn vector(name: &str, crc32: u32) -> Vec<u8> {
    let path = format!("{}/../../.cache/g711/{name}", env!("CARGO_MANIFEST_DIR"));
    let bytes = std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}; run scripts/audio/make-g711-vectors.sh"));
    assert_eq!(
        crc(&bytes),
        crc32,
        "{name} is not the vector this test was written against"
    );
    bytes
}

/// CRC-32 (IEEE 802.3), bit by bit.
fn crc(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (!(crc & 1)).wrapping_add(1));
        }
    }
    !crc
}

fn reference_decode(name: &str, crc32: u32) -> Vec<i16> {
    vector(name, crc32)
        .chunks(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}

#[test]
fn the_crc_helper_is_crc32() {
    assert_eq!(crc(b"123456789"), 0xcbf4_3926);
}

#[test]
fn every_code_decodes_as_ffmpeg_decodes_it() {
    for (law, name, crc32) in [
        (Law::Mu, "mulaw_decode.s16le", 0x0c84_7a9f),
        (Law::A, "alaw_decode.s16le", 0x9d76_4657),
    ] {
        let expected = reference_decode(name, crc32);
        assert_eq!(expected.len(), 256);
        for code in 0..=255u8 {
            assert_eq!(
                decode_sample(law, code),
                expected[usize::from(code)],
                "{law:?} code {code:#04x}"
            );
        }
    }
}

#[test]
fn the_ends_of_the_scales_decode_to_the_values_of_the_g711_tables() {
    // µ-law: both zeros, and the largest magnitudes.
    assert_eq!(decode_sample(Law::Mu, 0xff), 0);
    assert_eq!(decode_sample(Law::Mu, 0x7f), 0);
    assert_eq!(decode_sample(Law::Mu, 0x00), -32124);
    assert_eq!(decode_sample(Law::Mu, 0x80), 32124);
    // A-law has no zero: the smallest magnitudes are +8 and -8.
    assert_eq!(decode_sample(Law::A, 0xd5), 8);
    assert_eq!(decode_sample(Law::A, 0x55), -8);
    assert_eq!(decode_sample(Law::A, 0xaa), 32256);
    assert_eq!(decode_sample(Law::A, 0x2a), -32256);
}

#[test]
fn the_ends_of_the_input_range_encode_to_the_ends_of_the_scales() {
    assert_eq!(encode_sample(Law::Mu, 0), 0xff);
    assert_eq!(encode_sample(Law::Mu, -1), 0x7f);
    assert_eq!(encode_sample(Law::Mu, i16::MAX), 0x80);
    assert_eq!(encode_sample(Law::Mu, i16::MIN), 0x00);
    assert_eq!(encode_sample(Law::A, 0), 0xd5);
    assert_eq!(encode_sample(Law::A, -1), 0x55);
    assert_eq!(encode_sample(Law::A, i16::MAX), 0xaa);
    assert_eq!(encode_sample(Law::A, i16::MIN), 0x2a);
}

#[test]
fn every_code_survives_decode_then_encode() {
    for law in [Law::Mu, Law::A] {
        for code in 0..=255u8 {
            // µ-law has two zeros; the negative one (0x7f) decodes to 0, which encodes as 0xff.
            let expected = if (law, code) == (Law::Mu, 0x7f) {
                0xff
            } else {
                code
            };
            assert_eq!(
                encode_sample(law, decode_sample(law, code)),
                expected,
                "{law:?} code {code:#04x}"
            );
        }
    }
}

/// ffmpeg's encoders pick the nearest decoded level. G.711 itself defines decision values,
/// which differ from "nearest" in two places: at each decision value for negative inputs (a
/// run of 4 samples), and where a segment with a doubled step begins. There the two choose
/// neighbouring levels; everywhere else they must agree.
#[test]
fn every_sample_encodes_as_ffmpeg_does_or_to_the_neighbouring_level() {
    for (law, name, crc32) in [
        (Law::Mu, "mulaw_encode.raw", 0x1c42_1bec),
        (Law::A, "alaw_encode.raw", 0x9fa4_bdf1),
    ] {
        let expected = vector(name, crc32);
        assert_eq!(expected.len(), 65_536);
        // Every level a code can decode to, in order.
        let mut levels: Vec<i16> = (0..=255u8).map(|c| decode_sample(law, c)).collect();
        levels.sort_unstable();
        levels.dedup();
        let rank = |code: u8| levels.binary_search(&decode_sample(law, code)).unwrap();

        let mut differing = 0;
        for sample in i16::MIN..=i16::MAX {
            let ours = encode_sample(law, sample);
            let theirs = expected[(i32::from(sample) + 32_768) as usize];
            if ours == theirs {
                continue;
            }
            differing += 1;
            assert_eq!(
                rank(ours).abs_diff(rank(theirs)),
                1,
                "{law:?} sample {sample}: {ours:#04x} against ffmpeg's {theirs:#04x}"
            );
        }
        // Frozen: the count found when this test was written, with the ITU-T G.191 reference
        // algorithm modelled independently in Python.
        assert_eq!(differing, 964, "{law:?}");
    }
}

#[test]
fn the_error_of_a_round_trip_is_at_most_half_a_step_of_the_top_segment() {
    for law in [Law::Mu, Law::A] {
        for sample in i16::MIN..=i16::MAX {
            let back = i32::from(decode_sample(law, encode_sample(law, sample)));
            // The coarsest step is 1024; µ-law also clips above 32635.
            assert!(
                (i32::from(sample) - back).abs() <= 644,
                "{law:?} sample {sample} came back as {back}"
            );
        }
    }
}

#[test]
fn the_codec_plugin_carries_the_rtp_identity_of_each_law() {
    let mut mu = G711(Law::Mu);
    let mut a = G711(Law::A);
    assert_eq!((mu.payload_type(), mu.clock_rate()), (0, 8000));
    assert_eq!((a.payload_type(), a.clock_rate()), (8, 8000));

    let pcm = [0i16, -1, 1000, -1000, i16::MAX, i16::MIN];
    let mut payload = vec![0xee];
    mu.encode(&pcm, &mut payload);
    // Appended, one byte per sample.
    assert_eq!(payload, [0xee, 0xff, 0x7f, 0xce, 0x4e, 0x80, 0x00]);
    let mut back = Vec::new();
    mu.decode(&payload[1..], &mut back);
    assert_eq!(back, [0, 0, 988, -988, 32124, -32124]);

    let mut payload = Vec::new();
    a.encode(&pcm, &mut payload);
    let mut back = Vec::new();
    a.decode(&payload, &mut back);
    assert_eq!(back, [8, -8, 1008, -1008, 32256, -32256]);
}
