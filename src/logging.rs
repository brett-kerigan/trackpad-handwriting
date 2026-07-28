//! Release-build diagnostics. `trackpad-handwriting.exe` is built with
//! `windows_subsystem = "windows"` in release (see `main.rs`), so a plain
//! `eprintln!` from any of the hardening call sites -- hook/tray/autostart/
//! mousefilter setup failures, corrupt-template recovery, ... -- has no
//! console to reach. Those are exactly the diagnostics that mattered most
//! during the 2026-07-19 hardware round. `log` gives every one of those
//! sites a durable destination instead: a plain text file under the same
//! per-user data directory as `config.ron`/`user_templates.ron` (see
//! `paths.rs`), plus the same `eprintln!` as before so a debug build (or a
//! console dev tool like `handwrite.exe`) still shows it live.
//!
//! Deliberately NOT `#[cfg(windows)]` at the module level: `recognizer::store`
//! (cross-platform, no Windows dependency) needs to log its own corrupt-file
//! recovery warnings, so `log` itself has to be callable from non-Windows
//! builds too -- it just degrades to console-only there, since there is no
//! `%APPDATA%` to write a file under.

use std::io::Write;

const LOG_FILE_NAME: &str = "handwriting.log";
/// Truncate the log once it grows past this. Checked once at startup only
/// (see `truncate_if_large`, called from `main`) -- never on the per-`log()`
/// call hot path, so an individual log call never pays for a size check.
const MAX_LOG_BYTES: u64 = 1024 * 1024;

#[cfg(windows)]
fn log_path() -> std::path::PathBuf {
    crate::paths::data_dir().join(LOG_FILE_NAME)
}

/// Append one timestamped line to the log file, and always `eprintln!` too
/// (harmless with no console attached -- a release `trackpad-handwriting.exe` has
/// none -- and the only way a debug build or a console dev tool actually
/// sees this live). Best-effort: any failure to open/write the file is
/// silently ignored, and this never panics -- logging must never be the
/// reason the app misbehaves.
pub fn log(msg: &str) {
    eprintln!("{msg}");
    // The test harness must not write into the user's real data directory:
    // `store`'s corrupt-file recovery tests deliberately call this, and a
    // test run should never touch `%APPDATA%\TrackpadHandwriting`.
    if cfg!(test) {
        return;
    }
    #[cfg(windows)]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let line = format!("{secs} {msg}\n");
        if let Ok(mut f) =
            std::fs::OpenOptions::new().create(true).append(true).open(log_path())
        {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

/// Truncate the log file if it has grown past `MAX_LOG_BYTES`. Call once at
/// startup, before anything else this run might `log()` -- a plain
/// size-check-then-`File::create` (i.e. truncate), not a rotation scheme;
/// nothing here needs the old contents preserved, just bounded growth.
/// Best-effort, like `log`: any error (can't stat, can't recreate) is
/// silently ignored and just leaves the existing file as-is.
#[cfg(windows)]
pub fn truncate_if_large() {
    let path = log_path();
    let Ok(meta) = std::fs::metadata(&path) else { return };
    if meta.len() > MAX_LOG_BYTES {
        let _ = std::fs::File::create(&path);
    }
}
