//! The global shortcut that starts and stops a dictation from any application.

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{
    GlobalShortcutExt, Modifiers, Shortcut, ShortcutEvent, ShortcutState,
};

use crate::config::HotkeyMode;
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

/// Replace the registered shortcut. On failure the previous one stays active.
pub fn apply(app: &AppHandle, previous: &str, wanted: &str) -> Result<(), String> {
    let new = parse(wanted)?;
    let old = parse(previous).ok().flatten();
    let shortcuts = app.global_shortcut();
    let controller = app.state::<Controller>();

    if new == old && new.is_some_and(|s| shortcuts.is_registered(s)) {
        controller.set_hotkey_active(true);
        return Ok(());
    }
    if let Some(old) = old {
        let _ = shortcuts.unregister(old);
    }
    let Some(new) = new else {
        controller.set_hotkey_active(false);
        return Ok(());
    };
    if shortcuts.register(new).is_ok() {
        controller.set_hotkey_active(true);
        return Ok(());
    }
    // Registration only fails when the combination is already taken
    let restored = old.is_some_and(|old| shortcuts.register(old).is_ok());
    controller.set_hotkey_active(restored);
    Err(format!(
        "\"{}\" is already used by another application: choose another shortcut",
        wanted.trim()
    ))
}

/// Let go of the shortcut while the Settings window records a new one:
/// otherwise pressing the current combination there would start a dictation
/// instead of reaching the field.
pub fn pause(app: &AppHandle) {
    let settings = app.state::<Controller>().settings();
    if let Ok(Some(current)) = parse(&settings.hotkey) {
        let _ = app.global_shortcut().unregister(current);
    }
}

/// Take the saved shortcut back after `pause`.
pub fn resume(app: &AppHandle) {
    let controller = app.state::<Controller>();
    let active = match parse(&controller.settings().hotkey) {
        Ok(Some(current)) => {
            let shortcuts = app.global_shortcut();
            shortcuts.is_registered(current) || shortcuts.register(current).is_ok()
        }
        _ => false,
    };
    controller.set_hotkey_active(active);
}

/// Called by the plugin whenever the registered shortcut is pressed or released.
pub fn on_event(app: &AppHandle, _shortcut: &Shortcut, event: ShortcutEvent) {
    let mode = app.state::<Controller>().settings().hotkey_mode;
    match (mode, event.state) {
        (HotkeyMode::Toggle, ShortcutState::Pressed) => controller::toggle(app),
        (HotkeyMode::Hold, ShortcutState::Pressed) => controller::start(app),
        (HotkeyMode::Hold, ShortcutState::Released) => controller::stop(app),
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
}
