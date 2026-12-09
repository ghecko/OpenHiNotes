//! The global shortcuts, usable from any application: the main one starts
//! and stops a dictation, an optional second one does the same with its own
//! language and ending. Two more optional ones act on the last dictation:
//! one has it checked against the vocabulary, one erases it. A last optional
//! one starts and stops the recording of a meeting.

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{
    GlobalShortcutExt, Modifiers, Shortcut, ShortcutEvent, ShortcutState,
};

use crate::config::{HotkeyMode, Settings, Trigger, SHORTCUTS};
use crate::controller::{self, Controller};
use crate::{diag, inject, meeting};

/// Read a shortcut such as "Ctrl+Alt+Space". Empty means no shortcut.
pub fn parse(text: &str) -> Result<Option<Shortcut>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let shortcut: Shortcut = text
        .parse()
        .map_err(|_| format!("\"{text}\" is not a shortcut. Example: Ctrl+Alt+Space"))?;
    // A registered shortcut is taken away from every other application: a
    // bare letter would no longer type anywhere. Function keys are fine alone.
    let key = format!("{:?}", shortcut.key);
    let is_function_key = key
        .strip_prefix('F')
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    let standalone = is_function_key || matches!(key.as_str(), "Pause" | "ScrollLock" | "Insert");
    let only_shift = shortcut.mods == Modifiers::SHIFT;
    if (shortcut.mods.is_empty() || only_shift) && !standalone {
        return Err(format!(
            "\"{text}\" would block that key everywhere: add Ctrl, Alt or Win"
        ));
    }
    Ok(Some(shortcut))
}

/// The shortcuts of some settings: main, second, the one that corrects, the
/// one that erases, the one that records a meeting.
type Set = [Option<Shortcut>; SHORTCUTS];

/// Place of the shortcut that records a meeting among them.
pub const MEETING: usize = 4;

/// The same ones as the user wrote them.
fn texts(settings: &Settings) -> [&String; SHORTCUTS] {
    [
        &settings.hotkey,
        &settings.second_hotkey,
        &settings.correct_hotkey,
        &settings.erase_hotkey,
        &settings.meeting_hotkey,
    ]
}

/// What a shortcut does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    /// Start or stop a dictation
    Dictate(Trigger),
    /// Check the last dictation against the vocabulary
    Correct,
    /// Take the last dictation back out of its window
    Erase,
    /// Start or stop the recording of a meeting
    Meeting,
}

/// The shortcuts a form asks for, or why they cannot be used.
fn wanted(settings: &Settings) -> Result<Set, String> {
    let main = parse(&settings.hotkey)?;
    let second = parse(&settings.second_hotkey)?;
    let correct = parse(&settings.correct_hotkey)?;
    let erase = parse(&settings.erase_hotkey)?;
    let meeting = parse(&settings.meeting_hotkey)?;
    if second.is_some() && second == main {
        return Err("The two shortcuts are the same: choose another one for the second".into());
    }
    if correct.is_some() && (correct == main || correct == second) {
        return Err(
            "The shortcut that corrects is already one that dictates: choose another one".into(),
        );
    }
    if erase.is_some() && [main, second, correct].contains(&erase) {
        return Err(
            "The shortcut that erases already does something else: choose another one".into(),
        );
    }
    if meeting.is_some() && [main, second, correct, erase].contains(&meeting) {
        // Set in another place than the four others: either may be the new one
        return Err(
            "The shortcut that records a meeting and another shortcut are the same: change one of them"
                .into(),
        );
    }
    Ok([main, second, correct, erase, meeting])
}

/// The shortcuts of saved settings. One that cannot be read counts as none,
/// and so does one equal to a shortcut before it (a file edited by hand).
fn saved(settings: &Settings) -> Set {
    let main = parse(&settings.hotkey).ok().flatten();
    let second = parse(&settings.second_hotkey)
        .ok()
        .flatten()
        .filter(|second| Some(*second) != main);
    let correct = parse(&settings.correct_hotkey)
        .ok()
        .flatten()
        .filter(|correct| Some(*correct) != main && Some(*correct) != second);
    let erase = parse(&settings.erase_hotkey)
        .ok()
        .flatten()
        .filter(|erase| ![main, second, correct].contains(&Some(*erase)));
    let meeting = parse(&settings.meeting_hotkey)
        .ok()
        .flatten()
        .filter(|meeting| ![main, second, correct, erase].contains(&Some(*meeting)));
    [main, second, correct, erase, meeting]
}

/// What the saved shortcut that was pressed does.
fn action_of(settings: &Settings, pressed: &Shortcut) -> Action {
    let [_, second, correct, erase, meeting] = saved(settings);
    if meeting.as_ref() == Some(pressed) {
        Action::Meeting
    } else if erase.as_ref() == Some(pressed) {
        Action::Erase
    } else if correct.as_ref() == Some(pressed) {
        Action::Correct
    } else if second.as_ref() == Some(pressed) {
        Action::Dictate(Trigger::Second)
    } else {
        Action::Dictate(Trigger::Main)
    }
}

/// Make sure each shortcut of `set` is registered, and say which ones are.
fn register(app: &AppHandle, set: &Set) -> [bool; SHORTCUTS] {
    let shortcuts = app.global_shortcut();
    set.map(|shortcut| {
        shortcut.is_some_and(|s| shortcuts.is_registered(s) || shortcuts.register(s).is_ok())
    })
}

/// Let go of the shortcuts of `set` that `keep` does not hold.
fn unregister(app: &AppHandle, set: &Set, keep: &Set) {
    let shortcuts = app.global_shortcut();
    for shortcut in set.iter().flatten() {
        if !keep.contains(&Some(*shortcut)) {
            let _ = shortcuts.unregister(*shortcut);
        }
    }
}

/// Replace the registered shortcuts with those of `settings`. If one of them
/// cannot be had, nothing changes: the shortcuts of `previous` stay active.
pub fn apply(app: &AppHandle, previous: &Settings, settings: &Settings) -> Result<(), String> {
    let new = wanted(settings)?;
    let old = saved(previous);
    let controller = app.state::<Controller>();

    unregister(app, &old, &new);
    let active = register(app, &new);
    let refused = (0..new.len()).find(|&slot| new[slot].is_some() && !active[slot]);
    let Some(slot) = refused else {
        controller.set_hotkeys_active(active);
        return Ok(());
    };

    // Registration only fails when the combination is already taken
    unregister(app, &new, &old);
    controller.set_hotkeys_active(register(app, &old));
    let text = texts(settings)[slot].trim();
    Err(format!(
        "\"{text}\" is already used by another application: choose another shortcut"
    ))
}

/// Let go of the shortcuts while a field of the window records a new one:
/// otherwise pressing a current combination there would start a dictation
/// instead of reaching the field.
pub fn pause(app: &AppHandle) {
    let set = saved(&app.state::<Controller>().settings());
    unregister(app, &set, &[None; SHORTCUTS]);
}

/// Take the saved shortcuts: when the app starts, and after `pause`. Each
/// one stands alone, a shortcut that is taken does not cost the others.
/// Returns the shortcuts that could not be had.
pub fn resume(app: &AppHandle) -> Vec<String> {
    let controller = app.state::<Controller>();
    let settings = controller.settings();
    let active = register(app, &saved(&settings));
    controller.set_hotkeys_active(active);
    texts(&settings)
        .into_iter()
        .zip(active)
        .filter(|(text, active)| !text.is_empty() && !active)
        .map(|(text, _)| text.clone())
        .collect()
}

/// Called by the plugin whenever a registered shortcut is pressed or released.
pub fn on_event(app: &AppHandle, shortcut: &Shortcut, event: ShortcutEvent) {
    let settings = app.state::<Controller>().settings();
    let pressed = event.state == ShortcutState::Pressed;
    let action = action_of(&settings, shortcut);
    if diag::enabled() {
        diag!(
            "shortcut {action:?} {}, keys down: [{}]",
            if pressed { "pressed" } else { "released" },
            inject::held_modifiers_by_side()
        );
    }
    let trigger = match action {
        Action::Dictate(trigger) => trigger,
        Action::Correct => {
            if pressed {
                controller::correct_last(app);
            }
            return;
        }
        Action::Erase => {
            if pressed {
                controller::erase_last(app);
            }
            return;
        }
        Action::Meeting => {
            if pressed {
                meeting::toggle(app);
            }
            return;
        }
    };
    match (settings.hotkey_mode, event.state) {
        (HotkeyMode::Toggle, ShortcutState::Pressed) => controller::toggle(app, trigger),
        (HotkeyMode::Hold, ShortcutState::Pressed) => controller::start(app, trigger),
        (HotkeyMode::Hold, ShortcutState::Released) => controller::release(app, trigger),
        (HotkeyMode::Toggle, ShortcutState::Released) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usual_shortcuts_are_accepted() {
        for text in [
            "Ctrl+Alt+Space",
            "ctrl+shift+d",
            "Alt+F9",
            "F9",
            "Ctrl+Alt+1",
            "Super+Alt+H",
            " Ctrl+Alt+Space ",
            "Pause",
        ] {
            assert!(
                matches!(parse(text), Ok(Some(_))),
                "{text}: {:?}",
                parse(text)
            );
        }
        assert_eq!(
            parse("ctrl+alt+space").unwrap(),
            parse("Ctrl+Alt+Space").unwrap()
        );
    }

    #[test]
    fn empty_means_no_shortcut() {
        assert_eq!(parse("").unwrap(), None);
        assert_eq!(parse("   ").unwrap(), None);
    }

    #[test]
    fn keys_that_would_break_typing_are_refused() {
        for text in ["D", "Space", "Shift+D", "1"] {
            let error = parse(text).unwrap_err();
            assert!(error.contains("add Ctrl, Alt or Win"), "{text}: {error}");
        }
    }

    #[test]
    fn nonsense_is_refused_with_an_example() {
        for text in ["Ctrl+", "Ctrl+Alt+Nope", "Ctrl+A+B", "++"] {
            let error = parse(text).unwrap_err();
            assert!(error.contains("Example: Ctrl+Alt+Space"), "{text}: {error}");
        }
    }

    fn with(hotkey: &str, second: &str) -> Settings {
        Settings {
            hotkey: hotkey.into(),
            second_hotkey: second.into(),
            ..Settings::default()
        }
    }

    #[test]
    fn two_shortcuts_must_differ() {
        let pair = wanted(&with("Ctrl+Alt+Space", "Ctrl+Alt+Enter")).unwrap();
        assert!(pair[0].is_some() && pair[1].is_some() && pair[0] != pair[1]);
        // Written differently, still the same keys
        let error = wanted(&with("Ctrl+Alt+Space", "alt+ctrl+space")).unwrap_err();
        assert!(error.contains("the same"), "{error}");
        // No second shortcut, or only a second one: both are fine
        assert_eq!(wanted(&with("F9", "")).unwrap()[1], None);
        assert_eq!(wanted(&with("", "F9")).unwrap()[0], None);
        assert_eq!(wanted(&with("", "")).unwrap(), [None; SHORTCUTS]);
    }

    #[test]
    fn a_bad_second_shortcut_is_refused_like_the_first() {
        let error = wanted(&with("F9", "D")).unwrap_err();
        assert!(error.contains("add Ctrl, Alt or Win"), "{error}");
        let error = wanted(&with("F9", "Ctrl+Alt+Nope")).unwrap_err();
        assert!(error.contains("Example: Ctrl+Alt+Space"), "{error}");
    }

    #[test]
    fn a_hand_edited_file_never_breaks_the_main_shortcut() {
        // Same shortcut twice: the second one does not count
        let pair = saved(&with("Ctrl+Alt+Space", "Ctrl+Alt+Space"));
        assert!(pair[0].is_some());
        assert_eq!(pair[1], None);
        // Nonsense in one does not cost the other
        assert!(saved(&with("F9", "Ctrl+Alt+Nope"))[0].is_some());
        assert!(saved(&with("Nope", "F10"))[1].is_some());
    }

    #[test]
    fn the_pressed_shortcut_picks_what_happens() {
        let settings = Settings {
            correct_hotkey: "Ctrl+Alt+C".into(),
            ..with("Ctrl+Alt+Space", "Ctrl+Alt+Enter")
        };
        let main = parse("Ctrl+Alt+Space").unwrap().unwrap();
        let second = parse("Ctrl+Alt+Enter").unwrap().unwrap();
        let correct = parse("Ctrl+Alt+C").unwrap().unwrap();
        assert_eq!(action_of(&settings, &main), Action::Dictate(Trigger::Main));
        assert_eq!(
            action_of(&settings, &second),
            Action::Dictate(Trigger::Second)
        );
        assert_eq!(action_of(&settings, &correct), Action::Correct);
        // Same shortcut twice in the file: it stays the main one
        let twice = with("Ctrl+Alt+Space", "Ctrl+Alt+Space");
        assert_eq!(action_of(&twice, &main), Action::Dictate(Trigger::Main));
    }

    #[test]
    fn the_shortcut_that_erases_is_one_of_its_own() {
        let erasing = |erase: &str| Settings {
            correct_hotkey: "Ctrl+Alt+C".into(),
            erase_hotkey: erase.into(),
            ..with("Ctrl+Alt+Space", "Ctrl+Alt+Enter")
        };
        let set = wanted(&erasing("Ctrl+Alt+Backspace")).unwrap();
        assert!(set[..MEETING].iter().all(Option::is_some));
        let erase = parse("Ctrl+Alt+Backspace").unwrap().unwrap();
        assert_eq!(
            action_of(&erasing("Ctrl+Alt+Backspace"), &erase),
            Action::Erase
        );
        assert_eq!(wanted(&erasing("")).unwrap()[3], None);
        for taken in ["Ctrl+Alt+Space", "Ctrl+Alt+Enter", "ctrl+alt+c"] {
            let error = wanted(&erasing(taken)).unwrap_err();
            assert!(error.contains("already does something else"), "{error}");
            // In a file edited by hand, the other three keep what they do
            let set = saved(&erasing(taken));
            assert!(set[..3].iter().all(Option::is_some));
            assert_eq!(set[3], None);
            let pressed = parse(taken).unwrap().unwrap();
            assert_ne!(action_of(&erasing(taken), &pressed), Action::Erase);
        }
    }

    #[test]
    fn the_shortcut_that_records_a_meeting_is_one_of_its_own() {
        let recording = |meeting: &str| Settings {
            correct_hotkey: "Ctrl+Alt+C".into(),
            erase_hotkey: "Ctrl+Alt+Backspace".into(),
            meeting_hotkey: meeting.into(),
            ..with("Ctrl+Alt+Space", "Ctrl+Alt+Enter")
        };
        let set = wanted(&recording("Ctrl+Alt+M")).unwrap();
        assert!(set.iter().all(Option::is_some));
        let pressed = parse("ctrl+alt+m").unwrap().unwrap();
        assert_eq!(
            action_of(&recording("Ctrl+Alt+M"), &pressed),
            Action::Meeting
        );
        // None by default: a meeting is never recorded by a key pressed by mistake
        assert_eq!(wanted(&Settings::default()).unwrap()[MEETING], None);
        let error = wanted(&recording("M")).unwrap_err();
        assert!(error.contains("add Ctrl, Alt or Win"), "{error}");
        for taken in [
            "Ctrl+Alt+Space",
            "Ctrl+Alt+Enter",
            "ctrl+alt+c",
            "Ctrl+Alt+Backspace",
        ] {
            let error = wanted(&recording(taken)).unwrap_err();
            assert!(error.contains("are the same"), "{error}");
            // In a file edited by hand, the four others keep what they do
            let set = saved(&recording(taken));
            assert!(set[..MEETING].iter().all(Option::is_some));
            assert_eq!(set[MEETING], None);
            let pressed = parse(taken).unwrap().unwrap();
            assert_ne!(action_of(&recording(taken), &pressed), Action::Meeting);
        }
    }

    #[test]
    fn the_shortcut_that_corrects_is_one_of_its_own() {
        let correcting = |correct: &str| Settings {
            correct_hotkey: correct.into(),
            ..with("Ctrl+Alt+Space", "Ctrl+Alt+Enter")
        };
        assert!(wanted(&correcting("Ctrl+Alt+C")).unwrap()[2].is_some());
        assert_eq!(wanted(&correcting("")).unwrap()[2], None);
        for taken in ["Ctrl+Alt+Space", "ctrl+alt+enter"] {
            let error = wanted(&correcting(taken)).unwrap_err();
            assert!(error.contains("already one that dictates"), "{error}");
        }
        let error = wanted(&correcting("C")).unwrap_err();
        assert!(error.contains("add Ctrl, Alt or Win"), "{error}");
        // In a file edited by hand it never costs a dictation shortcut
        let set = saved(&correcting("Ctrl+Alt+Space"));
        assert!(set[0].is_some() && set[1].is_some());
        assert_eq!(set[2], None);
        assert_eq!(
            action_of(
                &correcting("Ctrl+Alt+Space"),
                &parse("Ctrl+Alt+Space").unwrap().unwrap()
            ),
            Action::Dictate(Trigger::Main)
        );
    }
}
