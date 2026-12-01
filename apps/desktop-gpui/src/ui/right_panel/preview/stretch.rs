//! `HTMLMediaElement.playbackRate` with `preservesPitch`: a sound played faster or slower at its
//! own pitch, by waveform-similarity overlap-add (WSOLA). Each 40ms window is taken from where the
//! rate says the sound has reached, nudged by up to 10ms to the spot that best continues the last
//! one, and windows overlap by half. At the normal rate the samples pass through untouched.

use rodio::{ChannelCount, Sample, SampleRate, Source};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// A rate the player and its thread share, as `f32` bits.
#[derive(Clone)]
pub struct Rate(Arc<AtomicU32>);

impl Default for Rate {
    fn default() -> Self {
        Self(Arc::new(AtomicU32::new(1f32.to_bits())))
    }
}

impl Rate {
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }

    pub fn set(&self, rate: f32) {
        self.0.store(rate.to_bits(), Ordering::Relaxed);
    }
}

pub struct Stretch<S> {
    inner: S,
    rate: Rate,
    channels: ChannelCount,
    sample_rate: SampleRate,
    /// Output frames per window step; a window is twice this.
    hop: usize,
    /// How far, in frames, a window may move to continue the last.
    tolerance: usize,
    window: Vec<f32>,
    /// Frames read from the source and not yet left behind, interleaved.
    input: Vec<f32>,
    /// Where the next window would start at the rate alone, in frames into `input`.
    position: f64,
    /// Where the last window started, in frames into `input`.
    last: Option<usize>,
    /// The overlap still being added to.
    overlap: Vec<f32>,
    out: Vec<f32>,
    out_at: usize,
    ended: bool,
}

impl<S: Source> Stretch<S> {
    pub fn new(inner: S, rate: Rate) -> Self {
        let channels = inner.channels();
        let sample_rate = inner.sample_rate();
        let hop = (sample_rate.get() as usize / 50).max(16);
        let width = hop * 2;
        let window = (0..width)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / width as f32).cos())
            .collect();
        Self {
            inner,
            rate,
            channels,
            sample_rate,
            hop,
            tolerance: hop / 2,
            window,
            input: Vec::new(),
            position: 0.,
            last: None,
            overlap: vec![0.; width * channels.get() as usize],
            out: Vec::new(),
            out_at: 0,
            ended: false,
        }
    }

    fn width(&self) -> usize {
        self.channels.get() as usize
    }

    fn frames(&self) -> usize {
        self.input.len() / self.width()
    }

    /// Reads until `frames` are buffered or the source ends.
    fn fill(&mut self, frames: usize) {
        let want = frames * self.width();
        while self.input.len() < want && !self.ended {
            match self.inner.next() {
                Some(sample) => self.input.push(sample),
                None => self.ended = true,
            }
        }
    }

    /// A frame's channels summed, for comparing waveforms.
    fn mono(&self, frame: usize) -> f32 {
        let width = self.width();
        self.input[frame * width..(frame + 1) * width].iter().sum()
    }

    /// The start near `nominal` whose first half best continues the last window.
    fn best_start(&self, nominal: usize) -> usize {
        let Some(last) = self.last else { return nominal };
        let natural = last + self.hop;
        let frames = self.frames();
        let span = self.hop;
        if natural + span > frames {
            return nominal;
        }
        let low = nominal.saturating_sub(self.tolerance);
        let high = (nominal + self.tolerance).min(frames.saturating_sub(span * 2));
        let mut best = (f32::MIN, nominal.min(high.max(low)));
        let mut candidate = low;
        while candidate <= high {
            let score: f32 = (0..span).step_by(4).map(|i| self.mono(candidate + i) * self.mono(natural + i)).sum();
            if score > best.0 {
                best = (score, candidate);
            }
            candidate += 2;
        }
        best.1
    }

    /// One step: `hop` frames of output.
    fn step(&mut self) -> bool {
        let rate = self.rate.get();
        let width = self.width();
        let hop = self.hop;
        if (rate - 1.).abs() < f32::EPSILON || !rate.is_finite() || rate <= 0. {
            // Untouched at the normal rate: the samples from where the sound has reached.
            let start = self.position.round() as usize;
            self.fill(start + hop);
            let end = (start + hop).min(self.frames());
            if start >= end {
                return false;
            }
            self.out.clear();
            self.out.extend_from_slice(&self.input[start * width..end * width]);
            self.position = end as f64;
            self.last = None;
            self.overlap.iter_mut().for_each(|sample| *sample = 0.);
            self.trim();
            return true;
        }
        let nominal = self.position.round() as usize;
        self.fill(nominal + self.tolerance + hop * 3);
        let frames = self.frames();
        if nominal >= frames {
            if self.overlap.iter().all(|sample| *sample == 0.) {
                return false;
            }
            self.out.clear();
            self.out.extend_from_slice(&self.overlap[..hop * width]);
            self.overlap.iter_mut().for_each(|sample| *sample = 0.);
            return true;
        }
        let start = self.best_start(nominal);
        for i in 0..hop * 2 {
            let Some(frame) = self.input.get((start + i) * width..(start + i + 1) * width) else { break };
            let gain = self.window[i];
            for (channel, sample) in frame.iter().enumerate() {
                self.overlap[i * width + channel] += gain * sample;
            }
        }
        self.out.clear();
        self.out.extend_from_slice(&self.overlap[..hop * width]);
        self.overlap.copy_within(hop * width.., 0);
        let tail = self.overlap.len() - hop * width;
        self.overlap[tail..].iter_mut().for_each(|sample| *sample = 0.);
        self.last = Some(start);
        self.position += hop as f64 * f64::from(rate);
        self.trim();
        true
    }

    /// Lets go of the frames no window can reach again.
    fn trim(&mut self) {
        let keep = (self.position as usize).min(self.last.unwrap_or(usize::MAX)).saturating_sub(self.tolerance);
        if keep < self.hop * 8 {
            return;
        }
        self.input.drain(..keep * self.width());
        self.position -= keep as f64;
        self.last = self.last.map(|last| last - keep);
    }
}

impl<S: Source> Iterator for Stretch<S> {
    type Item = Sample;

    fn next(&mut self) -> Option<Sample> {
        if self.out_at >= self.out.len() {
            self.out_at = 0;
            self.out.clear();
            if !self.step() {
                return None;
            }
        }
        let sample = self.out.get(self.out_at).copied();
        self.out_at += 1;
        sample
    }
}

impl<S: Source> Source for Stretch<S> {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> SampleRate {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{Rate, Stretch};
    use rodio::Source;
    use std::num::NonZero;

    /// A 440 Hz tone, `seconds` long at 8 kHz.
    fn tone(seconds: f32) -> rodio::buffer::SamplesBuffer {
        let rate = 8000;
        let samples: Vec<f32> = (0..(rate as f32 * seconds) as usize)
            .map(|i| (std::f32::consts::TAU * 440. * i as f32 / rate as f32).sin())
            .collect();
        rodio::buffer::SamplesBuffer::new(NonZero::new(1).unwrap(), NonZero::new(rate).unwrap(), samples)
    }

    /// Zero crossings per second, which follow the pitch.
    fn pitch(samples: &[f32], rate: f32) -> f32 {
        let crossings = samples.windows(2).filter(|w| w[0] <= 0. && w[1] > 0.).count();
        crossings as f32 / (samples.len() as f32 / rate)
    }

    #[test]
    fn faster_and_slower_keep_the_pitch() {
        for speed in [0.5f32, 1., 1.5, 2.] {
            let rate = Rate::default();
            rate.set(speed);
            let out: Vec<f32> = Stretch::new(tone(2.), rate).collect();
            let expected = 16_000. / speed;
            assert!((out.len() as f32 - expected).abs() < expected * 0.05, "{speed}: {} samples", out.len());
            let heard = pitch(&out[800..out.len() - 800], 8000.);
            assert!((heard - 440.).abs() < 20., "{speed}: {heard} Hz");
        }
        let plain: Vec<f32> = Stretch::new(tone(0.5), Rate::default()).collect();
        let source: Vec<f32> = tone(0.5).collect();
        assert_eq!(plain, source);
        assert_eq!(Stretch::new(tone(0.1), Rate::default()).channels().get(), 1);
    }
}
