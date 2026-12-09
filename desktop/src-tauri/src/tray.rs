//! The icon in the notification area, its menu, and the windows.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    include_image, AppHandle, Manager, PhysicalPosition, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::config::{OutputMode, TrayClick, Trigger};
use crate::controller::{self, Controller, Phase, Status};
use crate::{history, inject, meeting};

pub const WIDGET: &str = "widget";
pub const SETTINGS: &str = "settings";
pub const MEETING: &str = "meeting";
const TRAY: &str = "main";

const ICON_IDLE: Image<'static> = include_image!("icons/tray-idle.png");
const ICON_RECORDING: Image<'static> = include_image!("icons/tray-recording.png");
const ICON_BUSY: Image<'static> = include_image!("icons/tray-busy.png");

/// Set while the settings window is being created, so a second click during
/// that time does not start a second one.
static SETTINGS_OPENING: AtomicBool = AtomicBool::new(false);
static MEETING_OPENING: AtomicBool = AtomicBool::new(false);

/// Start of the menu ids of the last dictations: "recent-0" is the latest.
const RECENT: &str = "recent-";
const ERASE: &str = "Erase the last dictation";

/// The parts of the menu that follow the state.
struct TrayMenu {
    /// "Start dictation" / "Stop and transcribe" / "Cancel"
    dictate: MenuItem<tauri::Wry>,
    retry: MenuItem<tauri::Wry>,
    /// The last dictations, a click copies one
    recent: Submenu<tauri::Wry>,
    /// One line per dictation that can be kept. Only the first ones are in
    /// the submenu: as many as `shown` has lines.
    lines: Vec<MenuItem<tauri::Wry>>,
    /// What the submenu shows now
    shown: Mutex<Vec<String>>,
    erase: MenuItem<tauri::Wry>,
    correct: MenuItem<tauri::Wry>,
    widget: MenuItem<tauri::Wry>,
    /// "Record a meeting" / "Stop the meeting recording"
    meeting: MenuItem<tauri::Wry>,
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
    // Filled as dictations come in: until then only its last two lines
    let forget = MenuItem::with_id(app, "forget", "Forget them", true, None::<&str>)?;
    let recent = Submenu::with_id_and_items(
        app,
        "recent",
        "Copy a recent dictation",
        false,
        &[&PredefinedMenuItem::separator(app)?, &forget],
    )?;
    let lines = (0..history::CAPACITY)
        .map(|index| MenuItem::with_id(app, format!("{RECENT}{index}"), "", true, None::<&str>))
        .collect::<tauri::Result<Vec<_>>>()?;
    let erase = MenuItem::with_id(app, "erase", ERASE, false, None::<&str>)?;
    let correct = MenuItem::with_id(
        app,
        "correct",
        "Correct the last dictation",
        false,
        None::<&str>,
    )?;
    let widget = MenuItem::with_id(app, "widget", "Hide the window", true, None::<&str>)?;
    let record = MenuItem::with_id(app, "meeting", RECORD_MEETING, true, None::<&str>)?;
    let meeting_window = MenuItem::with_id(
        app,
        "meeting-window",
        "Meeting recorder…",
        true,
        None::<&str>,
    )?;
    let meeting_separator = PredefinedMenuItem::separator(app)?;
    let settings = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &dictate,
            &retry,
            &recent,
            &correct,
            &erase,
            &meeting_separator,
            &record,
            &meeting_window,
            &separator,
            &widget,
            &settings,
            &quit,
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
            "erase" => controller::erase_last(app),
            "correct" => controller::correct_last(app),
            "forget" => {
                app.state::<Controller>().forget_recent();
                controller::publish(app);
            }
            "widget" => toggle_widget(app),
            "settings" => open_settings(app),
            "meeting" => meeting::toggle(app),
            "meeting-window" => open_meeting(app),
            "quit" => app.exit(0),
            id => {
                let index = id.strip_prefix(RECENT).and_then(|n| n.parse().ok());
                let text = index.and_then(|index| app.state::<Controller>().recent_text(index));
                if let Some(text) = text {
                    let _ = inject::deliver(&text, OutputMode::Clipboard, false);
                }
            }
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
        recent,
        lines,
        shown: Mutex::new(Vec::new()),
        erase,
        correct,
        widget,
        meeting: record,
    });
    Ok(())
}

const RECORD_MEETING: &str = "Record a meeting";

/// Bring the icon and the menu in line with whether a meeting is recorded.
pub fn refresh_meeting(app: &AppHandle, recording: bool) {
    if let Some(menu) = app.try_state::<TrayMenu>() {
        let _ = menu.meeting.set_text(if recording {
            "Stop the meeting recording"
        } else {
            RECORD_MEETING
        });
    }
    refresh_icon(app, &app.state::<Controller>().status());
}

/// The icon and its tooltip: a dictation in progress comes first, then a
/// meeting being recorded.
fn refresh_icon(app: &AppHandle, status: &Status) {
    let meeting = app
        .try_state::<meeting::Meetings>()
        .is_some_and(|meetings| meetings.is_recording());
    let (icon, tooltip) = match status.phase {
        Phase::Idle if meeting => (ICON_RECORDING, "OpenHiNotes Dictation: recording a meeting"),
        Phase::Idle => (ICON_IDLE, "OpenHiNotes Dictation"),
        Phase::Recording => (ICON_RECORDING, "OpenHiNotes Dictation: recording"),
        Phase::Transcribing if status.correcting => {
            (ICON_BUSY, "OpenHiNotes Dictation: correcting")
        }
        Phase::Transcribing => (ICON_BUSY, "OpenHiNotes Dictation: transcribing"),
    };
    if let Some(tray) = app.tray_by_id(TRAY) {
        let _ = tray.set_icon(Some(icon));
        let _ = tray.set_tooltip(Some(tooltip));
    }
}

/// Bring the icon, its tooltip and its menu in line with the state.
pub fn refresh(app: &AppHandle, status: &Status) {
    let action = match status.phase {
        Phase::Idle => "Start dictation",
        Phase::Recording => "Stop and transcribe",
        Phase::Transcribing => "Cancel",
    };
    refresh_icon(app, status);
    if let Some(menu) = app.try_state::<TrayMenu>() {
        let _ = menu.dictate.set_text(action);
        let _ = menu
            .retry
            .set_enabled(status.can_retry && status.phase == Phase::Idle);
        let _ = menu.erase.set_text(match status.erasable {
            Some(1) => format!("{ERASE} (1 character)"),
            Some(count) => format!("{ERASE} ({count} characters)"),
            None => ERASE.to_string(),
        });
        let _ = menu.erase.set_enabled(status.erasable.is_some());
        let _ = menu.correct.set_enabled(status.correctable);
    }
    refresh_recent(app);
    refresh_widget_item(app);
}

/// Bring the submenu of the last dictations in line with what is kept.
///
/// Done on the main thread, which reads the list when its turn comes: two
/// dictations ending close to each other cannot leave the menu on the older
/// list, and no lock is held by a thread that waits for the main one.
fn refresh_recent(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(menu) = handle.try_state::<TrayMenu>() {
            show_recent(&menu, handle.state::<Controller>().recent_labels());
        }
    });
}

fn show_recent(menu: &TrayMenu, labels: Vec<String>) {
    let mut shown = menu.shown.lock().unwrap();
    if *shown == labels {
        return;
    }
    for (line, label) in menu.lines.iter().zip(&labels) {
        let _ = line.set_text(label);
    }
    // The lines sit above the separator and "Forget them", in order: add or
    // take away at the end of them
    let wanted = labels.len().min(menu.lines.len());
    let mut count = shown.len();
    while count < wanted && menu.recent.insert(&menu.lines[count], count).is_ok() {
        count += 1;
    }
    while count > wanted && menu.recent.remove(&menu.lines[count - 1]).is_ok() {
        count -= 1;
    }
    let _ = menu.recent.set_enabled(count > 0);
    *shown = labels;
    shown.truncate(count);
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

/// Shows the meeting window, creating it on first use (on its own thread,
/// for the reason given above `open_settings`).
pub fn open_meeting(app: &AppHandle) {
    if MEETING_OPENING.load(Ordering::SeqCst) {
        return;
    }
    if let Some(window) = app.get_webview_window(MEETING) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    if MEETING_OPENING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let built =
            WebviewWindowBuilder::new(&app, MEETING, WebviewUrl::App("meeting.html".into()))
                .title("OpenHiNotes: meeting recorder")
                .inner_size(460.0, 660.0)
                .min_inner_size(400.0, 420.0)
                .resizable(true)
                .maximizable(false)
                .center()
                .build();
        MEETING_OPENING.store(false, Ordering::SeqCst);
        if let Err(error) = built {
            eprintln!("Could not open the meeting window: {error}");
        }
    });
}
