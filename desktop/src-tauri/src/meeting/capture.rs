//! The real devices behind a session.
//!
//! The microphone is an input device like any other. What the computer plays
//! is captured from an output device: Windows hands an application that opens
//! an output for reading a copy of everything mixed for it ("loopback"), with
//! no driver and without the application sitting between the meeting and the
//! headset. That copy only flows while something plays; the session fills the
//! rest with silence.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use serde::Serialize;

use super::session::{Devices, Message, ME, OTHERS};
use crate::audio;
use crate::microphones::{self, Choice};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DeviceInfo {
    pub name: String,
    pub is_default: bool,
}

/// Whether this system lets an application record what it plays.
pub fn can_record_output() -> bool {
    cfg!(windows)
}

fn name_of(device: &cpal::Device) -> Option<String> {
    device.description().ok().map(|d| d.name().to_string())
}

fn candidates(host: &cpal::Host, source: usize) -> Vec<cpal::Device> {
    match source {
        OTHERS if !can_record_output() => Vec::new(),
        OTHERS => host
            .output_devices()
            .map(Iterator::collect)
            .unwrap_or_default(),
        _ => host
            .input_devices()
            .map(Iterator::collect)
            .unwrap_or_default(),
    }
}

fn default_of(host: &cpal::Host, source: usize) -> Option<cpal::Device> {
    match source {
        OTHERS if !can_record_output() => None,
        OTHERS => host.default_output_device(),
        _ => host.default_input_device(),
    }
}

fn nothing_to_open(source: usize) -> String {
    match source {
        OTHERS if !can_record_output() => {
            "Recording what the computer plays needs Windows for now".into()
        }
        OTHERS => "No audio output found".into(),
        _ => "No microphone found".into(),
    }
}

/// The devices a source can be recorded from right now.
pub fn list(source: usize) -> Vec<DeviceInfo> {
    let host = cpal::default_host();
    let default = default_of(&host, source).as_ref().and_then(name_of);
    let mut devices: Vec<DeviceInfo> = candidates(&host, source)
        .iter()
        .filter_map(name_of)
        .map(|name| DeviceInfo {
            is_default: Some(&name) == default.as_ref(),
            name,
        })
        .collect();
    devices.dedup_by(|a, b| a.name == b.name);
    devices
}

/// Which of `names` the user means by `preferred`: the device with exactly
/// that name (what the list of the window gives), else the first whose name
/// contains it ("HiDock"). None: no device in particular.
pub fn pick_by_name(names: &[String], preferred: &str) -> Option<usize> {
    microphones::find(names, preferred)
}

fn pick(
    host: &cpal::Host,
    source: usize,
    preferred: &str,
    choice: &Choice,
) -> Result<cpal::Device, String> {
    let devices = candidates(host, source);
    let names: Vec<String> = devices
        .iter()
        .map(|d| name_of(d).unwrap_or_default())
        .collect();
    if let Some(index) = pick_by_name(&names, preferred) {
        return Ok(devices
            .into_iter()
            .nth(index)
            .expect("index comes from this list"));
    }
    // No device in particular, or it is not there (the headset stayed in the
    // bag): the first microphone of the user's list, or the default device,
    // rather than nothing at all. The window shows which device is in use.
    if source == ME {
        let default = default_of(host, source).as_ref().and_then(name_of);
        return match choice.plan(&names, default.as_deref()).first {
            Some(name) => audio::input_device(host, &name).ok_or_else(|| nothing_to_open(source)),
            None => Err(choice.nothing_to_open(&names)),
        };
    }
    default_of(host, source).ok_or_else(|| nothing_to_open(source))
}

/// The devices of this computer.
#[derive(Default)]
pub struct SystemDevices {
    /// The microphones the user wants, and the ones they do not
    choice: Mutex<Choice>,
}

impl SystemDevices {
    /// A recording in progress follows, like it does when a device is
    /// plugged in.
    pub fn set_choice(&self, choice: Choice) {
        *self.choice.lock().unwrap() = choice;
    }

    fn choice(&self) -> Choice {
        self.choice.lock().unwrap().clone()
    }
}

impl Devices for SystemDevices {
    fn open(
        &self,
        source: usize,
        preferred: &str,
        attempt: u64,
        started: Instant,
        events: Sender<Message>,
    ) -> Box<dyn Send> {
        let (stop, stopped) = mpsc::channel::<()>();
        let (preferred, choice) = (preferred.to_string(), self.choice());
        let spawned = std::thread::Builder::new()
            .name(
                if source == ME {
                    "meeting-mic"
                } else {
                    "meeting-output"
                }
                .into(),
            )
            .spawn({
                let events = events.clone();
                move || {
                    capture(
                        source, &preferred, &choice, attempt, started, events, stopped,
                    )
                }
            });
        if let Err(error) = spawned {
            let _ = events.send(Message::Failed {
                source,
                attempt,
                message: format!("Could not start the capture thread: {error}"),
            });
        }
        // Dropping the sender ends the thread, which closes the device
        Box::new(stop)
    }

    fn wanted(&self, source: usize, preferred: &str) -> Option<String> {
        pick(&cpal::default_host(), source, preferred, &self.choice())
            .ok()
            .as_ref()
            .and_then(name_of)
    }

    fn names(&self, source: usize) -> Vec<String> {
        list(source).into_iter().map(|device| device.name).collect()
    }
}

/// The life of one capture: open the device, say so, deliver until told to
/// stop or until the device gives up.
fn capture(
    source: usize,
    preferred: &str,
    choice: &Choice,
    attempt: u64,
    started: Instant,
    events: Sender<Message>,
    stopped: mpsc::Receiver<()>,
) {
    let fail = |message: String| {
        let _ = events.send(Message::Failed {
            source,
            attempt,
            message,
        });
    };
    let broken = Arc::new(AtomicBool::new(false));

    let opened = (|| -> Result<(cpal::Stream, String, u32), String> {
        let host = cpal::default_host();
        let device = pick(&host, source, preferred, choice)?;
        let name = name_of(&device).unwrap_or_else(|| "Audio device".into());
        // An output opened for reading is recorded in the format it plays in
        let config = if source == OTHERS {
            device.default_output_config()
        } else {
            device.default_input_config()
        }
        .map_err(|e| format!("{name}: {e}"))?;
        let channels = usize::from(config.channels()).max(1);
        let rate = config.sample_rate();
        let format = config.sample_format();
        let stream_config: cpal::StreamConfig = config.into();
        let args = Args {
            source,
            attempt,
            channels,
            started,
            events: events.clone(),
            broken: broken.clone(),
        };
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
        Ok((stream, name, rate))
    })();

    let stream = match opened {
        Ok((stream, name, rate)) => {
            // Announced before the first block can leave
            let _ = events.send(Message::Opened {
                source,
                attempt,
                name: name.clone(),
                rate,
            });
            if let Err(error) = stream.play() {
                return fail(format!("{name}: {error}"));
            }
            stream
        }
        Err(message) => return fail(message),
    };

    loop {
        match stopped.recv_timeout(Duration::from_millis(200)) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                // The error callback already told the session why
                if broken.load(Ordering::Relaxed) {
                    break;
                }
            }
        }
    }
    drop(stream);
}

struct Args {
    source: usize,
    attempt: u64,
    channels: usize,
    started: Instant,
    events: Sender<Message>,
    broken: Arc<AtomicBool>,
}

/// Several channels as one. A voice sits in the two front channels, whatever
/// the number of loudspeakers the output has: dividing by all of them would
/// make it faint on a 5.1 output.
pub fn to_mono<T>(data: &[T], channels: usize) -> Vec<f32>
where
    T: Copy,
    f32: FromSample<T>,
{
    let channels = channels.max(1);
    let divisor = channels.min(2) as f32;
    data.chunks(channels)
        .map(|frame| frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / divisor)
        .collect()
}

fn build_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    args: Args,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let Args {
        source,
        attempt,
        channels,
        started,
        events,
        broken,
    } = args;
    let failures = events.clone();
    device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            let _ = events.send(Message::Block {
                source,
                attempt,
                samples: to_mono(data, channels),
                at: started.elapsed(),
            });
        },
        move |error: cpal::Error| {
            use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
            // These three are reported while the stream keeps running. Anything
            // else ends it: the device was unplugged, or it was the default
            // device and Windows now has another one (the session then opens
            // that one).
            if matches!(error.kind(), DeviceChanged | RealtimeDenied | Xrun) {
                return;
            }
            if !broken.swap(true, Ordering::Relaxed) {
                let _ = failures.send(Message::Failed {
                    source,
                    attempt,
                    message: error.to_string(),
                });
            }
        },
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exact_name_wins_over_a_name_that_only_contains_it() {
        let names: Vec<String> = [
            "Headphones (2- Poly VFOCUS2 Series)",
            "Speakers (Realtek(R) Audio)",
            "Speakers",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(pick_by_name(&names, "Speakers"), Some(2));
        assert_eq!(pick_by_name(&names, "poly"), Some(0));
        assert_eq!(pick_by_name(&names, "  "), None, "the default device");
        assert_eq!(
            pick_by_name(&names, "HiDock"),
            None,
            "not there: the caller falls back"
        );
    }

    #[test]
    fn stereo_is_averaged_and_surround_does_not_drown_the_voice() {
        assert_eq!(to_mono(&[0.5_f32, 0.5, -0.2, 0.2], 2), vec![0.5, 0.0]);
        assert_eq!(to_mono(&[0.25_f32, 0.75], 1), vec![0.25, 0.75]);
        // A voice in front left and right of a 5.1 output
        let frame = [0.4_f32, 0.4, 0.0, 0.0, 0.0, 0.0];
        assert_eq!(to_mono(&frame, 6), vec![0.4]);
        // 16-bit devices
        let mono = to_mono(&[i16::MAX, i16::MAX], 2);
        assert!((mono[0] - 1.0).abs() < 1e-3);
    }
}
