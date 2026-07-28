#![cfg(windows)]
//! Raw-mouse listener + re-injector for `suppress::FilterMode::BlockReinject`.
//!
//! The low-level mouse hook in `suppress` can only block or pass *all* mouse
//! input — Windows gives it no way to say "block the trackpad, not the
//! mouse". So when a mode wants the trackpad's cursor dead but a real
//! USB/Bluetooth mouse still alive underneath it (game mode), this module
//! takes a different tack: listen to Raw Input (which, like the touchpad's
//! HID reports in `capture::hid`, keeps flowing even while the LL hook
//! blocks legacy mouse messages), identify which physical device each report
//! came from, drop the trackpad's own reports (it's already read via the HID
//! path) and anything synthesized, and `SendInput` everything else back in
//! as a fresh, injected mouse event — which the hook lets through (see the
//! injected-flag check in `suppress::mouse_hook`).

use crate::suppress::{self, FilterMode};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::core::Result;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT, MOUSE_EVENT_FLAGS,
};
// Raw Input types (RAWINPUT*, RegisterRawInputDevices, GetRawInputDeviceInfoW,
// RIDI_DEVICENAME, RIM_TYPEMOUSE, RID_INPUT, MOUSE_MOVE_ABSOLUTE, ...) — same
// module `capture::hid` already draws its touchpad-HID plumbing from.
use windows::Win32::UI::Input::*;
// RI_MOUSE_* and XBUTTON1/XBUTTON2 live in Win32::UI::WindowsAndMessaging in
// this crate version (not Devices::HumanInterfaceDevice, despite the name);
// this glob also brings in WM_INPUT and the message-loop/window API.
use windows::Win32::UI::WindowsAndMessaging::*;

/// Our listener window, so the registration can be re-asserted later. See
/// [`reassert_registration`].
static FILTER_HWND: AtomicIsize = AtomicIsize::new(0);

/// Re-claim raw mouse input from winit.
///
/// eframe's winit backend registers the *same* usage (generic desktop /
/// mouse) for its own `DeviceEvent`s, and a later registration for a usage
/// supersedes the earlier one — so whatever we register at startup is taken
/// away as soon as the event loop comes up, and again whenever winit
/// re-registers on a focus change. Without raw reports there is nothing to
/// re-inject, which left game mode with no working mouse at all.
///
/// Cheap enough (one syscall) to simply re-assert on a timer while game
/// mode is actually using it, rather than trying to out-guess winit.
pub fn reassert_registration() {
    let h = FILTER_HWND.load(Ordering::Relaxed);
    if h == 0 {
        return;
    }
    unsafe {
        let rid = RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 2,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: HWND(h as *mut _),
        };
        let _ = RegisterRawInputDevices(&[rid], std::mem::size_of::<RAWINPUTDEVICE>() as u32);
    }
}

thread_local! {
    /// Per-device "is this the trackpad?" cache, keyed by `HANDLE.0 as isize`
    /// (queried once via `GetRawInputDeviceInfoW`, then reused — device
    /// identity doesn't change while the handle is valid).
    static DEVICE_IS_TRACKPAD: RefCell<HashMap<isize, bool>> = RefCell::new(HashMap::new());
}

/// Spawn the raw-mouse listener thread: message-only window + WM_INPUT pump.
/// Fire-and-forget and hardened the same way as `suppress::spawn_hook_thread`
/// — on any Win32 setup failure this logs and the thread ends, so the app
/// keeps running (just without game-mode mouse passthrough) rather than
/// crashing.
pub fn spawn() {
    std::thread::spawn(|| {
        if let Err(e) = run() {
            crate::logging::log(&format!("mousefilter: {e}"));
        }
    });
}

fn run() -> Result<()> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class_name = windows::core::w!("HandwritingMouseFilterWindow");

        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        // Deliberately NOT a message-only (`HWND_MESSAGE`) window, unlike
        // `capture::hid`'s: measured on real hardware, `RIDEV_INPUTSINK`
        // delivers no mouse `WM_INPUT` at all to a message-only window,
        // while an ordinary window receives it normally (the touchpad's HID
        // usage does arrive on a message-only window, which is why the two
        // differ). With no raw reports there is nothing to re-inject, so
        // `BlockReinject` blocked every mouse and resurrected none of them —
        // no cursor, no clicks. `examples/raw_mouse_probe.rs` reproduces
        // both cases side by side.
        //
        // This window is never shown, so it costs nothing visually;
        // TOOLWINDOW/NOACTIVATE keep it out of the taskbar and Alt-Tab and
        // stop it ever taking focus.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            windows::core::w!("mousefilter"),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?;

        // Generic mouse (usage page 1, usage 2), INPUTSINK so we receive
        // WM_INPUT regardless of focus.
        let rid = RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 2,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        };
        FILTER_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
        RegisterRawInputDevices(&[rid], std::mem::size_of::<RAWINPUTDEVICE>() as u32)?;

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_INPUT {
            handle_wm_input(lparam);
            // still let the system free the RAWINPUT buffer
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

unsafe fn handle_wm_input(lparam: LPARAM) {
    let hri = HRAWINPUT(lparam.0 as *mut _);

    let mut size = 0u32;
    let header_size = std::mem::size_of::<RAWINPUTHEADER>() as u32;
    GetRawInputData(hri, RID_INPUT, None, &mut size, header_size);
    if size == 0 {
        return;
    }
    let mut buffer = vec![0u8; size as usize];
    let got = GetRawInputData(
        hri,
        RID_INPUT,
        Some(buffer.as_mut_ptr() as *mut _),
        &mut size,
        header_size,
    );
    if got == u32::MAX || got == 0 {
        return;
    }

    let raw = &*(buffer.as_ptr() as *const RAWINPUT);
    if raw.header.dwType != RIM_TYPEMOUSE.0 {
        return;
    }

    // 1) Feedback-loop guard: SendInput-synthesized input — which includes
    // our own re-injections from `reinject` below — arrives with a null
    // device handle. Dropping it here is what keeps this from re-injecting
    // its own re-injections.
    if raw.header.hDevice.0.is_null() {
        return;
    }

    // 2) Never forward the trackpad's own mouse-emulation reports — it's
    // already read losslessly via the HID path in capture::hid.
    if is_trackpad(raw.header.hDevice) {
        return;
    }

    // 3) Only reinject in BlockReinject mode; other modes just observe (the
    // LL hook either isn't blocking at all, or — Freeze/ContactGated — wants
    // the real mouse blocked too, so there's nothing to resurrect).
    if suppress::filter() != FilterMode::BlockReinject {
        return;
    }

    let mouse = &raw.data.mouse;
    // Absolute-mode devices (tablets, RDP sessions) report lLastX/lLastY as
    // absolute coordinates, not deltas. MOUSEEVENTF_MOVE is always relative,
    // so reinjecting those numbers as a delta would fling the cursor across
    // the screen. Skip motion for them (v1 limitation) — buttons/wheel below
    // are unaffected by positioning mode, so they still get reinjected.
    let (dx, dy) = if mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 != 0 {
        (0, 0)
    } else {
        (mouse.lLastX, mouse.lLastY)
    };
    let btn = mouse.Anonymous.Anonymous;
    let evs = button_events(btn.usButtonFlags, btn.usButtonData);
    reinject(dx, dy, &evs);
}

/// Look up (and cache) whether `hdevice` is the trackpad, by substring-
/// matching "VID_05AC" (the trackpad's USB vendor ID) in its Raw Input
/// device name, case-insensitively.
unsafe fn is_trackpad(hdevice: HANDLE) -> bool {
    DEVICE_IS_TRACKPAD.with(|cache| {
        let mut cache = cache.borrow_mut();
        let key = hdevice.0 as isize;
        if let Some(&known) = cache.get(&key) {
            return known;
        }
        let is_tp = device_name(hdevice)
            .map(|n| n.to_uppercase().contains("VID_05AC"))
            .unwrap_or(false);
        cache.insert(key, is_tp);
        is_tp
    })
}

/// Fetch a Raw Input device's name string (`RIDI_DEVICENAME`), e.g.
/// `\\?\HID#VID_05AC&PID_0272&...`. `None` on any query failure.
unsafe fn device_name(hdevice: HANDLE) -> Option<String> {
    let mut size = 0u32;
    GetRawInputDeviceInfoW(Some(hdevice), RIDI_DEVICENAME, None, &mut size);
    if size == 0 {
        return None;
    }
    let mut buf = vec![0u16; size as usize];
    let got = GetRawInputDeviceInfoW(
        Some(hdevice),
        RIDI_DEVICENAME,
        Some(buf.as_mut_ptr() as *mut _),
        &mut size,
    );
    if got == u32::MAX {
        return None;
    }
    Some(String::from_utf16_lossy(&buf))
}

/// Map RAWMOUSE button-flag bits (`RI_MOUSE_*`) to `(MOUSEEVENTF_* bits,
/// mouseData)` pairs, in flag-table order: L down/up, R down/up, M down/up,
/// X1 down/up, X2 down/up, wheel, hwheel.
fn button_events(flags: u16, data: u16) -> Vec<(u32, i32)> {
    // (RI_MOUSE_* bit, MOUSEEVENTF_* bits, mouseData)
    const TABLE: &[(u32, u32, i32)] = &[
        (RI_MOUSE_LEFT_BUTTON_DOWN, MOUSEEVENTF_LEFTDOWN.0, 0),
        (RI_MOUSE_LEFT_BUTTON_UP, MOUSEEVENTF_LEFTUP.0, 0),
        (RI_MOUSE_RIGHT_BUTTON_DOWN, MOUSEEVENTF_RIGHTDOWN.0, 0),
        (RI_MOUSE_RIGHT_BUTTON_UP, MOUSEEVENTF_RIGHTUP.0, 0),
        (RI_MOUSE_MIDDLE_BUTTON_DOWN, MOUSEEVENTF_MIDDLEDOWN.0, 0),
        (RI_MOUSE_MIDDLE_BUTTON_UP, MOUSEEVENTF_MIDDLEUP.0, 0),
        (RI_MOUSE_BUTTON_4_DOWN, MOUSEEVENTF_XDOWN.0, XBUTTON1 as i32),
        (RI_MOUSE_BUTTON_4_UP, MOUSEEVENTF_XUP.0, XBUTTON1 as i32),
        (RI_MOUSE_BUTTON_5_DOWN, MOUSEEVENTF_XDOWN.0, XBUTTON2 as i32),
        (RI_MOUSE_BUTTON_5_UP, MOUSEEVENTF_XUP.0, XBUTTON2 as i32),
    ];

    let f = flags as u32;
    let mut out: Vec<(u32, i32)> = TABLE
        .iter()
        .filter(|&&(bit, _, _)| f & bit != 0)
        .map(|&(_, ev, data)| (ev, data))
        .collect();
    if f & RI_MOUSE_WHEEL != 0 {
        out.push((MOUSEEVENTF_WHEEL.0, data as i16 as i32));
    }
    if f & RI_MOUSE_HWHEEL != 0 {
        out.push((MOUSEEVENTF_HWHEEL.0, data as i16 as i32));
    }
    out
}

/// Re-inject physical mouse input via `SendInput`: one relative-move packet
/// (if `dx`/`dy` are nonzero) followed by each button/wheel event, as a
/// single batch.
fn reinject(dx: i32, dy: i32, button_evs: &[(u32, i32)]) {
    let mut inputs: Vec<INPUT> = Vec::new();
    if dx != 0 || dy != 0 {
        inputs.push(mouse_input(MOUSEEVENTF_MOVE.0, dx, dy, 0));
    }
    for &(flags, data) in button_evs {
        inputs.push(mouse_input(flags, 0, 0, data));
    }
    if inputs.is_empty() {
        return;
    }
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn mouse_input(flags: u32, dx: i32, dy: i32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: MOUSE_EVENT_FLAGS(flags),
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_WHEEL,
    };

    #[test]
    fn left_click_maps_to_down_and_up() {
        let evs = button_events(0x0001 | 0x0002, 0);
        assert_eq!(evs, vec![(MOUSEEVENTF_LEFTDOWN.0, 0), (MOUSEEVENTF_LEFTUP.0, 0)]);
    }

    #[test]
    fn wheel_carries_signed_delta() {
        let evs = button_events(0x0400, (-120i16) as u16);
        assert_eq!(evs, vec![(MOUSEEVENTF_WHEEL.0, -120)]);
    }
}
