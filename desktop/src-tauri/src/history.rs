//! The last few dictations, so that a text that went to the wrong window, or
//! was typed over, can be copied again from the tray menu.
//!
//! They only live in memory: nothing here is ever written to disk, and the
//! list is gone when the app quits or when the user empties it.

use std::collections::VecDeque;

/// How many dictations are kept
pub const CAPACITY: usize = 10;
/// A menu line longer than this is cut
const LABEL_CHARS: usize = 60;

#[derive(Debug, Default)]
pub struct History {
    /// Most recent first
    texts: VecDeque<String>,
}

impl History {
    pub fn push(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        self.texts.push_front(text);
        self.texts.truncate(CAPACITY);
    }

    pub fn latest(&self) -> Option<&str> {
        self.get(0)
    }

    /// 0 is the most recent dictation.
    pub fn get(&self, index: usize) -> Option<&str> {
        self.texts.get(index).map(String::as_str)
    }

    /// Put `text` in place of the most recent dictation (its corrected
    /// version: the same dictation, not a new one).
    pub fn replace_latest(&mut self, text: String) {
        if let Some(latest) = self.texts.front_mut() {
            *latest = text;
        }
    }

    pub fn clear(&mut self) {
        self.texts.clear();
    }

    /// One line per dictation for a menu, most recent first.
    pub fn labels(&self) -> Vec<String> {
        self.texts.iter().map(|text| label(text)).collect()
    }
}

/// One dictation as a line of a menu: its beginning, on one line.
///
/// Menus read `&` as "underline the next letter", so it is doubled to be
/// shown as itself.
pub fn label(text: &str) -> String {
    let mut line: String = text.chars().take(LABEL_CHARS).collect();
    if text.chars().count() > LABEL_CHARS {
        line = format!("{}…", line.trim_end());
    }
    line.replace('&', "&&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn most_recent_comes_first() {
        let mut history = History::default();
        assert_eq!(history.latest(), None);
        history.push("one".into());
        history.push("two".into());
        assert_eq!(history.latest(), Some("two"));
        assert_eq!(history.get(1), Some("one"));
        assert_eq!(history.get(2), None);
        assert_eq!(history.labels(), ["two", "one"]);
    }

    #[test]
    fn the_oldest_is_dropped_when_full() {
        let mut history = History::default();
        for n in 0..CAPACITY + 3 {
            history.push(format!("dictation {n}"));
        }
        assert_eq!(history.labels().len(), CAPACITY);
        assert_eq!(history.latest(), Some("dictation 12"));
        assert_eq!(history.get(CAPACITY - 1), Some("dictation 3"));
    }

    #[test]
    fn the_same_text_twice_is_kept_twice() {
        let mut history = History::default();
        history.push("yes".into());
        history.push("yes".into());
        assert_eq!(history.labels(), ["yes", "yes"]);
    }

    #[test]
    fn nothing_is_not_a_dictation() {
        let mut history = History::default();
        history.push(String::new());
        assert_eq!(history.latest(), None);
    }

    #[test]
    fn a_corrected_text_takes_the_place_of_its_dictation() {
        let mut history = History::default();
        history.replace_latest("nothing to replace".into());
        assert_eq!(history.latest(), None);
        history.push("one".into());
        history.push("vox up".into());
        history.replace_latest("VoxHub".into());
        assert_eq!(history.labels(), ["VoxHub", "one"]);
    }

    #[test]
    fn emptied_on_request() {
        let mut history = History::default();
        history.push("secret".into());
        history.clear();
        assert_eq!(history.latest(), None);
        assert!(history.labels().is_empty());
    }

    #[test]
    fn a_long_text_is_cut_for_the_menu() {
        let text = "é".repeat(LABEL_CHARS - 1) + " and then a lot more than fits on a line";
        let line = label(&text);
        assert_eq!(line.chars().count(), LABEL_CHARS);
        assert!(line.ends_with('…'));
        // Cut between characters, never inside one
        assert!(line.starts_with("ééé"));
        assert_eq!(label("short"), "short");
        let exact = "a".repeat(LABEL_CHARS);
        assert_eq!(label(&exact), exact);
    }

    #[test]
    fn an_ampersand_is_shown_as_itself() {
        assert_eq!(label("R&D"), "R&&D");
    }
}
