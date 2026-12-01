//! Microphone capture (`browserPcmCapture.ts`, `pcmWorklet.ts`, `pcmResampler.ts`): the input
//! device through cpal on its own thread, mixed to mono, metered twenty times a second, and
//! low-passed down to 16 kHz in half-second chunks, stopping at five minutes.

use super::speech::{RECORDING_LIMIT_SECONDS, SAMPLE_RATE};
use rodio::cpal;
use rodio::cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

const CHUNK_SAMPLES: usize = 8_000;

/// `PcmResampler`: a windowed-sinc low-pass before decimation, keeping filter and sample phase
/// across capture blocks.
pub struct Resampler {
    coefficients: Vec<f64>,
    history: Vec<f32>,
    position: usize,
    phase: f64,
    ratio: f64,
}

impl Resampler {
    pub fn new(sample_rate: u32) -> Result<Self, String> {
        if sample_rate < SAMPLE_RATE {
            return Err("Microphone sample rate must be at least 16 kHz.".into());
        }
        let taps = if sample_rate == SAMPLE_RATE { 1 } else { 63 };
        let middle = (taps - 1) as f64 / 2.;
        let cutoff = 7_200. / sample_rate as f64;
        let mut coefficients: Vec<f64> = (0..taps)
            .map(|i| {
                let x = i as f64 - middle;
                let sinc = if x == 0. {
                    2. * cutoff
                } else {
                    (2. * std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * x)
                };
                let window = if middle == 0. {
                    1.
                } else {
                    0.54 - 0.46 * (std::f64::consts::PI * i as f64 / middle).cos()
                };
                sinc * window
            })
            .collect();
        let sum: f64 = coefficients.iter().sum();
        for coefficient in &mut coefficients {
            *coefficient /= sum;
        }
        Ok(Self {
            history: vec![0.; taps],
            coefficients,
            position: 0,
            phase: 0.,
            ratio: sample_rate as f64 / SAMPLE_RATE as f64,
        })
    }

    pub fn push(&mut self, samples: &[f32], output: &mut Vec<f32>) {
        let len = self.history.len();
        for &sample in samples {
            self.history[self.position] = sample;
            self.phase += 1.;
            if self.phase >= self.ratio {
                self.phase -= self.ratio;
                let mut value = 0.;
                for (tap, coefficient) in self.coefficients.iter().enumerate() {
                    let index = (self.position + len - tap) % len;
                    value += self.history[index] as f64 * coefficient;
                }
                output.push(value.clamp(-1., 1.) as f32);
            }
            self.position = (self.position + 1) % len;
        }
    }

    pub fn flush(&mut self, output: &mut Vec<f32>) {
        if self.coefficients.len() > 1 {
            let silence = vec![0.; self.history.len() - 1];
            self.push(&silence, output);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CaptureEvent {
    /// The softened input level, 0 to 1.
    Level(f32),
    /// Half a second of 16 kHz mono audio (less at the end).
    Pcm(Vec<f32>),
    /// The device's own rate, mono, for the microphone test's playback.
    Raw(Vec<f32>),
    /// Five minutes recorded; capture stopped.
    Limit,
    Stopped,
    Disconnected,
    ProcessingFailed,
}

/// `PcmCaptureProcessor`, the worklet: metering and chunking, fed mono blocks.
pub struct Processor {
    sample_rate: u32,
    resampler: Option<Resampler>,
    chunk: Vec<f32>,
    resampled: Vec<f32>,
    recording: bool,
    flushed: bool,
    samples: usize,
    level_samples: usize,
    level_energy: f64,
    level: f64,
    raw: bool,
}

impl Processor {
    /// `meter_only` levels without audio; `raw` also hands back the device-rate audio.
    pub fn new(sample_rate: u32, meter_only: bool, raw: bool) -> Result<Self, String> {
        Ok(Self {
            sample_rate,
            resampler: if meter_only {
                None
            } else {
                Some(Resampler::new(sample_rate)?)
            },
            chunk: Vec::with_capacity(CHUNK_SAMPLES),
            resampled: Vec::new(),
            recording: false,
            flushed: false,
            samples: 0,
            level_samples: 0,
            level_energy: 0.,
            level: 0.,
            raw,
        })
    }

    pub fn start(&mut self) {
        self.recording = true;
    }

    pub fn stop(&mut self, events: &mut Vec<CaptureEvent>) {
        self.recording = false;
        if !self.flushed
            && let Some(resampler) = self.resampler.as_mut()
        {
            let mut tail = Vec::new();
            resampler.flush(&mut tail);
            self.append(&tail, events);
        }
        self.flushed = true;
        if !self.chunk.is_empty() {
            events.push(CaptureEvent::Pcm(std::mem::take(&mut self.chunk)));
        }
        events.push(CaptureEvent::Stopped);
    }

    fn append(&mut self, pcm: &[f32], events: &mut Vec<CaptureEvent>) {
        for &sample in pcm {
            if self.samples == SAMPLE_RATE as usize * RECORDING_LIMIT_SECONDS as usize {
                self.recording = false;
                events.push(CaptureEvent::Limit);
                break;
            }
            self.chunk.push(sample);
            self.samples += 1;
            if self.chunk.len() == CHUNK_SAMPLES {
                let chunk = std::mem::replace(&mut self.chunk, Vec::with_capacity(CHUNK_SAMPLES));
                events.push(CaptureEvent::Pcm(chunk));
            }
        }
    }

    pub fn process(&mut self, mono: &[f32], events: &mut Vec<CaptureEvent>) {
        if !self.recording {
            return;
        }
        let window = self.sample_rate as f64 / 20.;
        for &sample in mono {
            self.level_energy += sample as f64 * sample as f64;
            self.level_samples += 1;
            if self.level_samples as f64 >= window {
                let target = ((self.level_energy / self.level_samples as f64).sqrt() * 4.).min(1.);
                let time_constant = if target > self.level { 0.075 } else { 0.2 };
                let decay =
                    (-(self.level_samples as f64) / self.sample_rate as f64 / time_constant).exp();
                self.level = target + (self.level - target) * decay;
                events.push(CaptureEvent::Level(self.level as f32));
                self.level_energy = 0.;
                self.level_samples = 0;
            }
        }
        if self.raw {
            events.push(CaptureEvent::Raw(mono.to_vec()));
        }
        if let Some(resampler) = self.resampler.as_mut() {
            self.resampled.clear();
            resampler.push(mono, &mut self.resampled);
            let resampled = std::mem::take(&mut self.resampled);
            self.append(&resampled, events);
            self.resampled = resampled;
        }
    }
}

/// Why the microphone did not open, as `getUserMedia` reports it.
#[derive(Clone, Debug, PartialEq)]
pub enum OpenError {
    /// `NotFoundError`: no input device, or one that cannot open.
    NotFound,
    /// `NotAllowedError`.
    PermissionDenied,
    Other(String),
}

enum Control {
    Start,
    Stop,
}

/// An open microphone. Dropping it closes the device.
pub struct Capture {
    control: std::sync::mpsc::Sender<Control>,
    close: Option<std::sync::mpsc::Sender<()>>,
    pub events: async_channel::Receiver<CaptureEvent>,
    pub sample_rate: u32,
}

impl Capture {
    /// `port.postMessage("start")`.
    pub fn start(&self) {
        let _ = self.control.send(Control::Start);
    }

    /// `port.postMessage("stop")`: the last chunk, then `Stopped`.
    pub fn stop(&self) {
        let _ = self.control.send(Control::Stop);
    }

    /// A capture fed by the caller, for tests that inject samples.
    #[cfg(test)]
    pub fn fake(sample_rate: u32) -> (Self, FakeInput) {
        let (control, control_rx) = std::sync::mpsc::channel();
        let (events_tx, events) = async_channel::unbounded();
        let processor = Processor::new(sample_rate, false, false).expect("rate");
        (
            Self {
                control,
                close: None,
                events,
                sample_rate,
            },
            FakeInput {
                processor,
                control: control_rx,
                events: events_tx,
            },
        )
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(close) = self.close.take() {
            let _ = close.send(());
        }
    }
}

/// The audio callback's side of a fake capture.
#[cfg(test)]
pub struct FakeInput {
    processor: Processor,
    control: std::sync::mpsc::Receiver<Control>,
    events: async_channel::Sender<CaptureEvent>,
}

#[cfg(test)]
impl FakeInput {
    /// One audio callback with these mono samples.
    pub fn feed(&mut self, samples: &[f32]) {
        let mut events = Vec::new();
        drain(&self.control, &mut self.processor, &mut events);
        self.processor.process(samples, &mut events);
        for event in events {
            let _ = self.events.try_send(event);
        }
    }

}

fn drain(control: &std::sync::mpsc::Receiver<Control>, processor: &mut Processor, events: &mut Vec<CaptureEvent>) {
    while let Ok(message) = control.try_recv() {
        match message {
            Control::Start => processor.start(),
            Control::Stop => processor.stop(events),
        }
    }
}

/// The device for `device_id` (a cpal id; empty is the system default), falling back to the
/// default when it is gone, as `requestMicrophone` retries without `exact`.
fn input_device(host: &cpal::Host, device_id: &str) -> Option<cpal::Device> {
    if !device_id.is_empty()
        && let Ok(id) = device_id.parse::<cpal::DeviceId>()
        && let Some(device) = host.device_by_id(&id)
    {
        return Some(device);
    }
    host.default_input_device()
}

fn open_error(error: &cpal::Error) -> OpenError {
    match error.kind() {
        cpal::ErrorKind::PermissionDenied => OpenError::PermissionDenied,
        cpal::ErrorKind::DeviceNotAvailable
        | cpal::ErrorKind::HostUnavailable
        | cpal::ErrorKind::DeviceBusy
        | cpal::ErrorKind::BackendError => OpenError::NotFound,
        _ => OpenError::Other(error.to_string()),
    }
}

fn mono_of<T>(data: &[T], channels: usize, mono: &mut Vec<f32>)
where
    T: cpal::Sample,
    f32: cpal::FromSample<T>,
{
    mono.clear();
    let channels = channels.max(1);
    for frame in data.chunks(channels) {
        let sum: f32 = frame.iter().map(|&s| <f32 as cpal::FromSample<T>>::from_sample_(s)).sum();
        mono.push(sum / channels as f32);
    }
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut processor: Processor,
    control: std::sync::mpsc::Receiver<Control>,
    events: async_channel::Sender<CaptureEvent>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let channels = config.channels as usize;
    let errors = events.clone();
    let mut mono = Vec::new();
    let mut batch = Vec::new();
    device.build_input_stream::<T, _, _>(
        *config,
        move |data: &[T], _| {
            drain(&control, &mut processor, &mut batch);
            mono_of(data, channels, &mut mono);
            processor.process(&mono, &mut batch);
            for event in batch.drain(..) {
                let _ = events.try_send(event);
            }
        },
        move |error| {
            let event = match error.kind() {
                cpal::ErrorKind::DeviceNotAvailable => CaptureEvent::Disconnected,
                cpal::ErrorKind::Xrun
                | cpal::ErrorKind::DeviceChanged
                | cpal::ErrorKind::RealtimeDenied => return,
                _ => CaptureEvent::ProcessingFailed,
            };
            let _ = errors.try_send(event);
        },
        None,
    )
}

/// Opens `device_id` off the UI thread. The device stays open until the `Capture` drops.
pub fn open(
    device_id: String,
    meter_only: bool,
    raw: bool,
) -> async_channel::Receiver<Result<Capture, OpenError>> {
    let (reply, result) = async_channel::bounded(1);
    let spawned = std::thread::Builder::new()
        .name("voice-capture".into())
        .spawn(move || {
            let opened = (|| {
                let host = cpal::default_host();
                let device = input_device(&host, &device_id).ok_or(OpenError::NotFound)?;
                let supported = device.default_input_config().map_err(|e| open_error(&e))?;
                let sample_rate = supported.sample_rate();
                let processor =
                    Processor::new(sample_rate, meter_only, raw).map_err(OpenError::Other)?;
                let config = supported.config();
                let (control_tx, control_rx) = std::sync::mpsc::channel();
                let (events_tx, events) = async_channel::unbounded();
                let stream = match supported.sample_format() {
                    cpal::SampleFormat::F32 => build::<f32>(&device, &config, processor, control_rx, events_tx),
                    cpal::SampleFormat::I16 => build::<i16>(&device, &config, processor, control_rx, events_tx),
                    cpal::SampleFormat::I32 => build::<i32>(&device, &config, processor, control_rx, events_tx),
                    cpal::SampleFormat::U16 => build::<u16>(&device, &config, processor, control_rx, events_tx),
                    cpal::SampleFormat::U8 => build::<u8>(&device, &config, processor, control_rx, events_tx),
                    cpal::SampleFormat::I8 => build::<i8>(&device, &config, processor, control_rx, events_tx),
                    cpal::SampleFormat::F64 => build::<f64>(&device, &config, processor, control_rx, events_tx),
                    other => {
                        return Err(OpenError::Other(format!("Unsupported microphone format {other:?}.")));
                    }
                }
                .map_err(|e| open_error(&e))?;
                stream.play().map_err(|e| open_error(&e))?;
                Ok((stream, control_tx, events, sample_rate))
            })();
            match opened {
                Ok((stream, control, events, sample_rate)) => {
                    let (close, closed) = std::sync::mpsc::channel::<()>();
                    let capture = Capture {
                        control,
                        close: Some(close),
                        events,
                        sample_rate,
                    };
                    if reply.try_send(Ok(capture)).is_ok() {
                        let _ = closed.recv();
                    }
                    drop(stream);
                }
                Err(error) => {
                    let _ = reply.try_send(Err(error));
                }
            }
        });
    if spawned.is_err() {
        let (reply, result) = async_channel::bounded(1);
        let _ = reply.try_send(Err(OpenError::Other("Could not start the capture thread.".into())));
        return result;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels(events: &[CaptureEvent]) -> Vec<f32> {
        events
            .iter()
            .filter_map(|e| match e {
                CaptureEvent::Level(level) => Some(*level),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn metering_matches_between_microphone_test_and_transcription() {
        let mut transcription = Processor::new(48_000, false, false).unwrap();
        let mut microphone = Processor::new(48_000, true, false).unwrap();
        transcription.start();
        microphone.start();
        let (mut heard, mut metered) = (Vec::new(), Vec::new());
        let mut feed = |samples: &[f32], heard: &mut Vec<CaptureEvent>, metered: &mut Vec<CaptureEvent>| {
            transcription.process(samples, heard);
            microphone.process(samples, metered);
        };
        feed(&vec![0.1; 2_399], &mut heard, &mut metered);
        assert!(levels(&metered).is_empty());
        feed(&[0.1], &mut heard, &mut metered);
        assert_eq!(levels(&metered).len(), 1);
        feed(&vec![0.25; 48_000], &mut heard, &mut metered);
        feed(&vec![0.; 2_400], &mut heard, &mut metered);
        let measured = levels(&metered);
        assert_eq!(measured, levels(&heard));
        assert_eq!(measured.len(), 22);
        assert!(measured[0] > 0. && measured[0] < 0.4);
        let last = measured[measured.len() - 1];
        assert!(last > 0. && last < measured[measured.len() - 2]);
        assert!(heard.iter().any(|e| matches!(e, CaptureEvent::Pcm(_))));
        assert!(metered.iter().all(|e| matches!(e, CaptureEvent::Level(_))));
        let mut stopped = Vec::new();
        microphone.stop(&mut stopped);
        assert_eq!(stopped.last(), Some(&CaptureEvent::Stopped));
    }

    #[test]
    fn chunks_are_half_a_second_at_16_khz_and_the_tail_flushes() {
        let mut processor = Processor::new(48_000, false, false).unwrap();
        processor.start();
        let mut events = Vec::new();
        processor.process(&vec![0.5; 48_000], &mut events);
        processor.stop(&mut events);
        let chunks: Vec<usize> = events
            .iter()
            .filter_map(|e| match e {
                CaptureEvent::Pcm(pcm) => Some(pcm.len()),
                _ => None,
            })
            .collect();
        // One second at 48 kHz is 16 000 samples; the 62 silent samples that flush the filter
        // add 20 more.
        assert_eq!(chunks, [8_000, 8_000, 20]);
        assert_eq!(events.last(), Some(&CaptureEvent::Stopped));
    }

    #[test]
    fn the_low_pass_passes_speech_and_blocks_aliasing_tones() {
        let rate = 48_000.;
        let tone = |hz: f64| -> f32 {
            let mut resampler = Resampler::new(48_000).unwrap();
            let input: Vec<f32> = (0..48_000)
                .map(|i| (2. * std::f64::consts::PI * hz * i as f64 / rate).sin() as f32 * 0.5)
                .collect();
            let mut output = Vec::new();
            resampler.push(&input, &mut output);
            output[1_000..].iter().fold(0., |peak, s| peak.max(s.abs()))
        };
        assert!(tone(1_000.) > 0.45);
        assert!(tone(12_000.) < 0.01);
    }

    #[test]
    fn capture_stops_at_five_minutes() {
        let mut processor = Processor::new(16_000, false, false).unwrap();
        processor.start();
        let mut events = Vec::new();
        for _ in 0..301 {
            processor.process(&vec![0.; 16_000], &mut events);
        }
        let samples: usize = events
            .iter()
            .filter_map(|e| match e {
                CaptureEvent::Pcm(pcm) => Some(pcm.len()),
                _ => None,
            })
            .sum();
        assert_eq!(samples, 16_000 * 300);
        assert_eq!(events.iter().filter(|e| **e == CaptureEvent::Limit).count(), 1);
    }

    #[test]
    fn rates_under_16_khz_are_refused() {
        assert!(Resampler::new(8_000).is_err());
        assert!(Processor::new(8_000, true, false).is_ok());
    }
}
