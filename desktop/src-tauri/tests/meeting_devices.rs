//! Records ten seconds from the real devices of this computer: what it plays
//! and the microphone. Not run by default (it needs them): use it to check
//! the capture on a given machine, without the app's window or the server.
//!
//!     cargo test --test meeting_devices -- --ignored --nocapture
//!
//! Play something (a video, a call) and speak while it runs. Every output is
//! listened to, and the default microphone, as the app does out of the box.
//! Set OPENHINOTES_TEST_OUTPUT and OPENHINOTES_TEST_MIC to part of a device
//! name to pick one (an empty OPENHINOTES_TEST_OUTPUT: the default output of
//! the system). The file is left in the temporary folder, its path is
//! printed.

use std::sync::Arc;
use std::time::{Duration, Instant};

use openhinotes_dictation::meeting::capture::{can_record_output, list, SystemDevices};
use openhinotes_dictation::meeting::session::{Session, EVERY_OUTPUT, ME, OTHERS};

#[test]
#[ignore = "needs audio devices"]
fn ten_seconds_of_what_plays_and_of_the_microphone() {
    for (source, title) in [(OTHERS, "outputs"), (ME, "microphones")] {
        println!("{title}:");
        for device in list(source) {
            println!(
                "  {}{}",
                device.name,
                if device.is_default { "  (default)" } else { "" }
            );
        }
    }
    if !can_record_output() {
        println!("this system cannot record what it plays: only the microphone is recorded");
    }

    let mut preferred: [String; 2] = Default::default();
    preferred[OTHERS] =
        std::env::var("OPENHINOTES_TEST_OUTPUT").unwrap_or_else(|_| EVERY_OUTPUT.to_string());
    preferred[ME] = std::env::var("OPENHINOTES_TEST_MIC").unwrap_or_default();
    let every_output = preferred[OTHERS] == EVERY_OUTPUT;
    if every_output {
        println!("listening to every output: the ones that play are named each second");
    }
    let path = std::env::temp_dir().join("openhinotes-meeting-test.flac");
    let session = Session::start(
        Arc::new(SystemDevices::default()),
        preferred,
        Some(path.clone()),
    )
    .expect("could not start the recording");

    let began = Instant::now();
    let mut loudest = [0.0_f32; 2];
    let mut heard = [false; 2];
    let mut second = 0;
    while began.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(100));
        let view = session.snapshot();
        for source in [OTHERS, ME] {
            loudest[source] = loudest[source].max(view.sources[source].level);
            heard[source] |= view.sources[source].heard;
        }
        if began.elapsed().as_secs() > second {
            second = began.elapsed().as_secs();
            let line = |source: usize| {
                let s = &view.sources[source];
                let device = match &s.device {
                    Some(device) => device.clone(),
                    None if source == OTHERS && every_output => {
                        format!("(nothing playing, {} open)", s.open)
                    }
                    None => "(no device)".into(),
                };
                format!(
                    "{device} level {:.3}{}{}",
                    s.level,
                    if s.heard { "" } else { " (nothing arriving)" },
                    s.note
                        .as_deref()
                        .map(|n| format!(" [{n}]"))
                        .unwrap_or_default()
                )
            };
            println!(
                "{second:>2} s  output: {}  |  microphone: {}",
                line(OTHERS),
                line(ME)
            );
        }
    }
    let finished = session.stop().expect("the recording failed");
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    println!(
        "recorded {:.2} s in {:.2} s, {} kB: {}",
        finished.seconds,
        began.elapsed().as_secs_f64(),
        size / 1024,
        path.display()
    );
    println!(
        "loudest level: output {:.3}{}, microphone {:.3}{}",
        loudest[OTHERS],
        if heard[OTHERS] {
            ""
        } else {
            " (never delivered anything: was something playing?)"
        },
        loudest[ME],
        if heard[ME] {
            ""
        } else {
            " (never delivered anything)"
        }
    );
    // The file lasts what the clock says, whatever the devices delivered
    assert!(
        (9.5..=10.8).contains(&finished.seconds),
        "{:.2} s",
        finished.seconds
    );
    assert!(heard[ME], "the microphone never delivered any audio");
}
