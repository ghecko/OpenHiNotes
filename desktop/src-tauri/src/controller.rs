//! The dictation itself: idle, recording, transcribing, and back to idle.
//!
//! Everything that can start or stop a dictation (hotkey, tray icon, the
//! button in the small window) goes through `toggle`, `start`, `stop` and
//! `cancel`. Each change of state is sent to the windows as a `status` event
//! and mirrored on the tray icon.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::async_runtime::{self, JoinHandle};
use tauri::{AppHandle, Emitter, Manager};

use crate::api::ApiClient;
use crate::audio::Recorder;
use crate::config::{self, OutputMode, Settings};
use crate::inject::{self, Delivery};
use crate::{focus, tray};

/// Shorter than this is a slip of the finger, not a dictation
const MIN_SECONDS: f32 = 0.4;
/// A recording that never gets louder than this is a muted or dead microphone
const SILENCE_PEAK: f32 = 0.003;
/// Two presses closer than this are one press (key bounce, double click)
const DEBOUNCE: Duration = Duration::from_millis(250);
/// An opened microphone that has sent nothing after this long never will
const MIC_START_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    Recording,
    Transcribing,
}

/// What the windows and the tray show.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Status {
    pub phase: Phase,
    /// A server address and an API key are set
    pub configured: bool,
    pub hotkey: String,
    /// Microphone in use, or used last
    pub device: Option<String>,
    /// Result of the last dictation ("Too short") or what went wrong
    pub message: Option<String>,
    pub is_error: bool,
    /// Text of the last dictation, to copy it again
    pub last_text: Option<String>,
    pub delivery: Option<Delivery>,
}

/// Sent several times a second while recording.
#[derive(Debug, Clone, Serialize)]
struct Level {
    /// False until the microphone delivers its first audio: speaking before
    /// that is not recorded
    live: bool,
    level: f32,
    seconds: f32,
    max_seconds: u32,
}

struct Inner {
    config_dir: PathBuf,
    settings: Settings,
    api_key: Option<String>,
    phase: Phase,
    recorder: Option<Recorder>,
    /// Goes up at every start, stop and cancel. Background work remembers the
    /// value it started with and drops its result if it changed meanwhile.
    generation: u64,
    task: Option<JoinHandle<()>>,
    device: Option<String>,
    message: Option<String>,
    is_error: bool,
    last_text: Option<String>,
    delivery: Option<Delivery>,
    last_press: Option<Instant>,
}

impl Inner {
    fn status(&self) -> Status {
        Status {
            phase: self.phase,
            configured: !self.settings.server_url.is_empty() && self.api_key.is_some(),
            hotkey: self.settings.hotkey.clone(),
            device: self.device.clone(),
            message: self.message.clone(),
            is_error: self.is_error,
            last_text: self.last_text.clone(),
            delivery: self.delivery,
        }
    }

    fn note(&mut self, message: impl Into<String>, is_error: bool) {
        self.message = Some(message.into());
        self.is_error = is_error;
        self.delivery = None;
    }
}

pub struct Controller {
    inner: Mutex<Inner>,
}

impl Controller {
    pub fn new(config_dir: PathBuf) -> Self {
        let settings = Settings::load(&config_dir);
        Self {
            inner: Mutex::new(Inner {
                config_dir,
                settings,
                api_key: config::load_api_key(),
                phase: Phase::Idle,
                recorder: None,
                generation: 0,
                task: None,
                device: None,
                message: None,
                is_error: false,
                last_text: None,
                delivery: None,
                last_press: None,
            }),
        }
    }

    pub fn status(&self) -> Status {
        self.inner.lock().unwrap().status()
    }

    pub fn settings(&self) -> Settings {
        self.inner.lock().unwrap().settings.clone()
    }

    pub fn api_key(&self) -> Option<String> {
        self.inner.lock().unwrap().api_key.clone()
    }

    pub fn last_text(&self) -> Option<String> {
        self.inner.lock().unwrap().last_text.clone()
    }

    /// Replace the settings and save them. `new_key` Some = also replace the key.
    pub fn apply_settings(
        &self,
        settings: Settings,
        new_key: Option<String>,
    ) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        if let Some(key) = new_key {
            config::store_api_key(&key)?;
            inner.api_key = Some(key);
        }
        settings.save(&inner.config_dir)?;
        inner.settings = settings;
        if inner.is_error {
            // The error on screen was probably about what was just fixed
            inner.message = None;
            inner.is_error = false;
        }
        Ok(())
    }

    pub fn forget_api_key(&self) -> Result<(), String> {
        config::delete_api_key()?;
        self.inner.lock().unwrap().api_key = None;
        Ok(())
    }

    /// Remember where the user dragged the small window.
    pub fn set_widget_position(&self, position: (i32, i32)) {
        let mut inner = self.inner.lock().unwrap();
        if inner.settings.widget_position != Some(position) {
            inner.settings.widget_position = Some(position);
            let _ = inner.settings.save(&inner.config_dir);
        }
    }
}

fn controller(app: &AppHandle) -> tauri::State<'_, Controller> {
    app.state::<Controller>()
}

/// Tell the windows and the tray what the current state is.
pub fn publish(app: &AppHandle) {
    let status = controller(app).status();
    tray::refresh(app, &status);
    let _ = app.emit("status", status);
}

/// One press of the hotkey, the tray icon or the button.
pub fn toggle(app: &AppHandle) {
    let phase = {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        let now = Instant::now();
        if inner
            .last_press
            .is_some_and(|last| now.duration_since(last) < DEBOUNCE)
        {
            return;
        }
        inner.last_press = Some(now);
        inner.phase
    };
    match phase {
        Phase::Idle => start(app),
        Phase::Recording => stop(app),
        Phase::Transcribing => cancel(app),
    }
}

/// Open the microphone and start recording.
pub fn start(app: &AppHandle) {
    let started = {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.phase != Phase::Idle {
            return;
        }
        if inner.settings.server_url.is_empty() || inner.api_key.is_none() {
            inner.note("Add your server and API key in Settings", true);
            None
        } else {
            match Recorder::start(&inner.settings.microphone) {
                Ok(recorder) => {
                    inner.device = Some(recorder.device_name.clone());
                    inner.recorder = Some(recorder);
                    inner.phase = Phase::Recording;
                    inner.generation += 1;
                    inner.message = None;
                    inner.is_error = false;
                    inner.delivery = None;
                    Some((inner.generation, inner.settings.max_seconds))
                }
                Err(message) => {
                    inner.note(message, true);
                    None
                }
            }
        }
    };
    publish(app);
    if let Some((generation, max_seconds)) = started {
        watch_recording(app.clone(), generation, max_seconds);
    }
}

/// Feed the level meter and the timer, and stop a recording left running.
fn watch_recording(app: AppHandle, generation: u64, max_seconds: u32) {
    let opened = Instant::now();
    let _ = std::thread::Builder::new()
        .name("meter".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_millis(80));
            let (live, level, seconds, device) = {
                let state = controller(&app);
                let inner = state.inner.lock().unwrap();
                if inner.generation != generation || inner.phase != Phase::Recording {
                    return;
                }
                match &inner.recorder {
                    Some(r) => (
                        r.is_live(),
                        r.level(),
                        r.elapsed().as_secs_f32(),
                        r.device_name.clone(),
                    ),
                    None => return,
                }
            };
            if !live && opened.elapsed() > MIC_START_TIMEOUT {
                fail(
                    &app,
                    generation,
                    format!("\"{device}\" is not sending any sound"),
                );
                return;
            }
            let _ = app.emit(
                "level",
                Level {
                    live,
                    level,
                    seconds,
                    max_seconds,
                },
            );
            if seconds >= max_seconds as f32 {
                stop(&app);
                return;
            }
        });
}

/// Stop recording, send the audio, and type the text that comes back.
pub fn stop(app: &AppHandle) {
    let job = {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.phase != Phase::Recording {
            return;
        }
        let Some(recorder) = inner.recorder.take() else {
            inner.phase = Phase::Idle;
            return;
        };
        inner.phase = Phase::Transcribing;
        inner.generation += 1;
        (
            recorder,
            inner.generation,
            inner.settings.clone(),
            inner.api_key.clone().unwrap_or_default(),
        )
    };
    publish(app);

    let (recorder, generation, settings, key) = job;
    let task_app = app.clone();
    let task = async_runtime::spawn(async move {
        let outcome = transcribe(&task_app, generation, recorder, &settings, &key).await;
        finish(&task_app, generation, outcome);
    });
    let state = controller(app);
    let mut inner = state.inner.lock().unwrap();
    if inner.generation == generation && inner.phase == Phase::Transcribing {
        inner.task = Some(task);
    }
}

/// How a dictation ended when nothing went wrong.
enum Outcome {
    Text {
        text: String,
        delivery: Delivery,
    },
    /// Nothing to type, and why ("Too short")
    Nothing(String),
}

async fn transcribe(
    app: &AppHandle,
    generation: u64,
    recorder: Recorder,
    settings: &Settings,
    key: &str,
) -> Result<Outcome, String> {
    let device = recorder.device_name.clone();
    let recording = async_runtime::spawn_blocking(move || recorder.stop())
        .await
        .map_err(|e| format!("The recording failed: {e}"))??;

    if recording.seconds() < MIN_SECONDS {
        return Ok(Outcome::Nothing("Too short".into()));
    }
    if recording.peak() < SILENCE_PEAK {
        return Err(format!("No sound from \"{device}\": is it muted?"));
    }

    let client = ApiClient::new(&settings.server_url, key).map_err(|e| e.to_string())?;
    let transcript = client
        .transcribe(recording.to_wav(), &settings.language)
        .await
        .map_err(|e| e.to_string())?;
    let text = inject::normalize(&transcript.text, settings.trailing_space);
    if text.is_empty() {
        return Ok(Outcome::Nothing("Nothing was heard".into()));
    }

    // Cancelled while the server was working: do not type anything
    if controller(app).inner.lock().unwrap().generation != generation {
        return Ok(Outcome::Nothing(String::new()));
    }

    let mode = settings.output;
    let typed = text.clone();
    let delivery = async_runtime::spawn_blocking(move || {
        // No application window to type into (only this app or the taskbar is
        // in front): keep the text in the clipboard instead
        let mode = if mode != OutputMode::Clipboard && !focus::restore() {
            OutputMode::Clipboard
        } else {
            mode
        };
        inject::deliver(&typed, mode)
    })
    .await
    .map_err(|e| format!("Could not type the text: {e}"))??;

    Ok(Outcome::Text {
        text: text.trim_end().to_string(),
        delivery,
    })
}

fn finish(app: &AppHandle, generation: u64, outcome: Result<Outcome, String>) {
    {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.generation != generation {
            return; // cancelled, or a newer dictation is already running
        }
        inner.phase = Phase::Idle;
        inner.task = None;
        match outcome {
            Ok(Outcome::Text { text, delivery }) => {
                inner.last_text = Some(text);
                inner.message = None;
                inner.is_error = false;
                inner.delivery = Some(delivery);
            }
            Ok(Outcome::Nothing(reason)) => inner.note(reason, false),
            Err(message) => inner.note(message, true),
        }
    }
    publish(app);
}

/// End the current recording with an error instead of a transcription.
fn fail(app: &AppHandle, generation: u64, message: String) {
    {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.generation != generation {
            return;
        }
        inner.generation += 1;
        inner.recorder = None; // dropping it stops the capture
        inner.phase = Phase::Idle;
        inner.note(message, true);
    }
    publish(app);
}

/// Drop the recording, or the transcription in progress. Nothing is typed.
pub fn cancel(app: &AppHandle) {
    {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.phase == Phase::Idle {
            return;
        }
        inner.generation += 1;
        inner.recorder = None; // dropping it stops the capture
        if let Some(task) = inner.task.take() {
            task.abort(); // also drops the HTTP request
        }
        inner.phase = Phase::Idle;
        inner.note("Cancelled", false);
    }
    publish(app);
}
