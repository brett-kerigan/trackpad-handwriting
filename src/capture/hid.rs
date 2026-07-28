//! Win32 Raw Input + HID parsing for a Windows Precision Touchpad.
//! Integration code: verified by the spike against real hardware, not unit tests.
#![cfg(windows)]

use crate::capture::DeviceStatus;
use crate::model::RawContact;
use std::cell::RefCell;
use windows::core::Result;
use windows::Win32::Devices::HumanInterfaceDevice::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug)]
pub struct TouchpadInfo {
    pub max_x: u32,
    pub max_y: u32,
}

pub enum CaptureEvent {
    Info(TouchpadInfo),
    Frame(Vec<RawContact>),
}

// Per-thread parser state + user callback, so the wndproc can reach them
// without raw pointer juggling (capture runs on its own thread).
thread_local! {
    static SINK: RefCell<Option<Box<dyn FnMut(CaptureEvent)>>> = RefCell::new(None);
    static INFO_SENT: RefCell<bool> = RefCell::new(false);
}

const HIDP_STATUS_SUCCESS: NTSTATUS = NTSTATUS(0x0011_0000); // HidP_* return NTSTATUS

/// Create a message-only window, register Raw Input for the touchpad digitizer,
/// and pump messages forever. Calls `on_event` from this thread.
pub fn run_capture<F: FnMut(CaptureEvent) + 'static>(on_event: F) -> Result<()> {
    SINK.with(|s| *s.borrow_mut() = Some(Box::new(on_event)));

    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class_name = windows::core::w!("HandwritingCaptureWindow");

        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class_name,
            windows::core::w!("capture"),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinstance.into()),
            None,
        )?;

        // Register the touchpad digitizer TLC (0x0D / 0x05) with INPUTSINK so we
        // receive WM_INPUT regardless of focus.
        let rid = RAWINPUTDEVICE {
            usUsagePage: 0x0D,
            usUsage: 0x05,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        };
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
            handle_wm_input(LPARAM(lparam.0));
            // still let the system free the RAWINPUT buffer
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

unsafe fn handle_wm_input(lparam: LPARAM) {
    let hri = HRAWINPUT(lparam.0 as *mut _);

    // 1) size, then read the RAWINPUT buffer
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
    if raw.header.dwType != RIM_TYPEHID.0 {
        return;
    }

    let hdevice = raw.header.hDevice;

    // 2) preparsed data for this device
    let mut pp_size = 0u32;
    GetRawInputDeviceInfoW(Some(hdevice), RIDI_PREPARSEDDATA, None, &mut pp_size);
    if pp_size == 0 {
        return;
    }
    let mut preparsed = vec![0u8; pp_size as usize];
    GetRawInputDeviceInfoW(
        Some(hdevice),
        RIDI_PREPARSEDDATA,
        Some(preparsed.as_mut_ptr() as *mut _),
        &mut pp_size,
    );
    let pp = PHIDP_PREPARSED_DATA(preparsed.as_ptr() as isize);

    // 3) emit TouchpadInfo (logical maxima) once
    INFO_SENT.with(|sent| {
        if !*sent.borrow() {
            if let Some(info) = read_touchpad_info(pp) {
                emit(CaptureEvent::Info(info));
                *sent.borrow_mut() = true;
            }
        }
    });

    // 4) parse each report in the RAWHID block
    let hid = &raw.data.hid; // RAWHID — VERIFY this union path with cargo doc
    let count = hid.dwCount as usize;
    let stride = hid.dwSizeHid as usize;
    let base = std::ptr::addr_of!(hid.bRawData) as *const u8;

    let mut frame = Vec::new();
    for i in 0..count {
        let report = std::slice::from_raw_parts(base.add(i * stride), stride);
        collect_contacts(pp, report, &mut frame);
    }
    // Always emit (even an empty frame) so the StrokeAssembler detects a finger
    // lift as the absence of a previously-present contact. After the real finger
    // lifts, the only remaining slot is the filtered-out phantom, so the frame
    // is empty — that empty frame is exactly what signals the lift.
    emit(CaptureEvent::Frame(frame));
}

fn emit(ev: CaptureEvent) {
    SINK.with(|s| {
        if let Some(cb) = s.borrow_mut().as_mut() {
            cb(ev);
        }
    });
}

/// Read the X/Y logical maxima from the value caps.
unsafe fn read_touchpad_info(pp: PHIDP_PREPARSED_DATA) -> Option<TouchpadInfo> {
    let mut caps = HIDP_CAPS::default();
    if HidP_GetCaps(pp, &mut caps) != HIDP_STATUS_SUCCESS {
        return None;
    }
    let mut count = caps.NumberInputValueCaps;
    if count == 0 {
        return None;
    }
    let mut value_caps = vec![HIDP_VALUE_CAPS::default(); count as usize];
    if HidP_GetValueCaps(HidP_Input, value_caps.as_mut_ptr(), &mut count, pp) != HIDP_STATUS_SUCCESS
    {
        return None;
    }

    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for vc in value_caps.iter().take(count as usize) {
        // Generic Desktop (0x01): X = 0x30, Y = 0x31
        if vc.UsagePage == 0x01 {
            let usage = unsafe { vc.Anonymous.NotRange.Usage };
            if usage == 0x30 {
                max_x = vc.LogicalMax.max(0) as u32;
            } else if usage == 0x31 {
                max_y = vc.LogicalMax.max(0) as u32;
            }
        }
    }
    if max_x > 0 && max_y > 0 {
        Some(TouchpadInfo { max_x, max_y })
    } else {
        None
    }
}

/// Pull every finger contact out of one HID report.
unsafe fn collect_contacts(pp: PHIDP_PREPARSED_DATA, report: &[u8], out: &mut Vec<RawContact>) {
    // Discover the per-contact link collections via the Contact ID value caps.
    let mut caps = HIDP_CAPS::default();
    if HidP_GetCaps(pp, &mut caps) != HIDP_STATUS_SUCCESS {
        return;
    }
    let mut count = caps.NumberInputValueCaps;
    let mut value_caps = vec![HIDP_VALUE_CAPS::default(); count as usize];
    if HidP_GetValueCaps(HidP_Input, value_caps.as_mut_ptr(), &mut count, pp) != HIDP_STATUS_SUCCESS
    {
        return;
    }

    // Collect link-collection nodes that carry a Contact ID (0x0D / 0x51).
    let mut collections: Vec<u16> = value_caps
        .iter()
        .take(count as usize)
        .filter(|vc| vc.UsagePage == 0x0D && unsafe { vc.Anonymous.NotRange.Usage } == 0x51)
        .map(|vc| vc.LinkCollection)
        .collect();
    collections.sort_unstable();
    collections.dedup();

    for lc in collections {
        let mut x = 0u32;
        let mut y = 0u32;
        let mut id = 0u32;
        let ok_x = HidP_GetUsageValue(HidP_Input, 0x01, Some(lc), 0x30, &mut x, pp, report)
            == HIDP_STATUS_SUCCESS;
        let ok_y = HidP_GetUsageValue(HidP_Input, 0x01, Some(lc), 0x31, &mut y, pp, report)
            == HIDP_STATUS_SUCCESS;
        let _ = HidP_GetUsageValue(HidP_Input, 0x0D, Some(lc), 0x51, &mut id, pp, report);
        if !(ok_x && ok_y) {
            continue; // empty contact slot this frame
        }

        // Tip Switch (button 0x0D / 0x42): only contacts touching the surface.
        if !usage_on(pp, report, lc, 0x42) {
            continue;
        }

        // Magic Trackpad quirk: it emits a spurious constant contact pinned at
        // the origin corner with a sentinel id (observed: (x=1, y=0), id 254 /
        // 32766), reported tip=true and confidence=true, and even counted in
        // Contact Count (which stays 1 after the real finger lifts). The only
        // reliable signature is its fixed origin-corner position — drop it.
        // A real finger writing a letter never sits pinned at (<=2, <=2).
        if x <= 2 && y <= 2 {
            continue;
        }

        out.push(RawContact { id: id as u8, x, y, tip: true });
    }
}

/// True if digitizer-page button `target` is active in link collection `lc`.
unsafe fn usage_on(pp: PHIDP_PREPARSED_DATA, report: &[u8], lc: u16, target: u16) -> bool {
    let max = HidP_MaxUsageListLength(HidP_Input, Some(0x0D), pp);
    if max == 0 {
        return false;
    }
    let mut usages = vec![0u16; max as usize];
    let mut len = max;
    let mut report_mut = report.to_vec();
    let status = HidP_GetUsages(
        HidP_Input,
        0x0D,
        Some(lc),
        usages.as_mut_ptr(),
        &mut len,
        pp,
        &mut report_mut,
    );
    if status != HIDP_STATUS_SUCCESS {
        return false;
    }
    usages.iter().take(len as usize).any(|&u| u == target)
}

// --- Dashboard "device present?" probe -------------------------------------
//
// Separate from the run_capture/WM_INPUT pipeline above: a one-shot
// enumeration (not a registered, ongoing subscription) used to answer
// "is a trackpad plugged in, and is it Apple's?" for the Dashboard.

/// Enumerate Raw Input devices, classify any Windows Precision Touchpad
/// found (usage page 0x0D / usage 0x05 — the same top-level usage
/// `run_capture` registers for) as Apple's Magic Trackpad or some other
/// PTP, and report whether none qualifies. Apple wins if both are present.
pub fn probe_device() -> DeviceStatus {
    let mut other_touchpad = false;

    for dev in enumerate_raw_input_devices() {
        if dev.dwType != RIM_TYPEHID {
            continue;
        }
        if !unsafe { is_precision_touchpad(dev.hDevice) } {
            continue;
        }
        let is_apple = unsafe { device_name(dev.hDevice) }
            .map(|n| n.to_uppercase().contains("VID_05AC"))
            .unwrap_or(false);
        if is_apple {
            return DeviceStatus::AppleTrackpad; // Apple beats Other — short-circuit.
        }
        other_touchpad = true;
    }

    if other_touchpad {
        DeviceStatus::OtherTouchpad
    } else {
        DeviceStatus::Missing
    }
}

/// List every currently-connected Raw Input device (mice, keyboards, HID).
/// Empty on any enumeration failure — callers treat that the same as "no
/// devices found" (a probe has nothing safer to fall back to).
fn enumerate_raw_input_devices() -> Vec<RAWINPUTDEVICELIST> {
    unsafe {
        let item_size = std::mem::size_of::<RAWINPUTDEVICELIST>() as u32;

        // 1) size the buffer (uiNumDevices comes back as the device count).
        let mut count = 0u32;
        if GetRawInputDeviceList(None, &mut count, item_size) == u32::MAX || count == 0 {
            return Vec::new();
        }

        // 2) fill it. The device list could in principle change between the
        // two calls; treat that race (surfaced as an error return) the same
        // as any other enumeration failure rather than looping/retrying —
        // this is a best-effort probe, not a correctness-critical path.
        let mut list = vec![RAWINPUTDEVICELIST::default(); count as usize];
        let got = GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut count, item_size);
        if got == u32::MAX {
            return Vec::new();
        }
        list.truncate(got as usize);
        list
    }
}

/// True if `hdevice` is a HID digitizer reporting the Windows Precision
/// Touchpad top-level usage (usage page 0x0D / usage 0x05).
unsafe fn is_precision_touchpad(hdevice: HANDLE) -> bool {
    // RIDI_DEVICEINFO gotcha: cbSize must be set *before* the call (the API
    // validates it against sizeof(RID_DEVICE_INFO) and fails otherwise).
    let mut info = RID_DEVICE_INFO {
        cbSize: std::mem::size_of::<RID_DEVICE_INFO>() as u32,
        ..Default::default()
    };
    let mut size = info.cbSize;
    let got = GetRawInputDeviceInfoW(
        Some(hdevice),
        RIDI_DEVICEINFO,
        Some(&mut info as *mut RID_DEVICE_INFO as *mut _),
        &mut size,
    );
    if got == u32::MAX || info.dwType != RIM_TYPEHID {
        return false;
    }
    let hid = unsafe { info.Anonymous.hid };
    hid.usUsagePage == HID_USAGE_PAGE_DIGITIZER && hid.usUsage == HID_USAGE_DIGITIZER_TOUCH_PAD
}

/// Fetch a Raw Input device's name string (`RIDI_DEVICENAME`), e.g.
/// `\\?\HID#VID_05AC&PID_0272&...`. `None` on any query failure.
///
/// Mirrors `mousefilter::device_name`'s handling of the same gotcha:
/// `RIDI_DEVICENAME`'s size out-param is in UTF-16 **characters**, not
/// bytes (unlike the other `RIDI_*` commands), so `size` is used directly
/// as the `Vec<u16>` length rather than divided by 2.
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
