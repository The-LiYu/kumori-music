//! Graphic EQ between the decoder and Rodio's sink (before volume and resampling).
use rodio::{Source, source::SeekError};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

pub const BANDS: [u32; 10] = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
pub const RANGE: i8 = 12;
type Gains = [i8; BANDS.len()];

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Equalizer {
    pub enabled: bool,
    pub gains: Gains,
}

impl Equalizer {
    // The complete setting fits in one atomic word: 10 × 5 bits plus bypass.
    // A slider move never locks the audio thread or publishes a partial preset.
    fn pack(self) -> u64 {
        self.gains
            .into_iter()
            .rev()
            .fold(self.enabled as u64, |word, gain| {
                (word << 5) | (gain.clamp(-RANGE, RANGE) + RANGE) as u64
            })
    }

    fn unpack(mut word: u64) -> Self {
        let gains = std::array::from_fn(|_| {
            let gain = (word & 31) as i8 - RANGE;
            word >>= 5;
            gain
        });
        Self {
            enabled: word != 0,
            gains,
        }
    }
}

#[derive(Clone)]
pub(super) struct Control(Arc<AtomicU64>);

impl Control {
    pub(super) fn new(eq: Equalizer) -> Self {
        Self(Arc::new(AtomicU64::new(eq.pack())))
    }

    pub(super) fn set(&self, eq: Equalizer) {
        self.0.store(eq.pack(), Ordering::Relaxed);
    }

    fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Default, Clone, Copy)]
struct Peak {
    b0: f64,
    b1: f64,
    b2: f64,
    a2: f64,
}

impl Peak {
    // RBJ Audio EQ Cookbook, peaking EQ at Q ≈ sqrt(2) for octave spacing.
    // a1 = b1 after normalizing by a0.
    fn new(hz: u32, gain: i8, rate: u32) -> Self {
        let a = 10_f64.powf(gain as f64 / 40.0);
        let (sin, cos) = (std::f64::consts::TAU * hz as f64 / rate as f64).sin_cos();
        let alpha = sin / (2.0 * std::f64::consts::SQRT_2);
        let a0 = 1.0 + alpha / a;
        Self {
            b0: (1.0 + alpha * a) / a0,
            b1: -2.0 * cos / a0,
            b2: (1.0 - alpha * a) / a0,
            a2: (1.0 - alpha / a) / a0,
        }
    }

    fn tick(self, x: f64, state: &mut [f64; 2]) -> f64 {
        let y = self.b0 * x + state[0];
        state[0] = self.b1 * (x - y) + state[1];
        state[1] = self.b2 * x - self.a2 * y;
        y
    }
}

#[derive(Default)]
struct Bank {
    peaks: [Peak; BANDS.len()],
    count: usize,
    level: f64,
    // Delays are independent for each channel in the interleaved stream.
    history: Vec<[[f64; 2]; BANDS.len()]>,
}

impl Bank {
    fn configure(&mut self, word: u64, rate: u32, channels: usize) {
        let eq = Equalizer::unpack(word);
        self.history.clear();
        self.history.resize(channels, Default::default());
        self.count = 0;
        let mut boost = 0;
        if eq.enabled {
            for (hz, gain) in BANDS.into_iter().zip(eq.gains) {
                if gain != 0 && hz * 2 < rate {
                    self.peaks[self.count] = Peak::new(hz, gain, rate);
                    self.count += 1;
                    boost = boost.max(gain);
                }
            }
        }
        // Reserve headroom for the largest boost. Bound remaining overshoots
        // from adjacent bands and transients at the output, never in bypass.
        self.level = 10_f64.powf(-(boost as f64) / 20.0);
    }

    fn process(&mut self, channel: usize, sample: f32) -> f32 {
        if self.count == 0 {
            return sample;
        }
        let mut x = sample as f64 * self.level;
        let delays = &mut self.history[channel];
        for (peak, delay) in self.peaks[..self.count].iter().zip(delays) {
            x = peak.tick(x, delay);
        }
        x.clamp(-1.0, 1.0) as f32
    }
}

pub(super) struct Filtered<S> {
    source: S,
    control: Control,
    current: Bank,
    next: Bank,
    target: u64,
    rate: u32,
    channel: usize,
    fade_frames: u32,
    remaining: u32,
}

impl<S: Source> Filtered<S> {
    pub(super) fn new(source: S, control: Control) -> Self {
        let mut filtered = Self {
            source,
            control,
            current: Bank::default(),
            next: Bank::default(),
            target: 0,
            rate: 0,
            channel: 0,
            fade_frames: 0,
            remaining: 0,
        };
        filtered.reset();
        filtered
    }

    fn reset(&mut self) {
        self.channel = 0;
        self.rate = self.source.sample_rate();
        self.target = self.control.get();
        let channels = usize::from(self.source.channels()).max(1);
        self.current.configure(self.target, self.rate, channels);
        self.next.history.resize(channels, Default::default());
        self.fade_frames = (self.rate / 64).max(1);
        self.remaining = 0;
    }
}

impl<S: Source> Iterator for Filtered<S> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let sample = self.source.next()?;
        let channels = usize::from(self.source.channels()).max(1);
        if channels != self.current.history.len() || self.source.sample_rate() != self.rate {
            self.reset();
        }
        if self.channel == 0 && self.remaining == 0 {
            let target = self.control.get();
            if target != self.target {
                // Crossfade complete, stable filters for ~16 ms instead of
                // jumping coefficients. Coalesce further edits until it ends.
                self.target = target;
                self.next.configure(target, self.rate, channels);
                self.remaining = self.fade_frames;
            }
        }
        let mut y = self.current.process(self.channel, sample);
        if self.remaining > 0 {
            let wet = self.next.process(self.channel, sample);
            y += (wet - y) * (1.0 - self.remaining as f32 / self.fade_frames as f32);
        }
        self.channel += 1;
        if self.channel == channels {
            self.channel = 0;
            if self.remaining > 0 {
                self.remaining -= 1;
                if self.remaining == 0 {
                    std::mem::swap(&mut self.current, &mut self.next);
                }
            }
        }
        Some(y)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.source.size_hint()
    }
}

impl<S: Source> Source for Filtered<S> {
    fn channels(&self) -> u16 {
        self.source.channels()
    }
    fn sample_rate(&self) -> u32 {
        self.source.sample_rate()
    }
    fn current_span_len(&self) -> Option<usize> {
        self.source.current_span_len()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.source.total_duration()
    }

    fn try_seek(&mut self, position: Duration) -> Result<(), SeekError> {
        self.source.try_seek(position)?;
        self.reset();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;

    fn eq(band: usize, gain: i8) -> Equalizer {
        let mut gains = [0; BANDS.len()];
        gains[band] = gain;
        Equalizer {
            enabled: true,
            gains,
        }
    }

    #[test]
    fn persists_and_bounds_controls() {
        let mut settings = eq(3, 12);
        settings.gains[7] = -12;
        let json = serde_json::to_string(&settings).unwrap();
        assert_eq!(serde_json::from_str::<Equalizer>(&json).unwrap(), settings);
        assert_eq!(Equalizer::unpack(settings.pack()), settings);
        assert_eq!(Equalizer::unpack(eq(4, -100).pack()), eq(4, -12));
    }

    #[test]
    fn flat_disabled_and_out_of_band_are_bit_exact() {
        let samples = vec![0.5, -0.7, 0.0, 1.1, -1.2];
        for settings in [
            Equalizer {
                enabled: false,
                ..eq(2, 8)
            },
            eq(6, 0),
            eq(9, 12),
        ] {
            let buf = SamplesBuffer::new(1, 32000, samples.clone());
            assert_eq!(
                Filtered::new(buf, Control::new(settings)).collect::<Vec<_>>(),
                samples
            );
        }
    }

    #[test]
    fn center_cut_is_twelve_db_and_channels_are_independent() {
        let input = (0..4800)
            .flat_map(|i| [(i as f32 * std::f32::consts::TAU / 48.0).sin() * 0.5, 0.0])
            .collect::<Vec<_>>();
        let buf = SamplesBuffer::new(2, 48000, input);
        let output = Filtered::new(buf, Control::new(eq(5, -12))).collect::<Vec<_>>();
        assert!(output.iter().skip(1).step_by(2).all(|&s| s == 0.0));
        let peak = output[4800..].iter().copied().fold(0.0, f32::max);
        assert!((peak - 0.5 * 10_f32.powf(-0.6)).abs() < 0.001);
    }

    #[test]
    fn live_edits_and_seeks_reset_state() {
        let mut input = vec![0.5; 4800];
        input.extend([0.0; 4800]);
        let settings = Control::new(Equalizer::default());
        let mut output = Filtered::new(SamplesBuffer::new(1, 48000, input), settings.clone());
        assert_eq!(output.total_duration(), Some(Duration::from_millis(200)));
        assert_eq!(output.next(), Some(0.5));
        settings.set(eq(5, 12));
        assert_eq!(output.next(), Some(0.5));
        assert!(output.nth(2000).unwrap() < 0.14);
        output.try_seek(Duration::from_millis(150)).unwrap();
        assert!(output.take(128).all(|s| s == 0.0));
    }

    #[test]
    fn overlapping_boosts_cannot_overflow() {
        let settings = Equalizer {
            enabled: true,
            gains: [12; BANDS.len()],
        };
        let buf = SamplesBuffer::new(1, 44100, vec![1.0, -1.0, 1.0, -0.9].repeat(1024));
        assert!(Filtered::new(buf, Control::new(settings)).all(|s| s.abs() <= 1.0));
    }
}
