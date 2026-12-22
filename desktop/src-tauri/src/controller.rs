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
//! back, so it can be sent again after a failure or a cancelled wait. Once
//! it has failed it is also a file (see `unsent`), unless the user does not
//! want that, and the Dictation tab lists it.
//!
//! The last few texts are kept too (in memory only), to be copied again, and
//! the last one can be erased from the window it was typed into for a short
//! while after it arrived.
//!
//! The server can check a text against the user's vocabulary (its LLM names
//! the misheard words, only vocabulary terms take their place): before the
//! text is typed, or afterwards on request, in which case the words that
//! change are replaced in the window.

use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::async_runtime::{self, JoinHandle};
use tauri::{AppHandle, Emitter, Manager};

use crate::api::{self, ApiClient, ApiError};
use crate::audio::{MUTED_PEAK, SILENCE_PEAK};
use crate::config::{self, Correction, OutputMode, Settings, Trigger, WidgetStyle, SHORTCUTS};
use crate::focus::WindowId;
use crate::history::History;
use crate::inject::{self, Delivery};
use crate::microphones::{Choice, Microphones};
use crate::unsent::{Entry, Unsent};
use crate::{badge, diag, focus, tray, widget};

/// Shorter than this is a slip of the finger, not a dictation
const MIN_SECONDS: f32 = 0.4;
/// Two presses closer than this are one press (key bounce, double click)
const DEBOUNCE: Duration = Duration::from_millis(250);
/// An opened microphone that has sent nothing after this long never will
const MIC_START_TIMEOUT: Duration = Duration::from_secs(4);
/// Pause before the one automatic new attempt after a connection error
const RETRY_DELAY: Duration = Duration::from_millis(1500);
/// How long the last dictation can be erased. Nothing tells this app what
/// was typed or clicked since: the longer ago, the less likely the text is
/// still what sits right before the caret.
const ERASE_WINDOW: Duration = Duration::from_secs(120);
/// How long a dictation waits for its correction before it is typed as it
/// was heard
const CORRECT_BEFORE_TYPING: Duration = Duration::from_secs(12);
/// Keys of a shortcut that are still down after this long are being held on
/// purpose: time to say that the text waits for them
const HELD_NOTICE: Duration = Duration::from_millis(400);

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
    /// Goes up each time there is something new to show (a text, a note, an
    /// error): the same number again is the same result, already shown
    pub result: u64,
    /// Text of the last dictation, to copy it again
    pub last_text: Option<String>,
    pub delivery: Option<Delivery>,
    /// The last dictation can still be erased from its window: how many
    /// characters that removes
    pub erasable: Option<usize>,
    /// The wait in progress is for a correction, not for a transcription
    pub correcting: bool,
    /// The text is ready and waits for these keys to be let go of ("Ctrl+Alt")
    pub keys_held: Option<String>,
    /// The last dictation can be checked against the vocabulary now
    pub correctable: bool,
    /// The text on show was checked: how many words were replaced
    pub corrected: Option<usize>,
    /// The text on show was typed as heard because its check failed, and why
    pub correction_error: Option<String>,
    /// A recording was sent but its text never came back: it can be sent again
    pub can_retry: bool,
    /// The recordings that did not go through, as files, most recent first
    pub unsent: Vec<Entry>,
    /// How the small window stays out of the way (settings)
    pub widget_style: WidgetStyle,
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
    /// The microphone that is heard now
    device: String,
    /// The preferred one, when it is silent (muted by the meeting
    /// application, say) and another one is used
    silent: Option<String>,
}

struct Inner {
    config_dir: PathBuf,
    settings: Settings,
    api_key: Option<String>,
    /// The shortcuts of the settings (main, second, correct, erase,
    /// meeting) are registered with the system
    hotkeys_active: [bool; SHORTCUTS],
    /// What started the dictation in progress, or the last one
    trigger: Trigger,
    phase: Phase,
    microphones: Option<Microphones>,
    /// Goes up at every start, stop and cancel. Background work remembers the
    /// value it started with and drops its result if it changed meanwhile.
    generation: u64,
    task: Option<JoinHandle<()>>,
    device: Option<String>,
    message: Option<String>,
    is_error: bool,
    /// Counts what there was to show, see `Status::result`
    results: u64,
    /// The last dictations. Never written to disk.
    history: History,
    delivery: Option<Delivery>,
    /// Where the last dictation was typed, while it can be erased
    erasable: Option<Erasable>,
    correcting: bool,
    keys_held: Option<String>,
    /// How the last dictation was delivered, until it has been checked
    /// against the vocabulary. None once checked, sent with Enter or erased.
    uncorrected: Option<Delivery>,
    corrected: Option<usize>,
    correction_error: Option<String>,
    /// The last recording that was sent and whose text has not come back.
    /// Cleared when a transcription succeeds, replaced when a newer recording
    /// is sent.
    pending: Option<Kept>,
    /// `pending` is the recording of the dictation in progress, not one left
    /// by an earlier dictation
    sending: bool,
    unsent: Unsent,
    last_press: Option<Instant>,
}

/// A recording waiting to be sent again.
#[derive(Clone)]
struct Kept {
    /// A WAV file
    wav: Vec<u8>,
    /// What started it: a new attempt keeps its language and its ending
    trigger: Trigger,
    /// Its file, once it has failed
    file: Option<String>,
}

/// What it takes to take a dictation back out of the window it went into,
/// or to change its end there.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Erasable {
    window: WindowId,
    /// The text exactly as it was typed, with its space at the end
    typed: String,
    at: Instant,
    /// Taken back with one undo instead of Backspace: it went in as one
    /// paste, into a window that loses keys pressed in a burst
    undo: bool,
}

impl Erasable {
    fn expired(&self) -> bool {
        self.at.elapsed() >= ERASE_WINDOW
    }

    /// Presses of Backspace that erase it
    fn count(&self) -> usize {
        inject::erase_count(&self.typed)
    }
}

/// Whether a delivered text can be taken back out of its window. Not when it
/// only reached the clipboard, and not when Enter followed it (the message
/// is sent, the command has run).
fn can_be_erased(delivery: Delivery, enter: bool, typed: &str) -> bool {
    matches!(delivery, Delivery::Typed | Delivery::Pasted) && !enter && !typed.is_empty()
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
            result: self.results,
            last_text: self.history.latest().map(str::to_string),
            delivery: self.delivery,
            erasable: self
                .erasable
                .as_ref()
                .filter(|erasable| self.phase == Phase::Idle && !erasable.expired())
                .map(Erasable::count),
            correcting: self.correcting,
            keys_held: self.keys_held.clone(),
            correctable: self.correctable(),
            corrected: self.corrected,
            correction_error: self.correction_error.clone(),
            can_retry: self.pending.is_some(),
            unsent: self.unsent.entries().to_vec(),
            widget_style: self.settings.widget_style,
        }
    }

    /// The last dictation can be checked against the vocabulary now: its
    /// text is still where it was put (in its window, within the time it
    /// can be changed there, or in the clipboard) and was not checked yet.
    fn correctable(&self) -> bool {
        self.settings.correction != Correction::Off
            && self.phase == Phase::Idle
            && !self.settings.server_url.is_empty()
            && self.api_key.is_some()
            && self.history.latest().is_some()
            && match self.uncorrected {
                Some(Delivery::Clipboard) => true,
                Some(_) => self.erasable.as_ref().is_some_and(|e| !e.expired()),
                None => false,
            }
    }

    fn note(&mut self, message: impl Into<String>, is_error: bool) {
        self.message = Some(message.into());
        self.is_error = is_error;
        self.forget_result();
    }

    /// The dictation in progress did not go through: write its recording to
    /// the folder, or write down why it failed again. Nothing to do when it
    /// ended before there was a recording to send.
    fn keep_as_file(&mut self, reason: &str) {
        if !std::mem::take(&mut self.sending) {
            return;
        }
        let Some(kept) = &mut self.pending else {
            return;
        };
        match &kept.file {
            Some(file) => self.unsent.failed_again(file, reason),
            None => {
                if self.settings.keep_failed {
                    let now = chrono::Local::now();
                    // Not written (the disk is full): it is still in memory
                    match self.unsent.add(&kept.wav, kept.trigger, reason, now) {
                        Ok(file) => kept.file = Some(file),
                        Err(error) => diag!("a failed dictation could not be written: {error}"),
                    }
                }
            }
        }
    }

    /// The text of the recording that was sent is there.
    fn sent(&mut self) {
        self.sending = false;
        if let Some(file) = self.pending.take().and_then(|kept| kept.file) {
            let _ = self.unsent.remove(&file);
        }
    }

    fn clear_note(&mut self) {
        self.message = None;
        self.is_error = false;
        self.forget_result();
    }

    /// What was on show about the last text makes way for something new.
    fn forget_result(&mut self) {
        self.delivery = None;
        self.corrected = None;
        self.correction_error = None;
        self.results += 1;
    }
}

pub struct Controller {
    inner: Mutex<Inner>,
}

impl Controller {
    pub fn new(config_dir: PathBuf) -> Self {
        let settings = Settings::load(&config_dir);
        let unsent = Unsent::open(&config_dir);
        Self {
            inner: Mutex::new(Inner {
                config_dir,
                settings,
                api_key: config::load_api_key(),
                hotkeys_active: [false; SHORTCUTS],
                trigger: Trigger::Main,
                phase: Phase::Idle,
                microphones: None,
                generation: 0,
                task: None,
                device: None,
                message: None,
                is_error: false,
                results: 0,
                history: History::default(),
                delivery: None,
                erasable: None,
                correcting: false,
                keys_held: None,
                uncorrected: None,
                corrected: None,
                correction_error: None,
                pending: None,
                sending: false,
                unsent,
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

    /// One of the last dictations, 0 being the most recent.
    pub fn recent_text(&self, index: usize) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        inner.history.get(index).map(str::to_string)
    }

    /// The last dictations as menu lines, most recent first.
    pub fn recent_labels(&self) -> Vec<String> {
        self.inner.lock().unwrap().history.labels()
    }

    /// Forget the texts of the last dictations.
    pub fn forget_recent(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.history.clear();
        inner.uncorrected = None;
    }

    /// Whether the shortcuts (main, second, correct, erase, meeting) are
    /// registered with the system.
    pub fn hotkeys_active(&self) -> [bool; SHORTCUTS] {
        self.inner.lock().unwrap().hotkeys_active
    }

    pub fn set_hotkeys_active(&self, active: [bool; SHORTCUTS]) {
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

    /// Change the settings in place and save them: for what is set outside
    /// the form saved with Save (what the Meeting tab sets, at once).
    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        let mut settings = inner.settings.clone();
        change(&mut settings);
        if settings != inner.settings {
            settings.save(&inner.config_dir)?;
            inner.settings = settings;
        }
        Ok(())
    }

    /// The folder of the dictations that did not go through.
    pub fn unsent_folder(&self) -> PathBuf {
        self.inner.lock().unwrap().unsent.dir().to_path_buf()
    }

    /// Delete one of them.
    pub fn discard_unsent(&self, file: &str) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        let in_use = |kept: &Kept| kept.file.as_deref() == Some(file);
        if inner.pending.as_ref().is_some_and(in_use) {
            if inner.phase == Phase::Transcribing {
                return Err("This recording is being sent".into());
            }
            // Nor offered again from memory
            inner.pending = None;
        }
        inner.unsent.remove(file)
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

/// The last thing that went wrong that the small window was brought out
/// for, as `Status::result` counts them: once each.
static TOLD: AtomicU64 = AtomicU64::new(0);

/// Tell the windows and the tray what the current state is.
pub fn publish(app: &AppHandle) {
    let state = controller(app);
    let status = state.status();
    let went_wrong = status.is_error && status.message.is_some() && status.phase == Phase::Idle;
    let news = went_wrong && TOLD.swap(status.result, Ordering::SeqCst) != status.result;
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
    if news {
        // A small window that stays in the tray icon comes out for it: what
        // went wrong is written there, and nowhere else on screen
        widget::news(app);
    }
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
            let choice: Choice = inner.settings.microphone_choice();
            match Microphones::start(&choice) {
                Ok(microphones) => {
                    inner.device = Some(microphones.now().device);
                    inner.microphones = Some(microphones);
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
            let now = {
                let state = controller(&app);
                let inner = state.inner.lock().unwrap();
                if inner.generation != generation || inner.phase != Phase::Recording {
                    return;
                }
                match &inner.microphones {
                    Some(microphones) => microphones.now(),
                    None => return,
                }
            };
            if !now.live && opened.elapsed() > MIC_START_TIMEOUT {
                fail(
                    &app,
                    generation,
                    format!("\"{}\" is not sending any sound", now.device),
                );
                return;
            }
            let seconds = now.seconds;
            let _ = app.emit(
                "level",
                Level {
                    live: now.live,
                    level: now.level,
                    seconds,
                    max_seconds,
                    device: now.device,
                    silent: now.silent,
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
        let Some(microphones) = inner.microphones.take() else {
            inner.phase = Phase::Idle;
            return;
        };
        inner.phase = Phase::Transcribing;
        inner.correcting = false;
        inner.keys_held = None;
        inner.generation += 1;
        (
            microphones,
            inner.generation,
            inner.settings.clone(),
            inner.api_key.clone().unwrap_or_default(),
            inner.trigger,
        )
    };
    publish(app);

    let (microphones, generation, settings, key, trigger) = job;
    let task_app = app.clone();
    run(app, generation, async move {
        record_and_send(&task_app, generation, microphones, &settings, &key, trigger).await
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
        inner.correcting = false;
        inner.keys_held = None;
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

/// Send one of the recordings that did not go through, from the window that
/// lists them. Its text goes to the clipboard: the application it was meant
/// for is no longer the one in front.
pub fn send_unsent(app: &AppHandle, file: &str) -> Result<(), String> {
    let job = {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.phase != Phase::Idle {
            return Err("A dictation is in progress".into());
        }
        if inner.settings.server_url.is_empty() || inner.api_key.is_none() {
            return Err("Add your server and API key in the Server tab".into());
        }
        let (wav, trigger) = inner.unsent.read(file)?;
        // One that is only in memory (it could not be written, or is not
        // to be) makes way, as it does for a new dictation
        inner.trigger = trigger;
        inner.phase = Phase::Transcribing;
        inner.correcting = false;
        inner.keys_held = None;
        inner.generation += 1;
        inner.clear_note();
        let mut settings = inner.settings.clone();
        settings.output = OutputMode::Clipboard;
        (
            Kept {
                wav,
                trigger,
                file: Some(file.to_string()),
            },
            inner.generation,
            settings,
            inner.api_key.clone().unwrap_or_default(),
        )
    };
    publish(app);

    let (kept, generation, settings, key) = job;
    let task_app = app.clone();
    run(app, generation, async move {
        send(&task_app, generation, kept, &settings, &key).await
    });
    Ok(())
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
    Text {
        text: String,
        delivery: Delivery,
        /// Set when the text can be erased from its window again
        erasable: Option<Erasable>,
        /// Enter was asked for with this dictation
        enter: bool,
        /// Checked against the vocabulary before it was typed: how many
        /// words were replaced
        corrected: Option<usize>,
        /// That check failed, and why: the text was typed as heard
        correction_error: Option<String>,
    },
    /// The last text was checked on request, and words of it were replaced:
    /// in its window, or in the clipboard when it is no longer in a window
    Corrected {
        text: String,
        delivery: Delivery,
        erasable: Option<Erasable>,
        count: usize,
    },
    /// The last text was checked on request and nothing in it had to change
    Checked(String),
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
    microphones: Microphones,
    settings: &Settings,
    key: &str,
    trigger: Trigger,
) -> Outcome {
    let heard = match async_runtime::spawn_blocking(move || microphones.stop()).await {
        Ok(Ok(heard)) => heard,
        Ok(Err(message)) => return Outcome::Failed(message),
        Err(error) => return Outcome::Failed(format!("The recording failed: {error}")),
    };

    let recording = heard.recording;
    {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.generation != generation {
            return Outcome::Skipped(String::new());
        }
        inner.device = Some(heard.device);
    }

    if recording.seconds() < MIN_SECONDS {
        return Outcome::Skipped("Too short".into());
    }
    if recording.peak() < SILENCE_PEAK {
        let message = no_sound(&heard.tried);
        // Too faint to be worth sending, but not a muted microphone: the
        // file says what it heard
        if recording.peak() >= MUTED_PEAK {
            let state = controller(app);
            let mut inner = state.inner.lock().unwrap();
            if inner.settings.keep_failed && inner.generation == generation {
                let _ =
                    inner
                        .unsent
                        .add(&recording.to_wav(), trigger, &message, chrono::Local::now());
            }
        }
        return Outcome::Failed(message);
    }
    let kept = Kept {
        wav: recording.to_wav(),
        trigger,
        file: None,
    };
    send(app, generation, kept, settings, key).await
}

/// What to say when no microphone heard anything.
fn no_sound(tried: &[String]) -> String {
    match tried {
        [one] => format!("No sound from \"{one}\": is it muted?"),
        _ => format!(
            "No sound from \"{}\": are they muted?",
            tried.join("\" or \"")
        ),
    }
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
    {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.generation != generation {
            return Outcome::Skipped(String::new());
        }
        inner.pending = Some(kept.clone());
        inner.sending = true;
    }
    let Kept { wav, trigger, .. } = kept;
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

    let mut plain = inject::normalize(&transcript.text, false);
    if plain.is_empty() {
        return Outcome::Empty;
    }

    let mut corrected = None;
    let mut correction_error = None;
    if settings.correction == Correction::Always {
        {
            let state = controller(app);
            let mut inner = state.inner.lock().unwrap();
            // Cancelled while the server was transcribing
            if inner.generation != generation {
                return Outcome::Skipped(String::new());
            }
            inner.correcting = true;
        }
        publish(app);
        match client.correct(&plain, CORRECT_BEFORE_TYPING).await {
            Ok(checked) => {
                let text = inject::normalize(&checked.text, false);
                corrected = Some(checked.replacements.len());
                if !checked.replacements.is_empty() && !text.is_empty() {
                    plain = text;
                }
            }
            // The dictation is worth more than its correction: it is typed
            // as it was heard, and can be checked again on request
            Err(error) => correction_error = Some(error.to_string()),
        }
    }
    // No space to separate this text from the next one when Enter ends it
    let text = if settings.trailing_space && !enter {
        format!("{plain} ")
    } else {
        plain
    };

    // Cancelled while the server was working: do not type anything
    if controller(app).inner.lock().unwrap().generation != generation {
        return Outcome::Skipped(String::new());
    }

    let mode = settings.output;
    let typed = text.clone();
    if mode != OutputMode::Clipboard {
        announce_held_keys(app, generation).await;
    }
    let delivered = async_runtime::spawn_blocking(move || {
        // No application window to type into (only this app or the taskbar is
        // in front): keep the text in the clipboard instead
        let mode = if mode != OutputMode::Clipboard && !focus::restore() {
            OutputMode::Clipboard
        } else {
            mode
        };
        // The window the keystrokes are about to go to, to find the text again
        let window = focus::foreground();
        let class = focus::front_class();
        let asked = mode;
        let mode = inject::mode_for(&class, asked);
        diag!(
            "text of {} characters ready: {mode:?}{} into a window of class [{class}], keys down: [{}]",
            inject::erase_count(&typed),
            if mode == asked {
                ""
            } else {
                " (not typed: this application garbles typed text)"
            },
            inject::held_modifiers_by_side()
        );
        let delivered = inject::deliver(&typed, mode, enter);
        diag!(
            "delivered: {:?}, Enter asked: {enter}",
            delivered.as_ref().map_err(|_| "failed")
        );
        delivered.map(|delivery| {
            let undo = inject::taken_back_by_undo(&class, delivery);
            (delivery, window, undo)
        })
    })
    .await;

    match delivered {
        Ok(Ok((delivery, window, undo))) => Outcome::Text {
            erasable: window
                .filter(|_| can_be_erased(delivery, enter, &text))
                .map(|window| Erasable {
                    window,
                    typed: text.clone(),
                    at: Instant::now(),
                    undo,
                }),
            text: text.trim_end().to_string(),
            delivery,
            enter,
            corrected,
            correction_error,
        },
        Ok(Err(message)) => Outcome::Failed(message),
        Err(error) => Outcome::Failed(format!("Could not type the text: {error}")),
    }
}

fn finish(app: &AppHandle, generation: u64, outcome: Outcome) {
    let erasable = {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.generation != generation {
            return; // cancelled, or a newer dictation is already running
        }
        inner.phase = Phase::Idle;
        inner.task = None;
        inner.correcting = false;
        inner.keys_held = None;
        match outcome {
            Outcome::Text {
                text,
                delivery,
                erasable,
                enter,
                corrected,
                correction_error,
            } => {
                inner.history.push(text);
                inner.clear_note();
                inner.delivery = Some(delivery);
                // Only ever the last dictation: an older one is no longer
                // what sits before the caret
                inner.erasable = erasable;
                // Sent with Enter, the text is out of reach; checked, there
                // is nothing more to ask
                let sent = enter && delivery != Delivery::Clipboard;
                inner.uncorrected = (!sent && corrected.is_none()).then_some(delivery);
                inner.corrected = corrected;
                inner.correction_error = correction_error;
                inner.sent();
            }
            Outcome::Corrected {
                text,
                delivery,
                erasable,
                count,
            } => {
                inner.history.replace_latest(text);
                inner.clear_note();
                inner.delivery = Some(delivery);
                inner.erasable = erasable;
                inner.uncorrected = None;
                inner.corrected = Some(count);
            }
            Outcome::Checked(message) => {
                inner.uncorrected = None;
                inner.note(message, false);
            }
            Outcome::Empty => {
                // The server answered, there is no point in offering to send
                // it again. The file says what the microphone did hear.
                inner.keep_as_file("Nothing was heard");
                inner.pending = None;
                inner.note("Nothing was heard", false);
            }
            Outcome::Skipped(reason) => inner.note(reason, false),
            Outcome::Failed(message) => {
                inner.keep_as_file(&message);
                inner.note(message, true);
            }
        }
        inner.erasable.is_some()
    };
    publish(app);
    if erasable {
        withdraw_erase_later(app);
    }
}

/// Text and Backspace only go out once Ctrl, Alt, Shift and Win are up: with
/// one of them down they would be shortcuts of the application in front.
/// They are usually up long before the text is there. When they are not (the
/// shortcut is being held, or the next one is being prepared), say what the
/// text is waiting for.
async fn announce_held_keys(app: &AppHandle, generation: u64) {
    let Some(keys) = keys_stay_held().await else {
        return;
    };
    {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.generation != generation || inner.phase != Phase::Transcribing {
            return;
        }
        inner.keys_held = Some(keys);
    }
    publish(app);
}

/// Which of Ctrl, Alt, Shift and Win are still down after `HELD_NOTICE`
/// ("Ctrl+Alt"), None when they are all up. Comes back as soon as they are
/// up: a shortcut that was only tapped costs the time of the tap, not the
/// whole wait.
async fn keys_stay_held() -> Option<String> {
    let deadline = Instant::now() + HELD_NOTICE;
    while inject::modifier_held() {
        if Instant::now() >= deadline {
            return Some(inject::held_modifiers()).filter(|keys| !keys.is_empty());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    None
}

/// Stop offering to erase the last dictation once its time is up.
fn withdraw_erase_later(app: &AppHandle) {
    let app = app.clone();
    async_runtime::spawn(async move {
        tokio::time::sleep(ERASE_WINDOW + Duration::from_millis(200)).await;
        let due = {
            let state = controller(&app);
            let mut inner = state.inner.lock().unwrap();
            let expired = inner.erasable.as_ref().is_some_and(Erasable::expired);
            if expired {
                inner.erasable = None;
            }
            // During a dictation the option is not shown anyway, and the
            // windows are told again when it ends
            expired && inner.phase == Phase::Idle
        };
        if due {
            publish(&app);
        }
    });
}

/// Take the last dictation back out of the window it was typed into, by
/// pressing Backspace once per character.
///
/// Only in that very window, and only once: pressed anywhere else, or a
/// second time, the same keys would eat text that has nothing to do with it.
pub fn erase_last(app: &AppHandle) {
    let taken = {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        diag!(
            "erase asked: phase {:?}, text that can be erased: {}",
            inner.phase,
            match &inner.erasable {
                None => "none".to_string(),
                Some(erasable) if erasable.expired() => "too old".to_string(),
                Some(erasable) => format!("{} characters", erasable.count()),
            }
        );
        if inner.phase != Phase::Idle {
            return;
        }
        // Taken out before any key is pressed: a second click finds nothing
        inner
            .erasable
            .take()
            .filter(|erasable| !erasable.expired())
            .map(|erasable| (erasable, inner.generation))
    };
    publish(app);
    let Some((erasable, generation)) = taken else {
        return;
    };

    let app = app.clone();
    async_runtime::spawn(async move {
        // Asked for with a shortcut, its keys are still down: Backspace waits
        // for them, and says so if they stay down
        if let Some(keys) = keys_stay_held().await {
            let waiting = {
                let state = controller(&app);
                let mut inner = state.inner.lock().unwrap();
                let waiting = inner.generation == generation && inner.phase == Phase::Idle;
                if waiting {
                    inner.note(format!("Release {keys}: the text is erased then"), false);
                }
                waiting
            };
            if waiting {
                publish(&app);
            }
        }
        let (window, count, undo) = (erasable.window, erasable.count(), erasable.undo);
        let erased = async_runtime::spawn_blocking(move || {
            let in_front = focus::bring_back(window);
            diag!(
                "erase{}: its window in front: {in_front} (class [{}]), keys down: [{}]",
                if undo { " (one undo)" } else { "" },
                focus::front_class(),
                inject::held_modifiers_by_side()
            );
            if !in_front {
                return Ok(false);
            }
            if undo {
                inject::undo().map(|()| true)
            } else {
                inject::erase(count).map(|()| true)
            }
        })
        .await;
        diag!(
            "erase ended: {}",
            match &erased {
                Ok(Ok(true)) => "done".to_string(),
                Ok(Ok(false)) => "another window in front".to_string(),
                Ok(Err(unfinished)) => format!(
                    "{} (keys pressed before that: {})",
                    unfinished.reason, unfinished.started
                ),
                Err(error) => error.to_string(),
            }
        );
        {
            let state = controller(&app);
            let mut inner = state.inner.lock().unwrap();
            // A dictation that started meanwhile has the say from here on
            if inner.generation != generation {
                return;
            }
            let message = match erased {
                Ok(Ok(true)) => {
                    inner.uncorrected = None;
                    "Erased".to_string()
                }
                Ok(Ok(false)) => {
                    // No key was pressed: it can be tried again from the
                    // right window
                    inner.erasable = Some(erasable);
                    "Not erased: another window is in front".to_string()
                }
                Ok(Err(unfinished)) => {
                    // No key was pressed: the text is as it was, and can
                    // still be erased
                    if !unfinished.started {
                        inner.erasable = Some(erasable);
                    }
                    format!("Not erased: {}", unfinished.reason)
                }
                Err(error) => format!("Not erased: {error}"),
            };
            inner.note(message, false);
        }
        publish(&app);
    });
}

/// Have the server check the last dictation against the user's vocabulary,
/// and put the terms it finds in place of the misheard words: in the window
/// the text was typed into, or in the clipboard if that is where the text is.
pub fn correct_last(app: &AppHandle) {
    let job = {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        diag!(
            "correction asked: phase {:?}, can be corrected: {}",
            inner.phase,
            inner.correctable()
        );
        if !inner.correctable() {
            return;
        }
        let Some(text) = inner.history.latest().map(str::to_string) else {
            return;
        };
        // A wait like the one for a transcription: same spinner, and the
        // same press cancels it
        inner.phase = Phase::Transcribing;
        inner.correcting = true;
        inner.generation += 1;
        inner.clear_note();
        (
            text,
            inner.generation,
            inner.settings.clone(),
            inner.api_key.clone().unwrap_or_default(),
        )
    };
    publish(app);

    let (text, generation, settings, key) = job;
    let task_app = app.clone();
    run(app, generation, async move {
        correct_and_replace(&task_app, generation, text, &settings, &key).await
    });
}

async fn correct_and_replace(
    app: &AppHandle,
    generation: u64,
    text: String,
    settings: &Settings,
    key: &str,
) -> Outcome {
    let not_corrected = |reason: String| Outcome::Skipped(format!("Not corrected: {reason}"));
    let client = match ApiClient::new(&settings.server_url, key) {
        Ok(client) => client,
        Err(error) => return not_corrected(error.to_string()),
    };
    let checked = match client.correct(&text, api::CORRECT_TIMEOUT).await {
        Ok(checked) => checked,
        Err(error) => return not_corrected(error.to_string()),
    };
    let corrected = inject::normalize(&checked.text, false);
    if checked.replacements.is_empty() || corrected.is_empty() || corrected == text {
        return Outcome::Checked(match checked.reason.as_deref() {
            Some("no_vocabulary") => "Nothing to correct: your vocabulary is empty".into(),
            _ => "Nothing to correct".into(),
        });
    }
    let count = checked.replacements.len();
    diag!(
        "correction: {count} replacement(s) for a text of {} characters",
        text.chars().count()
    );

    // Where the text is now, unless the wait was cancelled meanwhile. Its
    // record is taken out for as long as keys may be pressed: should this be
    // cancelled half way, nothing may count on the old text still being there.
    let target = {
        let state = controller(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.generation != generation {
            return Outcome::Skipped(String::new());
        }
        inner.erasable.take().filter(|typed| !typed.expired())
    };
    let Some(target) = target else {
        // In the clipboard already, or too long in its window to be changed
        // there: the corrected text takes its place in the clipboard
        return match inject::deliver(&corrected, OutputMode::Clipboard, false) {
            Ok(delivery) => Outcome::Corrected {
                text: corrected,
                delivery,
                erasable: None,
                count,
            },
            Err(reason) => not_corrected(reason),
        };
    };

    // The text as it must sit in the window: with the space that followed it
    let typed = if target.typed.ends_with(' ') {
        format!("{corrected} ")
    } else {
        corrected.clone()
    };
    let (erase, tail) = inject::retype(&target.typed, &typed);
    let (window, tail, mode) = (target.window, tail.to_string(), settings.output);
    let (undo, whole) = (target.undo, typed.clone());
    announce_held_keys(app, generation).await;
    let replaced = async_runtime::spawn_blocking(move || {
        if !focus::bring_back(window) {
            return Ok(None);
        }
        if undo {
            // Where Backspace cannot be pressed that fast: the text that was
            // pasted is undone, and pasted again as it should be
            inject::replace_pasted(&whole).map(Some)
        } else {
            inject::replace_tail(erase, &tail, mode).map(Some)
        }
    })
    .await;

    match replaced {
        Ok(Ok(Some(delivery))) => Outcome::Corrected {
            text: corrected,
            delivery,
            // If its end only reached the clipboard, the text in the window
            // is no longer one that can be counted on
            erasable: (delivery != Delivery::Clipboard).then(|| Erasable {
                window,
                typed,
                at: Instant::now(),
                undo,
            }),
            count,
        },
        Ok(Ok(None)) => {
            // No key was pressed: it can be asked again from the right window
            let state = controller(app);
            let mut inner = state.inner.lock().unwrap();
            if inner.generation == generation {
                inner.erasable = Some(target);
            }
            not_corrected("another window is in front".into())
        }
        Ok(Err(unfinished)) if !unfinished.started => {
            // No key was pressed here either (the keys of the shortcut were
            // never let go of): the text is as it was
            let state = controller(app);
            let mut inner = state.inner.lock().unwrap();
            if inner.generation == generation {
                inner.erasable = Some(target);
            }
            not_corrected(unfinished.reason)
        }
        failed => {
            // Keys may have been pressed: what is in the window is no longer
            // the text that was typed
            let state = controller(app);
            let mut inner = state.inner.lock().unwrap();
            if inner.generation == generation {
                inner.uncorrected = None;
            }
            not_corrected(match failed {
                Ok(Err(unfinished)) => unfinished.reason,
                Err(error) => error.to_string(),
                Ok(Ok(_)) => unreachable!("handled above"),
            })
        }
    }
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
        inner.microphones = None; // dropping them stops the capture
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
        inner.microphones = None; // dropping them stops the capture
        if let Some(task) = inner.task.take() {
            task.abort(); // also drops the HTTP request
        }
        inner.keep_as_file("Cancelled");
        inner.phase = Phase::Idle;
        inner.correcting = false;
        inner.keys_held = None;
        inner.note("Cancelled", false);
    }
    publish(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_names_every_microphone_that_was_tried() {
        let names =
            |names: &[&str]| no_sound(&names.iter().map(|n| n.to_string()).collect::<Vec<_>>());
        assert_eq!(names(&["P1"]), "No sound from \"P1\": is it muted?");
        assert_eq!(
            names(&["P1", "Array"]),
            "No sound from \"P1\" or \"Array\": are they muted?"
        );
    }

    #[test]
    fn typed_and_pasted_text_can_be_erased() {
        assert!(can_be_erased(Delivery::Typed, false, "Bonjour. "));
        assert!(can_be_erased(Delivery::Pasted, false, "ça va"));
    }

    #[test]
    fn text_left_in_the_clipboard_is_not_in_any_window() {
        assert!(!can_be_erased(Delivery::Clipboard, false, "Bonjour"));
    }

    #[test]
    fn text_followed_by_enter_is_gone() {
        assert!(!can_be_erased(Delivery::Typed, true, "ls -la"));
        assert!(!can_be_erased(Delivery::Pasted, true, "ls -la"));
    }

    #[test]
    fn nothing_typed_is_nothing_to_erase() {
        assert!(!can_be_erased(Delivery::Typed, false, ""));
    }
}
