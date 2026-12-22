//! What the windows can ask for. The API key only travels from the
//! Settings form to here; it is never sent back to a window.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, PhysicalPosition, State, WebviewWindow};
use tauri_plugin_autostart::ManagerExt;

use crate::api::{self, ApiClient, Identity};
use crate::audio;
use crate::config::{self, BadgePosition, BadgeSize, Settings, Trigger};
use crate::controller::{self, Controller, Phase, Status};
use crate::meeting::capture::DeviceInfo;
use crate::meeting::session::{ME, OTHERS};
use crate::meeting::{self, MeetingStatus};
use crate::microphones::{self, Choice, Overview};
use crate::{badge, hotkey, inject, tray, widget};

#[tauri::command]
pub fn get_status(controller: State<'_, Controller>) -> Status {
    controller.status()
}

#[tauri::command]
pub fn toggle_dictation(app: AppHandle) {
    controller::toggle(&app, Trigger::Main);
}

#[tauri::command]
pub fn cancel_dictation(app: AppHandle) {
    controller::cancel(&app);
}

/// Send again the recording whose text never came back.
#[tauri::command]
pub fn retry_dictation(app: AppHandle) {
    controller::retry(&app);
}

/// A field of the window is about to record a new shortcut.
#[tauri::command]
pub fn pause_hotkey(app: AppHandle) {
    hotkey::pause(&app);
}

#[tauri::command]
pub fn resume_hotkey(app: AppHandle) {
    let _ = hotkey::resume(&app);
    controller::publish(&app);
    // The shortcut that records a meeting is among them
    meeting::publish(&app);
}

/// Put the last dictation in the clipboard again.
#[tauri::command]
pub fn copy_last_text(controller: State<'_, Controller>) -> Result<(), String> {
    let text = controller.recent_text(0).ok_or("Nothing to copy yet")?;
    inject::deliver(&text, config::OutputMode::Clipboard, false).map(|_| ())
}

/// Take the last dictation back out of the window it was typed into.
#[tauri::command]
pub fn erase_last_text(app: AppHandle) {
    controller::erase_last(&app);
}

/// Have the last dictation checked against the user's vocabulary.
#[tauri::command]
pub fn correct_last_text(app: AppHandle) {
    controller::correct_last(&app);
}

/// Show the window. `tab`: "meeting", "dictation", "server" or "app";
/// without one it shows the tab it was left on.
#[tauri::command]
pub fn open_settings(app: AppHandle, tab: Option<String>) {
    tray::open_settings(&app, tab.as_deref());
}

/// The tab the window was asked to show, once: its page asks when it loads
/// and when it is told that there is one.
#[tauri::command]
pub fn settings_tab() -> Option<String> {
    tray::wanted_tab()
}

#[tauri::command]
pub fn close_settings(app: AppHandle) {
    if let Some(window) = app.get_webview_window(tray::SETTINGS) {
        let _ = window.close();
    }
}

#[tauri::command]
pub fn hide_widget(app: AppHandle) {
    tray::hide_widget(&app);
}

/// Move the small window by a number of screen pixels (it has no title bar,
/// and a window that never takes the focus cannot use the system's own drag).
#[tauri::command]
pub fn move_widget(window: WebviewWindow, dx: f64, dy: f64) -> Result<(), String> {
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let position = window.outer_position().map_err(|e| e.to_string())?;
    let moved = PhysicalPosition::new(
        position.x + (dx * scale).round() as i32,
        position.y + (dy * scale).round() as i32,
    );
    window.set_position(moved).map_err(|e| e.to_string())
}

/// The drag ended: remember where the window is now. Answers with the end
/// of the bar the microphone is at from here on (a bubble opens towards the
/// middle of the screen).
#[tauri::command]
pub fn widget_moved(
    app: AppHandle,
    window: WebviewWindow,
    _controller: State<'_, Controller>,
) -> widget::Side {
    widget::moved(&app, &window)
}

/// The page of the small window is about to draw the bar out of its bubble
/// (asked before it does), or has drawn it back into the bubble (asked once
/// it has): the window lets the mouse through wherever only the bubble is
/// drawn. Answers with what the window is now: always the bar when the small
/// window is not set to be a bubble.
#[tauri::command]
pub fn widget_fold(
    app: AppHandle,
    _controller: State<'_, Controller>,
    folded: bool,
) -> widget::Shape {
    widget::fold(&app, folded)
}

/// Whether the bar that lives by the tray icon is up, for the page of the
/// small window when it starts: it is told of every coming and going after
/// that.
#[tauri::command]
pub fn widget_presence(app: AppHandle, _controller: State<'_, Controller>) -> widget::Presence {
    widget::presence(&app)
}

/// What the Settings form shows.
#[derive(Serialize)]
pub struct SettingsView {
    settings: Settings,
    /// Start of the saved key ("ohn_AbC123…"), None when there is none
    key_hint: Option<String>,
    /// False when the saved shortcut could not be registered (another
    /// application owns it)
    hotkey_active: bool,
    second_hotkey_active: bool,
    correct_hotkey_active: bool,
    erase_hotkey_active: bool,
    autostart: bool,
    version: &'static str,
}

fn settings_view(app: &AppHandle) -> SettingsView {
    let controller = app.state::<Controller>();
    let [hotkey_active, second_hotkey_active, correct_hotkey_active, erase_hotkey_active, _] =
        controller.hotkeys_active();
    SettingsView {
        settings: controller.settings(),
        key_hint: controller.api_key().as_deref().map(config::key_hint),
        hotkey_active,
        second_hotkey_active,
        correct_hotkey_active,
        erase_hotkey_active,
        autostart: app.autolaunch().is_enabled().unwrap_or(false),
        version: env!("CARGO_PKG_VERSION"),
    }
}

#[tauri::command]
pub fn get_settings(app: AppHandle) -> SettingsView {
    settings_view(&app)
}

#[derive(Deserialize)]
pub struct SettingsForm {
    settings: Settings,
    /// A new key typed in the form; empty or missing keeps the saved one
    #[serde(default)]
    api_key: Option<String>,
    autostart: bool,
}

#[tauri::command]
pub fn save_settings(app: AppHandle, form: SettingsForm) -> Result<SettingsView, String> {
    let controller = app.state::<Controller>();
    let previous = controller.settings();

    let mut settings = form.settings.cleaned();
    // The small window's position is not part of the form, nor is what the
    // Meeting tab sets: there, a change applies at once
    settings.widget_position = previous.widget_position;
    // ... nor the list of microphones, for the same reason
    settings.microphones = previous.microphones.clone();
    settings.microphones_never = previous.microphones_never.clone();
    settings.meeting_output = previous.meeting_output.clone();
    settings.meeting_microphone = previous.meeting_microphone.clone();
    settings.meeting_keep_audio = previous.meeting_keep_audio;
    settings.meeting_hotkey = previous.meeting_hotkey.clone();
    if !settings.server_url.is_empty() {
        settings.server_url = api::normalize_base_url(&settings.server_url)?;
    }
    let new_key = form
        .api_key
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty());
    if let Some(key) = &new_key {
        if !key.starts_with("ohn_") {
            return Err(
                "That does not look like an OpenHiNotes API key (it starts with ohn_)".into(),
            );
        }
    }

    // The shortcuts first: if another application already owns one, nothing is saved
    hotkey::apply(&app, &previous, &settings)?;
    if let Err(error) = controller.apply_settings(settings.clone(), new_key) {
        let _ = hotkey::apply(&app, &settings, &previous);
        return Err(error);
    }

    let autolaunch = app.autolaunch();
    if autolaunch.is_enabled().unwrap_or(false) != form.autostart {
        let changed = if form.autostart {
            autolaunch.enable()
        } else {
            autolaunch.disable()
        };
        changed.map_err(|e| {
            format!("Settings saved, but start with Windows could not be changed: {e}")
        })?;
    }

    // A bar, a bubble, or nothing until the mouse is over the tray icon
    widget::restyle(&app, previous.widget_style);
    controller::publish(&app);
    // The Meeting tab shows whether a server and a key are set
    meeting::publish(&app);
    Ok(settings_view(&app))
}

/// What the mark next to the pointer should draw: asked by its page when it
/// loads, then sent to it as "badge-look" events.
#[tauri::command]
pub fn get_badge_look() -> badge::Drawing {
    badge::drawing()
}

/// The Settings window changed how the mark looks: show it next to the
/// pointer for a moment with these values, saved or not.
#[tauri::command]
pub fn preview_badge(
    app: AppHandle,
    controller: State<'_, Controller>,
    enabled: bool,
    position: BadgePosition,
    size: BadgeSize,
) {
    // A dictation in progress owns the mark
    if controller.status().phase == Phase::Idle {
        badge::preview(&app, enabled, badge::Look { position, size });
    }
}

#[tauri::command]
pub fn forget_api_key(app: AppHandle) -> Result<SettingsView, String> {
    app.state::<Controller>().forget_api_key()?;
    controller::publish(&app);
    Ok(settings_view(&app))
}

#[derive(Serialize)]
pub struct ConnectionCheck {
    identity: Identity,
    server_url: String,
    /// The key travels unencrypted to another machine
    cleartext: bool,
}

/// Check an address and a key before saving them. An empty key means "the
/// one already saved".
#[tauri::command]
pub async fn test_connection(
    controller: State<'_, Controller>,
    server_url: String,
    api_key: Option<String>,
) -> Result<ConnectionCheck, String> {
    let typed = api_key
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty());
    let key = typed.or_else(|| controller.api_key()).unwrap_or_default();
    let client = ApiClient::new(&server_url, &key).map_err(|e| e.to_string())?;
    let identity = client.identity().await.map_err(|e| e.to_string())?;
    if !identity.scopes.iter().any(|s| s == "transcribe") {
        return Err(format!(
            "The key \"{}\" is valid but may not transcribe",
            identity.name
        ));
    }
    Ok(ConnectionCheck {
        identity,
        cleartext: api::is_cleartext_remote(client.base_url()),
        server_url: client.base_url().to_string(),
    })
}

/// What the two lists of the window mean with the microphones that are
/// plugged in right now.
#[tauri::command]
pub async fn microphones_overview(
    order: Vec<String>,
    never: Vec<String>,
) -> Result<Overview, String> {
    // Asking Windows for its devices can take a moment: keep it off the UI thread
    tauri::async_runtime::spawn_blocking(move || {
        let (names, default) = audio::input_names();
        microphones::overview(&Choice { order, never }, &names, default.as_deref())
    })
    .await
    .map_err(|e| e.to_string())
}

/// Change the two lists, at once: the next dictation uses them, and so does
/// a meeting recording in progress.
#[tauri::command]
pub fn set_microphones(
    app: AppHandle,
    order: Vec<String>,
    never: Vec<String>,
) -> Result<(), String> {
    app.state::<Controller>().update_settings(|settings| {
        settings.microphones = config::cleaned_names(order);
        settings.microphones_never = config::cleaned_names(never);
    })?;
    meeting::microphones_changed(&app);
    Ok(())
}

/// Have one of the dictations that did not go through transcribed.
#[tauri::command]
pub fn unsent_send(app: AppHandle, file: String) -> Result<(), String> {
    controller::send_unsent(&app, &file)
}

#[tauri::command]
pub fn unsent_discard(app: AppHandle, file: String) -> Result<(), String> {
    app.state::<Controller>().discard_unsent(&file)?;
    controller::publish(&app);
    Ok(())
}

/// Show a folder of recordings in the file manager: "dictations" or
/// "meetings".
#[tauri::command]
pub fn open_folder(app: AppHandle, which: String) -> Result<(), String> {
    let folder = match which.as_str() {
        "dictations" => app.state::<Controller>().unsent_folder(),
        "meetings" => meeting::folder(&app),
        _ => return Err("No such folder".into()),
    };
    let failed = |e: std::io::Error| format!("Could not open {}: {e}", folder.display());
    std::fs::create_dir_all(&folder).map_err(failed)?;
    let manager = if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    std::process::Command::new(manager)
        .arg(&folder)
        .spawn()
        .map(|_| ())
        .map_err(failed)
}

/// The small window asks when it loads, and it can load before the app has
/// finished starting: its window is created first, and on Windows creating
/// the next one lets its requests through. The two states are arguments so
/// that such a request is refused instead of stopping the app; the page asks
/// again a moment later.
#[tauri::command]
pub fn meeting_status(
    app: AppHandle,
    _controller: State<'_, Controller>,
    _meetings: State<'_, meeting::Meetings>,
) -> MeetingStatus {
    meeting::status(&app)
}

/// The Meeting tab is on show (its levels are wanted) or no longer is.
#[tauri::command]
pub fn meeting_watch(app: AppHandle, watched: bool) {
    meeting::watch(&app, watched);
}

/// The shortcut that starts and stops a recording, applied at once.
#[tauri::command]
pub fn meeting_set_hotkey(app: AppHandle, hotkey: String) -> Result<(), String> {
    meeting::set_hotkey(&app, &hotkey)
}

#[tauri::command]
pub fn meeting_toggle(app: AppHandle) {
    meeting::toggle(&app);
}

/// What each source can be recorded from right now.
#[derive(Serialize)]
pub struct MeetingDevices {
    output: Vec<DeviceInfo>,
    microphone: Vec<DeviceInfo>,
}

#[tauri::command]
pub async fn meeting_devices() -> Result<MeetingDevices, String> {
    tauri::async_runtime::spawn_blocking(|| MeetingDevices {
        output: meeting::capture::list(OTHERS),
        microphone: meeting::capture::list(ME),
    })
    .await
    .map_err(|e| e.to_string())
}

/// `source`: "output" or "microphone". `device` empty: the system's default.
#[tauri::command]
pub fn meeting_use_device(app: AppHandle, source: String, device: String) {
    let source = if source == "output" { OTHERS } else { ME };
    meeting::use_device(&app, source, device);
}

#[tauri::command]
pub fn meeting_keep_audio(app: AppHandle, keep: bool) {
    meeting::set_keep_audio(&app, keep);
}

#[tauri::command]
pub fn meeting_send_again(app: AppHandle) {
    meeting::send_again(&app);
}

#[tauri::command]
pub fn meeting_discard(app: AppHandle, file: String) {
    meeting::discard(&app, &file);
}

#[tauri::command]
pub fn quit(app: AppHandle) {
    app.exit(0);
}
