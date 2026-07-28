//! Probe: which "hidden to tray" window states keep `eframe::App::update`
//! running? `ProductApp` polls the tray menu and draws the overlay inside
//! `update`, so any state that stops frames disables both.
//!
//! `cargo run --example hidden_update_probe -- hide|minimize|offscreen`

#[cfg(windows)]
fn main() -> eframe::Result<()> {
    use eframe::egui;
    use std::time::{Duration, Instant};

    let mode = std::env::args().nth(1).unwrap_or_else(|| "hide".into());
    println!("=== mode: {mode} ===");

    struct Probe {
        mode: String,
        frame: u32,
        hidden: bool,
        started: Instant,
        after_hide: u32,
    }

    impl eframe::App for Probe {
        fn update(&mut self, ctx: &egui::Context, _f: &mut eframe::Frame) {
            ctx.request_repaint_after(Duration::from_millis(100));
            self.frame += 1;
            if self.hidden {
                self.after_hide += 1;
            }

            if self.frame == 20 {
                println!("--- applying '{}' ---", self.mode);
                self.hidden = true;
                match self.mode.as_str() {
                    "minimize" => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
                    "roundtrip" => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(
                            egui::pos2(-30000.0, -30000.0),
                        ));
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(1.0, 1.0)));
                    }
                    "offscreen" => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(
                            egui::pos2(-30000.0, -30000.0),
                        ));
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                            1.0, 1.0,
                        )));
                    }
                    "keepalive" => ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false)),
                    _ => ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false)),
                }
            }

            // roundtrip: park at 20, restore at 60, reporting the rect the
            // backend reports so the restore commands can be checked.
            if self.mode == "roundtrip" && self.frame == 60 {
                println!("--- restoring ---");
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(320.0, 200.0)));
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(300.0, 300.0)));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }

            if self.frame % 10 == 0 {
                let r = ctx.input(|i| i.viewport().outer_rect);
                println!("    rect={r:?}");
                println!(
                    "t={:>5}ms frame={} frames_since_hide={}",
                    self.started.elapsed().as_millis(),
                    self.frame,
                    self.after_hide
                );
            }
            // keepalive: a tiny off-screen child viewport kept alive every
            // frame, to see whether it can drive the loop while the root
            // window is genuinely hidden.
            if self.mode == "keepalive" && self.hidden {
                ctx.show_viewport_immediate(
                    egui::ViewportId::from_hash_of("keepalive"),
                    egui::ViewportBuilder::default()
                        .with_decorations(false)
                        .with_taskbar(false)
                        .with_active(false)
                        .with_inner_size(egui::vec2(1.0, 1.0))
                        .with_position(egui::pos2(-30000.0, -30000.0)),
                    |ctx, _| {
                        egui::CentralPanel::default().show(ctx, |_ui| {});
                    },
                );
            }
            egui::CentralPanel::default().show(ctx, |ui| ui.label("probe"));
        }
    }

    let m = mode.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(6));
        println!("--- watchdog exit (mode {m}) ---");
        std::process::exit(0);
    });

    eframe::run_native(
        "hidden update probe",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([320.0, 200.0]),
            ..Default::default()
        },
        Box::new(move |_cc| {
            Ok(Box::new(Probe {
                mode,
                frame: 0,
                hidden: false,
                started: Instant::now(),
                after_hide: 0,
            }))
        }),
    )
}

#[cfg(not(windows))]
fn main() {}
