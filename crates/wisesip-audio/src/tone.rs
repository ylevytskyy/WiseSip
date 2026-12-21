//! A sine test tone, and the analysis that finds it again in a recording. The acceptance
//! harness uses the pair to prove that audio really crossed the network.

use std::f64::consts::TAU;

/// A frame of 20 ms with a root-mean-square level above this is counted as sound.
const ACTIVE_RMS: f64 = 500.0;
/// The frequencies looked for: these bounds in steps of 10 Hz.
const SEARCH_HZ: std::ops::RangeInclusive<u32> = 100..=3900;

/// A sine wave generator that keeps its phase between calls.
#[derive(Debug, Clone)]
pub struct Tone {
    hz: u32,
    sample_rate: u32,
    amplitude: i16,
    /// The index of the next sample.
    position: u64,
}

impl Tone {
    pub fn new(hz: u32, sample_rate: u32, amplitude: i16) -> Self {
        Tone {
            hz,
            sample_rate,
            amplitude,
            position: 0,
        }
    }

    /// Write the next `out.len()` samples of the wave.
    pub fn fill(&mut self, out: &mut [i16]) {
        // The phase repeats every `sample_rate` samples when `hz` is whole, so the position can
        // wrap there and stay exact for any length of call.
        let period = u64::from(self.sample_rate.max(1));
        for sample in out {
            let turns = (self.position * u64::from(self.hz)) as f64 / period as f64;
            *sample = (f64::from(self.amplitude) * (TAU * turns).sin()).round() as i16;
            self.position = (self.position + 1) % period;
        }
    }
}

/// What [`analyze`] found in a recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToneReport {
    /// The strongest frequency between 100 and 3900 Hz, to 10 Hz; 0 when nothing is active.
    pub dominant_hz: u32,
    /// How much of the recording is sound, counted in whole 20 ms frames.
    pub active_ms: u32,
}

/// Find the dominant tone of a recording and how long it has sound.
pub fn analyze(samples: &[i16], sample_rate: u32) -> ToneReport {
    let frame = (sample_rate / 50).max(1) as usize;
    let active: Vec<&[i16]> = samples
        .chunks_exact(frame)
        .filter(|f| {
            let energy: f64 = f.iter().map(|s| f64::from(*s).powi(2)).sum();
            (energy / f.len() as f64).sqrt() > ACTIVE_RMS
        })
        .collect();
    if active.is_empty() {
        return ToneReport {
            dominant_hz: 0,
            active_ms: 0,
        };
    }
    let dominant_hz = SEARCH_HZ
        .step_by(10)
        .map(|hz| (hz, power_at(&active, hz, sample_rate)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(0, |(hz, _)| hz);
    ToneReport {
        dominant_hz,
        active_ms: active.len() as u32 * 20,
    }
}

/// The signal's power at `hz`, summed over the active frames (the Goertzel algorithm, one
/// frequency of a Fourier transform, run on each frame).
fn power_at(frames: &[&[i16]], hz: u32, sample_rate: u32) -> f64 {
    let coefficient = 2.0 * (TAU * f64::from(hz) / f64::from(sample_rate)).cos();
    frames
        .iter()
        .map(|frame| {
            let (mut previous, mut before) = (0.0f64, 0.0f64);
            for sample in *frame {
                let current = f64::from(*sample) + coefficient * previous - before;
                before = previous;
                previous = current;
            }
            previous * previous + before * before - coefficient * previous * before
        })
        .sum()
}

/// A [`tone_power`] above this counts as the Core's tone (amplitude 8000, power about 16e6) being
/// present.
pub const TONE_PRESENT: f64 = 4.0e6;
/// A [`tone_power`] below this counts as the tone being absent.
pub const TONE_ABSENT: f64 = 0.4e6;

/// Goertzel power at `hz`, divided by the square of the sample count: a sine of amplitude A
/// gives about A^2 / 4 for any window, so one threshold serves every window length.
pub fn tone_power(samples: &[i16], hz: u32, sample_rate: u32) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let n = samples.len() as f64;
    power_at(&[samples], hz, sample_rate) / (n * n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: u32, amplitude: i16, ms: usize) -> Vec<i16> {
        let mut out = vec![0i16; 8 * ms];
        Tone::new(hz, 8000, amplitude).fill(&mut out);
        out
    }

    #[test]
    fn tone_power_is_independent_of_the_window_and_selective() {
        let short = tone_power(&tone(600, 8000, 400), 600, 8000);
        let long = tone_power(&tone(600, 8000, 1000), 600, 8000);
        // A sine of amplitude 8000 has power A^2/4 = 16e6 after normalisation.
        assert!((short - 16.0e6).abs() < 1.0e6, "short {short}");
        assert!((long - 16.0e6).abs() < 1.0e6, "long {long}");
        println!("MEASURED present(600 Hz, A=8000, 400 ms)={short} 1000 ms={long}");
        let other = tone_power(&tone(600, 8000, 400), 800, 8000);
        println!("MEASURED absent(800 Hz vs 600 Hz tone)={other}");
        assert!(other < 1.0e5, "other {other}");
        assert_eq!(tone_power(&[], 600, 8000), 0.0);
    }
}
