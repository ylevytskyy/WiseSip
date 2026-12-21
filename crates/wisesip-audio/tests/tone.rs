//! Test tones: generating one and finding it again in a recording.
use wisesip_audio::g711::{decode_sample, encode_sample};
use wisesip_audio::tone::{Tone, ToneReport, analyze};
use wisesip_audio::{Law, wav};

fn tone(hz: u32, ms: usize) -> Vec<i16> {
    let mut samples = vec![0i16; 8 * ms];
    Tone::new(hz, 8000, 8000).fill(&mut samples);
    samples
}

#[test]
fn a_tone_is_a_sine_of_its_amplitude() {
    // 1000 Hz at 8 kHz has a period of 8 samples: 0, +A/sqrt(2), +A, +A/sqrt(2), 0, -A/sqrt(2), ...
    let samples = tone(1000, 2);
    assert_eq!(
        &samples[..9],
        [0, 5657, 8000, 5657, 0, -5657, -8000, -5657, 0]
    );
    assert_eq!(samples.iter().copied().max(), Some(8000));
    assert_eq!(samples.iter().copied().min(), Some(-8000));
}

#[test]
fn filling_in_pieces_continues_the_same_wave() {
    let whole = tone(440, 100);
    let mut pieces = vec![0i16; 800];
    let mut generator = Tone::new(440, 8000, 8000);
    for frame in pieces.chunks_mut(160) {
        generator.fill(frame);
    }
    assert_eq!(pieces, whole);
}

#[test]
fn two_seconds_of_440_hz_are_found_as_440_hz_and_fully_active() {
    assert_eq!(
        analyze(&tone(440, 2000), 8000),
        ToneReport {
            dominant_hz: 440,
            active_ms: 2000
        }
    );
    assert_eq!(analyze(&tone(880, 500), 8000).dominant_hz, 880);
    assert_eq!(analyze(&tone(1000, 500), 8000).dominant_hz, 1000);
}

#[test]
fn silence_is_not_active_and_has_no_dominant_frequency() {
    assert_eq!(
        analyze(&[0i16; 16_000], 8000),
        ToneReport {
            dominant_hz: 0,
            active_ms: 0
        }
    );
    assert_eq!(
        analyze(&[], 8000),
        ToneReport {
            dominant_hz: 0,
            active_ms: 0
        }
    );
    // Quiet noise (below the activity threshold) is silence too.
    let quiet: Vec<i16> = (0..8000)
        .map(|i| if i % 2 == 0 { 100 } else { -100 })
        .collect();
    assert_eq!(analyze(&quiet, 8000).active_ms, 0);
}

#[test]
fn only_the_part_with_sound_counts_as_active() {
    let mut samples = vec![0i16; 8000];
    samples.extend(tone(440, 1000));
    samples.extend(vec![0i16; 4000]);
    let report = analyze(&samples, 8000);
    assert_eq!(report.dominant_hz, 440);
    assert_eq!(report.active_ms, 1000);
}

#[test]
fn a_tone_survives_each_g711_law_and_a_wav_file() {
    let original = tone(440, 2000);
    for law in [Law::Mu, Law::A] {
        let coded: Vec<i16> = original
            .iter()
            .map(|s| decode_sample(law, encode_sample(law, *s)))
            .collect();
        let file = wav::write(8000, &coded);
        let read = wav::parse(&file).unwrap();
        let report = analyze(&read.samples, read.sample_rate);
        assert!(
            (430..=450).contains(&report.dominant_hz) && report.active_ms >= 1980,
            "{law:?}: {report:?}"
        );
    }
}
