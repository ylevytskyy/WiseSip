//! Sample-rate conversion between the Core's 8 kHz mono and the rates platforms deliver.

/// Zero crossings of the low-pass sinc kept on each side of its centre.
const LOBES: f64 = 16.0;

/// A streaming rational resampler: a windowed-sinc low-pass applied as `up / down` polyphase
/// filter. Its output is delayed by the filter's group delay (about 2 ms), and `n` input samples
/// always give `ceil(n * up / down)` output samples, however they are cut into calls.
pub struct Resampler {
    up: u64,
    down: u64,
    /// The filter at `up` times the input rate, gain `up` folded in; empty for a pass-through.
    taps: Vec<f32>,
    /// Input samples still needed, the first of which has absolute index `base`.
    history: Vec<i16>,
    base: u64,
    /// Index of the next output sample.
    next_out: u64,
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

impl Resampler {
    /// Pairs taken: 8000, 16000, 44100 or 48000 into 8000; 8000 into 8000, 16000 or 48000. Others: None.
    pub fn new(from_rate: u32, to_rate: u32) -> Option<Resampler> {
        let taken = matches!(
            (from_rate, to_rate),
            (8000 | 16000 | 44100 | 48000, 8000) | (8000, 16000 | 48000)
        );
        if !taken {
            return None;
        }
        let g = gcd(from_rate, to_rate);
        let (up, down) = (u64::from(to_rate / g), u64::from(from_rate / g));
        let mut taps = Vec::new();
        if up != down {
            let rate = f64::from(from_rate) * up as f64;
            let cutoff = 0.45 * f64::from(from_rate.min(to_rate));
            let half = (LOBES / (2.0 * cutoff) * rate).ceil() as i64;
            let pi = std::f64::consts::PI;
            for k in -half..=half {
                let t = k as f64 / rate;
                let x = 2.0 * cutoff * t;
                let sinc = if k == 0 {
                    1.0
                } else {
                    (pi * x).sin() / (pi * x)
                };
                let w = k as f64 / half as f64;
                let window = 0.42 + 0.5 * (pi * w).cos() + 0.08 * (2.0 * pi * w).cos();
                taps.push((2.0 * cutoff / rate * up as f64 * sinc * window) as f32);
            }
        }
        Some(Resampler {
            up,
            down,
            taps,
            history: Vec::new(),
            base: 0,
            next_out: 0,
        })
    }

    /// A resampler that takes its first input sample to be number `input_position` of the
    /// stream (rounded down to a whole output step), as after a very long call.
    #[cfg(test)]
    fn starting_at(from_rate: u32, to_rate: u32, input_position: u64) -> Option<Resampler> {
        let mut r = Resampler::new(from_rate, to_rate)?;
        if r.taps.is_empty() {
            return Some(r);
        }
        r.next_out = input_position / r.down * r.up;
        r.base = r.next_out / r.up * r.down;
        Some(r)
    }

    /// How many output samples may still have something in them of what was put in before them:
    /// the length of the filter. 0 for a pass-through.
    pub fn memory(&self) -> usize {
        self.taps.len().div_ceil(self.down as usize)
    }

    /// Appends the resampled samples to `output`. Keeps its state from call to call.
    pub fn process(&mut self, input: &[i16], output: &mut Vec<i16>) {
        if self.taps.is_empty() {
            output.extend_from_slice(input);
            return;
        }
        self.history.extend_from_slice(input);
        let available = self.base + self.history.len() as u64;
        let len = self.taps.len() as u64;
        loop {
            let pos = self.next_out * self.down;
            let newest = pos / self.up;
            if newest >= available {
                break;
            }
            // Input i contributes with tap `pos - i * up`, which must lie in 0..len.
            let oldest = (pos + 1)
                .saturating_sub(len)
                .div_ceil(self.up)
                .max(self.base);
            let mut acc = 0.0f32;
            for i in oldest..=newest {
                acc += f32::from(self.history[(i - self.base) as usize])
                    * self.taps[(pos - i * self.up) as usize];
            }
            output.push(acc.round().clamp(-32768.0, 32767.0) as i16);
            self.next_out += 1;
        }
        let keep_from = (self.next_out * self.down + 1)
            .saturating_sub(len)
            .div_ceil(self.up)
            .min(available);
        if keep_from > self.base {
            self.history.drain(..(keep_from - self.base) as usize);
            self.base = keep_from;
        }
    }
}

/// Interleaved `channels` (1 or 2) into mono, appended to `mono`.
pub fn downmix(interleaved: &[i16], channels: u32, mono: &mut Vec<i16>) {
    match channels {
        2 => mono.extend(
            interleaved
                .as_chunks::<2>()
                .0
                .iter()
                .map(|f| ((i32::from(f[0]) + i32::from(f[1])) / 2) as i16),
        ),
        _ => mono.extend_from_slice(interleaved),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f64, rate: u32, amp: f64) -> Vec<i16> {
        (0..rate)
            .map(|n| {
                (amp * (2.0 * std::f64::consts::PI * freq * n as f64 / rate as f64).sin()).round()
                    as i16
            })
            .collect()
    }

    fn rms(x: &[i16]) -> f64 {
        (x.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    fn db(a: f64, b: f64) -> f64 {
        20.0 * (a / b).log10()
    }

    fn crossings(x: &[i16]) -> usize {
        x.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count()
    }

    fn run(from: u32, to: u32, input: &[i16]) -> Vec<i16> {
        let mut r = Resampler::new(from, to).expect("pair taken");
        let mut out = Vec::new();
        r.process(input, &mut out);
        out
    }

    #[test]
    fn a_1khz_sine_keeps_count_level_and_pitch_across_the_taken_rates() {
        let pairs = [
            (8000, 8000),
            (16000, 8000),
            (44100, 8000),
            (48000, 8000),
            (8000, 16000),
            (8000, 48000),
        ];
        for (from, to) in pairs {
            let input = sine(1000.0, from, 10000.0);
            let out = run(from, to, &input);
            assert!(
                (out.len() as i64 - to as i64).abs() <= 1,
                "{from}->{to}: {} samples",
                out.len()
            );
            let level = db(rms(&out), rms(&input));
            assert!(level.abs() <= 1.0, "{from}->{to}: level {level} dB");
            let hz = crossings(&out) as i64;
            assert!((hz - 1000).abs() <= 10, "{from}->{to}: {hz} Hz");
        }
    }

    #[test]
    fn a_6khz_sine_at_48k_is_20_db_down_at_8k() {
        let input = sine(6000.0, 48000, 10000.0);
        let out = run(48000, 8000, &input);
        let level = db(rms(&out), rms(&input));
        assert!(level <= -20.0, "6 kHz level {level} dB");
    }

    #[test]
    fn pieces_of_any_size_join_to_the_output_of_one_call() {
        for (from, to) in [(48000, 8000), (44100, 8000), (8000, 48000)] {
            let input = sine(1000.0, from, 10000.0);
            let whole = run(from, to, &input);
            for piece in [1usize, 7, 160, 441] {
                let mut r = Resampler::new(from, to).unwrap();
                let mut out = Vec::new();
                for chunk in input.chunks(piece) {
                    r.process(chunk, &mut out);
                }
                assert_eq!(out, whole, "{from}->{to} in pieces of {piece}");
            }
        }
    }

    #[test]
    fn untaken_pairs_are_none_and_stereo_downmixes_to_half_level() {
        assert!(Resampler::new(22050, 8000).is_none());
        assert!(Resampler::new(8000, 44100).is_none());
        let mono = sine(1000.0, 8000, 10000.0);
        let stereo: Vec<i16> = mono.iter().flat_map(|&s| [s, 0]).collect();
        let mut out = Vec::new();
        downmix(&stereo, 2, &mut out);
        assert_eq!(out.len(), mono.len());
        let level = db(rms(&out), rms(&mono));
        assert!((level + 6.02).abs() < 0.1, "downmix level {level} dB");
    }

    #[test]
    fn a_resampler_far_into_a_stream_gives_the_output_of_one_at_the_start() {
        // More than 2^32 input samples in (about 27 hours of 44100 Hz), at a whole output step.
        for (from, to) in [(44100, 8000), (48000, 8000), (8000, 48000)] {
            let input = sine(1000.0, from, 10000.0);
            let fresh = run(from, to, &input);
            let mut far = Resampler::starting_at(from, to, 1 << 32).expect("pair taken");
            let mut out = Vec::new();
            far.process(&input, &mut out);
            assert_eq!(out, fresh, "{from}->{to}");
        }
    }
}
