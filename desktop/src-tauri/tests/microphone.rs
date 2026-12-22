//! Records three seconds from a real microphone. Not run by default (it needs
//! one): use it to check the capture on a given machine, without the server.
//!
//!     cargo test --test microphone -- --ignored --nocapture
//!
//! Set OPENHINOTES_TEST_MIC to part of a device name ("HiDock") to pick one,
//! or to several separated by ";" to have the next one take over when the
//! first is muted; otherwise the system default is used.

use std::time::{Duration, Instant};

use openhinotes_dictation::audio::input_names;
use openhinotes_dictation::microphones::{Choice, Microphones};

#[test]
#[ignore = "needs a microphone"]
fn three_seconds_from_the_microphone() {
    println!("input devices:");
    let (names, default) = input_names();
    for name in &names {
        println!(
            "  {name}{}",
            if Some(name) == default.as_ref() {
                "  (default)"
            } else {
                ""
            }
        );
    }

    let wanted = std::env::var("OPENHINOTES_TEST_MIC").unwrap_or_default();
    let choice = Choice {
        order: wanted.split(';').map(str::to_string).collect(),
        never: Vec::new(),
    };
    let opened = Instant::now();
    let microphones = Microphones::start(&choice).expect("could not open the microphone");
    println!("recording from {:?}", microphones.now().device);
    let mut live_after = None;
    let mut loudest_level = 0.0_f32;
    // Three seconds counted from the first audio
    loop {
        std::thread::sleep(Duration::from_millis(10));
        let now = microphones.now();
        if now.live && live_after.is_none() {
            live_after = Some(opened.elapsed());
        }
        loudest_level = loudest_level.max(now.level);
        if now.seconds >= 3.0 {
            break;
        }
        assert!(
            opened.elapsed() < Duration::from_secs(10),
            "the microphone never delivered any audio"
        );
    }
    println!("ready {:?} after the start", live_after.unwrap_or_default());
    let heard = microphones.stop().expect("the capture failed");
    println!(
        "kept {:?}{} (opened: {:?})",
        heard.device,
        heard
            .silent
            .map(|name| format!(", {name:?} was silent"))
            .unwrap_or_default(),
        heard.tried
    );
    let recording = heard.recording;
    let wav = recording.to_wav();
    let wav_rate = u32::from_le_bytes(wav[24..28].try_into().unwrap());
    let wav_seconds = (wav.len() - 44) as f32 / 2.0 / wav_rate as f32;
    println!(
        "captured {:.2} s at {} Hz, peak {:.3} (meter saw {:.3}); upload: {:.2} s at {} Hz, {} kB",
        recording.seconds(),
        recording.sample_rate,
        recording.peak(),
        loudest_level,
        wav_seconds,
        wav_rate,
        wav.len() / 1024
    );
    // Wall-clock time and recorded time must agree, or the sample rate or the
    // channel count is being misread and the speech would come out sped up
    assert!(
        (2.8..=3.6).contains(&recording.seconds()),
        "3 s of recording came out as {:.2} s",
        recording.seconds()
    );
    assert!((recording.seconds() - wav_seconds).abs() < 0.01);
}
