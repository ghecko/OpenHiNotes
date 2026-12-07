//! Make sure the text lands in the application the user was working in.
//!
//! The small window never takes the keyboard focus, so a dictation started
//! from it or from the hotkey leaves the focus where it was. Two cases still
//! move it: a click on the tray icon (the taskbar takes the focus) and this
//! app's own Settings window. For those, a background thread remembers the
//! last application window that was in front, and `restore()` brings it back
//! before the text is typed.
//!
//! Erasing a dictation is stricter: it must happen in the very window the
//! text went into. `foreground()` names that window when the text is typed,
//! and `bring_back()` only succeeds if it is still the one the user is in.

#[cfg(windows)]
mod platform {
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Threading::{
        AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow,
        SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    /// Last foreground window that belongs to another application (0 = none yet)
    static LAST_APP_WINDOW: AtomicIsize = AtomicIsize::new(0);

    /// Taskbar, tray overflow and desktop: in front after a click on the tray
    /// icon, but never where the user wants text.
    const SHELL_CLASSES: [&str; 7] = [
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "NotifyIconOverflowWindow",
        "TopLevelWindowForOverflowXamlIsland",
        "XamlExplorerHostIslandWindow",
        "Progman",
        "WorkerW",
    ];

    fn class_name(window: HWND) -> String {
        let mut buffer = [0u16; 128];
        // SAFETY: the buffer is valid for its whole length.
        let length = unsafe { GetClassNameW(window, &mut buffer) };
        String::from_utf16_lossy(&buffer[..length.max(0) as usize])
    }

    /// A window of another application that can receive text.
    fn is_app_window(window: HWND) -> bool {
        if window.is_invalid() {
            return false;
        }
        let mut process = 0u32;
        // SAFETY: `process` outlives the call.
        unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
        // SAFETY: no preconditions.
        if process == 0 || process == unsafe { GetCurrentProcessId() } {
            return false;
        }
        !SHELL_CLASSES.contains(&class_name(window).as_str())
    }

    pub fn start_tracking() {
        let _ = std::thread::Builder::new()
            .name("focus".into())
            .spawn(|| loop {
                // SAFETY: no preconditions.
                let window = unsafe { GetForegroundWindow() };
                if is_app_window(window) {
                    LAST_APP_WINDOW.store(window.0 as isize, Ordering::Relaxed);
                }
                sleep(Duration::from_millis(150));
            });
    }

    fn last_app_window() -> HWND {
        HWND(LAST_APP_WINDOW.load(Ordering::Relaxed) as *mut core::ffi::c_void)
    }

    pub fn restore() -> bool {
        // SAFETY: no preconditions.
        let front = unsafe { GetForegroundWindow() };
        if is_app_window(front) {
            return true;
        }
        activate(last_app_window(), front)
    }

    pub fn front_class() -> String {
        // SAFETY: no preconditions.
        class_name(unsafe { GetForegroundWindow() })
    }

    pub fn foreground() -> Option<isize> {
        // SAFETY: no preconditions.
        let front = unsafe { GetForegroundWindow() };
        is_app_window(front).then_some(front.0 as isize)
    }

    pub fn bring_back(window: isize) -> bool {
        let target = HWND(window as *mut core::ffi::c_void);
        // SAFETY: no preconditions.
        let front = unsafe { GetForegroundWindow() };
        if front == target {
            return true;
        }
        // The user moved on to another application, or was in another one
        // before clicking the tray icon: that is not where the text is
        if is_app_window(front) || last_app_window() != target {
            return false;
        }
        activate(target, front)
    }

    /// Put `target` in front, `front` being the window that is there now.
    fn activate(target: HWND, front: HWND) -> bool {
        // SAFETY: IsWindow accepts any handle value, valid or not.
        if target.is_invalid() || !unsafe { IsWindow(Some(target)) }.as_bool() {
            return false;
        }
        // SAFETY: every handle below was just checked or just obtained; the
        // calls only fail (and return FALSE) if a window went away meanwhile.
        unsafe {
            if IsIconic(target).as_bool() {
                let _ = ShowWindow(target, SW_RESTORE);
            }
            // Windows only lets the foreground thread hand the focus over.
            // Attaching to it for the duration of the call makes this thread
            // count as part of it.
            let this_thread = GetCurrentThreadId();
            let front_thread = if front.is_invalid() {
                0
            } else {
                GetWindowThreadProcessId(front, None)
            };
            let attached = front_thread != 0
                && front_thread != this_thread
                && AttachThreadInput(this_thread, front_thread, true).as_bool();
            let _ = SetForegroundWindow(target);
            if attached {
                let _ = AttachThreadInput(this_thread, front_thread, false);
            }
        }
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            // SAFETY: no preconditions.
            if unsafe { GetForegroundWindow() } == target {
                // Let the application process the activation before keys arrive
                sleep(Duration::from_millis(60));
                return true;
            }
            sleep(Duration::from_millis(20));
        }
        false
    }
}

#[cfg(not(windows))]
mod platform {
    pub fn start_tracking() {}

    pub fn restore() -> bool {
        false
    }

    pub fn foreground() -> Option<isize> {
        None
    }

    pub fn front_class() -> String {
        String::new()
    }

    pub fn bring_back(_window: isize) -> bool {
        false
    }
}

/// A window of another application, to find it again later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowId(isize);

/// Start remembering which application window was last in front.
pub fn start_tracking() {
    platform::start_tracking();
}

/// Make sure an application window (not this app, not the taskbar) is in
/// front, bringing back the last one if needed. Returns false when there is
/// no such window to type into.
pub fn restore() -> bool {
    platform::restore()
}

/// The kind of window in front (its window class, as "Notepad" or
/// "CASCADIA_HOSTING_WINDOW_CLASS" for Windows Terminal), for the diagnostic
/// log. Never its title, which can hold a file name or a conversation.
pub fn front_class() -> String {
    platform::front_class()
}

/// The application window in front, which is where keystrokes go. None when
/// this app or the taskbar is in front.
pub fn foreground() -> Option<WindowId> {
    platform::foreground().map(WindowId)
}

/// Make sure `window` is in front, without taking the user out of another
/// application: it is only brought back from behind this app or the taskbar
/// (a click on the tray icon), and only if it was the last application window
/// in front. Returns false when keystrokes would not land in `window`.
pub fn bring_back(window: WindowId) -> bool {
    platform::bring_back(window.0)
}
