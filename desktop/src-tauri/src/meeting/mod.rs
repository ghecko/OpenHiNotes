//! Recording a meeting: the microphone and what the computer plays, the two
//! channels of one file that is sent to the OpenHiNotes server like a recording
//! pulled from a HiDock.
//!
//! The app listens next to the meeting, it is not on its path: nothing has to
//! be installed or selected in the meeting application, and the call goes on
//! if this app stops.
//!
//! A recording is first a file on this computer (in the app's folder, under
//! `meetings`). It is sent when the recording ends and removed once the
//! server has it; if the server cannot be reached it stays there, listed in
//! the Meeting tab of the window, until it has been sent or deleted by hand.

pub mod capture;
pub mod flac;
pub mod resample;
pub mod session;
pub mod timeline;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::api::{ApiClient, SCOPE_RECORD};
use crate::controller::Controller;
use crate::{diag, hotkey, tray, widget};
use capture::SystemDevices;
use session::{Session, Snapshot, SourceView, ME, OTHERS, SOURCES};

/// Sample rate of the recording. Speech recognition uses no more.
pub const RATE: u32 = 16_000;

const FOLDER: &str = "meetings";
const EXTENSION: &str = "flac";
/// Shorter than this is a click by mistake
const MIN_SECONDS: f64 = 3.0;
/// A recording nobody stopped ends by itself
const MAX_SECONDS: f64 = 6.0 * 3600.0;
/// How often the window gets the levels and the elapsed time
const REFRESH: Duration = Duration::from_millis(150);

/// A recording that is not on the server yet.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Waiting {
    pub file: String,
    pub megabytes: f64,
    /// Why the last attempt to send it failed
    pub error: Option<String>,
}

/// What the Meeting tab, the small window and the tray show.
#[derive(Debug, Clone, Serialize)]
pub struct MeetingStatus {
    pub recording: bool,
    /// The devices are open and the levels live: a recording, or the level
    /// test that runs while the Meeting tab is on show
    pub listening: bool,
    pub seconds: f64,
    pub sources: [SourceView; SOURCES],
    /// False where the system cannot record what it plays (not Windows)
    pub can_record_output: bool,
    pub keep_audio: bool,
    /// A server address and an API key are set
    pub configured: bool,
    /// Whether the key may add recordings to the account, once the server
    /// has said so. None: not asked yet, or the server could not be reached.
    pub key_can_record: Option<bool>,
    pub waiting: Vec<Waiting>,
    /// The recording being sent right now
    pub sending: Option<String>,
    pub message: Option<String>,
    pub is_error: bool,
    /// The shortcut that starts and stops a recording; empty = none
    pub hotkey: String,
    /// False when another application owns that shortcut
    pub hotkey_active: bool,
}

struct Inner {
    dir: PathBuf,
    recording: Option<Session>,
    /// Levels only, while the Meeting tab is on show and nothing is recorded
    test: Option<Session>,
    /// The Meeting tab is on show: its levels are wanted
    watched: bool,
    waiting: Vec<Waiting>,
    sending: Option<String>,
    message: Option<String>,
    is_error: bool,
    key_can_record: Option<bool>,
    /// The task that refreshes the window is running
    refreshing: bool,
}

impl Inner {
    fn note(&mut self, message: impl Into<String>, is_error: bool) {
        self.message = Some(message.into());
        self.is_error = is_error;
    }

    fn snapshot(&self) -> Option<Snapshot> {
        self.recording
            .as_ref()
            .or(self.test.as_ref())
            .map(Session::snapshot)
    }
}

pub struct Meetings {
    inner: Mutex<Inner>,
    devices: Arc<SystemDevices>,
}

/// The recordings left in `dir` by earlier runs, oldest first.
fn left_behind(dir: &Path) -> Vec<Waiting> {
    let mut found: Vec<Waiting> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some(EXTENSION) {
                return None;
            }
            Some(waiting(&path))
        })
        .collect();
    found.sort_by(|a, b| a.file.cmp(&b.file));
    found
}

fn waiting(path: &Path) -> Waiting {
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    Waiting {
        file: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        megabytes: (bytes as f64 / 1_048_576.0 * 10.0).round() / 10.0,
        error: None,
    }
}

/// "Meeting-2026-12-09-140502.flac": the name the transcript gets on the server.
fn file_name(now: chrono::DateTime<chrono::Local>) -> String {
    format!("Meeting-{}.{EXTENSION}", now.format("%Y-%m-%d-%H%M%S"))
}

/// A name from the window is only ever one of the recordings in the folder.
fn is_plain_name(file: &str) -> bool {
    !file.is_empty()
        && !file.contains(['/', '\\', ':'])
        && file != "."
        && file != ".."
        && file.ends_with(&format!(".{EXTENSION}"))
}

impl Meetings {
    pub fn new(config_dir: &Path) -> Self {
        let dir = config_dir.join(FOLDER);
        let waiting = left_behind(&dir);
        Self {
            inner: Mutex::new(Inner {
                dir,
                recording: None,
                test: None,
                watched: false,
                waiting,
                sending: None,
                message: None,
                is_error: false,
                key_can_record: None,
                refreshing: false,
            }),
            devices: Arc::new(SystemDevices::default()),
        }
    }

    pub fn is_recording(&self) -> bool {
        self.inner.lock().unwrap().recording.is_some()
    }
}

fn meetings(app: &AppHandle) -> tauri::State<'_, Meetings> {
    app.state::<Meetings>()
}

fn preferred(app: &AppHandle) -> [String; SOURCES] {
    let settings = app.state::<Controller>().settings();
    meetings(app)
        .devices
        .set_choice(settings.microphone_choice());
    let mut preferred: [String; SOURCES] = Default::default();
    preferred[OTHERS] = settings.meeting_output;
    preferred[ME] = settings.meeting_microphone;
    preferred
}

/// The list of microphones was changed: it holds for a recording in
/// progress too.
pub fn microphones_changed(app: &AppHandle) {
    let choice = app.state::<Controller>().settings().microphone_choice();
    meetings(app).devices.set_choice(choice);
}

/// The folder of the recordings.
pub fn folder(app: &AppHandle) -> PathBuf {
    meetings(app).inner.lock().unwrap().dir.clone()
}

pub fn status(app: &AppHandle) -> MeetingStatus {
    let controller = app.state::<Controller>();
    let settings = controller.settings();
    let configured = controller.status().configured;
    let state = meetings(app);
    let inner = state.inner.lock().unwrap();
    let snapshot = inner.snapshot();
    let listening = snapshot.is_some();
    let mut snapshot = snapshot.unwrap_or_default();
    if !listening {
        // No device is open: show what would be used
        snapshot.sources[OTHERS].preferred = settings.meeting_output.clone();
        snapshot.sources[ME].preferred = settings.meeting_microphone.clone();
    }
    MeetingStatus {
        recording: inner.recording.is_some(),
        listening,
        seconds: if inner.recording.is_some() {
            snapshot.seconds
        } else {
            0.0
        },
        sources: snapshot.sources,
        can_record_output: capture::can_record_output(),
        keep_audio: settings.meeting_keep_audio,
        configured,
        key_can_record: inner.key_can_record,
        waiting: inner.waiting.clone(),
        sending: inner.sending.clone(),
        message: inner.message.clone(),
        is_error: inner.is_error,
        hotkey_active: controller.hotkeys_active()[hotkey::MEETING],
        hotkey: settings.meeting_hotkey,
    }
}

/// Tell the windows and the tray what the state is.
pub fn publish(app: &AppHandle) {
    let status = status(app);
    tray::refresh_meeting(app, status.recording);
    let _ = app.emit("meeting", status);
}

/// Keep the window up to date while devices are open, and end a recording
/// that has to end by itself.
fn keep_refreshing(app: &AppHandle) {
    {
        let state = meetings(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.refreshing {
            return;
        }
        inner.refreshing = true;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(REFRESH).await;
            let (active, ended, too_long) = {
                let state = meetings(&app);
                let mut inner = state.inner.lock().unwrap();
                let active = inner.recording.is_some() || inner.test.is_some();
                if !active {
                    inner.refreshing = false;
                }
                let ended = inner.recording.as_ref().is_some_and(Session::is_over);
                let too_long = inner
                    .recording
                    .as_ref()
                    .is_some_and(|s| s.snapshot().seconds > MAX_SECONDS);
                (active, ended, too_long)
            };
            if !active {
                break;
            }
            if ended || too_long {
                stop(&app);
            } else {
                let _ = app.emit("meeting", status(&app));
            }
        }
    });
}

/// The button of the small window, the shortcut, the tray entry and the
/// button of the Meeting tab.
pub fn toggle(app: &AppHandle) {
    if meetings(app).is_recording() {
        stop(app);
    } else {
        start(app);
    }
}

pub fn start(app: &AppHandle) {
    let state = meetings(app);
    let preferred = preferred(app);
    let started = {
        let mut inner = state.inner.lock().unwrap();
        if inner.recording.is_some() {
            return;
        }
        // The level test lets go of the devices
        inner.test = None;
        let started = std::fs::create_dir_all(&inner.dir)
            .map_err(|e| format!("Could not create {}: {e}", inner.dir.display()))
            .and_then(|()| {
                let path = inner.dir.join(file_name(chrono::Local::now()));
                Session::start(state.devices.clone(), preferred, Some(path))
            });
        match started {
            Ok(session) => {
                diag!("meeting: recording started");
                inner.recording = Some(session);
                inner.message = None;
                inner.is_error = false;
            }
            Err(error) => {
                diag!("meeting: could not start ({error})");
                inner.note(error, true);
            }
        }
        inner.recording.is_some()
    };
    if started {
        // A recording that starts is on screen, however it was started: the
        // small window shows the time and the levels, and stops it in a click
        widget::on_screen(app);
    }
    publish(app);
    keep_refreshing(app);
}

pub fn stop(app: &AppHandle) {
    let state = meetings(app);
    let Some(session) = state.inner.lock().unwrap().recording.take() else {
        return;
    };
    publish(app);
    widget::news(app);
    let app = app.clone();
    // Finishing the file waits for the recording thread: not on the UI thread
    tauri::async_runtime::spawn_blocking(move || {
        let finished = session.stop();
        {
            let state = meetings(&app);
            let mut inner = state.inner.lock().unwrap();
            match finished {
                Ok(done) => {
                    diag!("meeting: recording stopped after {:.0} s", done.seconds);
                    let path = done.path.expect("a recording has a file");
                    if done.seconds < MIN_SECONDS {
                        let _ = std::fs::remove_file(&path);
                        inner.note("Too short: nothing was kept", false);
                    } else {
                        inner.waiting.push(waiting(&path));
                        inner.message = None;
                        inner.is_error = false;
                    }
                }
                Err(error) => {
                    diag!("meeting: recording ended with an error ({error})");
                    // What reached the disk before the error still plays
                    inner.waiting = left_behind(&inner.dir);
                    inner.note(format!("The recording stopped: {error}"), true);
                }
            }
        }
        listen_if_wanted(&app);
        publish(&app);
        widget::news(&app);
        send_next(&app);
    });
}

/// Start the level test when the Meeting tab is on show and nothing is
/// recorded.
fn listen_if_wanted(app: &AppHandle) {
    let state = meetings(app);
    let preferred = preferred(app);
    {
        let mut inner = state.inner.lock().unwrap();
        if !inner.watched || inner.recording.is_some() || inner.test.is_some() {
            return;
        }
        match Session::start(state.devices.clone(), preferred, None) {
            Ok(session) => inner.test = Some(session),
            Err(error) => inner.note(error, true),
        }
    }
    keep_refreshing(app);
}

/// The Meeting tab came on show, or went away (another tab, the window
/// closed or minimised).
pub fn watch(app: &AppHandle, watched: bool) {
    {
        let state = meetings(app);
        let mut inner = state.inner.lock().unwrap();
        if inner.watched == watched {
            return;
        }
        inner.watched = watched;
        if !watched {
            // Nobody looks at the levels: the microphone is let go of
            inner.test = None;
        }
    }
    if watched {
        listen_if_wanted(app);
        check_key(app);
    }
    publish(app);
}

/// Change the shortcut that starts and stops a recording. Empty: none.
/// Nothing changes when the combination cannot be had.
pub fn set_hotkey(app: &AppHandle, text: &str) -> Result<(), String> {
    let controller = app.state::<Controller>();
    let previous = controller.settings();
    let mut settings = previous.clone();
    settings.meeting_hotkey = text.trim().to_string();
    hotkey::apply(app, &previous, &settings)?;
    let wanted = settings.meeting_hotkey.clone();
    if let Err(error) = controller.update_settings(|s| s.meeting_hotkey = wanted) {
        let _ = hotkey::apply(app, &settings, &previous);
        return Err(error);
    }
    publish(app);
    Ok(())
}

/// Ask the server what the saved key may do, so that a key made for
/// dictation only is known before an hour of meeting is recorded with it.
fn check_key(app: &AppHandle) {
    let controller = app.state::<Controller>();
    let client = ApiClient::new(
        &controller.settings().server_url,
        &controller.api_key().unwrap_or_default(),
    );
    let Ok(client) = client else {
        meetings(app).inner.lock().unwrap().key_can_record = None;
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // Unreachable server: nothing is known, and nothing is said
        let allowed = client
            .identity()
            .await
            .ok()
            .map(|identity| identity.scopes.iter().any(|scope| scope == SCOPE_RECORD));
        meetings(&app).inner.lock().unwrap().key_can_record = allowed;
        publish(&app);
    });
}

/// Record `source` from another device from now on, also in the middle of a
/// recording. Empty: the default device of the system.
pub fn use_device(app: &AppHandle, source: usize, preferred: String) {
    if source >= SOURCES {
        return;
    }
    let preferred = preferred.trim().to_string();
    let saved = app.state::<Controller>().update_settings(|settings| {
        if source == OTHERS {
            settings.meeting_output = preferred.clone();
        } else {
            settings.meeting_microphone = preferred.clone();
        }
    });
    {
        let state = meetings(app);
        let mut inner = state.inner.lock().unwrap();
        if let Err(error) = saved {
            inner.note(error, true);
        }
        if let Some(session) = inner.recording.as_ref().or(inner.test.as_ref()) {
            diag!("meeting: source {source} moved to another device by the user");
            session.use_device(source, preferred);
        }
    }
    publish(app);
}

pub fn set_keep_audio(app: &AppHandle, keep: bool) {
    let saved = app
        .state::<Controller>()
        .update_settings(|settings| settings.meeting_keep_audio = keep);
    if let Err(error) = saved {
        meetings(app).inner.lock().unwrap().note(error, true);
    }
    publish(app);
}

/// Send the oldest recording that has not failed yet, then the next one.
pub fn send_next(app: &AppHandle) {
    let controller = app.state::<Controller>();
    let settings = controller.settings();
    let state = meetings(app);
    let (path, file) = {
        let mut inner = state.inner.lock().unwrap();
        if inner.sending.is_some() || inner.recording.is_some() {
            // One at a time, and not while the line carries a meeting
            return;
        }
        let Some(next) = inner.waiting.iter().find(|w| w.error.is_none()).cloned() else {
            return;
        };
        inner.sending = Some(next.file.clone());
        (inner.dir.join(&next.file), next.file)
    };
    let client = ApiClient::new(
        &settings.server_url,
        &controller.api_key().unwrap_or_default(),
    );
    publish(app);

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let sent = match client {
            Ok(client) => client
                .queue_recording(&path, &settings.language, settings.meeting_keep_audio)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string()),
            Err(error) => Err(error.to_string()),
        };
        {
            let state = meetings(&app);
            let mut inner = state.inner.lock().unwrap();
            inner.sending = None;
            match sent {
                Ok(()) => {
                    diag!("meeting: a recording was sent");
                    let _ = std::fs::remove_file(&path);
                    inner.waiting.retain(|w| w.file != file);
                    inner.key_can_record = Some(true);
                    inner.note("Sent to OpenHiNotes: it is being transcribed", false);
                }
                Err(error) => {
                    diag!("meeting: a recording could not be sent");
                    if let Some(entry) = inner.waiting.iter_mut().find(|w| w.file == file) {
                        entry.error = Some(error.clone());
                    }
                    inner.note(format!("Not sent, kept on this computer: {error}"), true);
                }
            }
        }
        publish(&app);
        widget::news(&app);
        send_next(&app);
    });
}

/// The app is closing: finish the file of a recording in progress, so that it
/// is whole. It is sent the next time the app starts.
pub fn shutdown(app: &AppHandle) {
    // An app that stops before it finished starting has nothing to finish
    let Some(state) = app.try_state::<Meetings>() else {
        return;
    };
    let mut inner = state.inner.lock().unwrap();
    inner.test = None;
    if let Some(session) = inner.recording.take() {
        let _ = session.stop();
    }
}

/// Try again the recordings that could not be sent.
pub fn send_again(app: &AppHandle) {
    {
        let state = meetings(app);
        let mut inner = state.inner.lock().unwrap();
        for entry in &mut inner.waiting {
            entry.error = None;
        }
        inner.message = None;
        inner.is_error = false;
    }
    publish(app);
    send_next(app);
}

/// Delete a recording that was never sent.
pub fn discard(app: &AppHandle, file: &str) {
    {
        let state = meetings(app);
        let mut inner = state.inner.lock().unwrap();
        let listed = inner.waiting.iter().any(|w| w.file == file);
        if !listed || !is_plain_name(file) || inner.sending.as_deref() == Some(file) {
            return;
        }
        match std::fs::remove_file(inner.dir.join(file)) {
            Ok(()) => inner.waiting.retain(|w| w.file != file),
            Err(error) => inner.note(format!("Could not delete {file}: {error}"), true),
        }
    }
    publish(app);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn a_recording_is_named_after_the_local_time_it_started() {
        let at = chrono::Local
            .with_ymd_and_hms(2026, 12, 9, 14, 5, 2)
            .unwrap();
        assert_eq!(file_name(at), "Meeting-2026-12-09-140502.flac");
    }

    #[test]
    fn only_a_recording_of_the_folder_can_be_named_from_the_window() {
        assert!(is_plain_name("Meeting-2026-12-09-140502.flac"));
        for name in [
            "",
            "..",
            "../settings.json",
            "..\\settings.json",
            "C:\\Users\\me\\notes.flac",
            "meetings/Meeting.flac",
            "settings.json",
        ] {
            assert!(!is_plain_name(name), "{name}");
        }
    }

    #[test]
    fn recordings_left_by_an_earlier_run_are_found_again() {
        let dir = std::env::temp_dir().join(format!("ohn-meetings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("Meeting-2026-12-09-150000.flac"),
            vec![0u8; 2_621_440],
        )
        .unwrap();
        std::fs::write(dir.join("Meeting-2026-12-08-090000.flac"), b"fLaC").unwrap();
        std::fs::write(dir.join("notes.txt"), b"not a recording").unwrap();
        let found = left_behind(&dir);
        assert_eq!(
            found.iter().map(|w| w.file.as_str()).collect::<Vec<_>>(),
            vec![
                "Meeting-2026-12-08-090000.flac",
                "Meeting-2026-12-09-150000.flac"
            ],
            "oldest first"
        );
        assert_eq!(found[1].megabytes, 2.5);
        assert!(found.iter().all(|w| w.error.is_none()));
        // No folder yet: no recording, and no error
        assert!(left_behind(&dir.join("nothing-here")).is_empty());
    }
}
