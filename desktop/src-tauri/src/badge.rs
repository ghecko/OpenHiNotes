//! A small mark next to the mouse pointer while a dictation is recorded or
//! transcribed, so the state shows where the eyes already are.
//!
//! It is a window of its own: transparent, above the others, never focused
//! and transparent to clicks. Nothing in Windows is changed (the system
//! cursors are left alone), so there is nothing to restore if the app stops.
//!
//! The window is shown once, at startup, and then only moved: next to the
//! pointer while there is something to show, off the screens the rest of the
//! time. Showing and hiding it for each dictation could take the keyboard
//! focus away from the application being dictated into.

use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use tauri::{AppHandle, Manager, Monitor, PhysicalPosition, WebviewWindow};

use crate::controller::{Phase, Status};

pub const BADGE: &str = "badge";

/// Side of the window in logical pixels, as in tauri.conf.json
const SIZE: f64 = 32.0;
/// Distance from the pointer's tip to the window, in logical pixels
const OFFSET: f64 = 14.0;
/// Where the window waits while there is nothing to show
const PARKED: (i32, i32) = (-20_000, -20_000);
const TICK: Duration = Duration::from_millis(16);
/// The pointer resting is no reason to move the window, but it is moved again
/// this often anyway: it undoes a late "park" from a loop that just ended.
const REFRESH_TICKS: u32 = 30;
/// How long a failure stays next to the pointer
const ERROR_HOLD: Duration = Duration::from_secs(3);

/// Counts the calls to `update`: tells a delayed stop whether anything
/// happened since it was scheduled, and names each following loop.
static STAMP: AtomicU64 = AtomicU64::new(0);
/// 0 while the window is parked, otherwise the name of the loop moving it
static SESSION: AtomicU64 = AtomicU64::new(0);

fn window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(BADGE)
}

/// Once, at startup: out of sight, shown for good, deaf to the mouse.
pub fn setup(app: &AppHandle) {
    let Some(window) = window(app) else { return };
    park(&window);
    let _ = window.show();
    // After `show`: on Linux the window has nothing to apply this to before
    let _ = window.set_ignore_cursor_events(true);
    // And again: a window manager may have placed the window as it appeared
    park(&window);
}

fn park(window: &WebviewWindow) {
    let _ = window.set_position(PhysicalPosition::new(PARKED.0, PARKED.1));
}

/// Follow the state of the dictation. Called on every status change;
/// `enabled` is the user's setting.
pub fn update(app: &AppHandle, status: &Status, enabled: bool) {
    let stamp = STAMP.fetch_add(1, Ordering::SeqCst) + 1;

    if enabled && status.phase != Phase::Idle {
        let started = SESSION
            .compare_exchange(0, stamp, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok();
        if started {
            let app = app.clone();
            thread::spawn(move || follow(&app, stamp));
        }
        return;
    }

    if SESSION.load(Ordering::SeqCst) == 0 {
        return;
    }
    if enabled && status.is_error {
        // The dictation just failed: leave the mark a moment, unless
        // something else happens first
        thread::spawn(move || {
            thread::sleep(ERROR_HOLD);
            if STAMP.load(Ordering::SeqCst) == stamp {
                SESSION.store(0, Ordering::SeqCst);
            }
        });
    } else {
        SESSION.store(0, Ordering::SeqCst);
    }
}

/// Keep the window next to the pointer until this session is over.
#[allow(clippy::manual_is_multiple_of)] // keeps older toolchains building
fn follow(app: &AppHandle, session: u64) {
    let Some(window) = window(app) else {
        let _ = SESSION.compare_exchange(session, 0, Ordering::SeqCst, Ordering::SeqCst);
        return;
    };
    let screens: Vec<Screen> = app
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .map(Screen::from)
        .collect();

    let mut last = None;
    let mut ticks: u32 = 0;
    while SESSION.load(Ordering::SeqCst) == session {
        if let Ok(pointer) = app.cursor_position() {
            let target = place(pointer.x, pointer.y, &screens);
            if last != Some(target) || ticks % REFRESH_TICKS == 0 {
                let _ = window.set_position(PhysicalPosition::new(target.0, target.1));
                last = Some(target);
            }
        }
        ticks = ticks.wrapping_add(1);
        thread::sleep(TICK);
    }
    // A newer session may already be moving the window
    if SESSION.load(Ordering::SeqCst) == 0 {
        park(&window);
    }
}

/// A monitor, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Screen {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    scale: f64,
}

impl From<&Monitor> for Screen {
    fn from(monitor: &Monitor) -> Self {
        let (position, size) = (monitor.position(), monitor.size());
        Self {
            x: position.x,
            y: position.y,
            width: size.width as i32,
            height: size.height as i32,
            scale: monitor.scale_factor(),
        }
    }
}

impl Screen {
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x as f64
            && x < (self.x + self.width) as f64
            && y >= self.y as f64
            && y < (self.y + self.height) as f64
    }
}

/// Top-left corner of the window for a pointer at (x, y), in physical
/// pixels: below and to the right of the pointer, or on the other side
/// where that would leave the screen the pointer is on.
fn place(x: f64, y: f64, screens: &[Screen]) -> (i32, i32) {
    let screen = screens.iter().find(|s| s.contains(x, y));
    let scale = screen.map_or(1.0, |s| s.scale);
    let (size, offset) = (SIZE * scale, OFFSET * scale);

    let (mut left, mut top) = (x + offset, y + offset);
    if let Some(s) = screen {
        if left + size > (s.x + s.width) as f64 {
            left = x - offset - size;
        }
        if top + size > (s.y + s.height) as f64 {
            top = y - offset - size;
        }
    }
    (left.round() as i32, top.round() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_HD: Screen = Screen {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
        scale: 1.0,
    };
    /// A 4K screen at 150 % to the right of the first one
    const SCALED: Screen = Screen {
        x: 1920,
        y: 0,
        width: 3840,
        height: 2160,
        scale: 1.5,
    };

    #[test]
    fn sits_below_and_to_the_right_of_the_pointer() {
        assert_eq!(place(500.0, 300.0, &[FULL_HD]), (514, 314));
    }

    #[test]
    fn follows_the_scale_of_the_screen_the_pointer_is_on() {
        // 14 logical pixels are 21 physical ones at 150 %
        assert_eq!(place(2500.0, 300.0, &[FULL_HD, SCALED]), (2521, 321));
        assert_eq!(place(500.0, 300.0, &[FULL_HD, SCALED]), (514, 314));
    }

    #[test]
    fn flips_to_the_other_side_at_the_right_and_bottom_edges() {
        // Would end at x = 1946: goes left of the pointer instead
        assert_eq!(place(1900.0, 300.0, &[FULL_HD]), (1900 - 14 - 32, 314));
        assert_eq!(place(500.0, 1070.0, &[FULL_HD]), (514, 1070 - 14 - 32));
        assert_eq!(place(1919.0, 1079.0, &[FULL_HD]), (1919 - 46, 1079 - 46));
        // Still fits: no flip
        assert_eq!(place(1874.0, 300.0, &[FULL_HD]), (1888, 314));
    }

    #[test]
    fn does_not_spill_onto_the_next_screen() {
        // Right edge of the first screen, with a second one beyond it
        let (left, _) = place(1915.0, 300.0, &[FULL_HD, SCALED]);
        assert!(left + 32 <= 1920);
    }

    #[test]
    fn works_without_knowing_the_screens() {
        assert_eq!(place(100.0, 100.0, &[]), (114, 114));
        // A pointer outside every known screen (a monitor plugged in since)
        assert_eq!(place(-500.0, 100.0, &[FULL_HD]), (-486, 114));
    }
}
