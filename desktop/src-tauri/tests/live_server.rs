//! Talks to a real OpenHiNotes server. Skipped unless both variables are set:
//!
//!     OPENHINOTES_TEST_URL=https://notes.example.com \
//!     OPENHINOTES_TEST_KEY=ohn_... \
//!     cargo test --test live_server -- --nocapture
//!
//! The key needs the `transcribe` scope. One second of a tone is uploaded;
//! nothing is stored on the server.

use openhinotes_dictation::api::{ApiClient, ApiError};
use openhinotes_dictation::audio::Recording;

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
