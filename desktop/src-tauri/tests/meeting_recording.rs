//! A whole recording with its thread and its clock, against devices that
//! only exist here: one plays a tone and goes quiet for a second like the
//! loopback of a computer, the other is a microphone that gets swapped for a
//! headset in the middle. The file is then decoded with ffmpeg (when it is
//! installed; skipped otherwise) to check that what was heard is where it
//! was heard. A second recording listens to every output at once, with the
//! call in the one that is not the default.
//!
//!     cargo test --test meeting_recording -- --nocapture

use std::process::Command;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use openhinotes_dictation::meeting::session::{
    Devices, Message, Session, EVERY_OUTPUT, ME, OTHERS,
};

/// What a fake device delivers: `hz` at `rate`, silent between `quiet`.
struct Voice {
    name: &'static str,
    rate: u32,
    hz: f32,
    level: f32,
    quiet: Option<(f32, f32)>,
}

/// The outputs the "system" has.
struct Fake(&'static [&'static str]);

fn voice(source: usize, preferred: &str) -> Voice {
    match (source, preferred) {
        // Where the meeting application plays the call
        (OTHERS, "Headphones") => Voice {
            name: "Headphones",
            rate: 44_100,
            hz: 700.0,
            level: 0.25,
            quiet: None,
        },
        // The default output, which stays open and delivers silence
        (OTHERS, "Loudspeakers") => Voice {
            name: "Loudspeakers",
            rate: 48_000,
            hz: 440.0,
            level: 0.0,
            quiet: None,
        },
        (OTHERS, _) => Voice {
            name: "Speakers",
            rate: 48_000,
            hz: 440.0,
            level: 0.3,
            // A loopback sends nothing at all while nothing plays
            quiet: Some((1.0, 2.0)),
        },
        (_, "Headset") => Voice {
            name: "Headset (fake)",
            rate: 44_100,
            hz: 1_500.0,
            level: 0.25,
            quiet: None,
        },
        _ => Voice {
            name: "Microphone (fake)",
            rate: 16_000,
            hz: 1_000.0,
            level: 0.2,
            quiet: None,
        },
    }
}

impl Devices for Fake {
    fn open(
        &self,
        source: usize,
        preferred: &str,
        attempt: u64,
        started: Instant,
        events: Sender<Message>,
    ) -> Box<dyn Send> {
        let voice = voice(source, preferred);
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            // A real device takes a moment to open
            std::thread::sleep(Duration::from_millis(60));
            let _ = events.send(Message::Opened {
                source,
                attempt,
                name: voice.name.into(),
                rate: voice.rate,
            });
            let opened = Instant::now();
            let mut sent: u64 = 0;
            // Blocks of 10 ms, as many as the clock of the "device" says are due
            while stopped.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty) {
                std::thread::sleep(Duration::from_millis(10));
                let due = (opened.elapsed().as_secs_f64() * f64::from(voice.rate)) as u64;
                let at = started.elapsed();
                let quiet = voice
                    .quiet
                    .is_some_and(|(from, to)| (from..to).contains(&at.as_secs_f32()));
                let samples: Vec<f32> = (sent..due)
                    .map(|i| {
                        let t = i as f32 / voice.rate as f32;
                        voice.level * (2.0 * std::f32::consts::PI * voice.hz * t).sin()
                    })
                    .collect();
                sent = due;
                if !quiet && !samples.is_empty() {
                    let _ = events.send(Message::Block {
                        source,
                        attempt,
                        samples,
                        at,
                    });
                }
            }
        });
        Box::new(stop)
    }

    fn wanted(&self, _: usize, _: &str) -> Option<String> {
        None
    }

    fn names(&self, _: usize) -> Vec<String> {
        self.0.iter().map(|name| name.to_string()).collect()
    }
}

const USUAL: Fake = Fake(&["Speakers", "Headphones"]);

/// Level of `hz` in a stretch of 16 kHz samples.
fn level_at(samples: &[i16], hz: f32) -> f32 {
    let (mut re, mut im) = (0.0_f64, 0.0_f64);
    for (i, s) in samples.iter().enumerate() {
        let angle = 2.0 * std::f64::consts::PI * f64::from(hz) * i as f64 / 16_000.0;
        let value = f64::from(*s) / 32_768.0;
        re += value * angle.cos();
        im += value * angle.sin();
    }
    (2.0 * (re * re + im * im).sqrt() / samples.len() as f64) as f32
}

/// One channel of the file: 0 is the microphone, 1 what the computer played.
fn decode_channel(path: &std::path::Path, channel: usize) -> Option<Vec<i16>> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-af", &format!("pan=mono|c0=c{channel}")])
        .args(["-f", "s16le", "-ar", "16000", "-"])
        .output()
        .ok()?;
    assert!(
        output.status.success(),
        "ffmpeg could not read the recording: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Some(
        output
            .stdout
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect(),
    )
}

/// Both sides added up, as they are heard
fn decode(path: &std::path::Path) -> Option<Vec<i16>> {
    let (mic, others) = (decode_channel(path, 0)?, decode_channel(path, 1)?);
    assert_eq!(mic.len(), others.len());
    Some(mic.iter().zip(&others).map(|(a, b)| a + b).collect())
}

#[test]
fn a_meeting_with_a_quiet_spell_and_a_change_of_microphone() {
    let dir = std::env::temp_dir().join(format!("ohn-meeting-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Meeting-test.flac");

    let began = Instant::now();
    let session = Session::start(Arc::new(USUAL), Default::default(), Some(path.clone())).unwrap();

    std::thread::sleep(Duration::from_millis(700));
    let view = session.snapshot();
    assert_eq!(view.sources[OTHERS].device.as_deref(), Some("Speakers"));
    assert_eq!(
        view.sources[ME].device.as_deref(),
        Some("Microphone (fake)")
    );
    assert!(view.sources[OTHERS].heard && view.sources[ME].heard);

    // In the quiet second: the output is silent, which is not a fault. Well
    // inside it: what is read here is up to a tenth of a second old.
    std::thread::sleep(Duration::from_millis(1_100));
    let view = session.snapshot();
    assert!(!view.sources[OTHERS].heard && view.sources[OTHERS].note.is_none());
    assert!(view.sources[OTHERS].level < 0.01 && view.sources[ME].level > 0.1);

    // The headset is put on
    std::thread::sleep(Duration::from_millis(400));
    session.use_device(ME, "Headset".into());
    std::thread::sleep(Duration::from_millis(1_500));
    let view = session.snapshot();
    assert_eq!(view.sources[ME].device.as_deref(), Some("Headset (fake)"));
    assert_eq!(view.sources[ME].preferred, "Headset");
    assert!(view.sources[OTHERS].heard, "the output plays again");

    let elapsed = began.elapsed().as_secs_f64();
    let finished = session.stop().unwrap();
    assert_eq!(finished.path.as_deref(), Some(path.as_path()));
    assert!(
        (finished.seconds - elapsed).abs() < 0.25,
        "{:.2} s recorded in {:.2} s",
        finished.seconds,
        elapsed
    );
    let size = std::fs::metadata(&path).unwrap().len();
    println!(
        "{:.2} s recorded, {} kB on disk",
        finished.seconds,
        size / 1024
    );
    assert!(size as f64 > 1_000.0 && (size as f64) < finished.seconds * 64_000.0);

    let Some(samples) = decode(&path) else {
        eprintln!("ffmpeg is not installed: the content of the file was not checked");
        return;
    };
    let decoded = samples.len() as f64 / 16_000.0;
    assert!(
        (decoded - finished.seconds).abs() < 0.01,
        "ffmpeg reads {decoded:.2} s"
    );
    let part = |from: f64, to: f64| &samples[(from * 16_000.0) as usize..(to * 16_000.0) as usize];
    let report = |name: &str, hz: f32| {
        let levels: Vec<String> = [(0.3, 0.9), (1.25, 1.75), (2.9, 3.4)]
            .iter()
            .map(|(a, b)| format!("{:.3}", level_at(part(*a, *b), hz)))
            .collect();
        println!(
            "{name:>24} at {hz:>5} Hz: start {}  quiet spell {}  end {}",
            levels[0], levels[1], levels[2]
        );
    };
    report("output", 440.0);
    report("first microphone", 1_000.0);
    report("headset", 1_500.0);

    // Each side is alone on its channel
    let (mic, others) = (
        decode_channel(&path, 0).unwrap(),
        decode_channel(&path, 1).unwrap(),
    );
    let start = 4_800..14_400;
    assert!((level_at(&mic[start.clone()], 1_000.0) - 0.2).abs() < 0.03);
    assert!(level_at(&mic[start.clone()], 440.0) < 0.005);
    assert!((level_at(&others[start.clone()], 440.0) - 0.3).abs() < 0.03);
    assert!(level_at(&others[start], 1_000.0) < 0.005);

    // The output: there, gone for its quiet second, back
    assert!((level_at(part(0.3, 0.9), 440.0) - 0.3).abs() < 0.03);
    assert!(level_at(part(1.25, 1.75), 440.0) < 0.01);
    assert!((level_at(part(2.9, 3.4), 440.0) - 0.3).abs() < 0.03);
    // The first microphone until the change, never silent during the quiet spell of the output
    assert!((level_at(part(0.3, 0.9), 1_000.0) - 0.2).abs() < 0.03);
    assert!((level_at(part(1.25, 1.75), 1_000.0) - 0.2).abs() < 0.03);
    assert!(level_at(part(2.9, 3.4), 1_000.0) < 0.01);
    // The headset after it
    assert!(level_at(part(0.3, 0.9), 1_500.0) < 0.01);
    assert!((level_at(part(2.9, 3.4), 1_500.0) - 0.25).abs() < 0.03);
    // No hole in the microphone at the change: the old one went on until the new one had started
    let around_change: Vec<f32> = (0..12)
        .map(|i| {
            let from = 1.9 + f64::from(i) * 0.05;
            let window = part(from, from + 0.05);
            window
                .iter()
                .map(|s| f32::from(*s).abs())
                .fold(0.0, f32::max)
                / 32_768.0
        })
        .collect();
    println!("loudest sample per 50 ms around the change of microphone: {around_change:.2?}");
    assert!(
        around_change.iter().all(|peak| *peak > 0.1),
        "{around_change:?}"
    );
}

#[test]
fn a_level_test_opens_the_devices_and_leaves_no_file() {
    let session = Session::start(Arc::new(USUAL), Default::default(), None).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let view = session.snapshot();
    assert!(
        (view.sources[ME].level - 0.2).abs() < 0.03,
        "{}",
        view.sources[ME].level
    );
    assert!(
        (view.sources[OTHERS].level - 0.3).abs() < 0.03,
        "{}",
        view.sources[OTHERS].level
    );
    let finished = session.stop().unwrap();
    assert_eq!(finished.path, None);
}

#[test]
fn with_every_output_the_call_is_recorded_from_the_output_that_plays_it() {
    let dir = std::env::temp_dir().join(format!("ohn-meeting-every-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Meeting-test.flac");

    // The default output is silent: the call is in the headphones
    let devices = Fake(&["Loudspeakers", "Headphones"]);
    let preferred = [EVERY_OUTPUT.to_string(), String::new()];
    let session = Session::start(Arc::new(devices), preferred, Some(path.clone())).unwrap();

    std::thread::sleep(Duration::from_millis(900));
    let view = session.snapshot();
    assert_eq!(view.sources[OTHERS].preferred, EVERY_OUTPUT);
    assert_eq!(view.sources[OTHERS].open, 2, "both outputs are listened to");
    assert_eq!(
        view.sources[OTHERS].device.as_deref(),
        Some("Headphones"),
        "the one that plays is named"
    );
    assert!(view.sources[OTHERS].note.is_none());
    assert!((view.sources[OTHERS].level - 0.25).abs() < 0.03);
    assert_eq!(
        view.sources[ME].device.as_deref(),
        Some("Microphone (fake)")
    );

    std::thread::sleep(Duration::from_millis(900));
    let finished = session.stop().unwrap();
    let Some(samples) = decode(&path) else {
        eprintln!("ffmpeg is not installed: the content of the file was not checked");
        return;
    };
    let part = |from: f64, to: f64| &samples[(from * 16_000.0) as usize..(to * 16_000.0) as usize];
    let call = level_at(part(0.5, 1.5), 700.0);
    let voice = level_at(part(0.5, 1.5), 1_000.0);
    println!(
        "{:.2} s recorded; the call at 700 Hz: {call:.3}, the microphone at 1000 Hz: {voice:.3}",
        finished.seconds
    );
    // Once each: an output that plays nothing adds nothing, and none is doubled
    assert!((call - 0.25).abs() < 0.03, "{call}");
    assert!((voice - 0.2).abs() < 0.03, "{voice}");
    assert!(level_at(part(0.5, 1.5), 440.0) < 0.01);
}
