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
    if new == old && new.is_some_and(|s| app.global_shortcut().is_registered(s)) {
        return Ok(());
    }
    if let Some(old) = old {
        let _ = app.global_shortcut().unregister(old);
    }
    if let Some(new) = new {
        if let Err(error) = app.global_shortcut().register(new) {
            if let Some(old) = old {
                let _ = app.global_shortcut().register(old);
            }
            return Err(format!(
                "Could not take \"{}\": another application may already use it ({error})",
                wanted.trim()
            ));
        }
    }
    Ok(())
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
