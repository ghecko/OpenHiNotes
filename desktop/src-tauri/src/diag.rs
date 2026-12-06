//! A diagnostic log, written only when asked for.
//!
//! Start the app with the environment variable `OPENHINOTES_DICTATION_LOG=1`
//! and it writes what it does to `dictation.log`, next to its settings:
//! shortcuts as they arrive, which of Ctrl, Alt, Shift and Win Windows
//! reports as down, how long a text waited for them, how it was delivered.
//!
//! Never what was dictated, the server address or the API key: lengths,
//! states and timings only, so that the file can be attached to a bug report
//! as it is.

use std::fmt::Arguments;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const ENV: &str = "OPENHINOTES_DICTATION_LOG";
const FILE: &str = "dictation.log";
/// The log of one debugging session, not an archive: past this size the
/// next start begins a new file
const MAX_BYTES: u64 = 512 * 1024;

struct Log {
    file: Mutex<File>,
    started: Instant,
}

static LOG: OnceLock<Log> = OnceLock::new();

/// Whether `value` of the environment variable asks for the log.
fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|value| !matches!(value.trim(), "" | "0" | "false" | "no" | "off"))
}

/// Open the log in `dir` if the environment asks for one. Without it, every
/// `diag!` is a no-op.
pub fn start(dir: &Path) {
    if !asked(std::env::var(ENV).ok().as_deref()) {
        return;
    }
    let path = dir.join(FILE);
    let grown = fs::metadata(&path).is_ok_and(|meta| meta.len() > MAX_BYTES);
    let _ = fs::create_dir_all(dir);
    let mut options = OpenOptions::new();
    if grown {
        options.write(true).truncate(true);
    } else {
        options.append(true);
    }
    let Ok(file) = options.create(true).open(&path) else {
        return;
    };
    let _ = LOG.set(Log {
        file: Mutex::new(file),
        started: Instant::now(),
    });
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    write(format_args!(
        "---- OpenHiNotes Dictation {} started (unix time {unix}). Times below are seconds since then.",
        env!("CARGO_PKG_VERSION")
    ));
}

pub fn enabled() -> bool {
    LOG.get().is_some()
}

/// One line of the log. Use the `diag!` macro.
pub fn write(line: Arguments) {
    let Some(log) = LOG.get() else {
        return;
    };
    let at = log.started.elapsed().as_secs_f64();
    if let Ok(mut file) = log.file.lock() {
        let _ = writeln!(file, "{at:>9.3}  {line}");
    }
}

/// Write a line to the diagnostic log, if there is one. Never pass it text
/// that was dictated: its length says enough.
#[macro_export]
macro_rules! diag {
    ($($arg:tt)*) => {
        $crate::diag::write(format_args!($($arg)*))
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_written_when_asked_for() {
        assert!(!asked(None));
        for off in ["", " ", "0", "false", "no", "off"] {
            assert!(!asked(Some(off)), "{off:?}");
        }
        for on in ["1", "true", "yes", "on"] {
            assert!(asked(Some(on)), "{on:?}");
        }
    }

    #[test]
    fn without_a_log_a_line_goes_nowhere() {
        // No log was started in the tests: this must simply do nothing
        assert!(!enabled());
        crate::diag!("{} characters typed", 12);
    }
}
