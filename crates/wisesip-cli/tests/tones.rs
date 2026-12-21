//! "wisesip tones" over WAV files made on the spot: one line per window, each tone 1, 0 or ?.

use std::{path::PathBuf, process::Command};
use wisesip_audio::{tone::Tone, wav};

const RATE: u32 = 8000;
/// The Core's tone amplitude (see `TONE_PRESENT`).
const AMPLITUDE: i16 = 8000;

fn sine(hz: u32, ms: usize) -> Vec<i16> {
    let mut out = vec![0i16; RATE as usize / 1000 * ms];
    Tone::new(hz, RATE, AMPLITUDE).fill(&mut out);
    out
}

fn write_wav(label: &str, samples: &[i16]) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("wisesip-tones-{}-{label}.wav", std::process::id()));
    std::fs::write(&path, wav::write(RATE, samples)).unwrap();
    path
}

fn tones(path: &PathBuf, extra: &[&str]) -> (Option<i32>, Vec<String>) {
    let out = Command::new(env!("CARGO_BIN_EXE_wisesip"))
        .arg("tones")
        .arg(path)
        .args(["--hz", "600,800", "--window-ms", "500"])
        .args(extra)
        .output()
        .unwrap();
    let lines = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    (out.status.code(), lines)
}

#[test]
fn a_tone_then_silence_reads_one_then_zero() {
    let mut samples = sine(600, 1000);
    samples.extend(vec![0i16; RATE as usize]);
    let path = write_wav("then-silence", &samples);
    let (code, lines) = tones(&path, &[]);
    assert_eq!(code, Some(0));
    assert_eq!(
        lines,
        [
            "TONES t=0 600=1 800=0",
            "TONES t=500 600=1 800=0",
            "TONES t=1000 600=0 800=0",
            "TONES t=1500 600=0 800=0",
        ]
    );
}

#[test]
fn two_mixed_tones_both_read_one_and_a_range_limits_the_windows() {
    let (a, b) = (sine(600, 1500), sine(800, 1500));
    let mixed: Vec<i16> = a.iter().zip(&b).map(|(x, y)| x + y).collect();
    let path = write_wav("mixed", &mixed);
    let (code, lines) = tones(&path, &[]);
    assert_eq!(code, Some(0));
    assert_eq!(lines.len(), 3);
    for line in &lines {
        assert!(line.ends_with("600=1 800=1"), "{line}");
    }
    let (_, ranged) = tones(&path, &["--from-ms", "500", "--to-ms", "1500"]);
    assert_eq!(ranged.len(), 2, "{ranged:?}");
    assert!(ranged[0].starts_with("TONES t=500 "), "{ranged:?}");
}

#[test]
fn an_unreadable_file_exits_2() {
    let (code, lines) = tones(&PathBuf::from("/nonexistent/none.wav"), &[]);
    assert_eq!(code, Some(2));
    assert!(lines.is_empty());
}
