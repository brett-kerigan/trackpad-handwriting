#![cfg(windows)]
//! "Run at Windows startup" toggle, backed by the per-user HKCU `Run` key —
//! the same mechanism most tray apps use (no admin rights required, takes
//! effect next login, no scheduled-task/service machinery).
//!
//! Deliberately uses `RegOpenKeyExW` (open-existing) rather than
//! `RegCreateKeyExW` (create-if-missing): `HKCU\...\CurrentVersion\Run` is a
//! standard key that always exists on a real Windows install, so "create"
//! semantics are never needed. (`Win32_Security` is already a Cargo feature
//! of this crate regardless -- `main.rs`'s `CreateMutexW` single-instance
//! guard needs it for its `SECURITY_ATTRIBUTES` parameter -- so avoiding it
//! here was never actually saving a dependency.)

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ,
};

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE_NAME: PCWSTR = w!("TrackpadHandwriting");

/// RAII close for a `RegOpenKeyExW` handle: guarantees `RegCloseKey` runs on
/// every return path (including the `?`/early-return ones below) without
/// hand-written cleanup at each call site.
struct KeyGuard(HKEY);

impl Drop for KeyGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn open_run_key(sam: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Result<KeyGuard, String> {
    let mut hkey = HKEY::default();
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, None, sam, &mut hkey) };
    if status != ERROR_SUCCESS {
        return Err(format!("RegOpenKeyExW(Run) failed: {status:?}"));
    }
    Ok(KeyGuard(hkey))
}

/// Current executable path, quoted (so a path containing spaces still runs
/// as one argument), encoded as a null-terminated UTF-16 buffer ready for
/// `RegSetValueExW`'s `REG_SZ` data.
fn quoted_exe_path_utf16() -> Result<Vec<u16>, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let quoted = format!("\"{}\"", exe.display());
    let mut wide: Vec<u16> = quoted.encode_utf16().collect();
    wide.push(0); // REG_SZ data must be null-terminated
    Ok(wide)
}

/// Whether the `TrackpadHandwriting` autostart value is present in the Run
/// key. Checks existence only (not that it still points at this exe's
/// current path) — `set_enabled` is this app's only writer, so "present at
/// all" is the meaningful notion of "on" for a settings checkbox. Never
/// panics: any registry error (including the key or value being absent)
/// reads as `false`.
pub fn is_enabled() -> bool {
    let Ok(key) = open_run_key(KEY_QUERY_VALUE) else {
        return false;
    };
    // NULL subkey (query a value of the open key itself), NULL data/size
    // pointers: RegGetValueW still validates the value exists and matches
    // dwflags's type filter, returning ERROR_SUCCESS/ERROR_FILE_NOT_FOUND
    // without us needing to allocate a buffer for data we don't use.
    let status = unsafe {
        RegGetValueW(key.0, PCWSTR::null(), VALUE_NAME, RRF_RT_REG_SZ, None, None, None)
    };
    status == ERROR_SUCCESS
}

/// Turn autostart on (write the Run value = quoted current exe path) or off
/// (delete it). Deleting an already-absent value is treated as success
/// (idempotent), matching `is_enabled`'s existence-only semantics.
pub fn set_enabled(on: bool) -> Result<(), String> {
    if on {
        let key = open_run_key(KEY_SET_VALUE)?;
        let data = quoted_exe_path_utf16()?;
        let bytes: &[u8] =
            unsafe { std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2) };
        let status = unsafe { RegSetValueExW(key.0, VALUE_NAME, None, REG_SZ, Some(bytes)) };
        if status != ERROR_SUCCESS {
            return Err(format!("RegSetValueExW failed: {status:?}"));
        }
    } else {
        let key = open_run_key(KEY_SET_VALUE)?;
        let status = unsafe { RegDeleteValueW(key.0, VALUE_NAME) };
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            return Err(format!("RegDeleteValueW failed: {status:?}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mutates the REAL registry (HKCU is per-user, no admin needed, but
    /// this is still live system state) — not run as part of the normal
    /// suite. Run manually: `cargo test --lib autostart -- --ignored`.
    /// Verifies the full on/off round trip against the actual Run key and
    /// leaves it deleted (off) afterward either way.
    #[test]
    #[ignore]
    fn roundtrip_enable_disable() {
        // Start from a known state regardless of what the dev box already has.
        set_enabled(false).expect("initial disable");
        assert!(!is_enabled(), "should be disabled before the test begins");

        set_enabled(true).expect("enable");
        assert!(is_enabled(), "should read enabled after set_enabled(true)");

        set_enabled(false).expect("disable");
        assert!(!is_enabled(), "should read disabled after set_enabled(false)");
    }
}
