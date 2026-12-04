//! The dictation itself: idle, recording, transcribing, and back to idle.
//!
//! Everything that can start or stop a dictation (the shortcuts, the tray
//! icon, the button in the small window) goes through `toggle`, `start`,
//! `stop`, `release`, `cancel` and `retry`. Each change of state is sent to
//! the windows as a `status` event and mirrored on the tray icon.
//!
//! What started a dictation (its `Trigger`) stays with it to the end: it
//! decides the language sent to the server and whether Enter follows the text.
//!
//! A recording is never thrown away because the server could not be reached:
//! from the moment it is sent it is kept in memory until its text has come
//! back, so it can be sent again after a failure or a cancelled wait.

use std::future::Future;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::async_runtime::{self, JoinHandle};
use tauri::{AppHandle, Emitter, Manager};

use crate::api::{ApiClient, ApiError};
use crate::audio::Recorder;
use crate::config::{self, OutputMode, Settings, Trigger};
use crate::inject::{self, Delivery};
use crate::{badge, focus, tray};

/// Shorter than this is a slip of the finger, not a dictation
const MIN_SECONDS: f32 = 0.4;
/// A recording that never gets louder than this is a muted or dead microphone
const SILENCE_PEAK: f32 = 0.003;
/// Two presses closer than this are one press (key bounce, double click)
const DEBOUNCE: Duration = Duration::from_millis(250);
/// An opened microphone that has sent nothing after this long never will
const MIC_START_TIMEOUT: Duration = Duration::from_secs(4);
/// Pause before the one automatic new attempt after a connection error
const RETRY_DELAY: Duration = Duration::from_millis(1500);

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
    /// The main shortcut in effect. Empty when there is none, or when another
    /// application already owns the one in the settings.
    pub hotkey: String,
    /// Enter follows the text: of the dictation in progress, or of the last
    /// one if its text was typed or pasted
    pub enter: bool,
    /// Microphone in use, or used last
    pub device: Option<String>,
    /// Result of the last dictation ("Too short") or what went wrong
    pub message: Option<String>,
    pub is_error: bool,
    /// Text of the last dictation, to copy it again
    pub last_text: Option<String>,
    pub delivery: Option<Delivery>,
    /// A recording was sent but its text never came back: it can be sent again
    pub can_retry: bool,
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
    /// The shortcuts of the settings (main, second) are registered with the
    /// system
    hotkeys_active: [bool; 2],
    /// What started the dictation in progress, or the last one
    trigger: Trigger,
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
    /// The last recording that was sent and whose text has not come back.
    /// Cleared when a transcription succeeds, replaced when a newer recording
    /// is sent.
    pending: Option<Kept>,
    last_press: Option<Instant>,
}

/// A recording waiting to be sent again.
#[derive(Clone)]
struct Kept {
    /// A WAV file
    wav: Vec<u8>,
    /// What started it: a new attempt keeps its language and its ending
    trigger: Trigger,
}

impl Inner {
    fn status(&self) -> Status {
        Status {
            phase: self.phase,
            configured: !self.settings.server_url.is_empty() && self.api_key.is_some(),
            hotkey: if self.hotkeys_active[0] {
                self.settings.hotkey.clone()
            } else {
                String::new()
            },
            enter: self.settings.presses_enter(self.trigger)
                && match self.phase {
                    Phase::Idle => {
                        matches!(self.delivery, Some(Delivery::Typed | Delivery::Pasted))
                    }
                    Phase::Recording | Phase::Transcribing => true,
                },
            device: self.device.clone(),
            message: self.message.clone(),
            is_error: self.is_error,
            last_text: self.last_text.clone(),
            delivery: self.delivery,
            can_retry: self.pending.is_some(),
        }
    }

    fn note(&mut self, message: impl Into<String>, is_error: bool) {
        self.message = Some(message.into());
        self.is_error = is_error;
        self.delivery = None;
    }

    fn clear_note(&mut self) {
        self.message = None;
        self.is_error = false;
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
                hotkeys_active: [false; 2],
                trigger: Trigger::Main,
                phase: Phase::Idle,
                recorder: None,
                generation: 0,
                task: None,
                device: None,
                message: None,
                is_error: false,
                last_text: None,
                delivery: None,
                pending: None,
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

    /// Whether the main and the second shortcut are registered with the system.
    pub fn hotkeys_active(&self) -> [bool; 2] {
        self.inner.lock().unwrap().hotkeys_active
    }

    pub fn set_hotkeys_active(&self, active: [bool; 2]) {
        self.inner.lock().unwrap().hotkeys_active = active;
    }

    /// Show a problem that did not come from a dictation (the shortcut could
    /// not be registered at startup).
    pub fn report_error(&self, message: String) {
        self.inner.lock().unwrap().note(message, true);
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
            inner.clear_note();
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
    let state = controller(app);
    let status = state.status();
    tray::refresh(app, &status);
    let settings = state.settings();
    badge::update(
        app,
        &status,
        settings.pointer_badge,
        badge::Look {
            position: settings.pointer_badge_position,
            size: settings.pointer_badge_size,
        },
    );
    let _ = app.emit("status", status);
}

/// One press of a shortcut, the tray icon or the button. `trigger` only
/// matters when the press starts a dictation: any of them stops or cancels
/// the one in progress, which keeps what it was started with.
pub fn toggle(app: &AppHandle, trigger: Trigger) {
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
        Phase::Idle => start(app, trigger),
        Phase::Recording => stop(app),
        Phase::Transcribing => cancel(app),
    }
}

/// Open the microphone and start recording.
pub fn start(app: &AppHandle, trigger: Trigger) {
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
                    inner.trigger = trigger;
                    inner.phase = Phase::Recording;
                    inner.generation += 1;
                    inner.clear_note();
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
            inner.trigger,
        )
    };
    publish(app);

    let (recorder, generation, settings, key, trigger) = job;
    let task_app = app.clone();
    run(app, generation, async move {
        record_and_send(&task_app, generation, recorder, &settings, &key, trigger).await
    });
}

/// The keys of a held shortcut were let go. Only the shortcut that started
/// the recording ends it: the other one may be pressed and released meanwhile.
pub fn release(app: &AppHandle, trigger: Trigger) {
    let started_it = controller(app).inner.lock().unwrap().trigger == trigger;
    if started_it {
        stop(app);
    }
}

/// Send the kept recording again (its first attempt failed).
pub fn retry(app: &AppHandle) {
    let job = {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.phase != Phase::Idle {
            return;
        }
        // A copy is sent: the recording stays kept until its text is back
        let Some(kept) = inner.pending.clone() else {
            return;
        };
        inner.trigger = kept.trigger;
        inner.phase = Phase::Transcribing;
        inner.generation += 1;
        inner.clear_note();
        (
            kept,
            inner.generation,
            inner.settings.clone(),
            inner.api_key.clone().unwrap_or_default(),
        )
    };
    publish(app);

    let (kept, generation, settings, key) = job;
    let task_app = app.clone();
    run(app, generation, async move {
        send(&task_app, generation, kept, &settings, &key).await
    });
}

/// Run one transcription in the background and record how it ended.
fn run(app: &AppHandle, generation: u64, work: impl Future<Output = Outcome> + Send + 'static) {
    let task_app = app.clone();
    let task = async_runtime::spawn(async move {
        let outcome = work.await;
        finish(&task_app, generation, outcome);
    });
    let state = controller(app);
    let mut inner = state.inner.lock().unwrap();
    if inner.generation == generation && inner.phase == Phase::Transcribing {
        inner.task = Some(task);
    }
}

/// How a dictation ended.
enum Outcome {
    /// The server answered with text, and it was delivered
    Text { text: String, delivery: Delivery },
    /// The server answered: there was nothing to transcribe
    Empty,
    /// Nothing was sent, and why ("Too short")
    Skipped(String),
    /// It failed, and why. If the recording had been sent, it is still kept.
    Failed(String),
}

async fn record_and_send(
    app: &AppHandle,
    generation: u64,
    recorder: Recorder,
    settings: &Settings,
    key: &str,
    trigger: Trigger,
) -> Outcome {
    let device = recorder.device_name.clone();
    let recording = match async_runtime::spawn_blocking(move || recorder.stop()).await {
        Ok(Ok(recording)) => recording,
        Ok(Err(message)) => return Outcome::Failed(message),
        Err(error) => return Outcome::Failed(format!("The recording failed: {error}")),
    };

    if recording.seconds() < MIN_SECONDS {
        return Outcome::Skipped("Too short".into());
    }
    if recording.peak() < SILENCE_PEAK {
        return Outcome::Failed(format!("No sound from \"{device}\": is it muted?"));
    }
    let kept = Kept {
        wav: recording.to_wav(),
        trigger,
    };
    send(app, generation, kept, settings, key).await
}

/// Have one recording transcribed and deliver its text.
async fn send(
    app: &AppHandle,
    generation: u64,
    kept: Kept,
    settings: &Settings,
    key: &str,
) -> Outcome {
    // Kept from now until its text is back: a failure, a cancelled wait or
    // a lost connection must not cost the user what they said
    controller(app).inner.lock().unwrap().pending = Some(kept.clone());
    let Kept { wav, trigger } = kept;
    let language = settings.language_for(trigger);
    let enter = settings.presses_enter(trigger);

    let client = match ApiClient::new(&settings.server_url, key) {
        Ok(client) => client,
        Err(error) => return Outcome::Failed(error.to_string()),
    };

    let mut retried = false;
    let transcript = loop {
        match client.transcribe(wav.clone(), language).await {
            Ok(transcript) => break transcript,
            // The connection dropped for a moment (Wi-Fi roaming, a VPN
            // reconnecting): one more attempt before bothering the user. Not
            // after a timeout, which already took minutes.
            Err(ApiError::Network(_)) if !retried => {
                retried = true;
                tokio::time::sleep(RETRY_DELAY).await;
            }
            Err(error) => return Outcome::Failed(error.to_string()),
        }
    };

    // No space to separate this text from the next one when Enter ends it
    let text = inject::normalize(&transcript.text, settings.trailing_space && !enter);
    if text.is_empty() {
        return Outcome::Empty;
    }

    // Cancelled while the server was working: do not type anything
    if controller(app).inner.lock().unwrap().generation != generation {
        return Outcome::Skipped(String::new());
    }

    let mode = settings.output;
    let typed = text.clone();
    let delivered = async_runtime::spawn_blocking(move || {
        // No application window to type into (only this app or the taskbar is
        // in front): keep the text in the clipboard instead
        let mode = if mode != OutputMode::Clipboard && !focus::restore() {
            OutputMode::Clipboard
        } else {
            mode
        };
        inject::deliver(&typed, mode, enter)
    })
    .await;

    match delivered {
        Ok(Ok(delivery)) => Outcome::Text {
            text: text.trim_end().to_string(),
            delivery,
        },
        Ok(Err(message)) => Outcome::Failed(message),
        Err(error) => Outcome::Failed(format!("Could not type the text: {error}")),
    }
}

fn finish(app: &AppHandle, generation: u64, outcome: Outcome) {
    {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.generation != generation {
            return; // cancelled, or a newer dictation is already running
        }
        inner.phase = Phase::Idle;
        inner.task = None;
        match outcome {
            Outcome::Text { text, delivery } => {
                inner.last_text = Some(text);
                inner.clear_note();
                inner.delivery = Some(delivery);
                inner.pending = None;
            }
            Outcome::Empty => {
                inner.pending = None;
                inner.note("Nothing was heard", false);
            }
            Outcome::Skipped(reason) => inner.note(reason, false),
            Outcome::Failed(message) => inner.note(message, true),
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

/// Drop the recording in progress, or stop waiting for a transcription.
/// Nothing is typed. A recording that was already sent stays kept, so a
/// wait cancelled because the server hangs can be followed by a new attempt.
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
