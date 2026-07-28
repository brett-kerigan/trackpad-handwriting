#![cfg(windows)]
//! Where the app's two persistent data files actually live:
//! `%APPDATA%\TrackpadHandwriting`, not wherever the exe happens to sit.
//!
//! Both files used to be plain relative paths (`config.ron`, `user_templates.ron`)
//! resolved against the process's current directory, which `main()` anchors to
//! the exe's own directory at startup. That directory is normally fine -- until
//! it's `target\release\`, which is exactly where a dev build's exe lives. Every
//! `cargo clean` (and every fresh clone) deletes `target\` wholesale, taking the
//! user's hand-recorded `user_templates.ron` with it. Moving both files to the
//! per-user `%APPDATA%` tree, standard practice for Windows app data, removes
//! that trap for good: nothing under `target\` (or the repo) is load-bearing
//! for a real install anymore.

use std::path::{Path, PathBuf};

const APP_DIR_NAME: &str = "TrackpadHandwriting";
const CONFIG_FILE_NAME: &str = "config.ron";
const TEMPLATES_FILE_NAME: &str = "user_templates.ron";
const PROFILES_DIR_NAME: &str = "profiles";

/// The per-user data directory, creating it if it doesn't exist yet.
/// `%APPDATA%` is unset only in unusual/misconfigured environments -- not on
/// a normal Windows install -- so falling back to the exe's own directory
/// (the old behavior) keeps the app working rather than panicking if that
/// ever happens.
///
/// `create_dir_all` is naturally idempotent (no error just because the
/// directory already exists -- only if the path exists as something other
/// than a directory), and any other failure here (e.g. permissions) is
/// swallowed rather than surfaced: every caller of `data_dir`/`config_file`/
/// `templates_file` already has to tolerate its path being unreadable or
/// unwritable (see `Config::load`/`store::load`'s own fallbacks), so a
/// missing directory just means the next read/write fails the same
/// already-handled way instead of a fresh panic here.
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)))
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join(APP_DIR_NAME);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Where `config.ron` lives now.
pub fn config_file() -> PathBuf {
    data_dir().join(CONFIG_FILE_NAME)
}

/// Where `user_templates.ron` lives now.
pub fn templates_file() -> PathBuf {
    data_dir().join(TEMPLATES_FILE_NAME)
}

/// Directory holding saved profile snapshots (`<id>.ron` each), creating it
/// if it doesn't exist yet -- same idempotent, error-swallowing contract as
/// `data_dir` (a missing/uncreatable directory just means the next
/// `profiles::save`/`load` fails the same already-handled way, not a fresh
/// panic here).
pub fn profiles_dir() -> PathBuf {
    let dir = data_dir().join(PROFILES_DIR_NAME);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// One-time copy-forward from the pre-`%APPDATA%` location: for each of
/// `config.ron`/`user_templates.ron`, if the new (`%APPDATA%`) copy doesn't
/// exist yet and a same-named file sits next to the exe -- i.e. in the
/// process's current directory, which `main()` anchors to the exe's own
/// directory before calling this (see its comment there) -- copy it over.
/// Always a copy, never a move or delete: the exe-adjacent file (which, for
/// anyone running straight out of a dev checkout, may be the repo-root
/// master copy) is irreplaceable user data and is left completely alone.
///
/// Idempotent and cheap to call unconditionally on every launch (not just
/// "the first"): once the `%APPDATA%` copy exists, every later call is just
/// the one `exists()` check per file and returns immediately.
pub fn migrate_legacy() {
    migrate_one(CONFIG_FILE_NAME, &config_file());
    migrate_one(TEMPLATES_FILE_NAME, &templates_file());
}

fn migrate_one(file_name: &str, dest: &Path) {
    if dest.exists() {
        return;
    }
    let legacy = Path::new(file_name);
    if !legacy.exists() {
        return;
    }
    // Copy to a temp file and rename it into place, the same way
    // `Config::save`/`store::save` write. A direct copy onto `dest` that is
    // interrupted partway (power loss, kill, disk full) would leave a torn
    // file *at* `dest` -- and since the only "already migrated" test is
    // `dest.exists()`, that torn file permanently blocks any retry while the
    // intact legacy original sits right there, unread. The next load would
    // then treat it as corrupt, back it up, and hand the user an empty
    // template set. Rename is atomic, so `dest` only ever exists complete.
    let tmp = dest.with_extension("migrating.tmp");
    if let Err(e) = std::fs::copy(legacy, &tmp) {
        crate::logging::log(&format!(
            "paths: found legacy {file_name} but failed to copy it to {}: {e}",
            tmp.display()
        ));
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    match std::fs::rename(&tmp, dest) {
        Ok(()) => crate::logging::log(&format!(
            "paths: migrated legacy {file_name} -> {} (original left in place)",
            dest.display()
        )),
        Err(e) => {
            crate::logging::log(&format!(
                "paths: failed to move migrated {file_name} into {}: {e}",
                dest.display()
            ));
            let _ = std::fs::remove_file(&tmp);
        }
    }
}
