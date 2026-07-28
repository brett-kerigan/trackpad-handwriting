//! Probe: does creating the overlay viewport steal Windows foreground focus?
//!
//! Runs a HIDDEN main window (so the foreground stays whatever the user had),
//! samples the foreground window title, creates a viewport with the same
//! builder flags `ui/overlay.rs` uses, then samples the title again.
//!
//! `cargo run --example overlay_focus_probe`            -- current config
//! `cargo run --example overlay_focus_probe -- inactive` -- with_active(false)
//!
//! A changed title means the overlay took focus, which is what breaks
//! injection: `SendInput` types into the foreground window.

#[cfg(windows)]
fn main() -> eframe::Result<()> {
    use eframe::egui;

    let inactive = std::env::args().any(|a| a == "inactive");

    fn fg_title() -> String {
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW};
        unsafe {
            let h = GetForegroundWindow();
            let mut buf = [0u16; 256];
            let n = GetWindowTextW(h, &mut buf);
            format!("hwnd={:?} title={:?}", h.0, String::from_utf16_lossy(&buf[..n as usize]))
        }
    }

    struct Probe {
        inactive: bool,
        frame: u32,
        before: String,
    }

    impl eframe::App for Probe {
        fn update(&mut self, ctx: &egui::Context, _f: &mut eframe::Frame) {
            ctx.request_repaint();
            self.frame += 1;

            // Let the hidden main window settle before sampling.
            if self.frame == 20 {
                self.before = fg_title();
                println!("BEFORE overlay: {}", self.before);
            }

            // Same flags as ui/overlay.rs; only `active` varies.
            if self.frame >= 20 {
                let mut b = egui::ViewportBuilder::default()
                    .with_always_on_top()
                    .with_decorations(false)
                    .with_transparent(true)
                    .with_mouse_passthrough(true)
                    .with_taskbar(false)
                    .with_inner_size(egui::vec2(200.0, 84.0))
                    .with_position(egui::pos2(60.0, 60.0));
                if self.inactive {
                    b = b.with_active(false);
                }
                ctx.show_viewport_immediate(
                    egui::ViewportId::from_hash_of("probe_overlay"),
                    b,
                    |ctx, _| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            ui.label("probe overlay");
                        });
                    },
                );
            }

            if self.frame == 60 {
                let after = fg_title();
                println!("AFTER  overlay: {}", after);
                println!(
                    "RESULT ({}): focus {}",
                    if self.inactive { "with_active(false)" } else { "current config" },
                    if after == self.before { "KEPT by the original window" } else { "STOLEN by the overlay" }
                );
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    eframe::run_native(
        "overlay focus probe",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_visible(false)
                .with_inner_size([200.0, 100.0]),
            ..Default::default()
        },
        Box::new(move |_cc| Ok(Box::new(Probe { inactive, frame: 0, before: String::new() }))),
    )
}

#[cfg(not(windows))]
fn main() {
    eprintln!("windows only");
}
