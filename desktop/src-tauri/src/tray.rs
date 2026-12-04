//! The icon in the notification area, its menu, and the two windows.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    include_image, AppHandle, Manager, PhysicalPosition, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::config::{OutputMode, TrayClick, Trigger};
use crate::controller::{self, Controller, Phase, Status};
use crate::inject;

pub const WIDGET: &str = "widget";
pub const SETTINGS: &str = "settings";
const TRAY: &str = "main";

const ICON_IDLE: Image<'static> = include_image!("icons/tray-idle.png");
const ICON_RECORDING: Image<'static> = include_image!("icons/tray-recording.png");
const ICON_BUSY: Image<'static> = include_image!("icons/tray-busy.png");

/// Set while the settings window is being created, so a second click during
/// that time does not start a second one.
static SETTINGS_OPENING: AtomicBool = AtomicBool::new(false);

/// The menu item whose label follows the state ("Start dictation" / "Stop").
struct TrayMenu {
    dictate: MenuItem<tauri::Wry>,
    retry: MenuItem<tauri::Wry>,
    copy: MenuItem<tauri::Wry>,
    widget: MenuItem<tauri::Wry>,
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let dictate = MenuItem::with_id(app, "dictate", "Start dictation", true, None::<&str>)?;
    let retry = MenuItem::with_id(
        app,
        "retry",
        "Send the kept recording again",
        false,
        None::<&str>,
    )?;
    let copy = MenuItem::with_id(app, "copy", "Copy the last dictation", false, None::<&str>)?;
    let widget = MenuItem::with_id(app, "widget", "Hide the window", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &dictate, &retry, &copy, &widget, &settings, &separator, &quit,
        ],
    )?;

    TrayIconBuilder::with_id(TRAY)
        .icon(ICON_IDLE)
        .tooltip("OpenHiNotes Dictation")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "dictate" => controller::toggle(app, Trigger::Main),
            "retry" => controller::retry(app),
            "copy" => {
                if let Some(text) = app.state::<Controller>().last_text() {
                    let _ = inject::deliver(&text, OutputMode::Clipboard, false);
                }
            }
            "widget" => toggle_widget(app),
            "settings" => open_settings(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                match app.state::<Controller>().settings().tray_click {
                    TrayClick::Widget => toggle_widget(app),
                    TrayClick::Dictate => controller::toggle(app, Trigger::Main),
                }
            }
        })
        .build(app)?;

    app.manage(TrayMenu {
        dictate,
        retry,
        copy,
        widget,
    });
    Ok(())
}

/// Bring the icon, its tooltip and its menu in line with the state.
pub fn refresh(app: &AppHandle, status: &Status) {
    let (icon, tooltip, action) = match status.phase {
        Phase::Idle => (ICON_IDLE, "OpenHiNotes Dictation", "Start dictation"),
        Phase::Recording => (
            ICON_RECORDING,
            "OpenHiNotes Dictation: recording",
            "Stop and transcribe",
        ),
        Phase::Transcribing => (ICON_BUSY, "OpenHiNotes Dictation: transcribing", "Cancel"),
    };
    if let Some(tray) = app.tray_by_id(TRAY) {
        let _ = tray.set_icon(Some(icon));
        let _ = tray.set_tooltip(Some(tooltip));
    }
    if let Some(menu) = app.try_state::<TrayMenu>() {
        let _ = menu.dictate.set_text(action);
        let _ = menu.copy.set_enabled(status.last_text.is_some());
        let _ = menu
            .retry
            .set_enabled(status.can_retry && status.phase == Phase::Idle);
    }
    refresh_widget_item(app);
}

fn refresh_widget_item(app: &AppHandle) {
    let visible = widget(app)
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false);
    if let Some(menu) = app.try_state::<TrayMenu>() {
        let _ = menu.widget.set_text(if visible {
            "Hide the window"
        } else {
            "Show the window"
        });
    }
}

pub fn widget(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(WIDGET)
}

pub fn show_widget(app: &AppHandle) {
    place_widget(app);
    if let Some(window) = widget(app) {
        let _ = window.show();
        // It may have slipped behind another always-on-top window
        let _ = window.set_always_on_top(true);
    }
    refresh_widget_item(app);
}

pub fn hide_widget(app: &AppHandle) {
    if let Some(window) = widget(app) {
        let _ = window.hide();
    }
    refresh_widget_item(app);
}

pub fn toggle_widget(app: &AppHandle) {
    let visible = widget(app)
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false);
    if visible {
        hide_widget(app);
    } else {
        show_widget(app);
    }
}

/// Put the small window where the user left it, or in the bottom right
/// corner of the main screen, above the taskbar.
pub fn place_widget(app: &AppHandle) {
    let Some(window) = widget(app) else { return };
    let saved = app.state::<Controller>().settings().widget_position;
    let size = window
        .outer_size()
        .map(|s| (s.width as i32, s.height as i32))
        .unwrap_or((320, 64));
    let monitors = window.available_monitors().unwrap_or_default();

    // A saved position only counts if that spot is still on a screen (the
    // second monitor may be gone today)
    let on_a_screen = |(x, y): (i32, i32)| {
        monitors.iter().any(|m| {
            let (p, s) = (m.position(), m.size());
            x + size.0 / 2 >= p.x
                && x + size.0 / 2 < p.x + s.width as i32
                && y >= p.y
                && y + size.1 / 2 < p.y + s.height as i32
        })
    };
    let position = match saved.filter(|&p| on_a_screen(p)) {
        Some(p) => Some(p),
        None => window
            .primary_monitor()
            .ok()
            .flatten()
            .or_else(|| monitors.first().cloned())
            .map(|m| {
                let area = m.work_area();
                let margin = (16.0 * m.scale_factor()) as i32;
                (
                    area.position.x + area.size.width as i32 - size.0 - margin,
                    area.position.y + area.size.height as i32 - size.1 - margin,
                )
            }),
    };
    if let Some((x, y)) = position {
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
}

/// Shows the settings window, creating it on first use.
///
/// The window is built on its own thread. On Windows, building a webview on
/// the main thread (the tray menu handler, a synchronous command) deadlocks
/// the event loop: the window comes up blank and can no longer be closed.
pub fn open_settings(app: &AppHandle) {
    // Being created: it shows up by itself, and is not ready to be handled
    if SETTINGS_OPENING.load(Ordering::SeqCst) {
        return;
    }
    if let Some(window) = app.get_webview_window(SETTINGS) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    if SETTINGS_OPENING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let built =
            WebviewWindowBuilder::new(&app, SETTINGS, WebviewUrl::App("settings.html".into()))
                .title("OpenHiNotes Dictation: settings")
                .inner_size(460.0, 720.0)
                .min_inner_size(420.0, 520.0)
                .resizable(true)
                .maximizable(false)
                .center()
                .build();
        SETTINGS_OPENING.store(false, Ordering::SeqCst);
        if let Err(error) = built {
            eprintln!("Could not open the settings window: {error}");
        }
    });
}
