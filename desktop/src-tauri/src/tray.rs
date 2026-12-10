//! The icon in the notification area, its menu, and the windows.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    include_image, AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

use crate::config::{OutputMode, TrayClick, Trigger, WidgetStyle};
use crate::controller::{self, Controller, Phase, Status};
use crate::{history, inject, meeting, widget};

pub const WIDGET: &str = "widget";
/// The window with the tabs: Meeting, Dictation, Server, App
pub const SETTINGS: &str = "settings";
pub const TRAY: &str = "main";

// A microphone is a dictation: dark when idle, red while recording, amber
// while its text is on its way. Two people on red are a meeting being
// recorded; a dictation in the middle of one keeps its microphone and gains
// a recording dot in the corner.
const ICON_IDLE: Image<'static> = include_image!("icons/tray-idle.png");
const ICON_RECORDING: Image<'static> = include_image!("icons/tray-recording.png");
const ICON_BUSY: Image<'static> = include_image!("icons/tray-busy.png");
const ICON_MEETING: Image<'static> = include_image!("icons/tray-meeting.png");
const ICON_RECORDING_MEETING: Image<'static> = include_image!("icons/tray-recording-meeting.png");
const ICON_BUSY_MEETING: Image<'static> = include_image!("icons/tray-busy-meeting.png");

/// Set while the window is being created, so a second click during that
/// time does not start a second one.
static SETTINGS_OPENING: AtomicBool = AtomicBool::new(false);
/// The tab the window was asked to show and has not shown yet.
static WANTED_TAB: Mutex<Option<String>> = Mutex::new(None);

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
            "settings" => open_settings(app, None),
            "meeting" => meeting::toggle(app),
            "meeting-window" => open_settings(app, Some("meeting")),
            "quit" => app.exit(0),
            id => {
                let index = id.strip_prefix(RECENT).and_then(|n| n.parse().ok());
                let text = index.and_then(|index| app.state::<Controller>().recent_text(index));
                if let Some(text) = text {
                    let _ = inject::deliver(&text, OutputMode::Clipboard, false);
                }
            }
        })
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => {
                let app = tray.app_handle();
                let settings = app.state::<Controller>().settings();
                if settings.widget_style == WidgetStyle::Hover {
                    // The bar lives in the icon: a click brings it out like
                    // the mouse staying on it does (and is the way to it
                    // where the system does not say that the mouse is there)
                    widget::peek(app, widget::GLANCE);
                    return;
                }
                match settings.tray_click {
                    TrayClick::Widget => toggle_widget(app),
                    TrayClick::Dictate => controller::toggle(app, Trigger::Main),
                }
            }
            // The mouse is over the icon: with the small window set to come
            // up for that, it does (Windows and macOS say so, Linux does not)
            TrayIconEvent::Enter { rect, .. } => {
                let position = rect.position.to_physical::<i32>(1.0);
                let size = rect.size.to_physical::<u32>(1.0);
                widget::tray_entered(
                    tray.app_handle(),
                    widget::Rect {
                        x: position.x,
                        y: position.y,
                        width: size.width as i32,
                        height: size.height as i32,
                    },
                );
            }
            _ => {}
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

/// One of the six icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Icon {
    Idle,
    Recording,
    Busy,
    Meeting,
    RecordingMeeting,
    BusyMeeting,
}

/// The icon and the tooltip for what the app is doing: a dictation, the
/// recording of a meeting, or both at once.
fn icon_for(phase: Phase, correcting: bool, meeting: bool) -> (Icon, &'static str) {
    match (phase, meeting) {
        (Phase::Idle, false) => (Icon::Idle, "OpenHiNotes Dictation"),
        (Phase::Idle, true) => (Icon::Meeting, "OpenHiNotes Dictation: recording a meeting"),
        (Phase::Recording, false) => (Icon::Recording, "OpenHiNotes Dictation: recording"),
        (Phase::Recording, true) => (
            Icon::RecordingMeeting,
            "OpenHiNotes Dictation: dictating, and recording a meeting",
        ),
        (Phase::Transcribing, false) if correcting => {
            (Icon::Busy, "OpenHiNotes Dictation: correcting")
        }
        (Phase::Transcribing, false) => (Icon::Busy, "OpenHiNotes Dictation: transcribing"),
        (Phase::Transcribing, true) if correcting => (
            Icon::BusyMeeting,
            "OpenHiNotes Dictation: correcting, and recording a meeting",
        ),
        (Phase::Transcribing, true) => (
            Icon::BusyMeeting,
            "OpenHiNotes Dictation: transcribing, and recording a meeting",
        ),
    }
}

fn refresh_icon(app: &AppHandle, status: &Status) {
    let meeting = app
        .try_state::<meeting::Meetings>()
        .is_some_and(|meetings| meetings.is_recording());
    let (icon, tooltip) = icon_for(status.phase, status.correcting, meeting);
    let image = match icon {
        Icon::Idle => ICON_IDLE,
        Icon::Recording => ICON_RECORDING,
        Icon::Busy => ICON_BUSY,
        Icon::Meeting => ICON_MEETING,
        Icon::RecordingMeeting => ICON_RECORDING_MEETING,
        Icon::BusyMeeting => ICON_BUSY_MEETING,
    };
    // Where the small window comes up when the mouse is over the icon, the
    // tooltip of the system would come up too, on top of it
    let tooltip = (status.widget_style != WidgetStyle::Hover).then_some(tooltip);
    if let Some(tray) = app.tray_by_id(TRAY) {
        let _ = tray.set_icon(Some(image));
        let _ = tray.set_tooltip(tooltip);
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

pub fn refresh_widget_item(app: &AppHandle) {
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

/// Show the small window: where and how depends on its style (a bar or a
/// bubble where it was left, or the bar next to the tray icon for a moment).
pub fn show_widget(app: &AppHandle) {
    widget::show_now(app);
}

pub fn hide_widget(app: &AppHandle) {
    widget::hide_now(app);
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

/// The tab the window was asked to show, handed over once.
pub fn wanted_tab() -> Option<String> {
    WANTED_TAB.lock().unwrap().take()
}

/// Shows the window with the tabs, creating it on first use. `tab`: the one
/// to show ("meeting", "dictation", "server", "app"); None leaves it on the
/// tab it was left on.
///
/// The window is built on its own thread. On Windows, building a webview on
/// the main thread (the tray menu handler, a synchronous command) deadlocks
/// the event loop: the window comes up blank and can no longer be closed.
pub fn open_settings(app: &AppHandle, tab: Option<&str>) {
    if let Some(tab) = tab {
        // Kept until the page asks for it: when it loads, or when it is told
        // below that there is one
        *WANTED_TAB.lock().unwrap() = Some(tab.to_string());
    }
    // Being created: it shows up by itself, and is not ready to be handled
    if SETTINGS_OPENING.load(Ordering::SeqCst) {
        return;
    }
    if let Some(window) = app.get_webview_window(SETTINGS) {
        if tab.is_some() {
            let _ = app.emit("show-tab", ());
        }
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
                .title("OpenHiNotes Dictation")
                .inner_size(480.0, 720.0)
                .min_inner_size(440.0, 480.0)
                .resizable(true)
                .maximizable(false)
                .center()
                .build();
        SETTINGS_OPENING.store(false, Ordering::SeqCst);
        if let Err(error) = built {
            eprintln!("Could not open the window: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_says_what_is_being_recorded() {
        let icon = |phase, meeting| icon_for(phase, false, meeting).0;
        assert_eq!(icon(Phase::Idle, false), Icon::Idle);
        assert_eq!(icon(Phase::Recording, false), Icon::Recording);
        assert_eq!(icon(Phase::Transcribing, false), Icon::Busy);
        // A meeting alone has its own icon; a dictation in the middle of
        // one keeps the microphone of its state, with the mark of the meeting
        assert_eq!(icon(Phase::Idle, true), Icon::Meeting);
        assert_eq!(icon(Phase::Recording, true), Icon::RecordingMeeting);
        assert_eq!(icon(Phase::Transcribing, true), Icon::BusyMeeting);
    }

    #[test]
    fn the_tooltip_names_both_when_both_run() {
        let tooltip = |phase, correcting, meeting| icon_for(phase, correcting, meeting).1;
        assert_eq!(tooltip(Phase::Idle, false, false), "OpenHiNotes Dictation");
        assert!(tooltip(Phase::Idle, false, true).ends_with("recording a meeting"));
        assert!(
            tooltip(Phase::Recording, false, true).contains("dictating, and recording a meeting")
        );
        assert!(tooltip(Phase::Transcribing, false, true).contains("transcribing, and recording"));
        assert!(tooltip(Phase::Transcribing, true, true).contains("correcting, and recording"));
        assert!(tooltip(Phase::Transcribing, true, false).ends_with("correcting"));
        // The meeting is never left out of it
        for phase in [Phase::Idle, Phase::Recording, Phase::Transcribing] {
            assert!(tooltip(phase, false, true).contains("meeting"));
            assert!(!tooltip(phase, false, false).contains("meeting"));
        }
    }
}
