//! Bringing the audio of a device to 16 kHz as it arrives.
//!
//! A meeting lasts an hour: unlike a dictation, it cannot wait for the end
//! to be resampled in one go. Each source goes through one of these, block
//! after block. The filter is a windowed sinc, so what lies above the new
//! Nyquist frequency is removed instead of folding back into the speech
//! band (a 48 kHz device carries up to 24 kHz, the file up to 8 kHz).

use super::RATE;

/// Zero crossings of the sinc kept on each side of its centre
const LOBES: f64 = 8.0;
/// Part of the narrower band that is kept (the rest is the filter's slope)
const PASSBAND: f64 = 0.9;

pub struct Resampler {
    rate: u32,
    /// Filter reach on each side, in input samples
    half: usize,
    /// One row of `2 * half` weights per position an output sample can have
    /// between two input samples
    weights: Vec<f32>,
    phases: u64,
    /// Input not fully used yet. `pending[0]` is input sample number `base`.
    pending: Vec<f32>,
    base: i64,
    /// Number of the next output sample
    next: u64,
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

impl Resampler {
    /// `rate`: what the device delivers, in Hz.
    pub fn new(rate: u32) -> Self {
        let rate = rate.max(1);
        let narrow = f64::from(rate.min(RATE));
        // Cut-off as a fraction of the input rate
        let cutoff = PASSBAND * narrow / 2.0 / f64::from(rate);
        let half = (LOBES / (2.0 * cutoff)).ceil() as usize;
        let phases = u64::from(RATE) / gcd(u64::from(rate), u64::from(RATE));

        let mut weights = Vec::with_capacity(phases as usize * 2 * half);
        for phase in 0..phases {
            let fraction = phase as f64 / phases as f64;
            let row: Vec<f64> = (0..2 * half)
                .map(|tap| {
                    // Distance from the output sample to this input sample
                    let x = tap as f64 - (half as f64 - 1.0) - fraction;
                    let t = x / half as f64;
                    if t.abs() >= 1.0 {
                        return 0.0;
                    }
                    let window = 0.5 + 0.5 * (std::f64::consts::PI * t).cos();
                    let arg = 2.0 * std::f64::consts::PI * cutoff * x;
                    let sinc = if arg.abs() < 1e-9 {
                        1.0
                    } else {
                        arg.sin() / arg
                    };
                    sinc * window
                })
                .collect();
            // A steady level must come out as the same level
            let sum: f64 = row.iter().sum();
            weights.extend(row.iter().map(|w| (w / sum) as f32));
        }

        Self {
            rate,
            half,
            weights,
            phases,
            pending: Vec::new(),
            // The stream is taken to be silent before its first sample
            base: 0,
            next: 0,
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Take a block from the device and add what it yields at 16 kHz to `out`.
    pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.rate == RATE {
            out.extend_from_slice(input);
            return;
        }
        self.pending.extend_from_slice(input);
        let available = self.base + self.pending.len() as i64;
        let (rate, target) = (u64::from(self.rate), u64::from(RATE));
        let half = self.half as i64;
        loop {
            let position = self.next * rate;
            let centre = (position / target) as i64;
            // The filter reads input samples centre-half+1 ..= centre+half
            if centre + half >= available {
                break;
            }
            let phase = (position % target) / (target / self.phases);
            let row = &self.weights[phase as usize * 2 * self.half..][..2 * self.half];
            let first = centre - half + 1;
            let mut sum = 0.0_f32;
            for (tap, weight) in row.iter().enumerate() {
                let index = first + tap as i64 - self.base;
                if index >= 0 {
                    sum += weight * self.pending[index as usize];
                }
            }
            out.push(sum);
            self.next += 1;
        }
        // Keep only what the next output sample still reads
        let centre = (self.next * rate / target) as i64;
        let keep_from = (centre - half + 1).max(self.base);
        let drop = (keep_from - self.base) as usize;
        if drop > 0 {
            self.pending.drain(..drop.min(self.pending.len()));
            self.base = keep_from;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, rate: u32, seconds: f32, level: f32) -> Vec<f32> {
        (0..(rate as f32 * seconds) as usize)
            .map(|i| level * (2.0 * std::f32::consts::PI * hz * i as f32 / rate as f32).sin())
            .collect()
    }

    fn run(rate: u32, input: &[f32], block: usize) -> Vec<f32> {
        let mut resampler = Resampler::new(rate);
        let mut out = Vec::new();
        for chunk in input.chunks(block) {
            resampler.push(chunk, &mut out);
        }
        out
    }

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0_f32, |m, s| m.max(s.abs()))
    }

    /// Level of `hz` in `samples` (16 kHz), by correlation with that tone
    fn level_at(samples: &[f32], hz: f32) -> f32 {
        let (mut re, mut im) = (0.0_f64, 0.0_f64);
        for (i, s) in samples.iter().enumerate() {
            let angle = 2.0 * std::f64::consts::PI * f64::from(hz) * i as f64 / f64::from(RATE);
            re += f64::from(*s) * angle.cos();
            im += f64::from(*s) * angle.sin();
        }
        (2.0 * (re * re + im * im).sqrt() / samples.len() as f64) as f32
    }

    #[test]
    fn speech_frequencies_keep_their_level_and_length() {
        for rate in [48_000, 44_100, 32_000, 96_000, 22_050, 8_000] {
            let out = run(rate, &tone(1_000.0, rate, 1.0, 0.5), 480);
            let expected = RATE as usize;
            assert!(
                out.len() <= expected && out.len() + 40 >= expected,
                "{rate} Hz: {} samples for one second",
                out.len()
            );
            // Past the start, where the filter still reads the silence before
            let steady = &out[400..out.len() - 400];
            let level = level_at(steady, 1_000.0);
            assert!(
                (level - 0.5).abs() < 0.01,
                "{rate} Hz: 1 kHz comes out at {level}"
            );
        }
    }

    #[test]
    fn what_the_file_cannot_hold_is_removed_not_folded_back() {
        // 10 kHz would land on 6 kHz, in the middle of the speech band
        let out = run(48_000, &tone(10_000.0, 48_000, 1.0, 0.5), 480);
        assert!(peak(&out[400..]) < 0.005, "{}", peak(&out[400..]));
        // 12.5 kHz from a 44.1 kHz device would land on 3.5 kHz
        let out = run(44_100, &tone(12_500.0, 44_100, 1.0, 0.5), 441);
        assert!(peak(&out[400..]) < 0.005, "{}", peak(&out[400..]));
    }

    #[test]
    fn the_size_of_the_blocks_does_not_change_the_result() {
        let input = tone(700.0, 44_100, 0.5, 0.4);
        let whole = run(44_100, &input, input.len());
        for block in [1, 7, 441, 4096] {
            assert_eq!(run(44_100, &input, block), whole, "blocks of {block}");
        }
    }

    #[test]
    fn a_steady_level_stays_the_same_level() {
        for rate in [48_000, 44_100, 8_000] {
            let out = run(rate, &vec![0.25; rate as usize / 2], 512);
            for sample in &out[400..] {
                assert!((sample - 0.25).abs() < 1e-4, "{rate} Hz: {sample}");
            }
        }
    }

    #[test]
    fn audio_already_at_16k_is_passed_through() {
        let input = tone(300.0, RATE, 0.1, 0.3);
        assert_eq!(run(RATE, &input, 160), input);
    }

    #[test]
    fn an_hour_of_audio_does_not_pile_up() {
        let mut resampler = Resampler::new(48_000);
        let mut out = Vec::new();
        let block = vec![0.1_f32; 480];
        for _ in 0..2_000 {
            resampler.push(&block, &mut out);
            out.clear();
        }
        assert!(resampler.pending.len() < 4 * resampler.half + 480);
    }
}
