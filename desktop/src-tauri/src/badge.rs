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

use crate::config::BadgePosition;
use crate::controller::{Phase, Status};

pub const BADGE: &str = "badge";

// Lengths are in logical pixels; `place` scales them to the screen.

/// Diameter of the disc, as drawn by badge.css
const DISC: f64 = 24.0;
/// Where the disc starts inside the window, from its top-left corner
/// (badge.css). The size of the window itself is never used: Windows makes
/// it wider than asked.
const INSET: f64 = 4.0;
/// Room for the arrow when the disc has to go below the tip instead of above
const ARROW: f64 = 12.0;

/// Centre of the disc, relative to the tip of the pointer.
fn offset(position: BadgePosition) -> (f64, f64) {
    match position {
        BadgePosition::Above => (0.0, -20.0),
        BadgePosition::Right => (26.0, 0.0),
        BadgePosition::Below => (24.0, 28.0),
    }
}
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
/// `enabled` and `position` are the user's settings.
pub fn update(app: &AppHandle, status: &Status, enabled: bool, position: BadgePosition) {
    let stamp = STAMP.fetch_add(1, Ordering::SeqCst) + 1;

    if enabled && status.phase != Phase::Idle {
        let started = SESSION
            .compare_exchange(0, stamp, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok();
        if started {
            let app = app.clone();
            thread::spawn(move || follow(&app, stamp, position));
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
fn follow(app: &AppHandle, session: u64, position: BadgePosition) {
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
            let target = place(pointer.x, pointer.y, position, &screens);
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

/// Top-left corner of the window for a pointer whose tip is at (x, y), in
/// physical pixels, so that the disc sits at `position`. Where the disc
/// would leave the screen the pointer is on, it goes to the opposite side of
/// the tip, and it is never cut by an edge.
fn place(x: f64, y: f64, position: BadgePosition, screens: &[Screen]) -> (i32, i32) {
    let screen = screens.iter().find(|s| s.contains(x, y));
    let scale = screen.map_or(1.0, |s| s.scale);
    let radius = DISC / 2.0 * scale;
    let (dx, dy) = offset(position);
    let (dx, dy) = (dx * scale, dy * scale);

    let (mut cx, mut cy) = (x + dx, y + dy);
    if let Some(s) = screen {
        let (left, right) = (s.x as f64, (s.x + s.width) as f64);
        let (top, bottom) = (s.y as f64, (s.y + s.height) as f64);
        if cx - radius < left || cx + radius > right {
            cx = x - dx;
        }
        if cy - radius < top {
            // From above the tip to below it: past the arrow, not on it
            cy = y - dy + ARROW * scale;
        } else if cy + radius > bottom {
            cy = y - dy;
        }
        cx = cx.clamp(left + radius, (right - radius).max(left + radius));
        cy = cy.clamp(top + radius, (bottom - radius).max(top + radius));
    }
    let corner = radius + INSET * scale;
    ((cx - corner).round() as i32, (cy - corner).round() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use BadgePosition::{Above, Below, Right};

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

    /// Centre of the disc for a window placed at `corner`, at 100 %.
    fn centre(corner: (i32, i32)) -> (i32, i32) {
        (corner.0 + 16, corner.1 + 16)
    }

    #[test]
    fn above_is_centred_on_the_tip_with_a_small_gap() {
        // Disc from y = 268 to 292: 8 pixels clear of a tip at y = 300
        assert_eq!(centre(place(500.0, 300.0, Above, &[FULL_HD])), (500, 280));
    }

    #[test]
    fn right_and_below_stay_clear_of_the_arrow() {
        assert_eq!(centre(place(500.0, 300.0, Right, &[FULL_HD])), (526, 300));
        assert_eq!(centre(place(500.0, 300.0, Below, &[FULL_HD])), (524, 328));
    }

    #[test]
    fn the_disc_starts_four_pixels_inside_the_window() {
        // Window corner = centre - radius (12) - inset (4)
        assert_eq!(place(500.0, 300.0, Above, &[FULL_HD]), (484, 264));
    }

    #[test]
    fn follows_the_scale_of_the_screen_the_pointer_is_on() {
        // At 150 %: 30 px above the tip, radius 18, inset 6
        assert_eq!(
            place(2500.0, 300.0, Above, &[FULL_HD, SCALED]),
            (2500 - 24, 300 - 30 - 24)
        );
        assert_eq!(place(500.0, 300.0, Above, &[FULL_HD, SCALED]), (484, 264));
    }

    #[test]
    fn at_the_top_edge_above_becomes_below_past_the_arrow() {
        // Centre 32 px under the tip: the disc starts 20 px under it
        assert_eq!(centre(place(500.0, 10.0, Above, &[FULL_HD])), (500, 42));
        // Enough room: stays above
        assert_eq!(centre(place(500.0, 32.0, Above, &[FULL_HD])), (500, 12));
    }

    #[test]
    fn at_the_other_edges_the_disc_goes_to_the_opposite_side() {
        assert_eq!(centre(place(1900.0, 300.0, Right, &[FULL_HD])), (1874, 300));
        assert_eq!(centre(place(500.0, 1070.0, Below, &[FULL_HD])), (524, 1042));
        assert_eq!(
            centre(place(1915.0, 1075.0, Below, &[FULL_HD])),
            (1891, 1047)
        );
    }

    #[test]
    fn is_never_cut_by_an_edge() {
        // Above is centred on the tip: at the left edge it slides right
        assert_eq!(centre(place(3.0, 300.0, Above, &[FULL_HD])), (12, 280));
        assert_eq!(centre(place(1918.0, 300.0, Above, &[FULL_HD])), (1908, 280));
        // And does not spill onto the screen next door
        let (left, _) = place(1915.0, 300.0, Right, &[FULL_HD, SCALED]);
        assert!(left + 4 + 24 <= 1920);
    }

    #[test]
    fn works_without_knowing_the_screens() {
        assert_eq!(place(100.0, 100.0, Above, &[]), (84, 64));
        // A pointer outside every known screen (a monitor plugged in since)
        assert_eq!(centre(place(-500.0, 100.0, Right, &[FULL_HD])), (-474, 100));
    }
}
