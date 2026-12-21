//! WAV files: 16-bit mono PCM only.
use wisesip_audio::wav::{self, Wav, WavError};

/// A canonical 44-byte header and the samples, written out by hand.
fn canonical(sample_rate: u32, samples: &[i16]) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVE");
    b.extend_from_slice(b"fmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&sample_rate.to_le_bytes());
    b.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // bytes per second
    b.extend_from_slice(&2u16.to_le_bytes()); // block align
    b.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        b.extend_from_slice(&s.to_le_bytes());
    }
    b
}

/// Patch a little-endian u16 at `offset`.
fn with_u16(mut bytes: Vec<u8>, offset: usize, value: u16) -> Vec<u8> {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    bytes
}

#[test]
fn writing_gives_the_canonical_file() {
    let samples = [0i16, 1, -1, 32767, -32768];
    assert_eq!(wav::write(8000, &samples), canonical(8000, &samples));
}

#[test]
fn a_canonical_file_reads_back() {
    let samples = [0i16, 1, -1, 32767, -32768];
    assert_eq!(
        wav::parse(&canonical(8000, &samples)),
        Ok(Wav {
            sample_rate: 8000,
            samples: samples.to_vec()
        })
    );
    assert_eq!(
        wav::parse(&canonical(44_100, &[])).unwrap().sample_rate,
        44_100
    );
}

#[test]
fn chunks_we_do_not_know_are_skipped() {
    // A LIST chunk of odd length (padded to even) between fmt and data.
    let plain = canonical(8000, &[7, 8]);
    let mut with_list = plain[..36].to_vec();
    with_list.extend_from_slice(b"LIST");
    with_list.extend_from_slice(&3u32.to_le_bytes());
    with_list.extend_from_slice(&[b'a', b'b', b'c', 0]);
    with_list.extend_from_slice(&plain[36..]);
    assert_eq!(wav::parse(&with_list).unwrap().samples, [7, 8]);
}

#[test]
fn only_16_bit_mono_pcm_is_accepted() {
    let good = canonical(8000, &[1, 2]);
    assert!(matches!(
        wav::parse(&with_u16(good.clone(), 22, 2)),
        Err(WavError::Unsupported(why)) if why.contains("2 channels")
    ));
    assert!(matches!(
        wav::parse(&with_u16(good.clone(), 34, 8)),
        Err(WavError::Unsupported(why)) if why.contains("8 bits")
    ));
    // Format tag 3 is IEEE float.
    assert!(matches!(
        wav::parse(&with_u16(good, 20, 3)),
        Err(WavError::Unsupported(why)) if why.contains("format 3")
    ));
}

#[test]
fn files_that_are_not_wav_or_are_cut_short_are_errors() {
    let good = canonical(8000, &[1, 2, 3]);
    assert_eq!(wav::parse(b""), Err(WavError::NotWav));
    assert_eq!(wav::parse(b"RIFF\x04\0\0\0AVI "), Err(WavError::NotWav));
    assert_eq!(wav::parse(&good[..20]), Err(WavError::Truncated));
    // The data chunk announces 6 bytes; only 4 are there.
    assert_eq!(
        wav::parse(&good[..good.len() - 2]),
        Err(WavError::Truncated)
    );
    // No data chunk at all, and a data chunk before any format.
    assert_eq!(wav::parse(&good[..36]), Err(WavError::Truncated));
    let mut no_fmt = good[..12].to_vec();
    no_fmt.extend_from_slice(&good[36..]);
    assert_eq!(wav::parse(&no_fmt), Err(WavError::Truncated));
    // Half a sample.
    let mut odd = canonical(8000, &[1]);
    odd[40] = 1;
    odd.pop();
    assert_eq!(wav::parse(&odd), Err(WavError::Truncated));
}
