//! Probe: why does `WM_INPUT` never arrive for mice in this app?
//!
//! In-app, `RegisterRawInputDevices` for generic mouse (usage page 1, usage
//! 2) reports success but not one `WM_INPUT` is delivered, even while the
//! mouse is physically moving. That kills `BlockReinject`, which can only
//! resurrect a real mouse from raw reports.
//!
//! This isolates the question outside the app: enumerate what Raw Input
//! thinks exists, then register on a message-only window (as the app does)
//! or a normal hidden window, and report what arrives.
//!
//! `cargo run --example raw_mouse_probe`           -- message-only window (app's setup)
//! `cargo run --example raw_mouse_probe -- normal` -- ordinary window instead

#[cfg(windows)]
fn main() {
    use std::time::Instant;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    let normal_window = std::env::args().any(|a| a == "normal");
    // "both" reproduces the app's real situation: the touchpad HID usage is
    // already registered from a *different* (message-only) window before the
    // mouse usage is registered here.
    let also_touchpad = std::env::args().any(|a| a == "both");
    // "reverse": register the touchpad usage AFTER the mouse usage, which is
    // the order the app's two independently-spawned threads can produce.
    let reverse = std::env::args().any(|a| a == "reverse");

    unsafe {
        // 1) What does Raw Input think is attached?
        let mut count = 0u32;
        let sz = std::mem::size_of::<RAWINPUTDEVICELIST>() as u32;
        GetRawInputDeviceList(None, &mut count, sz);
        let mut list = vec![RAWINPUTDEVICELIST::default(); count as usize];
        let got = GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut count, sz);
        println!("=== raw input devices: {got} ===");
        for d in list.iter().take(got as usize) {
            if d.dwType != RIM_TYPEMOUSE {
                continue;
            }
            let mut len = 0u32;
            GetRawInputDeviceInfoW(Some(d.hDevice), RIDI_DEVICENAME, None, &mut len);
            let mut buf = vec![0u16; len as usize];
            GetRawInputDeviceInfoW(
                Some(d.hDevice),
                RIDI_DEVICENAME,
                Some(buf.as_mut_ptr() as *mut _),
                &mut len,
            );
            let name = String::from_utf16_lossy(&buf)
                .trim_end_matches('\0')
                .to_string();
            println!("  MOUSE hDevice={:?} name={name}", d.hDevice.0);
        }

        // 2) Register and see whether anything is delivered.
        let hinstance = GetModuleHandleW(None).unwrap();
        let class = windows::core::w!("RawMouseProbeClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let parent = if normal_window { None } else { Some(HWND_MESSAGE) };
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            windows::core::w!("raw mouse probe"),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            parent,
            None,
            Some(hinstance.into()),
            None,
        )
        .unwrap();

        if also_touchpad && !reverse {
            let tp_hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                windows::core::w!("probe touchpad"),
                WINDOW_STYLE::default(),
                0, 0, 0, 0,
                Some(HWND_MESSAGE),
                None,
                Some(hinstance.into()),
                None,
            )
            .unwrap();
            let tp = RAWINPUTDEVICE {
                usUsagePage: 0x0D,
                usUsage: 0x05,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: tp_hwnd,
            };
            match RegisterRawInputDevices(&[tp], std::mem::size_of::<RAWINPUTDEVICE>() as u32) {
                Ok(()) => println!("also registered touchpad usage on a message-only window"),
                Err(e) => println!("touchpad registration failed: {e}"),
            }
        }

        let rid = RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 2,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        };
        match RegisterRawInputDevices(&[rid], std::mem::size_of::<RAWINPUTDEVICE>() as u32) {
            Ok(()) => println!(
                "registered ok on {} window -- MOVE THE MOUSE for ~8s",
                if normal_window { "normal" } else { "message-only" }
            ),
            Err(e) => println!("registration FAILED: {e}"),
        }

        if also_touchpad && reverse {
            let tp_hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                windows::core::w!("probe touchpad2"),
                WINDOW_STYLE::default(),
                0, 0, 0, 0,
                Some(HWND_MESSAGE),
                None,
                Some(hinstance.into()),
                None,
            )
            .unwrap();
            let tp = RAWINPUTDEVICE {
                usUsagePage: 0x0D,
                usUsage: 0x05,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: tp_hwnd,
            };
            match RegisterRawInputDevices(&[tp], std::mem::size_of::<RAWINPUTDEVICE>() as u32) {
                Ok(()) => println!("touchpad registered AFTER mouse (message-only window)"),
                Err(e) => println!("touchpad registration failed: {e}"),
            }
        }

        let start = Instant::now();
        let mut msg = MSG::default();
        while start.elapsed().as_secs() < 8 {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        println!("=== done: {} WM_INPUT mouse events ===", COUNT.load(std::sync::atomic::Ordering::Relaxed));
    }
}

#[cfg(windows)]
static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[cfg(windows)]
extern "system" fn wndproc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use std::sync::atomic::Ordering;
    use windows::Win32::UI::Input::*;
    use windows::Win32::UI::WindowsAndMessaging::{DefWindowProcW, WM_INPUT};
    unsafe {
        if msg == WM_INPUT {
            let mut size = 0u32;
            let hs = std::mem::size_of::<RAWINPUTHEADER>() as u32;
            GetRawInputData(HRAWINPUT(lparam.0 as *mut _), RID_INPUT, None, &mut size, hs);
            let mut buf = vec![0u8; size as usize];
            let got = GetRawInputData(
                HRAWINPUT(lparam.0 as *mut _),
                RID_INPUT,
                Some(buf.as_mut_ptr() as *mut _),
                &mut size,
                hs,
            );
            if got != u32::MAX && got != 0 {
                let raw = &*(buf.as_ptr() as *const RAWINPUT);
                if raw.header.dwType == RIM_TYPEMOUSE.0 {
                    let n = COUNT.fetch_add(1, Ordering::Relaxed);
                    if n < 10 {
                        let m = &raw.data.mouse;
                        println!(
                            "  WM_INPUT #{n} dev={:?} flags={:#x} d=({},{})",
                            raw.header.hDevice.0, m.usFlags.0, m.lLastX, m.lLastY
                        );
                    }
                }
            }
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

#[cfg(not(windows))]
fn main() {}
