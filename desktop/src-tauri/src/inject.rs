//! Put the transcribed text where the user is working.
//!
//! "Type" sends the text as Unicode keystrokes to whatever window has the
//! keyboard focus, exactly as if it had been typed. "Paste" goes through the
//! clipboard and Ctrl+V. If Windows refuses the keystrokes (the focused window
//! runs as administrator and this app does not), the text is left in the
//! clipboard so it is never lost.
//!
//! A few applications cannot be given keys that fast (see
//! `NO_BURST_OF_KEYS`): the text is pasted into those, whatever the setting,
//! and taken back with one undo.
//!
//! Enter is only pressed when the dictation asked for it (the second
//! shortcut, when set to), and only after text that really reached the window.
//!
//! `erase` takes a text back out by pressing Backspace once per character.
//! There is no way to ask a window what it holds, so this is only right while
//! the text is still where it was put, with the caret right after it.

use std::time::Duration;

use crate::config::OutputMode;

/// How the text reached the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    Typed,
    Pasted,
    /// In the clipboard, waiting for a Ctrl+V
    Clipboard,
}

/// Windows that cannot be given keys in a burst, by window class. A single
/// shortcut does arrive: text is pasted there, and taken back with one undo.
///
/// "Notepad": the Notepad of Windows 11 while its spell check is on (seen in
/// December 2026). Of characters typed in a burst it reads whole runs as
/// copies of a later one: "problème" arrived as "bbbblème", and the end of a
/// text as that many spaces. Of 283 presses of Backspace it took only a part.
const NO_BURST_OF_KEYS: [&str; 1] = ["Notepad"];

fn no_burst_of_keys(class: &str) -> bool {
    NO_BURST_OF_KEYS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(class))
}

/// How to deliver into a window of class `class` (see `focus::front_class`)
/// when the user asked for `mode`: the same, except that text is pasted where
/// typing it is known to fail.
pub fn mode_for(class: &str, mode: OutputMode) -> OutputMode {
    if mode == OutputMode::Type && no_burst_of_keys(class) {
        OutputMode::Paste
    } else {
        mode
    }
}

/// Whether a text delivered into a window of class `class` is taken back
/// with one undo instead of one Backspace per character. Only where
/// Backspace cannot be pressed that fast, and only for a text that went in
/// as one paste: that is what one undo takes back.
pub fn taken_back_by_undo(class: &str, delivery: Delivery) -> bool {
    delivery == Delivery::Pasted && no_burst_of_keys(class)
}

/// One line of text, ready to be typed.
///
/// A line break typed into a terminal or a chat box sends the message, so
/// every run of whitespace (line breaks included) becomes a single space.
pub fn normalize(raw: &str, trailing_space: bool) -> String {
    let mut text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if trailing_space && !text.is_empty() {
        text.push(' ');
    }
    text
}

fn set_clipboard(text: &str) -> Result<(), String> {
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.set_text(text.to_string()))
        .map_err(|e| format!("Could not use the clipboard: {e}"))
}

/// How long to wait between the text and Enter, or None when Enter must not
/// be pressed at all.
///
/// Text that only reached the clipboard is not in the window: Enter would
/// send whatever was there before. The pause lets the application take the
/// text in first: a terminal program that receives the text and Enter in one
/// burst treats it as a pasted block and adds a line instead of running it,
/// and Windows Terminal reads the clipboard in the background after Ctrl+V.
pub fn enter_pause(delivery: Delivery) -> Option<Duration> {
    match delivery {
        Delivery::Typed => Some(Duration::from_millis(150)),
        Delivery::Pasted => Some(Duration::from_millis(300)),
        Delivery::Clipboard => None,
    }
}

/// Deliver `text` (already normalized) according to `mode`, then press Enter
/// if `enter` is set and the text reached the window.
///
/// Returns how it was delivered, which is `Clipboard` when typing or pasting
/// was not possible. Blocks while typing: call it off the UI thread.
pub fn deliver(text: &str, mode: OutputMode, enter: bool) -> Result<Delivery, String> {
    let delivery = match mode {
        OutputMode::Clipboard => {
            set_clipboard(text.trim_end())?;
            Delivery::Clipboard
        }
        OutputMode::Type => match platform::type_text(text) {
            Ok(()) => Delivery::Typed,
            Err(_) => {
                set_clipboard(text.trim_end())?;
                Delivery::Clipboard
            }
        },
        OutputMode::Paste => {
            set_clipboard(text)?;
            match platform::press_paste() {
                Ok(()) => Delivery::Pasted,
                Err(_) => Delivery::Clipboard,
            }
        }
    };
    if enter {
        if let Some(pause) = enter_pause(delivery) {
            std::thread::sleep(pause);
            // The text is already in the window: a refused Enter loses nothing
            let _ = platform::press_enter();
        }
    }
    Ok(delivery)
}

/// How many presses of Backspace take `typed` out of a window again.
///
/// One per character: a character outside the basic plane (an emoji) reaches
/// the window as two keystrokes but is one character there.
pub fn erase_count(typed: &str) -> usize {
    typed.chars().count()
}

/// Why keystrokes did not all go out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unfinished {
    /// Some of them reached the window before it stopped: what is there is
    /// no longer what was there. False when nothing was pressed at all.
    pub started: bool,
    pub reason: String,
}

/// Ctrl, Alt, Shift or the Windows key is down right now. Nothing is typed
/// or erased until they are let go of: with one of them down, the same keys
/// are shortcuts of the application in front (Ctrl+D, Ctrl+W, Ctrl+Backspace).
pub fn modifier_held() -> bool {
    platform::modifier_held()
}

/// Which of them are down right now, as "Ctrl+Alt", to tell the user what
/// the text is waiting for. Empty when none is.
pub fn held_modifiers() -> String {
    platform::held_modifiers(false)
}

/// The same with the side of each key ("LCtrl+RAlt"), for the diagnostic log:
/// the right Alt of many keyboards is AltGr, which Windows reports as Ctrl+Alt.
pub fn held_modifiers_by_side() -> String {
    platform::held_modifiers(true)
}

/// Press Backspace `count` times in the window that has the keyboard focus.
/// Blocks while doing so: call it off the UI thread.
pub fn erase(count: usize) -> Result<(), Unfinished> {
    platform::press_backspace(count)
}

/// Press Ctrl+Z once in the window that has the keyboard focus: for a text
/// that went in as one paste (see `taken_back_by_undo`). Unlike Backspace it
/// does not depend on where the caret is, and the application can redo it.
pub fn undo() -> Result<(), Unfinished> {
    platform::press_undo()
}

/// What it takes to turn `old`, as it sits right before the caret, into
/// `new`: how many characters to erase from its end, and what to type then.
/// The beginning they share is left alone, so that a word corrected near the
/// end of a long text does not have the whole text typed again.
pub fn retype<'a>(old: &str, new: &'a str) -> (usize, &'a str) {
    let shared = old
        .chars()
        .zip(new.chars())
        .take_while(|(before, after)| before == after)
        .count();
    let kept = new
        .char_indices()
        .nth(shared)
        .map_or(new.len(), |(offset, _)| offset);
    (erase_count(old) - shared, &new[kept..])
}

/// Replace the end of the text before the caret: erase `count` characters,
/// then deliver `tail` the way the text was delivered (`mode`). Blocks.
pub fn replace_tail(count: usize, tail: &str, mode: OutputMode) -> Result<Delivery, Unfinished> {
    erase(count)?;
    if tail.is_empty() {
        return Ok(Delivery::Typed);
    }
    deliver(tail, mode, false).map_err(|reason| Unfinished {
        started: count > 0,
        reason,
    })
}

/// Time left to the application to undo before the next shortcut arrives:
/// these are the windows that lose keys which come in a burst.
const AFTER_UNDO: Duration = Duration::from_millis(200);

/// Replace a text that went in as one paste: one undo takes it back, then
/// `new` is pasted whole. Blocks.
pub fn replace_pasted(new: &str) -> Result<Delivery, Unfinished> {
    undo()?;
    std::thread::sleep(AFTER_UNDO);
    deliver(new, OutputMode::Paste, false).map_err(|reason| Unfinished {
        started: true,
        reason,
    })
}

#[cfg(windows)]
mod platform {
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use super::Unfinished;
    use crate::diag;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_LCONTROL,
        VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RETURN, VK_RMENU, VK_RSHIFT,
        VK_RWIN, VK_SHIFT, VK_V, VK_Z,
    };

    /// Characters per SendInput call. Small batches with a pause in between:
    /// some applications drop characters that arrive faster than they read them.
    const CHUNK: usize = 24;
    const PAUSE: Duration = Duration::from_millis(6);

    fn key(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    fn send(inputs: &[INPUT]) -> Result<(), String> {
        // SAFETY: `inputs` is a valid slice of initialised INPUT structures.
        let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent as usize == inputs.len() {
            Ok(())
        } else {
            Err(
                "Windows refused the keystrokes (the focused window may run as administrator)"
                    .into(),
            )
        }
    }

    /// How long keystrokes wait for Ctrl, Alt, Shift and Win to be let go of
    const RELEASE_WAIT: Duration = Duration::from_secs(5);

    fn down(vk: VIRTUAL_KEY) -> bool {
        // SAFETY: GetAsyncKeyState has no preconditions.
        unsafe { GetAsyncKeyState(i32::from(vk.0)) < 0 }
    }

    /// Ctrl, Alt, Shift or Win is down right now.
    pub fn modifier_held() -> bool {
        [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
            .into_iter()
            .any(down)
    }

    /// Each modifier key with its plain name and its name with its side.
    const MODIFIERS: [(VIRTUAL_KEY, &str, &str); 8] = [
        (VK_LCONTROL, "Ctrl", "LCtrl"),
        (VK_RCONTROL, "Ctrl", "RCtrl"),
        (VK_LMENU, "Alt", "LAlt"),
        (VK_RMENU, "Alt", "RAlt"),
        (VK_LSHIFT, "Shift", "LShift"),
        (VK_RSHIFT, "Shift", "RShift"),
        (VK_LWIN, "Win", "LWin"),
        (VK_RWIN, "Win", "RWin"),
    ];

    pub fn held_modifiers(by_side: bool) -> String {
        let mut names: Vec<&str> = Vec::new();
        for (vk, plain, sided) in MODIFIERS {
            let name = if by_side { sided } else { plain };
            if down(vk) && !names.contains(&name) {
                names.push(name);
            }
        }
        names.join("+")
    }

    /// Why nothing was sent: the keys that never came up.
    fn held_error() -> String {
        match held_modifiers(false) {
            held if held.is_empty() => "a modifier key stayed down".into(),
            held => format!("{held} stayed down"),
        }
    }

    /// The hotkey's own Ctrl/Alt/Shift/Win may still be down when the text
    /// arrives; typing then would trigger shortcuts instead of text. Returns
    /// false when they are still down after `RELEASE_WAIT`: the caller must
    /// then send nothing.
    fn wait_for_modifiers_released() -> bool {
        if !modifier_held() {
            return true;
        }
        let started = Instant::now();
        diag!("keys down: {}, waiting for them", held_modifiers(true));
        while modifier_held() {
            if started.elapsed() >= RELEASE_WAIT {
                diag!(
                    "still down after {} s: {}",
                    RELEASE_WAIT.as_secs(),
                    held_modifiers(true)
                );
                return false;
            }
            sleep(Duration::from_millis(20));
        }
        diag!("keys up after {} ms", started.elapsed().as_millis());
        true
    }

    pub fn type_text(text: &str) -> Result<(), String> {
        let units: Vec<u16> = text.encode_utf16().collect();
        for chunk in units.chunks(CHUNK) {
            // Before every batch, not only the first: with Ctrl or Alt down
            // each character is read as a shortcut by the application
            if !wait_for_modifiers_released() {
                return Err(held_error());
            }
            let mut inputs = Vec::with_capacity(chunk.len() * 2);
            for &unit in chunk {
                inputs.push(key(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE));
                inputs.push(key(
                    VIRTUAL_KEY(0),
                    unit,
                    KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                ));
            }
            send(&inputs)?;
            sleep(PAUSE);
        }
        diag!("typed {} characters as keystrokes", units.len());
        Ok(())
    }

    pub fn press_paste() -> Result<(), String> {
        // Alt or Shift down would make it another shortcut than Ctrl+V
        if !wait_for_modifiers_released() {
            return Err(held_error());
        }
        let none = KEYBD_EVENT_FLAGS(0);
        send(&[
            key(VK_CONTROL, 0, none),
            key(VK_V, 0, none),
            key(VK_V, 0, KEYEVENTF_KEYUP),
            key(VK_CONTROL, 0, KEYEVENTF_KEYUP),
        ])
    }

    pub fn press_undo() -> Result<(), Unfinished> {
        // Shift down would make it a redo in many applications
        let not_pressed = |reason: String| Unfinished {
            started: false,
            reason,
        };
        if !wait_for_modifiers_released() {
            return Err(not_pressed(held_error()));
        }
        let none = KEYBD_EVENT_FLAGS(0);
        send(&[
            key(VK_CONTROL, 0, none),
            key(VK_Z, 0, none),
            key(VK_Z, 0, KEYEVENTF_KEYUP),
            key(VK_CONTROL, 0, KEYEVENTF_KEYUP),
        ])
        .map_err(not_pressed)?;
        diag!("pressed Ctrl+Z");
        Ok(())
    }

    /// Scan code of the main Enter key. Sent along with the virtual key:
    /// terminals pass it on to the program they run.
    const ENTER_SCAN: u16 = 0x1C;

    pub fn press_enter() -> Result<(), String> {
        // Ctrl+Enter or Shift+Enter mean something else almost everywhere
        if !wait_for_modifiers_released() {
            return Err(held_error());
        }
        send(&[
            key(VK_RETURN, ENTER_SCAN, KEYBD_EVENT_FLAGS(0)),
            key(VK_RETURN, ENTER_SCAN, KEYEVENTF_KEYUP),
        ])
    }

    const BACKSPACE_SCAN: u16 = 0x0E;

    pub fn press_backspace(count: usize) -> Result<(), Unfinished> {
        // Ctrl+Backspace erases a whole word: never press it with a modifier
        // down, and stop at once if one goes down on the way
        let stopped = |left: usize, reason: String| Unfinished {
            started: left < count,
            reason,
        };
        if !wait_for_modifiers_released() {
            return Err(stopped(count, held_error()));
        }
        let mut left = count;
        while left > 0 {
            if modifier_held() {
                return Err(stopped(left, held_error()));
            }
            let batch = left.min(CHUNK);
            let mut inputs = Vec::with_capacity(batch * 2);
            for _ in 0..batch {
                inputs.push(key(VK_BACK, BACKSPACE_SCAN, KEYBD_EVENT_FLAGS(0)));
                inputs.push(key(VK_BACK, BACKSPACE_SCAN, KEYEVENTF_KEYUP));
            }
            send(&inputs).map_err(|reason| stopped(left, reason))?;
            sleep(PAUSE);
            left -= batch;
        }
        diag!("pressed Backspace {count} times");
        Ok(())
    }
}

/// Typing into other applications is only implemented for Windows; elsewhere
/// (development builds) the text ends up in the clipboard.
#[cfg(not(windows))]
mod platform {
    use super::Unfinished;

    pub fn type_text(_text: &str) -> Result<(), String> {
        Err("Typing into other applications is only available on Windows".into())
    }

    pub fn press_paste() -> Result<(), String> {
        Err("Pasting into other applications is only available on Windows".into())
    }

    pub fn press_enter() -> Result<(), String> {
        Err("Pressing Enter in other applications is only available on Windows".into())
    }

    pub fn press_backspace(_count: usize) -> Result<(), Unfinished> {
        Err(Unfinished {
            started: false,
            reason: "Erasing text in other applications is only available on Windows".into(),
        })
    }

    pub fn press_undo() -> Result<(), Unfinished> {
        press_backspace(0)
    }

    pub fn modifier_held() -> bool {
        false
    }

    pub fn held_modifiers(_by_side: bool) -> String {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_pasted_where_typing_fails() {
        assert_eq!(mode_for("Notepad", OutputMode::Type), OutputMode::Paste);
        assert_eq!(mode_for("notepad", OutputMode::Type), OutputMode::Paste);
        // Only typing is replaced, and never by more than was asked
        assert_eq!(mode_for("Notepad", OutputMode::Paste), OutputMode::Paste);
        assert_eq!(
            mode_for("Notepad", OutputMode::Clipboard),
            OutputMode::Clipboard
        );
        // Everywhere else the setting decides
        for class in [
            "CASCADIA_HOSTING_WINDOW_CLASS",
            "Notepad++",
            "Chrome_WidgetWin_1",
            "",
        ] {
            assert_eq!(mode_for(class, OutputMode::Type), OutputMode::Type);
        }
    }

    #[test]
    fn a_pasted_text_is_taken_back_by_undo_where_backspace_fails() {
        assert!(taken_back_by_undo("Notepad", Delivery::Pasted));
        // One undo takes back one paste, nothing else
        assert!(!taken_back_by_undo("Notepad", Delivery::Typed));
        assert!(!taken_back_by_undo("Notepad", Delivery::Clipboard));
        // Ctrl+Z means something else in a terminal: Backspace everywhere else
        for class in ["CASCADIA_HOSTING_WINDOW_CLASS", "Chrome_WidgetWin_1", ""] {
            assert!(!taken_back_by_undo(class, Delivery::Pasted));
        }
    }

    #[test]
    fn text_becomes_one_line() {
        assert_eq!(
            normalize("  Bonjour,\n comment   ça va ?\r\n", false),
            "Bonjour, comment ça va ?"
        );
        assert_eq!(
            normalize("Hello.\n\nSecond paragraph.", true),
            "Hello. Second paragraph. "
        );
    }

    #[test]
    fn nothing_stays_nothing() {
        assert_eq!(normalize("  \n\t ", true), "");
        assert_eq!(normalize("", false), "");
    }

    #[test]
    fn enter_never_follows_a_clipboard_fallback() {
        assert!(enter_pause(Delivery::Typed).is_some());
        assert!(enter_pause(Delivery::Pasted).is_some());
        assert_eq!(enter_pause(Delivery::Clipboard), None);
        // Pasting is taken in later than keystrokes
        assert!(enter_pause(Delivery::Pasted) > enter_pause(Delivery::Typed));
    }

    #[test]
    fn one_backspace_per_character() {
        assert_eq!(erase_count("Bonjour "), 8);
        // Accents and other scripts are one character each, whatever their
        // size in memory
        assert_eq!(erase_count("ça, 日本"), 6);
        // Two keystrokes when typed, one character in the window
        assert_eq!(erase_count("ok 😀"), 4);
        assert_eq!(erase_count(""), 0);
    }

    #[test]
    fn only_what_changed_is_typed_again() {
        // The end changes: the start stays in the window
        assert_eq!(
            retype("Je relance vox up. ", "Je relance VoxHub. "),
            (8, "VoxHub. ")
        );
        // Nothing changes: nothing to do
        assert_eq!(retype("Bonjour. ", "Bonjour. "), (0, ""));
        // Everything changes
        assert_eq!(retype("vox up", "VoxHub"), (6, "VoxHub"));
        // Shorter and longer
        assert_eq!(retype("abc def", "abc"), (4, ""));
        assert_eq!(retype("abc", "abc def"), (0, " def"));
        // Counted in characters, cut between characters
        assert_eq!(retype("été à vox", "été à Vox"), (3, "Vox"));
        assert_eq!(retype("😀 vox", "😀 Vox"), (3, "Vox"));
    }

    #[test]
    fn non_latin_text_is_kept() {
        assert_eq!(normalize("Zürich,  日本語 😀", false), "Zürich, 日本語 😀");
    }
}
