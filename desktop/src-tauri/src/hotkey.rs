//! The global shortcuts that start and stop a dictation from any application:
//! the main one, and an optional second one with its own language and ending.

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{
    GlobalShortcutExt, Modifiers, Shortcut, ShortcutEvent, ShortcutState,
};

use crate::config::{HotkeyMode, Settings, Trigger};
use crate::controller::{self, Controller};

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

/// The two shortcuts of some settings: main, then second.
type Pair = [Option<Shortcut>; 2];

/// The shortcuts a form asks for, or why they cannot be used.
fn wanted(settings: &Settings) -> Result<Pair, String> {
    let main = parse(&settings.hotkey)?;
    let second = parse(&settings.second_hotkey)?;
    if second.is_some() && second == main {
        return Err("The two shortcuts are the same: choose another one for the second".into());
    }
    Ok([main, second])
}

/// The shortcuts of saved settings. One that cannot be read counts as none,
/// and so does a second one equal to the main one (a file edited by hand).
fn saved(settings: &Settings) -> Pair {
    let main = parse(&settings.hotkey).ok().flatten();
    let second = parse(&settings.second_hotkey)
        .ok()
        .flatten()
        .filter(|second| Some(*second) != main);
    [main, second]
}

/// Which of the saved shortcuts was pressed.
fn trigger_of(settings: &Settings, pressed: &Shortcut) -> Trigger {
    if saved(settings)[1].as_ref() == Some(pressed) {
        Trigger::Second
    } else {
        Trigger::Main
    }
}

/// Make sure each shortcut of `pair` is registered, and say which ones are.
fn register(app: &AppHandle, pair: &Pair) -> [bool; 2] {
    let shortcuts = app.global_shortcut();
    pair.map(|shortcut| {
        shortcut.is_some_and(|s| shortcuts.is_registered(s) || shortcuts.register(s).is_ok())
    })
}

/// Let go of the shortcuts of `pair` that `keep` does not hold.
fn unregister(app: &AppHandle, pair: &Pair, keep: &Pair) {
    let shortcuts = app.global_shortcut();
    for shortcut in pair.iter().flatten() {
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
    let refused = (0..2).find(|&slot| new[slot].is_some() && !active[slot]);
    let Some(slot) = refused else {
        controller.set_hotkeys_active(active);
        return Ok(());
    };

    // Registration only fails when the combination is already taken
    unregister(app, &new, &old);
    controller.set_hotkeys_active(register(app, &old));
    let text = [&settings.hotkey, &settings.second_hotkey][slot].trim();
    Err(format!(
        "\"{text}\" is already used by another application: choose another shortcut"
    ))
}

/// Let go of the shortcuts while the Settings window records a new one:
/// otherwise pressing a current combination there would start a dictation
/// instead of reaching the field.
pub fn pause(app: &AppHandle) {
    let pair = saved(&app.state::<Controller>().settings());
    unregister(app, &pair, &[None, None]);
}

/// Take the saved shortcuts: when the app starts, and after `pause`. Each
/// one stands alone, a second shortcut that is taken does not cost the main
/// one. Returns the shortcuts that could not be had.
pub fn resume(app: &AppHandle) -> Vec<String> {
    let controller = app.state::<Controller>();
    let settings = controller.settings();
    let active = register(app, &saved(&settings));
    controller.set_hotkeys_active(active);
    [&settings.hotkey, &settings.second_hotkey]
        .into_iter()
        .zip(active)
        .filter(|(text, active)| !text.is_empty() && !active)
        .map(|(text, _)| text.clone())
        .collect()
}

/// Called by the plugin whenever a registered shortcut is pressed or released.
pub fn on_event(app: &AppHandle, shortcut: &Shortcut, event: ShortcutEvent) {
    let settings = app.state::<Controller>().settings();
    let trigger = trigger_of(&settings, shortcut);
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
        assert_eq!(wanted(&with("", "")).unwrap(), [None, None]);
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
    fn the_pressed_shortcut_picks_the_trigger() {
        let settings = with("Ctrl+Alt+Space", "Ctrl+Alt+Enter");
        let main = parse("Ctrl+Alt+Space").unwrap().unwrap();
        let second = parse("Ctrl+Alt+Enter").unwrap().unwrap();
        assert_eq!(trigger_of(&settings, &main), Trigger::Main);
        assert_eq!(trigger_of(&settings, &second), Trigger::Second);
        // Same shortcut twice in the file: it stays the main one
        let twice = with("Ctrl+Alt+Space", "Ctrl+Alt+Space");
        assert_eq!(trigger_of(&twice, &main), Trigger::Main);
    }
}
