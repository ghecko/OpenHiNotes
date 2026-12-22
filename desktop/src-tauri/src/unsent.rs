//! The dictations that did not go through, as files.
//!
//! A dictation that works leaves nothing behind. When one fails (the server
//! cannot be reached, nothing was understood, the wait was cancelled) its
//! recording is written to the `dictations` folder of the app, so that what
//! was said can be listened to and sent again, also after a restart. The
//! Dictation tab lists them; one that is sent again with success is removed.
//!
//! Only the most recent ones are kept, and not for ever: it is somebody's
//! voice, and nobody looks after that folder.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use crate::config::Trigger;

const FOLDER: &str = "dictations";
const EXTENSION: &str = "wav";
/// How many are kept
const CAPACITY: usize = 30;
/// ... and for how long
const KEPT_FOR: Duration = Duration::from_secs(30 * 24 * 3600);

/// One recording of the folder.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Entry {
    pub file: String,
    pub seconds: f32,
    /// Why it did not go through. None for one of an earlier run.
    pub reason: Option<String>,
    /// What started it, for its language. The main shortcut after a restart.
    #[serde(skip)]
    pub trigger: Trigger,
}

#[derive(Debug)]
pub struct Unsent {
    dir: PathBuf,
    /// Most recent first
    entries: Vec<Entry>,
}

/// A name from the window is only ever one of the recordings in the folder.
fn is_plain_name(file: &str) -> bool {
    Path::new(file).extension().and_then(|e| e.to_str()) == Some(EXTENSION)
        && !file.contains(['/', '\\', ':'])
}

/// Length of a WAV file as this app writes them: the bytes per second are at
/// 28, the audio starts at 44.
fn seconds_of(path: &Path) -> f32 {
    let mut head = [0u8; 44];
    let read = fs::File::open(path).and_then(|mut file| {
        file.read_exact(&mut head)?;
        file.metadata()
    });
    let rate = u32::from_le_bytes([head[28], head[29], head[30], head[31]]);
    match read {
        Ok(meta) if rate > 0 => meta.len().saturating_sub(44) as f32 / rate as f32,
        _ => 0.0,
    }
}

impl Unsent {
    /// The recordings earlier runs left in the app's folder.
    pub fn open(config_dir: &Path) -> Self {
        let dir = config_dir.join(FOLDER);
        let mut entries = Vec::new();
        for found in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let file = found.file_name().to_string_lossy().into_owned();
            if !is_plain_name(&file) {
                continue;
            }
            let age = found
                .metadata()
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|at| SystemTime::now().duration_since(at).ok());
            if age.is_some_and(|age| age > KEPT_FOR) {
                let _ = fs::remove_file(found.path());
                continue;
            }
            entries.push(Entry {
                seconds: seconds_of(&found.path()),
                file,
                reason: None,
                trigger: Trigger::Main,
            });
        }
        // They are named after the time they were made
        entries.sort_by(|a, b| b.file.cmp(&a.file));
        let mut unsent = Self { dir, entries };
        unsent.prune();
        unsent
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    fn prune(&mut self) {
        while self.entries.len() > CAPACITY {
            if let Some(oldest) = self.entries.pop() {
                let _ = fs::remove_file(self.dir.join(oldest.file));
            }
        }
    }

    /// Write a recording to the folder. Returns the name of its file.
    pub fn add(
        &mut self,
        wav: &[u8],
        trigger: Trigger,
        reason: &str,
        now: chrono::DateTime<chrono::Local>,
    ) -> Result<String, String> {
        let failed = |e: std::io::Error| format!("Could not keep the recording: {e}");
        fs::create_dir_all(&self.dir).map_err(failed)?;
        let stem = format!("Dictation-{}", now.format("%Y-%m-%d-%H%M%S"));
        let mut file = format!("{stem}.{EXTENSION}");
        let mut again = 1;
        while self.dir.join(&file).exists() {
            again += 1;
            file = format!("{stem}-{again}.{EXTENSION}");
        }
        let path = self.dir.join(&file);
        if let Err(error) = fs::write(&path, wav) {
            // Half a file is worth nothing (the disk is full)
            let _ = fs::remove_file(&path);
            return Err(failed(error));
        }
        self.entries.insert(
            0,
            Entry {
                file: file.clone(),
                seconds: seconds_of(&path),
                reason: Some(reason.to_string()),
                trigger,
            },
        );
        self.prune();
        Ok(file)
    }

    /// Sending it again failed too.
    pub fn failed_again(&mut self, file: &str, reason: &str) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.file == file) {
            entry.reason = Some(reason.to_string());
        }
    }

    /// The audio of a listed recording, and what started it.
    pub fn read(&self, file: &str) -> Result<(Vec<u8>, Trigger), String> {
        let entry = self
            .entries
            .iter()
            .find(|e| e.file == file)
            .ok_or("This recording is no longer there")?;
        let wav =
            fs::read(self.dir.join(&entry.file)).map_err(|e| format!("Could not read it: {e}"))?;
        Ok((wav, entry.trigger))
    }

    /// Remove a recording: its text came back, or the user deleted it.
    pub fn remove(&mut self, file: &str) -> Result<(), String> {
        if !self.entries.iter().any(|e| e.file == file) {
            return Ok(());
        }
        match fs::remove_file(self.dir.join(file)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("Could not delete {file}: {e}"))
            }
            _ => {
                self.entries.retain(|e| e.file != file);
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::encode_wav;
    use chrono::TimeZone;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ohn-unsent-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn at(second: u32) -> chrono::DateTime<chrono::Local> {
        chrono::Local
            .with_ymd_and_hms(2026, 12, 22, 9, 30, second)
            .unwrap()
    }

    #[test]
    fn a_failed_dictation_is_found_again_after_a_restart() {
        let dir = folder("restart");
        let wav = encode_wav(&vec![0.1; 32_000], 16_000);
        let mut unsent = Unsent::open(&dir);
        assert!(unsent.entries().is_empty(), "no folder yet, and no error");
        let file = unsent
            .add(&wav, Trigger::Second, "Server unreachable", at(5))
            .unwrap();
        assert_eq!(file, "Dictation-2026-12-22-093005.wav");
        // Two in the same second do not overwrite each other
        let other = unsent.add(&wav, Trigger::Main, "x", at(5)).unwrap();
        assert_ne!(file, other);
        assert_eq!(unsent.read(&file).unwrap(), (wav.clone(), Trigger::Second));
        unsent.failed_again(&file, "Timeout");
        assert_eq!(unsent.entries()[1].reason.as_deref(), Some("Timeout"));

        let mut later = Unsent::open(&dir);
        assert_eq!(later.entries().len(), 2);
        assert_eq!(later.entries()[0].seconds, 2.0);
        assert_eq!(later.entries()[0].reason, None);
        later.remove(&file).unwrap();
        assert!(!later.dir().join(&file).exists());
        assert!(later.read(&file).is_err());
        // Deleted by hand in the folder: gone from the list as well
        fs::remove_file(later.dir().join(&other)).unwrap();
        later.remove(&other).unwrap();
        assert!(later.entries().is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_the_most_recent_ones_are_kept() {
        let dir = folder("prune");
        let wav = encode_wav(&[0.1; 160], 16_000);
        let mut unsent = Unsent::open(&dir);
        for second in 0..=CAPACITY as u32 {
            unsent.add(&wav, Trigger::Main, "x", at(second)).unwrap();
        }
        assert_eq!(unsent.entries().len(), CAPACITY);
        assert!(!unsent
            .dir()
            .join("Dictation-2026-12-22-093000.wav")
            .exists());
        assert!(unsent
            .dir()
            .join("Dictation-2026-12-22-093001.wav")
            .exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nothing_outside_the_list_can_be_read_or_removed() {
        let dir = folder("outside");
        fs::create_dir_all(dir.join(FOLDER)).unwrap();
        fs::write(dir.join("settings.json"), "{}").unwrap();
        fs::write(dir.join(FOLDER).join("notes.txt"), "mine").unwrap();
        let mut unsent = Unsent::open(&dir);
        assert!(unsent.entries().is_empty());
        for name in ["../settings.json", "notes.txt", "..", ""] {
            assert!(unsent.read(name).is_err(), "{name}");
            unsent.remove(name).unwrap();
        }
        assert!(dir.join("settings.json").exists());
        assert!(dir.join(FOLDER).join("notes.txt").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
