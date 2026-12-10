//! Where the small window is, and when. It has three ways of staying out of
//! the way, chosen in the settings:
//!
//! - a bar that stays on screen;
//! - a bubble that stays on screen, and opens into the bar under the mouse
//!   or while there is something to read;
//! - nothing until the mouse is over the tray icon: the bar then comes up
//!   next to the icon, and goes away once the mouse has left both.
//!
//! The window always has the size and the place of the bar, and is
//! see-through: the page draws the bubble at one end of it and unrolls the
//! bar from there, so nothing on screen ever jumps. While only the bubble is
//! drawn, the window is cut down to it, so that the rest of its rectangle
//! belongs to what is underneath, for the mouse as for the eye.
//!
//! The window never takes the keyboard focus, so "the user is done with it"
//! can only be read from where the mouse is.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

use crate::config::WidgetStyle;
use crate::controller::Controller;
use crate::tray;

/// Size of the bar, in the pixels of a screen at 100 %. The bubble is a
/// square of its height: the microphone, with the same space around it.
const BAR: (f64, f64) = (360.0, 64.0);
/// Space kept between the window and the edge of the screen
const MARGIN: f64 = 16.0;
/// ... and between the bar and the tray icon it came up for
const GAP: f64 = 8.0;

/// How long the mouse has to stay on the tray icon before the bar comes up:
/// a pointer on its way to the clock does not bring it up
const DWELL: Duration = Duration::from_millis(180);
/// Time given to reach the bar from the icon, and to come back to it
const LINGER: Duration = Duration::from_millis(700);
/// How long the bar shows when it was asked for with no mouse near it (the
/// tray menu, a second start of the app)
pub const GLANCE: Duration = Duration::from_millis(2500);
/// ... and when it comes up by itself with news (a meeting recording
/// started, ended, was sent)
pub const NEWS: Duration = Duration::from_secs(4);
const WATCH_EVERY: Duration = Duration::from_millis(100);
/// Time the page takes to draw the bar going back into the tray icon,
/// before the window is hidden (the animation is in style.css)
const LEAVING: Duration = Duration::from_millis(200);
/// The longest the page is kept waiting for the window to be whole again
const CUT_WAIT: Duration = Duration::from_millis(300);
/// Where the bar comes out of when the system does not say where the tray
/// icon is: under it, towards the right, which is where the tray usually is
const FROM_THE_CORNER: (f64, f64) = (0.8, 1.0);
/// The page is told with this that the bar by the tray icon comes or goes
const PRESENCE: &str = "widget-presence";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    fn contains(&self, (x, y): (i32, i32)) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    fn grown(&self, by: i32) -> Rect {
        Rect {
            x: self.x - by,
            y: self.y - by,
            width: self.width + 2 * by,
            height: self.height + 2 * by,
        }
    }
}

/// A monitor: all of it, and what the taskbar leaves.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Screen {
    area: Rect,
    work: Rect,
    scale: f64,
}

impl Screen {
    fn px(&self, at_100: f64) -> i32 {
        (at_100 * self.scale).round() as i32
    }

    fn bar(&self) -> (i32, i32) {
        (self.px(BAR.0), self.px(BAR.1))
    }
}

/// The end of the bar that holds the microphone, and so where the bubble is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
}

/// What the page is told when it asks for the bubble or for the bar.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Shape {
    pub folded: bool,
    pub side: Side,
}

/// The bar that lives by the tray icon is coming up, or going away. `x` and
/// `y` say where the icon is, from 0 to 1 across and down the window: the
/// bar is drawn coming out of that point, and going back into it.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Presence {
    here: bool,
    x: f64,
    y: f64,
}

/// Where the bar goes: where the user left it if that spot is still on a
/// screen (the second monitor may be gone today), else the bottom right
/// corner of the main screen, above the taskbar.
fn bar_on(saved: Option<(i32, i32)>, screens: &[Screen], main: usize) -> Option<(Rect, Screen)> {
    let kept = saved.and_then(|(x, y)| {
        screens.iter().find_map(|screen| {
            let (width, height) = screen.bar();
            let area = screen.area;
            let middle = x + width / 2;
            let on_it = middle >= area.x
                && middle < area.x + area.width
                && y >= area.y
                && y + height / 2 < area.y + area.height;
            // The bar may be wider than when it was left against an edge
            let x = x.min(area.x + area.width - width).max(area.x);
            on_it.then_some((
                Rect {
                    x,
                    y,
                    width,
                    height,
                },
                *screen,
            ))
        })
    });
    kept.or_else(|| {
        let screen = screens.get(main).or_else(|| screens.first())?;
        let (width, height) = screen.bar();
        let margin = screen.px(MARGIN);
        let work = screen.work;
        Some((
            Rect {
                x: work.x + work.width - width - margin,
                y: work.y + work.height - height - margin,
                width,
                height,
            },
            *screen,
        ))
    })
}

/// The bubble sits at the end of the bar that is nearest to the edge of the
/// screen, so that the bar opens towards the middle and never off screen.
fn side_of(bar: Rect, screen: Rect) -> Side {
    if bar.x + bar.width / 2 > screen.x + screen.width / 2 {
        Side::Right
    } else {
        Side::Left
    }
}

/// The part of the bar's window the bubble is drawn in: a square at the end
/// the microphone is at. Counted from the corner of the window.
fn bubble_in(window: (i32, i32), side: Side) -> Rect {
    let (width, height) = window;
    Rect {
        x: match side {
            Side::Left => 0,
            Side::Right => width - height,
        },
        y: 0,
        width: height,
        height,
    }
}

/// The point of the bar nearest to the tray icon, from 0 to 1 across and
/// down it: where the bar is drawn coming out of.
fn towards(icon: Rect, bar: Rect) -> (f64, f64) {
    let along = |middle: i32, from: i32, length: i32| {
        (f64::from(middle - from) / f64::from(length.max(1))).clamp(0.0, 1.0)
    };
    (
        along(icon.x + icon.width / 2, bar.x, bar.width),
        along(icon.y + icon.height / 2, bar.y, bar.height),
    )
}

/// Where the bar comes up for the tray icon: above the icon, and wholly in
/// what the taskbar leaves of the screen. With the taskbar at the top or on
/// a side, that puts it against the taskbar, as near to the icon as it fits.
fn next_to_icon(icon: Rect, screen: &Screen) -> Rect {
    let (width, height) = screen.bar();
    let gap = screen.px(GAP);
    let work = screen.work;
    let within = |value: i32, from: i32, room: i32| value.min(from + room - gap).max(from + gap);
    Rect {
        x: within(
            icon.x + icon.width / 2 - width / 2,
            work.x,
            work.width - width,
        ),
        y: within(icon.y - height - gap, work.y, work.height - height),
        width,
        height,
    }
}

/// The page draws only the bubble. Only means something in that style.
static FOLDED: AtomicBool = AtomicBool::new(false);
/// The part the window was last cut down to, not to ask the system again
/// for what it already has. None: the whole window.
static CUT: Mutex<Option<Rect>> = Mutex::new(None);

/// The bar that comes up for the tray icon.
struct Peek {
    /// When it goes away again; None while it is not up
    until: Option<Instant>,
    /// A thread is watching the mouse to take it away
    watched: bool,
    /// Where the tray icon was when the mouse last entered it
    icon: Option<Rect>,
    /// The point of the bar the icon is nearest to (see `towards`)
    from: (f64, f64),
    /// Where the bar was last put
    bar: Option<Rect>,
}

static PEEK: Mutex<Peek> = Mutex::new(Peek {
    until: None,
    watched: false,
    icon: None,
    from: FROM_THE_CORNER,
    bar: None,
});

fn style(app: &AppHandle) -> WidgetStyle {
    app.state::<Controller>().settings().widget_style
}

/// The screens, and which of them is the main one.
fn screens(window: &WebviewWindow) -> (Vec<Screen>, usize) {
    let monitors = window.available_monitors().unwrap_or_default();
    let primary = window.primary_monitor().ok().flatten();
    let main = primary
        .and_then(|p| monitors.iter().position(|m| m.position() == p.position()))
        .unwrap_or(0);
    let rect = |position: &PhysicalPosition<i32>, size: &PhysicalSize<u32>| Rect {
        x: position.x,
        y: position.y,
        width: size.width as i32,
        height: size.height as i32,
    };
    let screens = monitors
        .iter()
        .map(|m| {
            let work = m.work_area();
            Screen {
                area: rect(m.position(), m.size()),
                work: rect(&work.position, &work.size),
                scale: m.scale_factor(),
            }
        })
        .collect();
    (screens, main)
}

/// Where the tray icon is, as last seen or as the system says now.
fn icon_rect(app: &AppHandle) -> Option<Rect> {
    let now = app
        .tray_by_id(tray::TRAY)
        .and_then(|icon| icon.rect().ok().flatten())
        .map(|rect| {
            let position = rect.position.to_physical::<i32>(1.0);
            let size = rect.size.to_physical::<u32>(1.0);
            Rect {
                x: position.x,
                y: position.y,
                width: size.width as i32,
                height: size.height as i32,
            }
        })
        .filter(|rect| rect.width > 0 && rect.height > 0);
    now.or(PEEK.lock().unwrap().icon)
}

/// Leave of the window only this part of it, counted from the corner of
/// what the page draws in; None gives all of it back. What is left out
/// stops being the window: it is not drawn, and the mouse goes through it
/// to what is underneath.
///
/// Only Windows cuts a window that way here. Elsewhere the whole rectangle
/// of the bar stays the window's, see-through where nothing is drawn.
#[cfg(windows)]
fn limit_to(window: &WebviewWindow, part: Option<Rect>) {
    use windows::Win32::Graphics::Gdi::{CreateRectRgn, SetWindowRgn};

    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    // The system counts from the corner of the window, borders included
    let border = match (window.inner_position(), window.outer_position()) {
        (Ok(inner), Ok(outer)) => (inner.x - outer.x, inner.y - outer.y),
        _ => (0, 0),
    };
    // SAFETY: the handle is this live window's, and this runs on the thread
    // that owns it. The system owns the region once it has been given one.
    unsafe {
        let region = part.map(|part| {
            let (x, y) = (part.x + border.0, part.y + border.1);
            CreateRectRgn(x, y, x + part.width, y + part.height)
        });
        let _ = SetWindowRgn(hwnd, region, true);
    }
}

#[cfg(not(windows))]
fn limit_to(_window: &WebviewWindow, _part: Option<Rect>) {}

/// Cut the window down to this part of it, or give it all back (see
/// `limit_to`). `wait`: do not return before the system has done it, for the
/// page that is about to draw outside the part the window was cut down to.
fn cut(window: &WebviewWindow, part: Option<Rect>, wait: bool) {
    // The lock is let go of before anything is asked of the main thread:
    // the main thread may be here too, waiting for it
    if std::mem::replace(&mut *CUT.lock().unwrap(), part) == part {
        return;
    }
    let (done, is_done) = mpsc::channel();
    let target = window.clone();
    // Run where it stands when this is the main thread already
    let asked = window.run_on_main_thread(move || {
        limit_to(&target, part);
        let _ = done.send(());
    });
    if wait && asked.is_ok() {
        let _ = is_done.recv_timeout(CUT_WAIT);
    }
}

/// Bring what is left of the window in line with what the page draws in it:
/// the bubble alone, or the bar. Returns the end of the bar the microphone
/// is at.
///
/// `place` is where the bar is: the place it was left at, as the settings
/// keep it, or the one a drag has just given it. The window is not asked: a
/// hidden one does not always know where it will be.
fn shape(app: &AppHandle, window: &WebviewWindow, place: Option<(i32, i32)>, wait: bool) -> Side {
    let (screens, main) = screens(window);
    let bar = bar_on(place, &screens, main)
        .filter(|_| style(app) == WidgetStyle::Bubble)
        .map(|(bar, screen)| (bar, side_of(bar, screen.area)));
    let Some((bar, side)) = bar else {
        cut(window, None, wait);
        return Side::Left;
    };
    let folded = FOLDED.load(Ordering::SeqCst);
    cut(
        window,
        folded.then(|| bubble_in((bar.width, bar.height), side)),
        wait,
    );
    side
}

/// Give the window the place its style asks for now, with the size of the
/// bar. Returns the end of the bar the microphone is at.
pub fn layout(app: &AppHandle) -> Side {
    let Some(window) = tray::widget(app) else {
        return Side::Left;
    };
    let settings = app.state::<Controller>().settings();
    let (screens, main) = screens(&window);
    let rect = match settings.widget_style {
        WidgetStyle::Hover => {
            let icon = icon_rect(app);
            let by_icon = icon.and_then(|icon| {
                let middle = (icon.x + icon.width / 2, icon.y + icon.height / 2);
                let screen = screens.iter().find(|s| s.area.contains(middle))?;
                Some(next_to_icon(icon, screen))
            });
            // No icon to go by (it is not shown, or the system does not say
            // where it is): the corner the bar has by default, which is
            // above the tray where the tray usually is
            let Some(rect) = by_icon.or_else(|| bar_on(None, &screens, main).map(|(bar, _)| bar))
            else {
                return Side::Left;
            };
            let mut peek = PEEK.lock().unwrap();
            peek.from = match (icon, by_icon) {
                (Some(icon), Some(bar)) => towards(icon, bar),
                _ => FROM_THE_CORNER,
            };
            peek.bar = Some(rect);
            rect
        }
        _ => {
            let Some((bar, _)) = bar_on(settings.widget_position, &screens, main) else {
                return Side::Left;
            };
            bar
        }
    };
    // The place first: on its way to another screen the system may resize
    // the window for that screen's scale, the size asked for here is the
    // one that counts
    let _ = window.set_position(PhysicalPosition::new(rect.x, rect.y));
    let _ = window.set_size(PhysicalSize::new(rect.width as u32, rect.height as u32));
    shape(app, &window, settings.widget_position, false)
}

/// The page is about to draw the bar out of the bubble, or has just drawn
/// it back into the bubble: what is left of the window follows. The window
/// itself stays where it is, with the size it has. Any other style has the
/// bar.
pub fn fold(app: &AppHandle, folded: bool) -> Shape {
    let folded = folded && style(app) == WidgetStyle::Bubble;
    FOLDED.store(folded, Ordering::SeqCst);
    let place = app.state::<Controller>().settings().widget_position;
    let side = tray::widget(app).map_or(Side::Left, |window| shape(app, &window, place, true));
    Shape { folded, side }
}

/// The drag ended: remember where the bar is now. Returns the end the
/// microphone is at from here on (a bubble dragged across the middle of the
/// screen opens the other way).
pub fn moved(app: &AppHandle, window: &WebviewWindow) -> Side {
    // Next to the tray icon, the bar has no place of its own to remember;
    // and a bubble is only ever dragged open, by the bar
    if style(app) == WidgetStyle::Hover || FOLDED.load(Ordering::SeqCst) {
        return Side::Left;
    }
    let Ok(position) = window.outer_position() else {
        return Side::Left;
    };
    let place = (position.x, position.y);
    app.state::<Controller>().set_widget_position(place);
    shape(app, window, Some(place), false)
}

fn show(app: &AppHandle) {
    if let Some(window) = tray::widget(app) {
        let _ = window.show();
        // It may have slipped behind another always-on-top window
        let _ = window.set_always_on_top(true);
    }
    tray::refresh_widget_item(app);
}

fn put_away(app: &AppHandle) {
    if let Some(window) = tray::widget(app) {
        let _ = window.hide();
    }
    tray::refresh_widget_item(app);
}

/// Asked for by hand: the tray menu, a click on the tray icon, a second
/// start of the app.
pub fn show_now(app: &AppHandle) {
    if style(app) == WidgetStyle::Hover {
        peek(app, GLANCE);
    } else {
        layout(app);
        show(app);
    }
}

/// Hidden by hand: its cross, the tray menu, a click on the tray icon.
pub fn hide_now(app: &AppHandle) {
    let was_up = PEEK.lock().unwrap().until.take().is_some();
    if was_up && style(app) == WidgetStyle::Hover {
        // Back into the tray icon, as when the mouse leaves it
        let app = app.clone();
        thread::spawn(move || leave(&app));
    } else {
        put_away(app);
    }
}

/// Tell the page that the bar by the tray icon is coming up or going away,
/// and where the icon is from the bar.
fn announce(app: &AppHandle, here: bool) {
    let (x, y) = PEEK.lock().unwrap().from;
    let _ = app.emit_to(tray::WIDGET, PRESENCE, Presence { here, x, y });
}

/// Whether the bar by the tray icon is up, for a page that was not there
/// (or not listening yet) when it was told.
pub fn presence(app: &AppHandle) -> Presence {
    let peek = PEEK.lock().unwrap();
    Presence {
        here: peek.until.is_some() && style(app) == WidgetStyle::Hover,
        x: peek.from.0,
        y: peek.from.1,
    }
}

/// The bar goes back into the tray icon: the page draws that, and then the
/// window is hidden. Not on the main thread: this waits for the drawing.
fn leave(app: &AppHandle) {
    announce(app, false);
    thread::sleep(LEAVING);
    // In another style by now, the window is no longer this thread's to
    // hide; and asked for again meanwhile, it stays
    let gone = || PEEK.lock().unwrap().until.is_none();
    if style(app) != WidgetStyle::Hover || !gone() {
        return;
    }
    put_away(app);
    // Asked for again in that very instant
    if !gone() {
        show(app);
        announce(app, true);
    }
}

/// The mouse came over the tray icon. If it is still there a moment later,
/// the bar comes up.
pub fn tray_entered(app: &AppHandle, icon: Rect) {
    if style(app) != WidgetStyle::Hover {
        return;
    }
    PEEK.lock().unwrap().icon = Some(icon);
    let app = app.clone();
    thread::spawn(move || {
        thread::sleep(DWELL);
        let still_there = app
            .cursor_position()
            .is_ok_and(|p| icon.grown(2).contains((p.x as i32, p.y as i32)));
        if still_there {
            peek(&app, LINGER);
        }
    });
}

/// Bring the bar up next to the tray icon for at least this long, and then
/// for as long as the mouse is on it or on the icon. Nothing in the other
/// styles.
pub fn peek(app: &AppHandle, at_least: Duration) {
    if style(app) != WidgetStyle::Hover {
        return;
    }
    let (coming, start_watching) = {
        let mut peek = PEEK.lock().unwrap();
        let until = Instant::now() + at_least;
        let coming = peek.until.is_none();
        peek.until = Some(peek.until.map_or(until, |current| current.max(until)));
        (coming, !std::mem::replace(&mut peek.watched, true))
    };
    if coming {
        // Up already, it stays where it is, under the mouse that may be on it
        layout(app);
    }
    show(app);
    // Told again when it is up already: a page that was drawing it away
    // draws it back
    announce(app, true);
    if start_watching {
        let app = app.clone();
        thread::spawn(move || watch(&app));
    }
}

/// Whether the mouse is on the bar or on the tray icon, with a little room
/// around each so that the way from one to the other counts too.
fn mouse_is_near(app: &AppHandle) -> bool {
    let Ok(pointer) = app.cursor_position() else {
        return false;
    };
    let pointer = (pointer.x as i32, pointer.y as i32);
    // Where the window says it is (it may have been dragged), and where it
    // was put: a window that has just been shown does not always know yet
    let window = tray::widget(app).and_then(|window| {
        let position = window.outer_position().ok()?;
        let size = window.outer_size().ok()?;
        Some(Rect {
            x: position.x,
            y: position.y,
            width: size.width as i32,
            height: size.height as i32,
        })
    });
    let put = PEEK.lock().unwrap().bar;
    let room = 12;
    [window, put, icon_rect(app)]
        .into_iter()
        .flatten()
        .any(|rect| rect.grown(room).contains(pointer))
}

/// Take the bar away once the mouse has been away from it for a moment.
fn watch(app: &AppHandle) {
    loop {
        thread::sleep(WATCH_EVERY);
        // Nothing here is asked of the main thread while the lock is held:
        // the main thread may be waiting for that lock
        let near = style(app) == WidgetStyle::Hover && mouse_is_near(app);
        let over = {
            let mut peek = PEEK.lock().unwrap();
            let now = Instant::now();
            let over = match peek.until {
                // Hidden by hand with the mouse still on it: it does not
                // come back for that mouse
                None => true,
                Some(until) if near => {
                    peek.until = Some(until.max(now + LINGER));
                    false
                }
                Some(until) => now >= until,
            };
            if over {
                peek.until = None;
                peek.watched = false;
            }
            over
        };
        if over {
            leave(app);
            return;
        }
    }
}

/// Something worth a look happened while nobody asked for the window: a
/// meeting recording ended, was sent or could not be, a dictation failed.
/// The bar that lives in the tray icon comes out for a moment; in the two
/// other styles the window is on screen already, or was hidden on purpose.
pub fn news(app: &AppHandle) {
    peek(app, NEWS);
}

/// A meeting recording is starting: it is not left to run with nothing on
/// screen.
pub fn on_screen(app: &AppHandle) {
    if style(app) == WidgetStyle::Hover {
        peek(app, NEWS);
    } else {
        layout(app);
        show(app);
    }
}

/// The style may have changed in the settings: bring the window in line.
pub fn restyle(app: &AppHandle, previous: WidgetStyle) {
    let style = style(app);
    if style == previous {
        return;
    }
    FOLDED.store(false, Ordering::SeqCst);
    PEEK.lock().unwrap().until = None;
    if style == WidgetStyle::Hover {
        // Hidden first: it is not seen going to the tray icon. Placing it
        // also gives back the whole of a window that was cut to a bubble.
        put_away(app);
        layout(app);
    } else {
        layout(app);
        show(app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(x: i32, width: i32, height: i32, taskbar: i32, scale: f64) -> Screen {
        Screen {
            area: Rect {
                x,
                y: 0,
                width,
                height,
            },
            work: Rect {
                x,
                y: 0,
                width,
                height: height - taskbar,
            },
            scale,
        }
    }

    #[test]
    fn the_bar_starts_in_the_corner_above_the_taskbar() {
        let screens = [screen(0, 1920, 1080, 48, 1.0)];
        let (bar, _) = bar_on(None, &screens, 0).unwrap();
        assert_eq!(
            bar,
            Rect {
                x: 1920 - 360 - 16,
                y: 1080 - 48 - 64 - 16,
                width: 360,
                height: 64
            }
        );
        // At 150 % everything is one and a half times as large
        let screens = [screen(0, 2880, 1620, 72, 1.5)];
        let (bar, _) = bar_on(None, &screens, 0).unwrap();
        assert_eq!((bar.width, bar.height), (540, 96));
        assert_eq!((bar.x, bar.y), (2880 - 540 - 24, 1620 - 72 - 96 - 24));
    }

    #[test]
    fn the_bar_goes_back_where_it_was_left_if_that_is_still_on_a_screen() {
        let two = [
            screen(0, 1920, 1080, 48, 1.0),
            screen(1920, 2560, 1440, 0, 1.0),
        ];
        let (bar, on) = bar_on(Some((2500, 300)), &two, 0).unwrap();
        assert_eq!((bar.x, bar.y), (2500, 300));
        assert_eq!(on, two[1]);
        // The second screen is not there today: back to the corner of the main one
        let one = [two[0]];
        let (bar, _) = bar_on(Some((2500, 300)), &one, 0).unwrap();
        assert_eq!((bar.x, bar.y), (1920 - 360 - 16, 1080 - 48 - 64 - 16));
        // Left against the right edge when it was narrower: brought back in
        let (bar, _) = bar_on(Some((1600, 300)), &one, 0).unwrap();
        assert_eq!((bar.x, bar.y), (1920 - 360, 300));
    }

    #[test]
    fn the_bubble_is_the_end_of_the_bar_nearest_to_the_edge() {
        let area = screen(0, 1920, 1080, 48, 1.0).area;
        let right = Rect {
            x: 1544,
            y: 952,
            width: 360,
            height: 64,
        };
        assert_eq!(side_of(right, area), Side::Right);
        // The window stays the bar's: the bubble is the square at its right
        // end, counted from the corner of the window
        assert_eq!(
            bubble_in((360, 64), Side::Right),
            Rect {
                x: 360 - 64,
                y: 0,
                width: 64,
                height: 64
            }
        );

        let left = Rect { x: 40, ..right };
        assert_eq!(side_of(left, area), Side::Left);
        assert_eq!(
            bubble_in((360, 64), Side::Left),
            Rect {
                x: 0,
                y: 0,
                width: 64,
                height: 64
            }
        );
        // At 150 % the window is one and a half times as large, so is its bubble
        assert_eq!(bubble_in((540, 96), Side::Right).x, 540 - 96);
        // On a second screen the middle is the middle of that screen
        let second = screen(1920, 2560, 1440, 0, 1.0).area;
        let there = Rect { x: 2000, ..right };
        assert_eq!(side_of(there, second), Side::Left);
    }

    #[test]
    fn the_bar_comes_up_against_the_tray_icon() {
        let taskbar_below = screen(0, 1920, 1080, 48, 1.0);
        let icon = Rect {
            x: 1700,
            y: 1044,
            width: 24,
            height: 24,
        };
        let bar = next_to_icon(icon, &taskbar_below);
        // Centred on the icon, right above the taskbar
        assert_eq!((bar.x, bar.y), (1712 - 180, 1080 - 48 - 64 - 8));
        // An icon near the corner: the bar stays wholly on screen
        let corner = Rect { x: 1890, ..icon };
        let bar = next_to_icon(corner, &taskbar_below);
        assert_eq!(bar.x + bar.width, 1920 - 8);

        // The taskbar at the top: under it
        let taskbar_above = Screen {
            work: Rect {
                x: 0,
                y: 48,
                width: 1920,
                height: 1032,
            },
            ..taskbar_below
        };
        let bar = next_to_icon(Rect { y: 12, ..icon }, &taskbar_above);
        assert_eq!(bar.y, 48 + 8);
        // ... and on the left: beside it, level with the icon
        let taskbar_left = Screen {
            work: Rect {
                x: 64,
                y: 0,
                width: 1856,
                height: 1080,
            },
            ..taskbar_below
        };
        let on_the_left = Rect {
            x: 20,
            y: 900,
            width: 24,
            height: 24,
        };
        let bar = next_to_icon(on_the_left, &taskbar_left);
        assert_eq!((bar.x, bar.y), (64 + 8, 900 - 64 - 8));
        // In the pop-up of hidden icons, above the taskbar: above the icon
        let hidden = Rect {
            x: 1650,
            y: 960,
            width: 24,
            height: 24,
        };
        let bar = next_to_icon(hidden, &taskbar_below);
        assert_eq!(bar.y + bar.height + 8, hidden.y);
    }

    #[test]
    fn the_bar_comes_out_of_the_point_nearest_to_the_icon() {
        let taskbar_below = screen(0, 1920, 1080, 48, 1.0);
        let icon = Rect {
            x: 1700,
            y: 1044,
            width: 24,
            height: 24,
        };
        // Centred on the icon: out of the middle of its lower edge
        let bar = next_to_icon(icon, &taskbar_below);
        assert_eq!(towards(icon, bar), (0.5, 1.0));
        // Pushed in from the corner of the screen: the icon is under its right end
        let corner = Rect { x: 1890, ..icon };
        let bar = next_to_icon(corner, &taskbar_below);
        let (across, down) = towards(corner, bar);
        assert!(across > 0.9 && across <= 1.0, "{across}");
        assert_eq!(down, 1.0);
        // The taskbar at the top: out of its upper edge
        let above = Rect { y: 12, ..icon };
        let bar = Rect {
            x: 1532,
            y: 56,
            width: 360,
            height: 64,
        };
        assert_eq!(towards(above, bar), (0.5, 0.0));
        // The taskbar on the left, the bar beside the icon: out of its left end
        let beside = Rect {
            x: 20,
            y: 900,
            width: 24,
            height: 24,
        };
        let bar = Rect {
            x: 72,
            y: 880,
            width: 360,
            height: 64,
        };
        assert_eq!(towards(beside, bar), (0.0, 0.5));
    }

    #[test]
    fn near_means_on_it_or_just_around_it() {
        let bar = Rect {
            x: 100,
            y: 100,
            width: 360,
            height: 64,
        };
        assert!(bar.contains((100, 100)) && bar.contains((459, 163)));
        assert!(!bar.contains((460, 100)) && !bar.contains((100, 164)));
        assert!(bar.grown(12).contains((90, 170)) && !bar.grown(12).contains((80, 170)));
    }
}
