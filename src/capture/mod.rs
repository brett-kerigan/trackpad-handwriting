pub mod tracker;

#[cfg(windows)]
pub mod hid;

use crate::model::ContactEvent;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

/// Pack the touchpad's logical maxima into one atomic word (`max_x` in the
/// high 32 bits, `max_y` in the low). `0` means "not reported yet". The
/// capture thread is the sole writer; the runtime reads it to publish the
/// pad's real aspect into `Shared::pad`. Lock-free so the capture hot path
/// never blocks on a mutex.
pub fn pack_dims(max_x: u32, max_y: u32) -> u64 {
    ((max_x as u64) << 32) | max_y as u64
}

/// Inverse of [`pack_dims`]; `None` when nothing has been reported (`0`).
pub fn unpack_dims(packed: u64) -> Option<(u32, u32)> {
    if packed == 0 {
        None
    } else {
        Some(((packed >> 32) as u32, packed as u32))
    }
}

/// Dashboard "device present?" probe result: whether a Windows Precision
/// Touchpad is enumerated via Raw Input, and if so, whether it identifies
/// itself as an Apple Magic Trackpad (VID_05AC) or some other PTP device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceStatus {
    /// A Precision Touchpad whose Raw Input device name carries Apple's USB
    /// vendor ID — the Magic Trackpad this app is built around.
    AppleTrackpad,
    /// A Precision Touchpad is present, but it isn't Apple's.
    OtherTouchpad,
    /// No Precision Touchpad (HID usage page 0x0D / usage 0x05) found.
    Missing,
}

/// Probe Raw Input for a Windows Precision Touchpad (Dashboard "device
/// present?" check). Real Win32 enumeration; see `hid::probe_device`.
#[cfg(windows)]
pub fn device_status() -> DeviceStatus {
    hid::probe_device()
}

/// Non-Windows stub so the crate builds on any host (no Raw Input there).
#[cfg(not(windows))]
pub fn device_status() -> DeviceStatus {
    DeviceStatus::Missing
}

/// Spawn the capture thread; returns the receiver of normalized contact
/// events plus a lock-free cell carrying the touchpad's logical maxima
/// (`pack_dims`) once a device reports them, so the runtime can publish the
/// pad's real aspect into `Shared::pad`.
#[cfg(windows)]
pub fn start_capture() -> (Receiver<ContactEvent>, Arc<AtomicU64>) {
    use hid::{run_capture, CaptureEvent};
    use tracker::ContactTracker;

    let (tx, rx) = channel::<ContactEvent>();
    let dims = Arc::new(AtomicU64::new(0));
    let dims_writer = dims.clone();
    std::thread::spawn(move || {
        let mut tracker: Option<ContactTracker> = None;
        let result = run_capture(move |ev| match ev {
            CaptureEvent::Info(info) => {
                tracker = Some(ContactTracker::new(info.max_x, info.max_y));
                dims_writer.store(pack_dims(info.max_x, info.max_y), Ordering::Relaxed);
            }
            CaptureEvent::Frame(frame) => {
                if let Some(t) = tracker.as_mut() {
                    for e in t.update(&frame) {
                        let _ = tx.send(e);
                    }
                }
            }
        });
        if let Err(e) = result {
            crate::logging::log(&format!("capture thread error: {e:?}"));
        }
    });
    (rx, dims)
}

/// Non-Windows stub so the crate builds on any host (returns an empty channel
/// and a never-updated `0` dims cell).
#[cfg(not(windows))]
pub fn start_capture() -> (Receiver<ContactEvent>, Arc<AtomicU64>) {
    let (_tx, rx) = channel::<ContactEvent>();
    (rx, Arc::new(AtomicU64::new(0)))
}
