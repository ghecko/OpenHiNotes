//! Where each block of audio goes in the recording, and the mix.
//!
//! The two sources of a meeting (what the computer plays, the microphone) are
//! separate devices with separate clocks, and neither is steady: a loopback
//! capture delivers nothing at all while nothing plays, a device that is
//! swapped for another leaves a hole, a Bluetooth headset sends its audio in
//! bursts. So the recording follows the clock of the computer: a block is
//! placed where it arrived, and whatever a source did not deliver is silence.
//!
//! Each source goes to one channel of the recording, and the sources of a
//! channel are added up.
//!
//! Positions are counted in samples at 16 kHz from the start of the recording.

use std::collections::VecDeque;

use super::RATE;

/// A block is joined to the previous one when it lands within this distance
/// of its end. Further than that, the source was silent or gone in between
/// and the gap is kept.
pub const TOLERANCE: u64 = RATE as u64 * 150 / 1000;
/// The mix runs this far behind the clock: the time a block may take to get
/// from the device to here.
pub const LATENESS: u64 = RATE as u64 * 400 / 1000;

/// One source on the timeline.
#[derive(Default)]
pub struct Track {
    /// Audio not mixed yet. Its first sample is at position `base`.
    samples: VecDeque<f32>,
    base: u64,
    /// The channel of the recording it is heard on
    channel: usize,
    /// Samples left out because the source ran ahead of the clock
    pub dropped: u64,
}

impl Track {
    fn end(&self) -> u64 {
        self.base + self.samples.len() as u64
    }

    /// Add a block (16 kHz) whose last sample arrived at position `now`.
    pub fn place(&mut self, block: &[f32], now: u64) {
        let start = now.saturating_sub(block.len() as u64);
        if start > self.end() + TOLERANCE {
            // Nothing came for a while: that time was silent
            let gap = (start - self.end()) as usize;
            self.samples.resize(self.samples.len() + gap, 0.0);
        }
        // A source whose clock runs fast, or a burst after a stall: it cannot
        // be further along than the clock of the computer
        let room = (now + TOLERANCE).saturating_sub(self.end()) as usize;
        let kept = block.len().min(room);
        self.dropped += (block.len() - kept) as u64;
        self.samples.extend(&block[..kept]);
    }

    /// Hand over the samples for positions `self.base .. until`, silence
    /// where the source delivered nothing. `into` holds `channels` samples
    /// for each position.
    fn take(&mut self, until: u64, into: &mut [f32], channels: usize) {
        debug_assert_eq!((into.len() / channels) as u64, until - self.base);
        for slot in into.iter_mut().skip(self.channel).step_by(channels) {
            *slot += self.samples.pop_front().unwrap_or(0.0);
        }
        self.base = until;
    }
}

/// The sources of a recording and how far they have been mixed.
pub struct Mixer {
    pub tracks: Vec<Track>,
    channels: usize,
    cursor: u64,
    scratch: Vec<f32>,
}

impl Mixer {
    /// One source for each entry of `placement`: the channel it goes to, out
    /// of `channels`.
    pub fn new(channels: usize, placement: &[usize]) -> Self {
        assert!(placement.iter().all(|channel| *channel < channels));
        Self {
            tracks: placement
                .iter()
                .map(|&channel| Track {
                    channel,
                    ..Track::default()
                })
                .collect(),
            channels,
            cursor: 0,
            scratch: Vec::new(),
        }
    }

    /// Samples mixed so far
    pub fn position(&self) -> u64 {
        self.cursor
    }

    /// One more source on `channel`, from now on. Returns its place in `tracks`.
    pub fn add_track(&mut self, channel: usize) -> usize {
        assert!(channel < self.channels);
        self.tracks.push(Track {
            base: self.cursor,
            channel,
            ..Track::default()
        });
        self.tracks.len() - 1
    }

    /// Mix everything up to position `until` and add it to `out` as 16-bit
    /// samples, one for each channel in turn. Positions already mixed are not
    /// mixed again.
    pub fn mix_until(&mut self, until: u64, out: &mut Vec<i32>) {
        if until <= self.cursor {
            return;
        }
        let count = (until - self.cursor) as usize;
        self.scratch.clear();
        self.scratch.resize(count * self.channels, 0.0);
        for track in &mut self.tracks {
            track.take(until, &mut self.scratch, self.channels);
        }
        self.cursor = until;
        out.extend(self.scratch.iter().map(|sample| {
            // Two people talking at once can add up to more than full scale
            (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i32
        }));
    }
}

/// Position of a moment `seconds` after the start of the recording.
pub fn position_at(seconds: f64) -> u64 {
    (seconds.max(0.0) * f64::from(RATE)) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: usize = 160; // 10 ms

    fn mixed(mixer: &mut Mixer, until: u64) -> Vec<i32> {
        let mut out = Vec::new();
        mixer.mix_until(until, &mut out);
        out
    }

    fn level(value: f32) -> i32 {
        (value * f32::from(i16::MAX)).round() as i32
    }

    #[test]
    fn two_steady_sources_are_added_sample_for_sample() {
        let mut mixer = Mixer::new(1, &[0, 0]);
        let mut now = 0;
        for _ in 0..100 {
            now += BLOCK as u64;
            mixer.tracks[0].place(&[0.25; BLOCK], now);
            mixer.tracks[1].place(&[0.5; BLOCK], now);
        }
        let out = mixed(&mut mixer, now);
        assert_eq!(out.len(), 16_000);
        assert!(out.iter().all(|s| *s == level(0.75)));
        assert_eq!(mixer.position(), 16_000);
    }

    #[test]
    fn a_source_that_delivers_nothing_is_silence_and_holds_nothing_up() {
        // The loopback of a silent computer: no block at all for ten seconds
        let mut mixer = Mixer::new(1, &[0, 0]);
        let mut now = 0;
        let mut out = Vec::new();
        for tick in 0..1_000 {
            now += BLOCK as u64;
            mixer.tracks[1].place(&[0.5; BLOCK], now);
            if tick % 10 == 9 {
                mixer.mix_until(now.saturating_sub(LATENESS), &mut out);
            }
        }
        mixer.mix_until(now, &mut out);
        assert_eq!(out.len(), 160_000);
        assert!(out.iter().all(|s| *s == level(0.5)));
    }

    #[test]
    fn sound_after_a_long_silence_lands_where_it_was_heard() {
        let mut mixer = Mixer::new(1, &[0]);
        let mut out = Vec::new();
        // One second of sound, eight seconds of nothing, one second of sound
        let mut now = 0;
        for _ in 0..100 {
            now += BLOCK as u64;
            mixer.tracks[0].place(&[0.5; BLOCK], now);
        }
        for _ in 0..80 {
            now += 1_600;
            mixer.mix_until(now - LATENESS, &mut out);
        }
        for _ in 0..100 {
            now += BLOCK as u64;
            mixer.tracks[0].place(&[0.25; BLOCK], now);
        }
        mixer.mix_until(now, &mut out);
        assert_eq!(out.len(), 160_000);
        assert!(out[..16_000].iter().all(|s| *s == level(0.5)));
        assert!(out[16_000..144_000].iter().all(|s| *s == 0));
        assert!(out[144_000..].iter().all(|s| *s == level(0.25)));
    }

    #[test]
    fn blocks_that_arrive_unevenly_are_joined_without_holes() {
        // A Bluetooth headset: the same audio, but three blocks at once every 30 ms
        let mut mixer = Mixer::new(1, &[0]);
        let mut now = 0;
        for _ in 0..100 {
            now += 3 * BLOCK as u64;
            for _ in 0..3 {
                mixer.tracks[0].place(&[0.5; BLOCK], now);
            }
        }
        let out = mixed(&mut mixer, now);
        assert_eq!(out.len(), 48_000);
        let silent = out.iter().filter(|s| **s == 0).count();
        assert_eq!(silent, 0, "no hole inside continuous audio");
    }

    #[test]
    fn a_device_swapped_for_another_leaves_a_gap_of_the_right_length() {
        let mut mixer = Mixer::new(1, &[0]);
        let mut now = 0;
        for _ in 0..50 {
            now += BLOCK as u64;
            mixer.tracks[0].place(&[0.5; BLOCK], now);
        }
        // 600 ms without a device, then the new one
        now += 9_600;
        for _ in 0..50 {
            now += BLOCK as u64;
            mixer.tracks[0].place(&[0.25; BLOCK], now);
        }
        let out = mixed(&mut mixer, now);
        assert_eq!(out.len(), 25_600);
        assert_eq!(out.iter().filter(|s| **s == level(0.5)).count(), 8_000);
        assert_eq!(out.iter().filter(|s| **s == 0).count(), 9_600);
        assert_eq!(out.iter().filter(|s| **s == level(0.25)).count(), 8_000);
    }

    #[test]
    fn a_source_with_a_fast_clock_cannot_run_ahead_of_the_computer() {
        // One percent fast for a minute: 0.6 s too much audio
        let mut mixer = Mixer::new(1, &[0]);
        let mut now = 0;
        let mut out = Vec::new();
        let fast = vec![0.5_f32; BLOCK + 2];
        for tick in 0..6_000 {
            now += BLOCK as u64;
            mixer.tracks[0].place(
                if tick % 5 == 0 {
                    &fast
                } else {
                    &fast[..BLOCK + 1]
                },
                now,
            );
            mixer.mix_until(now.saturating_sub(LATENESS), &mut out);
        }
        mixer.mix_until(now, &mut out);
        assert_eq!(
            out.len(),
            960_000,
            "the recording lasts what the clock says"
        );
        assert!(mixer.tracks[0].dropped > 0);
        // What was left out is the excess, not more
        assert!(
            mixer.tracks[0].dropped <= 7_200 + TOLERANCE,
            "{}",
            mixer.tracks[0].dropped
        );
        assert!(out.iter().all(|s| *s == level(0.5)));
    }

    #[test]
    fn a_source_with_a_slow_clock_gets_short_silences_not_a_growing_delay() {
        // One percent slow for a minute
        let mut mixer = Mixer::new(1, &[0]);
        let mut now = 0;
        let mut out = Vec::new();
        for _ in 0..6_000 {
            now += BLOCK as u64;
            mixer.tracks[0].place(&[0.5; BLOCK - 2], now);
            mixer.mix_until(now.saturating_sub(LATENESS), &mut out);
        }
        mixer.mix_until(now, &mut out);
        assert_eq!(out.len(), 960_000);
        let silent = out.iter().filter(|s| **s == 0).count();
        // 1 % of a minute is missing, give or take the tolerance at the end
        assert!((9_000..=15_000).contains(&silent), "{silent}");
    }

    #[test]
    fn a_source_that_joins_later_starts_where_the_recording_is() {
        let mut mixer = Mixer::new(1, &[0]);
        let mut now = 0;
        let mut out = Vec::new();
        for _ in 0..100 {
            now += BLOCK as u64;
            mixer.tracks[0].place(&[0.25; BLOCK], now);
        }
        mixer.mix_until(now - LATENESS, &mut out);
        // A headset is switched on one second into the meeting
        let headset = mixer.add_track(0);
        assert_eq!(headset, 1);
        for _ in 0..100 {
            now += BLOCK as u64;
            mixer.tracks[0].place(&[0.25; BLOCK], now);
            mixer.tracks[headset].place(&[0.5; BLOCK], now);
            mixer.mix_until(now - LATENESS, &mut out);
        }
        mixer.mix_until(now, &mut out);
        assert_eq!(out.len(), 32_000);
        assert!(out[..16_000].iter().all(|s| *s == level(0.25)));
        assert!(out[16_000..].iter().all(|s| *s == level(0.75)));
    }

    #[test]
    fn each_source_is_on_its_channel_and_those_of_a_channel_are_added() {
        // Two outputs on the second channel, the microphone on the first
        let mut mixer = Mixer::new(2, &[1, 0]);
        let output = mixer.add_track(1);
        mixer.tracks[0].place(&[0.25; BLOCK], BLOCK as u64);
        mixer.tracks[output].place(&[0.5; BLOCK], BLOCK as u64);
        mixer.tracks[1].place(&[0.125; BLOCK], BLOCK as u64);
        let out = mixed(&mut mixer, 2 * BLOCK as u64);
        assert_eq!(out.len(), 2 * 2 * BLOCK);
        assert_eq!(mixer.position(), 2 * BLOCK as u64);
        for (position, pair) in out.chunks(2).enumerate() {
            let heard = position < BLOCK;
            assert_eq!(pair[0], if heard { level(0.125) } else { 0 });
            assert_eq!(pair[1], if heard { level(0.75) } else { 0 });
        }
    }

    #[test]
    fn loud_sources_are_clipped_not_wrapped() {
        let mut mixer = Mixer::new(1, &[0, 0]);
        mixer.tracks[0].place(&[0.9; BLOCK], BLOCK as u64);
        mixer.tracks[1].place(&[0.9; BLOCK], BLOCK as u64);
        let out = mixed(&mut mixer, BLOCK as u64);
        assert!(out.iter().all(|s| *s == i32::from(i16::MAX)));
    }

    #[test]
    fn mixing_in_small_or_large_steps_gives_the_same_recording() {
        let run = |step: u64| {
            let mut mixer = Mixer::new(1, &[0, 0]);
            let mut out = Vec::new();
            let mut now = 0;
            for tick in 0..500_u64 {
                now += BLOCK as u64;
                let a = [(tick % 7) as f32 / 20.0; BLOCK];
                mixer.tracks[0].place(&a, now);
                if tick % 3 != 0 {
                    mixer.tracks[1].place(&[0.1; BLOCK], now);
                }
                if tick % step == 0 {
                    mixer.mix_until(now.saturating_sub(LATENESS), &mut out);
                }
            }
            mixer.mix_until(now, &mut out);
            out
        };
        assert_eq!(run(1), run(10));
        assert_eq!(run(1), run(37));
    }
}
