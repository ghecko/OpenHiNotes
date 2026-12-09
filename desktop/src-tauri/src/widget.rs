//! Where the small window is, and when. It has three ways of staying out of
//! the way, chosen in the settings:
//!
//! - a bar that stays on screen;
//! - a bubble that stays on screen, and opens into the bar under the mouse
//!   or while there is something to read (the page decides when, this file
//!   resizes the window);
//! - nothing until the mouse is over the tray icon: the bar then comes up
//!   next to the icon, and goes away once the mouse has left both.
//!
//! The window never takes the keyboard focus, so "the user is done with it"
//! can only be read from where the mouse is.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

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

/// What the page is told after the window changed shape.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Shape {
    pub folded: bool,
    pub side: Side,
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

/// The bubble of a bar: its microphone, where the microphone is.
fn bubble_of(bar: Rect, side: Side) -> Rect {
    Rect {
        x: match side {
            Side::Left => bar.x,
            Side::Right => bar.x + bar.width - bar.height,
        },
        y: bar.y,
        width: bar.height,
        height: bar.height,
    }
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

/// The bubble is folded. Only means something in that style.
static FOLDED: AtomicBool = AtomicBool::new(false);

/// The bar that comes up for the tray icon.
struct Peek {
    /// When it goes away again; None while it is not up
    until: Option<Instant>,
    /// A thread is watching the mouse to take it away
    watched: bool,
    /// Where the tray icon was when the mouse last entered it
    icon: Option<Rect>,
}

static PEEK: Mutex<Peek> = Mutex::new(Peek {
    until: None,
    watched: false,
    icon: None,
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

/// Give the window the size and the place its style asks for now. Returns
/// the end of the bar the microphone is at.
///
/// The window can be as small as the bubble because its configuration names
/// a smallest size: without one, Windows keeps any window with a title bar
/// style, shown or not, wider than that. (On Linux a window the user may not
/// resize keeps its first size: the bubble is drawn in the window of the
/// bar there.)
pub fn layout(app: &AppHandle) -> Side {
    let Some(window) = tray::widget(app) else {
        return Side::Left;
    };
    let settings = app.state::<Controller>().settings();
    let (screens, main) = screens(&window);
    let (rect, side) = match settings.widget_style {
        WidgetStyle::Hover => {
            let by_icon = icon_rect(app).and_then(|icon| {
                let middle = (icon.x + icon.width / 2, icon.y + icon.height / 2);
                let screen = screens.iter().find(|s| s.area.contains(middle))?;
                Some(next_to_icon(icon, screen))
            });
            // No icon to go by (it is not shown, or the system does not say
            // where it is): the corner the bar has by default
            let Some(rect) = by_icon.or_else(|| bar_on(None, &screens, main).map(|(bar, _)| bar))
            else {
                return Side::Left;
            };
            (rect, Side::Left)
        }
        style => {
            let Some((bar, screen)) = bar_on(settings.widget_position, &screens, main) else {
                return Side::Left;
            };
            if style == WidgetStyle::Bubble {
                let side = side_of(bar, screen.area);
                let folded = FOLDED.load(Ordering::SeqCst);
                (if folded { bubble_of(bar, side) } else { bar }, side)
            } else {
                (bar, Side::Left)
            }
        }
    };
    // The place first: on its way to another screen the system may resize
    // the window for that screen's scale, the size asked for here is the
    // one that counts
    let _ = window.set_position(PhysicalPosition::new(rect.x, rect.y));
    let _ = window.set_size(PhysicalSize::new(rect.width as u32, rect.height as u32));
    side
}

/// The page wants the bubble folded or open. Any other style has the bar.
pub fn fold(app: &AppHandle, folded: bool) -> Shape {
    let folded = folded && style(app) == WidgetStyle::Bubble;
    FOLDED.store(folded, Ordering::SeqCst);
    Shape {
        folded,
        side: layout(app),
    }
}

/// The drag ended: remember where the bar is now. Returns the end the
/// microphone is at from here on (a bubble dragged across the middle of the
/// screen opens the other way).
pub fn moved(app: &AppHandle, window: &WebviewWindow) -> Side {
    let style = style(app);
    // Next to the tray icon, the bar has no place of its own to remember;
    // and a bubble is only ever dragged open, by the bar
    if style == WidgetStyle::Hover || FOLDED.load(Ordering::SeqCst) {
        return Side::Left;
    }
    let Ok(position) = window.outer_position() else {
        return Side::Left;
    };
    app.state::<Controller>()
        .set_widget_position((position.x, position.y));
    if style != WidgetStyle::Bubble {
        return Side::Left;
    }
    let (screens, main) = screens(window);
    bar_on(Some((position.x, position.y)), &screens, main)
        .map(|(bar, screen)| side_of(bar, screen.area))
        .unwrap_or(Side::Left)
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
    PEEK.lock().unwrap().until = None;
    put_away(app);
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
    let start_watching = {
        let mut peek = PEEK.lock().unwrap();
        let until = Instant::now() + at_least;
        peek.until = Some(peek.until.map_or(until, |current| current.max(until)));
        !std::mem::replace(&mut peek.watched, true)
    };
    layout(app);
    show(app);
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
    let bar = tray::widget(app).and_then(|window| {
        let position = window.outer_position().ok()?;
        let size = window.outer_size().ok()?;
        Some(Rect {
            x: position.x,
            y: position.y,
            width: size.width as i32,
            height: size.height as i32,
        })
    });
    let room = 12;
    bar.is_some_and(|bar| bar.grown(room).contains(pointer))
        || icon_rect(app).is_some_and(|icon| icon.grown(room).contains(pointer))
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
            if near {
                peek.until = Some(peek.until.map_or(now + LINGER, |u| u.max(now + LINGER)));
            }
            let over = match peek.until {
                Some(until) => now >= until,
                None => true,
            };
            if over {
                peek.until = None;
                peek.watched = false;
            }
            over
        };
        if over {
            // In another style by now, the window is no longer this
            // thread's to hide
            if style(app) == WidgetStyle::Hover {
                put_away(app);
                // Asked for again in that very instant: it stays
                if PEEK.lock().unwrap().until.is_some() {
                    show(app);
                }
            }
            return;
        }
    }
}

/// Something worth a look happened while nobody asked for the window: a
/// meeting recording ended, was sent or could not be. The bar that lives by
/// the tray icon comes up for a moment; in the two other styles the window
/// is on screen already, or was hidden on purpose.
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
        put_away(app);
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
        // The microphone does not move when the bar opens: same right edge
        let bubble = bubble_of(right, Side::Right);
        assert_eq!(
            bubble,
            Rect {
                x: 1544 + 360 - 64,
                y: 952,
                width: 64,
                height: 64
            }
        );
        assert_eq!(bubble.x + bubble.width, right.x + right.width);

        let left = Rect { x: 40, ..right };
        assert_eq!(side_of(left, area), Side::Left);
        // On the left the window only gets wider: it does not move at all
        let bubble = bubble_of(left, Side::Left);
        assert_eq!((bubble.x, bubble.y), (left.x, left.y));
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
