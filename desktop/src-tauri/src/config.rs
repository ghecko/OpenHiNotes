//! Settings (a JSON file in the app's config folder) and the API key (the
//! Windows Credential Manager, never the JSON file).

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::microphones::Choice;

/// What the hotkey does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum HotkeyMode {
    /// Press once to start, press again to stop
    #[default]
    Toggle,
    /// Record while the keys are held down
    Hold,
}

/// Where the transcribed text goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OutputMode {
    /// Typed as keystrokes into the focused window
    #[default]
    Type,
    /// Put in the clipboard and pasted with Ctrl+V (faster for long texts)
    Paste,
    /// Only put in the clipboard
    Clipboard,
}

/// What a left click on the tray icon does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TrayClick {
    /// Show or hide the small window
    #[default]
    Widget,
    /// Start or stop a dictation straight away
    Dictate,
}

/// How the small window stays out of the way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WidgetStyle {
    /// A bar that stays on screen
    #[default]
    Bar,
    /// A bubble that stays on screen and opens into the bar under the mouse
    Bubble,
    /// Hidden: the bar comes up next to the tray icon while the mouse is
    /// over the icon
    Hover,
}

/// Where the mark sits, relative to the arrow of the mouse pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BadgePosition {
    /// Against the lower right of the arrow, where Windows puts its own
    /// "working" ring: it reads as part of the pointer and hides nothing of
    /// what is pointed at. The positions of the first version of the mark
    /// (a larger disc, further away) are read as this one.
    #[default]
    #[serde(alias = "above", alias = "right", alias = "below")]
    Corner,
    /// Centred under the arrow
    Under,
    /// Just above the tip
    Top,
}

/// How large the mark is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BadgeSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl BadgeSize {
    /// Diameter of the disc, in logical pixels. The arrow of the standard
    /// pointer is 12 wide and 19 tall.
    pub fn diameter(self) -> f64 {
        match self {
            BadgeSize::Small => 10.0,
            BadgeSize::Medium => 14.0,
            BadgeSize::Large => 20.0,
        }
    }
}

/// What started a dictation. It decides the language and whether Enter
/// follows the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Trigger {
    /// The main shortcut, the tray icon or the button of the small window
    #[default]
    Main,
    /// The second shortcut
    Second,
}

/// `second_language` when the second shortcut uses the language of the first
pub const SAME_LANGUAGE: &str = "same";

/// How many global shortcuts the settings hold: the main one, the second
/// one, the one that corrects, the one that erases and the one that records
/// a meeting, in that order.
pub const SHORTCUTS: usize = 5;

/// Whether the server's LLM restores the user's vocabulary in a dictation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Correction {
    #[default]
    Off,
    /// After the text is there, when asked for: a shortcut, the button, the menu
    Ask,
    /// Every dictation, before its text is typed
    Always,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Base URL of the OpenHiNotes instance, without `/api`
    pub server_url: String,
    /// The microphones to use, the preferred one first: names, or parts of
    /// names ("HiDock" matches the H1 and the P1). The first one plugged in
    /// is used; none = the Windows default input device.
    pub microphones: Vec<String>,
    /// Names of the microphones never to be used
    pub microphones_never: Vec<String>,
    /// The single microphone of the settings files written before there was
    /// a list. Read once, as a list of one.
    #[serde(rename = "microphone", skip_serializing)]
    pub(crate) old_microphone: String,
    /// Write the recording of a dictation that fails to the app's folder
    pub keep_failed: bool,
    /// Language code sent to the server ("fr", "en", ...). Empty = detect.
    pub language: String,
    /// Global shortcut, e.g. "Ctrl+Alt+Space". Empty = none.
    pub hotkey: String,
    pub hotkey_mode: HotkeyMode,
    /// A second global shortcut, with its own language and ending. Empty = none.
    pub second_hotkey: String,
    /// Language of a dictation started with the second shortcut: a code,
    /// empty = detect, "same" = `language`.
    pub second_language: String,
    /// Press Enter after the text of a dictation started with the second
    /// shortcut (sends the message in a chat, runs the line in a terminal)
    pub second_send: bool,
    pub correction: Correction,
    /// Global shortcut that corrects the last dictation. Empty = none.
    pub correct_hotkey: String,
    /// Global shortcut that erases the last dictation. Empty = none.
    pub erase_hotkey: String,
    pub output: OutputMode,
    pub tray_click: TrayClick,
    /// A bar, a bubble, or nothing until the mouse is over the tray icon
    pub widget_style: WidgetStyle,
    /// Show the small window when the app starts. Off = only the tray icon,
    /// until the icon is clicked.
    pub show_at_startup: bool,
    /// Show a mark next to the mouse pointer while recording and transcribing
    pub pointer_badge: bool,
    pub pointer_badge_position: BadgePosition,
    pub pointer_badge_size: BadgeSize,
    /// A recording stops by itself after this long
    pub max_seconds: u32,
    /// Add a space after the text, so two dictations in a row do not stick together
    pub trailing_space: bool,
    /// Top-left corner of the small window, in physical pixels. None = bottom right.
    pub widget_position: Option<(i32, i32)>,
    /// Meeting recordings: the output whose sound is recorded (what the
    /// others say). "*" = every output at once, a device name or part of
    /// one, or empty = the default output of the system, followed when it
    /// changes.
    pub meeting_output: String,
    /// Meeting recordings: the microphone. Same rules.
    pub meeting_microphone: String,
    /// Ask the server to keep the audio of a meeting next to its transcript
    /// (the server only does when its administrator allows it)
    pub meeting_keep_audio: bool,
    /// Global shortcut that starts and stops a meeting recording. Empty = none.
    pub meeting_hotkey: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            server_url: String::new(),
            microphones: Vec::new(),
            microphones_never: Vec::new(),
            old_microphone: String::new(),
            keep_failed: true,
            language: String::new(),
            hotkey: "Ctrl+Alt+Space".into(),
            hotkey_mode: HotkeyMode::Toggle,
            second_hotkey: String::new(),
            second_language: SAME_LANGUAGE.into(),
            second_send: false,
            correction: Correction::Off,
            correct_hotkey: String::new(),
            erase_hotkey: String::new(),
            output: OutputMode::Type,
            tray_click: TrayClick::Widget,
            widget_style: WidgetStyle::Bar,
            show_at_startup: true,
            pointer_badge: true,
            pointer_badge_position: BadgePosition::Corner,
            pointer_badge_size: BadgeSize::Medium,
            max_seconds: 300,
            trailing_space: true,
            widget_position: None,
            // A meeting application plays where it was told to, which is
            // often not the default output of the system
            meeting_output: crate::meeting::session::EVERY_OUTPUT.into(),
            meeting_microphone: String::new(),
            meeting_keep_audio: true,
            meeting_hotkey: String::new(),
        }
    }
}

pub const MIN_MAX_SECONDS: u32 = 10;
pub const MAX_MAX_SECONDS: u32 = 1800;

impl Settings {
    /// Trim what the user typed and keep numbers in range.
    pub fn cleaned(mut self) -> Self {
        self.server_url = self.server_url.trim().to_string();
        let old_microphone = std::mem::take(&mut self.old_microphone);
        if self.microphones.is_empty() {
            self.microphones.push(old_microphone);
        }
        self.microphones = cleaned_names(self.microphones);
        self.microphones_never = cleaned_names(self.microphones_never);
        self.language = self.language.trim().to_lowercase();
        if self.language == "auto" {
            self.language.clear();
        }
        self.hotkey = self.hotkey.trim().to_string();
        self.second_hotkey = self.second_hotkey.trim().to_string();
        self.correct_hotkey = self.correct_hotkey.trim().to_string();
        self.erase_hotkey = self.erase_hotkey.trim().to_string();
        self.second_language = self.second_language.trim().to_lowercase();
        if self.second_language == "auto" {
            self.second_language.clear();
        }
        self.max_seconds = self.max_seconds.clamp(MIN_MAX_SECONDS, MAX_MAX_SECONDS);
        self.meeting_output = self.meeting_output.trim().to_string();
        self.meeting_microphone = self.meeting_microphone.trim().to_string();
        self.meeting_hotkey = self.meeting_hotkey.trim().to_string();
        self
    }

    pub fn microphone_choice(&self) -> Choice {
        Choice {
            order: self.microphones.clone(),
            never: self.microphones_never.clone(),
        }
    }

    /// Language sent to the server for a dictation started by `trigger`.
    /// Empty = detect.
    pub fn language_for(&self, trigger: Trigger) -> &str {
        match trigger {
            Trigger::Second if self.second_language != SAME_LANGUAGE => &self.second_language,
            _ => &self.language,
        }
    }

    /// Whether Enter follows the text of a dictation started by `trigger`.
    /// Only the second shortcut can ask for it: the main shortcut, the tray
    /// icon and the button never press Enter.
    pub fn presses_enter(&self, trigger: Trigger) -> bool {
        trigger == Trigger::Second && self.second_send
    }

    pub fn load(dir: &Path) -> Self {
        match fs::read_to_string(settings_path(dir)) {
            Ok(text) => serde_json::from_str::<Settings>(&text)
                .map(Settings::cleaned)
                .unwrap_or_default(),
            Err(_) => Settings::default(),
        }
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        let path = settings_path(dir);
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        // Write next to the file, then rename: a crash never leaves half a file
        fs::write(&tmp, json).map_err(|e| format!("Could not write {}: {e}", tmp.display()))?;
        fs::rename(&tmp, &path).map_err(|e| format!("Could not write {}: {e}", path.display()))
    }
}

/// Trimmed, without the empty ones and the ones that are there twice.
pub fn cleaned_names(names: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for name in names {
        let name = name.trim();
        if !name.is_empty() && !kept.iter().any(|k| k.eq_ignore_ascii_case(name)) {
            kept.push(name.to_string());
        }
    }
    kept
}

fn settings_path(dir: &Path) -> PathBuf {
    dir.join("settings.json")
}

/// The first characters of a key, enough to recognise it ("ohn_AbC123…").
pub fn key_hint(key: &str) -> String {
    let head: String = key.chars().take(10).collect();
    format!("{head}…")
}

#[cfg(windows)]
mod key_store {
    const SERVICE: &str = "OpenHiNotes Dictation";
    const ACCOUNT: &str = "api-key";

    fn entry() -> Result<keyring::Entry, String> {
        keyring::Entry::new(SERVICE, ACCOUNT).map_err(|e| format!("Credential Manager: {e}"))
    }

    pub fn load() -> Option<String> {
        entry().ok()?.get_password().ok().filter(|k| !k.is_empty())
    }

    pub fn store(key: &str) -> Result<(), String> {
        entry()?
            .set_password(key)
            .map_err(|e| format!("Could not save the key in the Credential Manager: {e}"))
    }

    pub fn delete() -> Result<(), String> {
        match entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!(
                "Could not remove the key from the Credential Manager: {e}"
            )),
        }
    }
}

/// Outside Windows the app is only built to develop and test it: the key comes
/// from the `OPENHINOTES_API_KEY` environment variable and is never written.
#[cfg(not(windows))]
mod key_store {
    pub fn load() -> Option<String> {
        std::env::var("OPENHINOTES_API_KEY")
            .ok()
            .filter(|k| !k.is_empty())
    }

    pub fn store(_key: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn delete() -> Result<(), String> {
        Ok(())
    }
}

pub use key_store::{delete as delete_api_key, load as load_api_key, store as store_api_key};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_fill_missing_fields() {
        let s: Settings =
            serde_json::from_str(r#"{"server_url": "https://notes.example"}"#).unwrap();
        assert_eq!(s.server_url, "https://notes.example");
        assert_eq!(s.hotkey, "Ctrl+Alt+Space");
        assert_eq!(s.output, OutputMode::Type);
        assert_eq!(s.max_seconds, 300);
        assert!(s.trailing_space);
        assert!(s.show_at_startup);
        // A settings file written before the pointer mark existed
        assert!(s.pointer_badge);
        assert_eq!(s.pointer_badge_position, BadgePosition::Corner);
        assert_eq!(s.pointer_badge_size, BadgeSize::Medium);
        // ... and before the second shortcut: none, and nothing presses Enter
        assert_eq!(s.second_hotkey, "");
        assert_eq!(s.second_language, SAME_LANGUAGE);
        assert!(!s.second_send);
        assert!(!s.presses_enter(Trigger::Main));
        assert!(!s.presses_enter(Trigger::Second));
        // ... before failed dictations were kept as files
        assert!(s.keep_failed);
        // ... before the small window had other shapes than its bar
        assert_eq!(s.widget_style, WidgetStyle::Bar);
        // ... and before meetings were recorded: every output, the default
        // microphone, no shortcut
        assert_eq!(s.meeting_output, "*");
        assert_eq!(s.meeting_microphone, "");
        assert_eq!(s.meeting_hotkey, "");
        assert!(s.meeting_keep_audio);
    }

    #[test]
    fn positions_of_the_first_mark_do_not_reset_the_settings() {
        // A file saved when the mark was a larger disc "above", "right" or
        // "below": an unknown value would throw the whole file away
        for old in ["above", "right", "below"] {
            let json = format!(r#"{{"hotkey": "F9", "pointer_badge_position": "{old}"}}"#);
            let s: Settings = serde_json::from_str(&json).unwrap();
            assert_eq!(s.pointer_badge_position, BadgePosition::Corner, "{old}");
            assert_eq!(s.hotkey, "F9");
        }
        let s: Settings = serde_json::from_str(
            r#"{"pointer_badge_position": "under", "pointer_badge_size": "small"}"#,
        )
        .unwrap();
        assert_eq!(s.pointer_badge_position, BadgePosition::Under);
        assert_eq!(s.pointer_badge_size, BadgeSize::Small);
        // Written back under the new names
        let json = serde_json::to_string(&Settings::default()).unwrap();
        assert!(
            json.contains(r#""pointer_badge_position":"corner""#),
            "{json}"
        );
        assert!(json.contains(r#""pointer_badge_size":"medium""#), "{json}");
    }

    #[test]
    fn the_microphone_of_an_older_version_becomes_a_list_of_one() {
        let s: Settings =
            serde_json::from_str(r#"{"microphone": " HiDock ", "hotkey": "F9"}"#).unwrap();
        let s = s.cleaned();
        assert_eq!(s.microphones, ["HiDock"]);
        assert_eq!(s.hotkey, "F9");
        // Written back as a list only: once emptied, the list stays empty
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains(r#""microphone":"#), "{json}");
        let none: Settings = serde_json::from_str(r#"{"microphone": ""}"#).unwrap();
        assert!(none.cleaned().microphones.is_empty());
        // A list wins over what is left of the older version
        let both: Settings =
            serde_json::from_str(r#"{"microphone": "Old", "microphones": ["A", " a", ""]}"#)
                .unwrap();
        assert_eq!(both.cleaned().microphones, ["A"]);
    }

    #[test]
    fn second_shortcut_has_its_own_language() {
        let mut s = Settings {
            language: "fr".into(),
            ..Settings::default()
        };
        // "same" follows the main language, whatever it becomes
        assert_eq!(s.language_for(Trigger::Main), "fr");
        assert_eq!(s.language_for(Trigger::Second), "fr");
        s.second_language = "en".into();
        assert_eq!(s.language_for(Trigger::Main), "fr");
        assert_eq!(s.language_for(Trigger::Second), "en");
        // Empty = detect, only for the second shortcut
        s.second_language.clear();
        assert_eq!(s.language_for(Trigger::Main), "fr");
        assert_eq!(s.language_for(Trigger::Second), "");
    }

    #[test]
    fn only_the_second_shortcut_can_press_enter() {
        let s = Settings {
            second_send: true,
            ..Settings::default()
        };
        assert!(s.presses_enter(Trigger::Second));
        assert!(!s.presses_enter(Trigger::Main));
        assert!(!Settings::default().presses_enter(Trigger::Second));
    }

    #[test]
    fn cleaned_trims_and_clamps() {
        let s = Settings {
            server_url: "  https://notes.example/ ".into(),
            language: " Auto ".into(),
            hotkey: " F9 ".into(),
            second_hotkey: " Ctrl+Alt+Enter ".into(),
            second_language: " AUTO ".into(),
            max_seconds: 3,
            ..Settings::default()
        }
        .cleaned();
        assert_eq!(s.server_url, "https://notes.example/");
        assert_eq!(s.language, "");
        assert_eq!(s.hotkey, "F9");
        assert_eq!(s.second_hotkey, "Ctrl+Alt+Enter");
        assert_eq!(s.second_language, "");
        assert_eq!(
            Settings {
                second_language: " Same ".into(),
                ..Settings::default()
            }
            .cleaned()
            .second_language,
            SAME_LANGUAGE
        );
        assert_eq!(s.max_seconds, MIN_MAX_SECONDS);
        assert_eq!(
            Settings {
                language: "FR".into(),
                ..Settings::default()
            }
            .cleaned()
            .language,
            "fr"
        );
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = std::env::temp_dir().join(format!("ohn-dictation-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let s = Settings {
            server_url: "https://notes.example".into(),
            microphones: vec!["HiDock".into(), "Microphone Array".into()],
            microphones_never: vec!["Microphone (Dock)".into()],
            keep_failed: false,
            output: OutputMode::Paste,
            hotkey_mode: HotkeyMode::Hold,
            second_hotkey: "Ctrl+Alt+Enter".into(),
            second_language: "en".into(),
            second_send: true,
            show_at_startup: false,
            widget_position: Some((-1200, 40)),
            ..Settings::default()
        };
        s.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), s);
        // A broken file falls back to defaults instead of crashing at startup
        fs::write(dir.join("settings.json"), "{ not json").unwrap();
        assert_eq!(Settings::load(&dir), Settings::default());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn key_hint_shows_only_the_start() {
        let hint = key_hint("ohn_AbC123secretsecretsecret");
        assert_eq!(hint, "ohn_AbC123…");
    }
}
