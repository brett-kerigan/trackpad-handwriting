#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Product entry point: single-instance guard, then hand off to the
/// always-on runtime thread (capture -> gesture -> mode -> inject) and the
/// settings/training window, connected by a `Shared` snapshot + a
/// `RuntimeMsg` channel -- see `runtime.rs` for the contract between them.
#[cfg(windows)]
fn main() -> eframe::Result<()> {
    use handwriting::config::Config;
    use handwriting::logging;
    use handwriting::paths;
    use handwriting::runtime::{self, RuntimeMsg, Shared};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use windows::core::w;
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;

    // Autostart (HKCU Run key, see autostart.rs) launches this exe with
    // CWD=System32 -- the Windows default for Run-key launches, not the
    // exe's own directory -- so a relative lookup for a legacy config/
    // template file sitting next to the exe (see `paths::migrate_legacy`)
    // would silently miss it on every autostarted (post-reboot) launch.
    // Anchor CWD to the exe's own directory first, before anything else
    // below reads or writes a relative path. Best-effort: if this fails,
    // the app just continues with whatever CWD it was launched with, same
    // as before.
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let _ = std::env::set_current_dir(dir);
        }
    }

    // Bound the log file's growth before anything else this run might log
    // to it (see logging.rs) -- a plain size-check-then-truncate, not a
    // rotation scheme; nothing here needs the old contents preserved.
    logging::truncate_if_large();

    // Re-point autostart if it still names an old exe path (see
    // `autostart::heal_stale_path`). Best-effort and silent unless something
    // actually changed: a failure here only means the next login starts the
    // old path, which is exactly today's behavior.
    match handwriting::autostart::heal_stale_path() {
        None => {}
        Some(Ok(())) => logging::log("autostart: re-pointed a stale Run entry at this exe"),
        Some(Err(e)) => logging::log(&format!("autostart: couldn't re-point stale Run entry: {e}")),
    }

    // Single-instance guard: a named kernel mutex only one process can
    // hold. Win32 `CreateMutex*` semantics: if a mutex with this name
    // already exists, the call still SUCCEEDS (opens a handle to the
    // existing one) but sets the last-error to ERROR_ALREADY_EXISTS -- that
    // combination, not the `Result` itself, is what signals "another
    // instance is running." The handle is deliberately never closed:
    // Windows releases it (and the claim on the name) automatically when
    // this process exits, which is exactly when the claim should lapse.
    unsafe {
        match CreateMutexW(None, false, w!("TrackpadHandwritingSingleInstance")) {
            Ok(_handle) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    std::process::exit(0); // another instance owns it; exit silently
                }
            }
            Err(e) => {
                logging::log(&format!("main: CreateMutexW failed: {e} (no single-instance guard this run)"));
            }
        }
    }

    // One-time copy-forward from the pre-%APPDATA% data location (next to
    // the exe, i.e. the CWD just anchored above) -- see
    // `paths::migrate_legacy`'s doc comment. Idempotent, so running it on
    // every launch (not just tracking whether this is "the first") is
    // simplest and safe; must happen before the config/template loads just
    // below and inside `runtime::spawn`/`ui::run_app`.
    paths::migrate_legacy();

    // Belt-and-suspenders with runtime.rs's own first-run check: writing it
    // here too, before either the runtime thread or the UI reads it,
    // removes the startup race between "runtime thread writes the default"
    // and "UI thread loads it" that would otherwise exist between two
    // independently-started threads.
    let config_path = paths::config_file();
    if !config_path.exists() {
        if let Err(e) = Config::default().save(&config_path) {
            logging::log(&format!("main: failed to write default config: {e}"));
        }
    }

    let shared = Arc::new(Mutex::new(Shared::default()));
    let (tx, rx) = mpsc::channel::<RuntimeMsg>();
    let _runtime = runtime::spawn(shared.clone(), rx);

    handwriting::ui::run_app(shared, tx)
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Windows only");
}
