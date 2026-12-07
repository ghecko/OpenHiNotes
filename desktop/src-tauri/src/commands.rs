//! What the two windows can ask for. The API key only travels from the
//! Settings form to here; it is never sent back to a window.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, PhysicalPosition, State, WebviewWindow};
use tauri_plugin_autostart::ManagerExt;

use crate::api::{self, ApiClient, Identity};
use crate::audio::{self, InputDevice};
use crate::config::{self, BadgePosition, BadgeSize, Settings, Trigger};
use crate::controller::{self, Controller, Phase, Status};
use crate::{badge, hotkey, inject, tray};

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

/// The Settings window is about to record a new shortcut.
#[tauri::command]
pub fn pause_hotkey(app: AppHandle) {
    hotkey::pause(&app);
}

#[tauri::command]
pub fn resume_hotkey(app: AppHandle) {
    let _ = hotkey::resume(&app);
    controller::publish(&app);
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

#[tauri::command]
pub fn open_settings(app: AppHandle) {
    tray::open_settings(&app);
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

/// The drag ended: remember where the window is now.
#[tauri::command]
pub fn widget_moved(window: WebviewWindow, controller: State<'_, Controller>) {
    if let Ok(position) = window.outer_position() {
        controller.set_widget_position((position.x, position.y));
    }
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
    let [hotkey_active, second_hotkey_active, correct_hotkey_active, erase_hotkey_active] =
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
    // The small window's position is not part of the form
    settings.widget_position = previous.widget_position;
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

    controller::publish(&app);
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

#[tauri::command]
pub async fn list_microphones() -> Result<Vec<InputDevice>, String> {
    // Asking Windows for its devices can take a moment: keep it off the UI thread
    tauri::async_runtime::spawn_blocking(audio::list_input_devices)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn quit(app: AppHandle) {
    app.exit(0);
}
