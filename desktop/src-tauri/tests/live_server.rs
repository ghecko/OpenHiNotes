//! Talks to a real OpenHiNotes server. Skipped unless both variables are set:
//!
//!     OPENHINOTES_TEST_URL=https://notes.example.com \
//!     OPENHINOTES_TEST_KEY=ohn_... \
//!     cargo test --test live_server -- --nocapture
//!
//! The key needs the `transcribe` scope. One second of a tone is uploaded;
//! nothing is stored on the server.
//!
//! One more test adds a recording to the account of the key, as the meeting
//! recorder does: it runs only with OPENHINOTES_TEST_RECORD=1 on top of the
//! two variables, and leaves a five-second transcription on the server.

use openhinotes_dictation::api::{ApiClient, ApiError, SCOPE_RECORD};
use openhinotes_dictation::audio::Recording;
use openhinotes_dictation::meeting::flac::FlacWriter;

fn target() -> Option<(String, String)> {
    let url = std::env::var("OPENHINOTES_TEST_URL")
        .ok()
        .filter(|v| !v.is_empty())?;
    let key = std::env::var("OPENHINOTES_TEST_KEY")
        .ok()
        .filter(|v| !v.is_empty())?;
    Some((url, key))
}

/// What a 48 kHz USB microphone delivers for `seconds` of a 440 Hz tone.
fn tone(seconds: f32) -> Recording {
    let rate = 48_000u32;
    let count = (seconds * rate as f32) as usize;
    let samples = (0..count)
        .map(|i| 0.4 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate as f32).sin())
        .collect();
    Recording {
        samples,
        sample_rate: rate,
    }
}

#[test]
fn the_key_identifies_itself() {
    let Some((url, key)) = target() else {
        eprintln!("skipped: OPENHINOTES_TEST_URL / OPENHINOTES_TEST_KEY not set");
        return;
    };
    let client = ApiClient::new(&url, &key).unwrap();
    let identity = tauri::async_runtime::block_on(client.identity()).expect("identity");
    println!(
        "connected to {} as {} with the key {:?}",
        client.base_url(),
        identity.user_email,
        identity.name
    );
    assert!(key.starts_with(&identity.prefix));
    assert!(identity.scopes.iter().any(|s| s == "transcribe"));
}

#[test]
fn a_recording_comes_back_as_text() {
    let Some((url, key)) = target() else {
        eprintln!("skipped: OPENHINOTES_TEST_URL / OPENHINOTES_TEST_KEY not set");
        return;
    };
    let client = ApiClient::new(&url, &key).unwrap();
    let wav = tone(1.0).to_wav();
    let transcript =
        tauri::async_runtime::block_on(client.transcribe(wav, "fr")).expect("transcription");
    println!(
        "text: {:?} (language {:?})",
        transcript.text, transcript.language
    );
    // With the stand-in transcription server used in development, the text
    // describes the audio it received: the upload must arrive intact.
    if let Ok(expected) = std::env::var("OPENHINOTES_TEST_EXPECT") {
        assert!(
            transcript.text.contains(&expected),
            "{:?} does not contain {expected:?}",
            transcript.text
        );
    }
}

#[test]
fn a_wrong_key_is_refused_with_the_servers_reason() {
    let Some((url, _)) = target() else {
        eprintln!("skipped: OPENHINOTES_TEST_URL / OPENHINOTES_TEST_KEY not set");
        return;
    };
    let client = ApiClient::new(&url, "ohn_this-key-was-never-issued").unwrap();
    let error = tauri::async_runtime::block_on(client.identity()).unwrap_err();
    assert_eq!(error, ApiError::Unauthorized("Invalid API key".into()));
    let error =
        tauri::async_runtime::block_on(client.transcribe(tone(0.5).to_wav(), "")).unwrap_err();
    assert_eq!(error, ApiError::Unauthorized("Invalid API key".into()));
}

#[test]
fn an_unreachable_server_is_reported_as_such() {
    // Port 9 (discard) on this machine: nothing listens there
    let client = ApiClient::new("http://127.0.0.1:9", "ohn_x").unwrap();
    let error = tauri::async_runtime::block_on(client.identity()).unwrap_err();
    match error {
        ApiError::Network(message) => assert!(message.contains("127.0.0.1"), "{message}"),
        other => panic!("expected a network error, got {other:?}"),
    }
}

#[test]
fn a_meeting_recording_is_added_to_the_account() {
    let Some((url, key)) = target() else {
        eprintln!("skipped: OPENHINOTES_TEST_URL / OPENHINOTES_TEST_KEY not set");
        return;
    };
    if std::env::var("OPENHINOTES_TEST_RECORD").as_deref() != Ok("1") {
        eprintln!("skipped: OPENHINOTES_TEST_RECORD=1 not set (this test stores a transcription)");
        return;
    }
    let client = ApiClient::new(&url, &key).unwrap();
    let identity = tauri::async_runtime::block_on(client.identity()).expect("identity");
    let may_record = identity.scopes.iter().any(|s| s == SCOPE_RECORD);

    // Five seconds of a tone, written the way a meeting is
    let dir = std::env::temp_dir().join(format!("ohn-live-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Meeting-2026-01-02-030405.flac");
    let mut writer = FlacWriter::create(&path, 1).unwrap();
    let samples: Vec<i32> = (0..5 * 16_000)
        .map(|i| {
            (9_000.0 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 16_000.0).sin()) as i32
        })
        .collect();
    writer.write(&samples).unwrap();
    writer.finish().unwrap();

    let sent = tauri::async_runtime::block_on(client.queue_recording(&path, "fr", true));
    if !may_record {
        // A key made for dictation: refused, in words that say what to do
        match sent {
            Err(ApiError::Forbidden(message)) => {
                println!("refused as expected: {message}");
                assert!(message.contains("may not add recordings"), "{message}");
            }
            other => panic!("a key without the record scope was not refused: {other:?}"),
        }
        return;
    }
    let queued = sent.expect("the recording was not accepted");
    println!(
        "queued on {} as transcription {}",
        client.base_url(),
        queued.id
    );
    assert_eq!(queued.id.len(), 36, "a transcription id: {}", queued.id);
}
