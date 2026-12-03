//! Microphone capture and the WAV file sent to the server.
//!
//! The capture runs on its own thread (an audio stream cannot move between
//! threads). Samples are mixed down to mono as they arrive; when the recording
//! stops they are brought down to 16 kHz, which is all speech recognition uses
//! and keeps the upload small (32 kB per second).

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use serde::Serialize;

pub const TARGET_RATE: u32 = 16_000;
/// Longest wait for the device's last block of audio when a recording stops
const TAIL_WAIT: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct InputDevice {
    pub name: String,
    pub is_default: bool,
}

fn device_name(device: &cpal::Device) -> Option<String> {
    device.description().ok().map(|d| d.name().to_string())
}

/// The microphones Windows offers right now.
pub fn list_input_devices() -> Vec<InputDevice> {
    let host = cpal::default_host();
    let default = host.default_input_device().as_ref().and_then(device_name);
    let mut devices: Vec<InputDevice> = match host.input_devices() {
        Ok(found) => found
            .filter_map(|d| device_name(&d))
            .map(|name| InputDevice {
                is_default: Some(&name) == default.as_ref(),
                name,
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    devices.dedup_by(|a, b| a.name == b.name);
    devices
}

/// Index of the device to record from: the first whose name contains
/// `preferred` (case-insensitive), or None to use the system default.
pub fn pick_by_name(names: &[String], preferred: &str) -> Option<usize> {
    let wanted = preferred.trim().to_lowercase();
    if wanted.is_empty() {
        return None;
    }
    names
        .iter()
        .position(|n| n.to_lowercase().contains(&wanted))
}

fn pick_device(host: &cpal::Host, preferred: &str) -> Result<cpal::Device, String> {
    if !preferred.trim().is_empty() {
        if let Ok(found) = host.input_devices() {
            let devices: Vec<cpal::Device> = found.collect();
            let names: Vec<String> = devices
                .iter()
                .map(|d| device_name(d).unwrap_or_default())
                .collect();
            if let Some(index) = pick_by_name(&names, preferred) {
                return Ok(devices
                    .into_iter()
                    .nth(index)
                    .expect("index comes from this list"));
            }
        }
        // The preferred microphone is not plugged in (the HiDock stayed at the
        // office): record with the default one rather than fail.
    }
    host.default_input_device()
        .ok_or_else(|| "No microphone found".to_string())
}

/// What a finished capture holds: mono samples at the device's own rate.
#[derive(Debug, Clone, PartialEq)]
pub struct Recording {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

impl Recording {
    pub fn seconds(&self) -> f32 {
        if self.sample_rate == 0 {
            return 0.0;
        }
        self.samples.len() as f32 / self.sample_rate as f32
    }

    /// Loudest sample, 0.0 to 1.0. Near zero means a muted or dead microphone.
    pub fn peak(&self) -> f32 {
        self.samples.iter().fold(0.0_f32, |m, s| m.max(s.abs()))
    }

    /// The WAV file to upload: 16-bit mono, 16 kHz when the device rate allows.
    pub fn to_wav(&self) -> Vec<u8> {
        let (samples, rate) = downsample(&self.samples, self.sample_rate);
        encode_wav(&samples, rate)
    }
}

/// A capture in progress.
pub struct Recorder {
    stop: mpsc::Sender<()>,
    thread: Option<JoinHandle<Result<Recording, String>>>,
    level: Arc<AtomicU32>,
    /// Audio blocks received so far
    blocks: Arc<AtomicU64>,
    /// When the first block was noticed
    live_since: Mutex<Option<Instant>>,
    pub device_name: String,
}

impl Recorder {
    /// Open the microphone and start capturing. Fails right away if no
    /// microphone can be opened.
    pub fn start(preferred_microphone: &str) -> Result<Recorder, String> {
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<String, String>>();
        let level = Arc::new(AtomicU32::new(0));
        let blocks = Arc::new(AtomicU64::new(0));
        let (thread_level, thread_blocks) = (level.clone(), blocks.clone());
        let preferred = preferred_microphone.to_string();

        let thread = std::thread::Builder::new()
            .name("capture".into())
            .spawn(move || capture(&preferred, thread_level, thread_blocks, ready_tx, stop_rx))
            .map_err(|e| format!("Could not start the capture thread: {e}"))?;

        match ready_rx.recv_timeout(Duration::from_secs(8)) {
            Ok(Ok(device_name)) => Ok(Recorder {
                stop: stop_tx,
                thread: Some(thread),
                level,
                blocks,
                live_since: Mutex::new(None),
                device_name,
            }),
            Ok(Err(message)) => Err(message),
            Err(_) => Err("The microphone did not start".into()),
        }
    }

    /// Loudest sample of the last audio block, 0.0 to 1.0 (for the level meter).
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed)).clamp(0.0, 1.0)
    }

    /// The microphone has started delivering audio. An opened device takes a
    /// moment to do so (longer for some USB and Bluetooth devices), and what
    /// is said before that is not recorded.
    pub fn is_live(&self) -> bool {
        self.blocks.load(Ordering::Relaxed) > 0
    }

    /// How long the microphone has been delivering audio.
    pub fn elapsed(&self) -> Duration {
        if !self.is_live() {
            return Duration::ZERO;
        }
        self.live_since
            .lock()
            .unwrap()
            .get_or_insert_with(Instant::now)
            .elapsed()
    }

    /// Stop capturing and return what was recorded. Blocks briefly.
    pub fn stop(mut self) -> Result<Recording, String> {
        let _ = self.stop.send(());
        match self.thread.take() {
            Some(thread) => thread
                .join()
                .map_err(|_| "The capture thread crashed".to_string())?,
            None => Err("The capture already stopped".into()),
        }
    }
}

// Dropping a Recorder without calling stop() (a cancelled dictation) closes
// the channel: the capture thread sees it, ends, and the audio is discarded.

fn capture(
    preferred: &str,
    level: Arc<AtomicU32>,
    blocks: Arc<AtomicU64>,
    ready: mpsc::Sender<Result<String, String>>,
    stop: mpsc::Receiver<()>,
) -> Result<Recording, String> {
    let buffer = Arc::new(Mutex::new(Vec::<f32>::new()));
    let failure = Arc::new(Mutex::new(None::<String>));

    let opened = (|| -> Result<(cpal::Stream, String, u32), String> {
        let host = cpal::default_host();
        let device = pick_device(&host, preferred)?;
        let name = device_name(&device).unwrap_or_else(|| "Microphone".into());
        let config = device
            .default_input_config()
            .map_err(|e| format!("{name}: {e}"))?;
        let channels = usize::from(config.channels()).max(1);
        let rate = config.sample_rate();
        let format = config.sample_format();
        let stream_config: cpal::StreamConfig = config.into();
        let args = (
            channels,
            buffer.clone(),
            level.clone(),
            failure.clone(),
            blocks.clone(),
        );
        let stream = match format {
            SampleFormat::F32 => build_stream::<f32>(&device, stream_config, args),
            SampleFormat::I16 => build_stream::<i16>(&device, stream_config, args),
            SampleFormat::U16 => build_stream::<u16>(&device, stream_config, args),
            SampleFormat::I32 => build_stream::<i32>(&device, stream_config, args),
            SampleFormat::I8 => build_stream::<i8>(&device, stream_config, args),
            SampleFormat::U8 => build_stream::<u8>(&device, stream_config, args),
            other => return Err(format!("{name}: unsupported sample format {other}")),
        }
        .map_err(|e| format!("{name}: {e}"))?;
        stream.play().map_err(|e| format!("{name}: {e}"))?;
        Ok((stream, name, rate))
    })();

    let (stream, _name, sample_rate) = match opened {
        Ok((stream, name, rate)) => {
            let _ = ready.send(Ok(name.clone()));
            (stream, name, rate)
        }
        Err(message) => {
            let _ = ready.send(Err(message.clone()));
            return Err(message);
        }
    };

    let stopped_on_request = loop {
        match stop.recv_timeout(Duration::from_millis(100)) {
            Ok(()) => break true,
            // The Recorder is gone without a stop: cancelled
            Err(RecvTimeoutError::Disconnected) => break false,
            Err(RecvTimeoutError::Timeout) => {
                if failure.lock().unwrap().is_some() {
                    break false;
                }
            }
        }
    };
    if stopped_on_request {
        // The device hands audio over in blocks, so the last thing said is
        // still on its way. Wait for the next block (10 ms on most Windows
        // devices) so the end of the sentence is not cut off.
        let seen = blocks.load(Ordering::Relaxed);
        let deadline = Instant::now() + TAIL_WAIT;
        while blocks.load(Ordering::Relaxed) == seen
            && Instant::now() < deadline
            && failure.lock().unwrap().is_none()
        {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    drop(stream);

    let samples = std::mem::take(&mut *buffer.lock().unwrap());
    if samples.is_empty() {
        if let Some(message) = failure.lock().unwrap().take() {
            return Err(format!("The microphone stopped: {message}"));
        }
    }
    // A microphone unplugged mid-sentence still yields what was said before
    Ok(Recording {
        samples,
        sample_rate,
    })
}

type StreamArgs = (
    usize,
    Arc<Mutex<Vec<f32>>>,
    Arc<AtomicU32>,
    Arc<Mutex<Option<String>>>,
    Arc<AtomicU64>,
);

fn build_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    args: StreamArgs,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let (channels, buffer, level, failure, blocks) = args;
    device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            let mut peak = 0.0_f32;
            let mut out = buffer.lock().unwrap();
            out.reserve(data.len() / channels);
            for frame in data.chunks(channels) {
                let sum: f32 = frame.iter().map(|s| f32::from_sample(*s)).sum();
                let mono = sum / frame.len() as f32;
                peak = peak.max(mono.abs());
                out.push(mono);
            }
            level.store(peak.to_bits(), Ordering::Relaxed);
            blocks.fetch_add(1, Ordering::Relaxed);
        },
        move |error: cpal::Error| {
            use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
            // These three are reported while the stream keeps running
            if !matches!(error.kind(), DeviceChanged | RealtimeDenied | Xrun) {
                *failure.lock().unwrap() = Some(error.to_string());
            }
        },
        None,
    )
}

/// Bring a recording down to 16 kHz when its rate is a whole multiple of it
/// (48 kHz, 32 kHz, 96 kHz: what USB microphones use), by averaging each group
/// of samples. Other rates (44.1 kHz) are sent as they are; the server resamples.
#[allow(clippy::manual_is_multiple_of)] // keeps older toolchains building
pub fn downsample(samples: &[f32], rate: u32) -> (Vec<f32>, u32) {
    if rate <= TARGET_RATE || rate % TARGET_RATE != 0 {
        return (samples.to_vec(), rate);
    }
    let factor = (rate / TARGET_RATE) as usize;
    let out = samples
        .chunks(factor)
        .map(|group| group.iter().sum::<f32>() / group.len() as f32)
        .collect();
    (out, TARGET_RATE)
}

/// A complete 16-bit mono PCM WAV file.
pub fn encode_wav(samples: &[f32], rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + samples.len() * 2);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // size of the fmt chunk
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes()); // bytes per second
    wav.extend_from_slice(&2u16.to_le_bytes()); // bytes per frame
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
        wav.extend_from_slice(&value.to_le_bytes());
    }
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn wav_header_describes_the_samples() {
        let wav = encode_wav(&[0.0, 0.5, -0.5, 1.0, -1.0, 2.0], 16_000);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(u32_at(&wav, 4) as usize, wav.len() - 8);
        assert_eq!(u16::from_le_bytes([wav[22], wav[23]]), 1, "mono");
        assert_eq!(u32_at(&wav, 24), 16_000);
        assert_eq!(u32_at(&wav, 28), 32_000, "bytes per second");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32_at(&wav, 40), 12);
        let pcm: Vec<i16> = wav[44..]
            .chunks(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        // 2.0 is clipped instead of wrapping around to a negative value
        assert_eq!(pcm, vec![0, 16384, -16384, 32767, -32767, 32767]);
    }

    #[test]
    fn whole_multiples_of_16k_are_averaged_down() {
        let (out, rate) = downsample(&[0.0, 0.3, 0.6, 1.0, 1.0, 1.0, 0.5], 48_000);
        assert_eq!(rate, 16_000);
        assert_eq!(out.len(), 3);
        assert!(
            (out[0] - 0.3).abs() < 1e-6
                && (out[1] - 1.0).abs() < 1e-6
                && (out[2] - 0.5).abs() < 1e-6
        );
        assert_eq!(downsample(&[0.1; 64], 32_000), (vec![0.1; 32], 16_000));
    }

    #[test]
    fn other_rates_are_left_alone() {
        let samples = vec![0.25; 10];
        assert_eq!(downsample(&samples, 16_000), (samples.clone(), 16_000));
        assert_eq!(downsample(&samples, 44_100), (samples.clone(), 44_100));
        assert_eq!(downsample(&samples, 8_000), (samples.clone(), 8_000));
    }

    #[test]
    fn a_tone_keeps_its_length_and_level_through_the_wav() {
        // One second of a 440 Hz tone at 48 kHz, as a USB microphone delivers it
        let samples: Vec<f32> = (0..48_000)
            .map(|i| 0.5 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48_000.0).sin())
            .collect();
        let recording = Recording {
            samples,
            sample_rate: 48_000,
        };
        assert!((recording.seconds() - 1.0).abs() < 1e-3);
        assert!((recording.peak() - 0.5).abs() < 1e-3);
        let wav = recording.to_wav();
        assert_eq!(u32_at(&wav, 24), 16_000);
        assert_eq!(wav.len(), 44 + 16_000 * 2);
        let loudest = wav[44..]
            .chunks(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs())
            .max()
            .unwrap();
        // Averaging 3 samples of a 440 Hz tone barely lowers its peak
        assert!((15_800..=16_400).contains(&loudest), "{loudest}");
    }

    #[test]
    fn the_preferred_microphone_is_found_by_part_of_its_name() {
        let names: Vec<String> = [
            "Microphone (Realtek Audio)",
            "Microphone (2- HiDock H1)",
            "Headset (Jabra)",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(pick_by_name(&names, "hidock"), Some(1));
        assert_eq!(pick_by_name(&names, "  JABRA "), Some(2));
        assert_eq!(pick_by_name(&names, ""), None);
        assert_eq!(
            pick_by_name(&names, "HiDock P1"),
            None,
            "not plugged in: the caller falls back to the default"
        );
    }
}
