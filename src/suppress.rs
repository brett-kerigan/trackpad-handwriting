#![cfg(windows)]
//! Global mouse suppression (WH_MOUSE_LL) + Esc escape hatch (WH_KEYBOARD_LL).
//! Productized from the hardware-proven `hook_spike`. All state is process-global
//! because low-level hook procs are plain `extern "system"` functions.
//!
//! `FilterMode` replaces the old on/off bool with four levels, so a mode can
//! ask for exactly the suppression it needs: `Freeze` for handwriting (kill
//! the trackpad outright), `BlockReinject` for games that want the trackpad's
//! cursor dead but a real mouse still alive underneath it (paired with
//! `mousefilter`, which re-injects the real mouse's input), or `ContactGated`
//! to block only while a finger is actually down on the trackpad.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::OnceLock;
use std::time::Instant;
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage, HC_ACTION,
    KBDLLHOOKSTRUCT, LLMHF_INJECTED, LLMHF_LOWER_IL_INJECTED, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};

/// How aggressively the low-level mouse hook suppresses trackpad-driven
/// input. Stored as an `AtomicU8` (0..=3) so the hook procs — plain
/// `extern "system"` functions with no state of their own — can read it
/// lock-free.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterMode {
    /// No suppression; events pass straight through.
    Off = 0,
    /// Swallow every real mouse event (handwriting mode).
    Freeze = 1,
    /// Swallow every real mouse event; `mousefilter` re-injects physical
    /// mouse movement/clicks from any non-trackpad device, so a real mouse
    /// keeps working underneath the blocked trackpad (game mode).
    BlockReinject = 2,
    /// Swallow real mouse events only while a trackpad contact is down.
    ContactGated = 3,
    /// Swallow real mouse events only in the brief window just after a
    /// trackpad contact actually *moved*. See [`note_trackpad_motion`].
    MotionGated = 4,
}

impl FilterMode {
    fn from_u8(v: u8) -> FilterMode {
        match v {
            1 => FilterMode::Freeze,
            2 => FilterMode::BlockReinject,
            3 => FilterMode::ContactGated,
            4 => FilterMode::MotionGated,
            _ => FilterMode::Off,
        }
    }
}

static FILTER: AtomicU8 = AtomicU8::new(FilterMode::Off as u8);
static CONTACT_ACTIVE: AtomicBool = AtomicBool::new(false);
static ESC: AtomicBool = AtomicBool::new(false);

/// Milliseconds since [`BASE`] at which the trackpad last moved; 0 = never.
static LAST_TRACKPAD_MOTION_MS: AtomicU64 = AtomicU64::new(0);
/// Monotonic origin for the millisecond stamps above. `OnceLock` because the
/// hook procs are plain functions with no state to hand a clock to.
static BASE: OnceLock<Instant> = OnceLock::new();

/// How long after a trackpad contact moves `MotionGated` keeps blocking.
/// Long enough to cover the cursor motion that movement produces, short
/// enough that a resting finger never holds the real mouse hostage.
const MOTION_BLOCK_MS: u64 = 60;

fn now_ms() -> u64 {
    BASE.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Report that a trackpad contact moved. Windows synthesizes cursor motion
/// from the same physical movement, and — verified on real hardware — that
/// synthesized motion is indistinguishable from a real mouse's at the hook
/// (identical `flags` and `dwExtraInfo`), so *when* it happened is the only
/// signal available to tell the two apart.
pub fn note_trackpad_motion() {
    LAST_TRACKPAD_MOTION_MS.store(now_ms().max(1), Ordering::Relaxed);
}

/// True while inside the post-motion blocking window.
fn motion_recent() -> bool {
    let last = LAST_TRACKPAD_MOTION_MS.load(Ordering::Relaxed);
    last != 0 && now_ms().saturating_sub(last) < MOTION_BLOCK_MS
}

const VK_ESCAPE: u32 = 0x1B;

/// Set the active filter mode.
pub fn set_filter(m: FilterMode) {
    FILTER.store(m as u8, Ordering::Relaxed);
}

/// Read the active filter mode.
pub fn filter() -> FilterMode {
    FilterMode::from_u8(FILTER.load(Ordering::Relaxed))
}

/// Feed trackpad-contact state (true while any finger is down) for
/// `ContactGated` mode. Harmless to call in any other mode.
pub fn set_contact_active(on: bool) {
    CONTACT_ACTIVE.store(on, Ordering::Relaxed);
}

/// True once if Esc was pressed while filtering was active; clears the flag.
pub fn take_esc() -> bool {
    ESC.swap(false, Ordering::Relaxed)
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let injected = ms.flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED) != 0;
        // Our own re-injections (mousefilter's SendInput calls) must always
        // survive, in every mode — otherwise BlockReinject would swallow the
        // very mouse input it just resurrected.
        if !injected {
            let block = match filter() {
                FilterMode::Off => false,
                FilterMode::Freeze | FilterMode::BlockReinject => true,
                FilterMode::ContactGated => CONTACT_ACTIVE.load(Ordering::Relaxed),
                FilterMode::MotionGated => motion_recent(),
            };
            if block {
                return LRESULT(1); // swallow
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

unsafe extern "system" fn key_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && filter() != FilterMode::Off {
        let msg = wparam.0 as u32;
        if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            if kb.vkCode == VK_ESCAPE {
                ESC.store(true, Ordering::Relaxed);
                return LRESULT(1); // swallow the Esc; the app handles the exit
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

/// Install both hooks and pump messages forever. Call on a dedicated thread.
/// Hardened: never panics. If any install step fails, this logs to stderr
/// and returns — the app keeps running without suppression rather than
/// crashing.
pub fn spawn_hook_thread() {
    std::thread::spawn(|| unsafe {
        let hinstance: HINSTANCE = match GetModuleHandleW(None) {
            Ok(h) => h.into(),
            Err(e) => {
                crate::logging::log(&format!("suppress: GetModuleHandleW failed: {e}"));
                return;
            }
        };
        let _mouse = match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), Some(hinstance), 0) {
            Ok(h) => h,
            Err(e) => {
                crate::logging::log(&format!("suppress: install WH_MOUSE_LL failed: {e}"));
                return;
            }
        };
        let _key = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), Some(hinstance), 0) {
            Ok(h) => h,
            Err(e) => {
                crate::logging::log(&format!("suppress: install WH_KEYBOARD_LL failed: {e}"));
                return;
            }
        };
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}
