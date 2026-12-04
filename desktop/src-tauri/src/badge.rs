//! A small mark against the mouse pointer while a dictation is recorded or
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
//!
//! The Settings window can show the mark for a moment with the values being
//! chosen there (`preview`), so that a position or a size is judged on the
//! spot instead of during the next dictation.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Monitor, PhysicalPosition, WebviewWindow};

use crate::config::{BadgePosition, BadgeSize};
use crate::controller::{Phase, Status};

pub const BADGE: &str = "badge";

// Lengths are in logical pixels; `place` scales them to the screen.

/// Where the disc starts inside the window, from its top-left corner
/// (badge.css). The size of the window itself is never used: Windows makes
/// it wider than asked.
const INSET: f64 = 4.0;
/// The arrow of the standard pointer, measured from its tip: the end of its
/// tail, where a disc can nestle against its lower right...
const TAIL: (f64, f64) = (8.0, 14.0);
/// ... how far down it reaches, and where its middle is
const ARROW_HEIGHT: f64 = 19.0;
const ARROW_MIDDLE: f64 = 5.0;
/// Clear space between the disc and the tip or the bottom of the arrow
const GAP: f64 = 2.0;

/// Where the window waits while there is nothing to show
const PARKED: (i32, i32) = (-20_000, -20_000);
const TICK: Duration = Duration::from_millis(16);
/// The pointer resting is no reason to move the window, but it is moved again
/// this often anyway: it undoes a late "park" from a loop that just ended.
const REFRESH_TICKS: u32 = 30;
/// How long a failure stays next to the pointer
const ERROR_HOLD: Duration = Duration::from_secs(3);
/// How long the mark stays after a change in the Settings window
const PREVIEW_HOLD: Duration = Duration::from_secs(4);

/// Where the mark sits and how large it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub position: BadgePosition,
    pub size: BadgeSize,
}

/// What badge.js needs to draw the mark.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Drawing {
    /// Diameter of the disc, in CSS pixels
    size: f64,
    /// Shown from the Settings window, with no dictation behind it
    preview: bool,
}

/// Counts the calls to `update` and `preview`: tells a delayed stop whether
/// anything happened since it was scheduled, and names each following loop.
static STAMP: AtomicU64 = AtomicU64::new(0);
/// 0 while the window is parked, otherwise the name of the loop moving it
static SESSION: AtomicU64 = AtomicU64::new(0);
/// The look in effect: the user's settings, or the values being tried in the
/// Settings window. Read by the loop at every step, so a change shows at once.
static LOOK: Mutex<(Look, bool)> = Mutex::new((
    Look {
        position: BadgePosition::Corner,
        size: BadgeSize::Medium,
    },
    false,
));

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

/// What the page should draw right now.
pub fn drawing() -> Drawing {
    let (look, preview) = *LOOK.lock().unwrap();
    Drawing {
        size: look.size.diameter(),
        preview,
    }
}

/// Put a look in effect and tell the page, if anything changed.
fn set_look(app: &AppHandle, look: Look, preview: bool) {
    {
        let mut current = LOOK.lock().unwrap();
        if *current == (look, preview) {
            return;
        }
        *current = (look, preview);
    }
    let _ = app.emit_to(BADGE, "badge-look", drawing());
}

/// Start following the pointer, unless a loop already does.
fn start_following(app: &AppHandle, stamp: u64) {
    let started = SESSION
        .compare_exchange(0, stamp, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok();
    if started {
        let app = app.clone();
        thread::spawn(move || follow(&app, stamp));
    }
}

/// Follow the state of the dictation. Called on every status change;
/// `enabled` and `look` are the user's settings.
pub fn update(app: &AppHandle, status: &Status, enabled: bool, look: Look) {
    let stamp = STAMP.fetch_add(1, Ordering::SeqCst) + 1;
    // Also ends a preview: the saved settings are back in effect
    set_look(app, look, false);

    if enabled && status.phase != Phase::Idle {
        start_following(app, stamp);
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

/// Show the mark next to the pointer for a moment, as it would look with
/// `look`: the Settings window calls this when one of its values changes.
/// `visible` false (the mark is being turned off there) ends it at once.
/// Not for use during a dictation, which owns the mark.
pub fn preview(app: &AppHandle, visible: bool, look: Look) {
    let stamp = STAMP.fetch_add(1, Ordering::SeqCst) + 1;
    if !visible {
        set_look(app, look, false);
        SESSION.store(0, Ordering::SeqCst);
        return;
    }
    set_look(app, look, true);
    start_following(app, stamp);

    let app = app.clone();
    thread::spawn(move || {
        thread::sleep(PREVIEW_HOLD);
        // Unless another change, or a dictation, came in the meantime
        if STAMP.load(Ordering::SeqCst) == stamp {
            set_look(&app, look, false);
            SESSION.store(0, Ordering::SeqCst);
        }
    });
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
            let look = LOOK.lock().unwrap().0;
            let target = place(pointer.x, pointer.y, look, &screens);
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

/// Centre of a disc of this radius, relative to the tip of the pointer.
fn offset(position: BadgePosition, radius: f64) -> (f64, f64) {
    match position {
        BadgePosition::Corner => (TAIL.0 + radius, TAIL.1 + radius),
        BadgePosition::Under => (ARROW_MIDDLE, ARROW_HEIGHT + GAP + radius),
        BadgePosition::Top => (0.0, -(GAP + radius)),
    }
}

/// Top-left corner of the window for a pointer whose tip is at (x, y), in
/// physical pixels, so that the disc sits where `look` says. Where the disc
/// would leave the screen the pointer is on, it goes to the other side of
/// the tip, and it is never cut by an edge.
fn place(x: f64, y: f64, look: Look, screens: &[Screen]) -> (i32, i32) {
    let screen = screens.iter().find(|s| s.contains(x, y));
    let scale = screen.map_or(1.0, |s| s.scale);
    let logical_radius = look.size.diameter() / 2.0;
    let radius = logical_radius * scale;
    let (dx, dy) = offset(look.position, logical_radius);
    let (dx, dy) = (dx * scale, dy * scale);

    let (mut cx, mut cy) = (x + dx, y + dy);
    if let Some(s) = screen {
        let (left, right) = (s.x as f64, (s.x + s.width) as f64);
        let (top, bottom) = (s.y as f64, (s.y + s.height) as f64);
        if cx - radius < left || cx + radius > right {
            // Left of the tip there is no arrow to stay clear of
            cx = x - dx;
        }
        if cy + radius > bottom {
            // From under the tip to just above it
            cy = y - (GAP + logical_radius) * scale;
        } else if cy - radius < top {
            // From above the tip to under the whole arrow
            cy = y + (ARROW_HEIGHT + GAP + logical_radius) * scale;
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
    use BadgePosition::{Corner, Top, Under};
    use BadgeSize::{Large, Medium, Small};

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

    fn look(position: BadgePosition, size: BadgeSize) -> Look {
        Look { position, size }
    }

    /// Centre of the disc for a pointer at (x, y) on a screen at 100 %.
    fn centre(x: f64, y: f64, position: BadgePosition, size: BadgeSize) -> (i32, i32) {
        let corner = place(x, y, look(position, size), &[FULL_HD]);
        let radius = (size.diameter() / 2.0) as i32;
        (corner.0 + 4 + radius, corner.1 + 4 + radius)
    }

    #[test]
    fn corner_nestles_against_the_tail_of_the_arrow() {
        // The tail ends 8 right and 14 down from the tip: a disc of radius 7
        // centred 7 further each way touches it
        assert_eq!(centre(500.0, 300.0, Corner, Medium), (515, 321));
        // Whatever its size, the disc starts at the same spot
        assert_eq!(centre(500.0, 300.0, Corner, Small), (513, 319));
        assert_eq!(centre(500.0, 300.0, Corner, Large), (518, 324));
    }

    #[test]
    fn under_and_top_leave_two_pixels() {
        // Under: the arrow ends 19 below the tip, the disc starts at 21
        assert_eq!(centre(500.0, 300.0, Under, Medium), (505, 328));
        // Top: the disc ends 2 above the tip, centred on it
        assert_eq!(centre(500.0, 300.0, Top, Medium), (500, 291));
        assert_eq!(centre(500.0, 300.0, Top, Large), (500, 288));
    }

    #[test]
    fn the_disc_starts_four_pixels_inside_the_window() {
        // Window corner = centre - radius (7) - inset (4)
        assert_eq!(
            place(500.0, 300.0, look(Corner, Medium), &[FULL_HD]),
            (504, 310)
        );
    }

    #[test]
    fn follows_the_scale_of_the_screen_the_pointer_is_on() {
        // At 150 %: centre (22.5, 31.5) from the tip, radius 10.5, inset 6
        assert_eq!(
            place(2500.0, 300.0, look(Corner, Medium), &[FULL_HD, SCALED]),
            (2506, 315)
        );
        assert_eq!(
            place(500.0, 300.0, look(Corner, Medium), &[FULL_HD, SCALED]),
            (504, 310)
        );
    }

    #[test]
    fn at_the_bottom_edge_the_disc_goes_just_above_the_tip() {
        assert_eq!(centre(500.0, 1070.0, Corner, Medium), (515, 1061));
        assert_eq!(centre(500.0, 1070.0, Under, Medium), (505, 1061));
        // Enough room: stays where it was asked
        assert_eq!(centre(500.0, 1050.0, Corner, Medium), (515, 1071));
    }

    #[test]
    fn at_the_top_edge_top_goes_under_the_arrow() {
        assert_eq!(centre(500.0, 5.0, Top, Medium), (500, 33));
        assert_eq!(centre(500.0, 16.0, Top, Medium), (500, 7));
    }

    #[test]
    fn at_the_right_edge_the_disc_goes_left_of_the_tip() {
        assert_eq!(centre(1910.0, 300.0, Corner, Medium), (1895, 321));
        // Both edges at once, in the corner of the screen
        assert_eq!(centre(1915.0, 1075.0, Corner, Medium), (1900, 1066));
    }

    #[test]
    fn is_never_cut_by_an_edge() {
        // Top is centred on the tip: at the left edge it slides right
        assert_eq!(centre(3.0, 300.0, Top, Medium), (7, 291));
        assert_eq!(centre(1918.0, 300.0, Top, Medium), (1913, 291));
        // And does not spill onto the screen next door
        let (left, _) = place(1915.0, 300.0, look(Corner, Large), &[FULL_HD, SCALED]);
        assert!(left + 4 + 20 <= 1920);
    }

    #[test]
    fn works_without_knowing_the_screens() {
        assert_eq!(place(100.0, 100.0, look(Corner, Medium), &[]), (104, 110));
        // A pointer outside every known screen (a monitor plugged in since)
        let corner = place(-500.0, 100.0, look(Top, Medium), &[FULL_HD]);
        assert_eq!(corner, (-511, 80));
    }
}
