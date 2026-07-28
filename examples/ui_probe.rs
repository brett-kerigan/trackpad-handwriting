//! Screenshot harness for the amber visual overhaul: renders the REAL page
//! `show` fns (via `handwriting::ui::preview_scene`) with representative
//! sample data to a PNG, so each migrated page produces a reviewable comp
//! without a live trackpad. Unlike the since-retired `peripheral_mock.rs`
//! design comp (which hardcoded its own throwaway drawing code, never
//! touching `src/ui/*`),
//! this example is a thin app shell around the product's actual UI code --
//! it exists to verify (and let a human eyeball) what the app itself would
//! draw, not to mock up a design comp.
//!
//! Font/palette setup goes through `handwriting::ui::preview_setup`, which
//! just calls the same `theme::apply` the real `run_app` does -- this file
//! must never redeclare fonts or colors of its own, or a drift between the
//! harness and the real app would go unnoticed.
//!
//! `cargo run --release --example ui_probe -- <scene> <out.png> [width]`
//! `<scene>` is one of: dashboard | characters | characters_advisory |
//! gestures | gamemode | settings | overlay | wizard
//!   dashboard/characters/characters_advisory/gestures/gamemode/settings/wizard -> 1100x720
//!   overlay -> 560x320
//! Optional trailing `[width]` overrides the scene's default logical window
//! width (height unchanged) -- added for Task 13 to eyeball the responsive
//! character grid at a narrow width without a live trackpad.

use eframe::egui;
use handwriting::ui::{self, PreviewScene};
use std::path::PathBuf;

const WIN_W: f32 = 1100.0;
const WIN_H: f32 = 720.0;
const OVERLAY_W: f32 = 560.0;
const OVERLAY_H: f32 = 320.0;

fn parse_scene(s: &str) -> Option<PreviewScene> {
    Some(match s {
        "dashboard" => PreviewScene::Dashboard,
        "characters" => PreviewScene::Characters,
        "characters_advisory" => PreviewScene::CharactersAdvisory,
        "gestures" => PreviewScene::Gestures,
        "gamemode" => PreviewScene::GameMode,
        "settings" => PreviewScene::Settings,
        "overlay" => PreviewScene::Overlay,
        "wizard" => PreviewScene::Wizard,
        _ => return None,
    })
}

fn scene_size(scene: PreviewScene) -> (f32, f32) {
    match scene {
        PreviewScene::Overlay => (OVERLAY_W, OVERLAY_H),
        _ => (WIN_W, WIN_H),
    }
}

// ---------------------------------------------------------------------
// App shell: draw a few frames, request a screenshot, save it, exit.
// Same settle/timeout/screenshot-save shape the retired design comp used.
// ---------------------------------------------------------------------

const SETTLE_FRAMES: u32 = 6;
const TIMEOUT_FRAMES: u32 = 240;

struct ProbeApp {
    scene: PreviewScene,
    out_path: PathBuf,
    frame: u32,
    requested: bool,
    /// Logical (width, height) the screenshot gets normalized to -- usually
    /// `scene_size(scene)`, but overridden by the optional CLI `[width]` arg
    /// so a narrow-window probe saves at the narrow size, not the scene's
    /// default.
    target_size: (f32, f32),
}

impl eframe::App for ProbeApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint();
        self.frame += 1;

        ui::preview_scene(ctx, self.scene);

        if self.frame == SETTLE_FRAMES {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
            self.requested = true;
        }

        if self.requested {
            let shot = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(image) = shot {
                let (w, h) = self.target_size;
                save_screenshot(&image, &self.out_path, w as u32, h as u32);
                std::process::exit(0);
            }
        }

        if self.frame > SETTLE_FRAMES + TIMEOUT_FRAMES {
            eprintln!("ui_probe: timed out waiting for Event::Screenshot");
            std::process::exit(1);
        }
    }
}

fn save_screenshot(image: &egui::ColorImage, out_path: &std::path::Path, target_w: u32, target_h: u32) {
    let w = image.width() as u32;
    let h = image.height() as u32;
    let Some(buf) = image::RgbaImage::from_raw(w, h, image.as_raw().to_vec()) else {
        eprintln!("ui_probe: captured buffer size mismatch ({w}x{h})");
        std::process::exit(1);
    };
    // The backbuffer is read in *physical* pixels; on a scaled display that
    // can differ from the logical size we asked for. Normalize back down to
    // exactly the requested size instead of trusting the machine's OS scale.
    let final_img = if w != target_w || h != target_h {
        image::imageops::resize(&buf, target_w, target_h, image::imageops::FilterType::Lanczos3)
    } else {
        buf
    };
    match final_img.save(out_path) {
        Ok(()) => println!(
            "ui_probe: saved {}x{} (captured {w}x{h}) -> {}",
            final_img.width(),
            final_img.height(),
            out_path.display()
        ),
        Err(e) => {
            eprintln!("ui_probe: failed to save {}: {e}", out_path.display());
            std::process::exit(1);
        }
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let scene_name = args.get(1).cloned().unwrap_or_default();
    let out = args.get(2).cloned().unwrap_or_default();
    if scene_name.is_empty() || out.is_empty() {
        eprintln!("usage: ui_probe <dashboard|characters|characters_advisory|gestures|gamemode|settings|overlay|wizard> <out.png>");
        std::process::exit(2);
    }
    let Some(scene) = parse_scene(&scene_name) else {
        eprintln!(
            "ui_probe: unknown scene '{scene_name}' (expected dashboard|characters|characters_advisory|gestures|gamemode|settings|overlay|wizard)"
        );
        std::process::exit(2);
    };
    let (mut w, h) = scene_size(scene);
    if let Some(width_arg) = args.get(3) {
        match width_arg.parse::<f32>() {
            Ok(width_override) if width_override > 0.0 => w = width_override,
            _ => {
                eprintln!("ui_probe: invalid width override '{width_arg}' (expected a positive number)");
                std::process::exit(2);
            }
        }
    }
    let out_path = PathBuf::from(out);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size(egui::vec2(w, h)),
        ..Default::default()
    };

    eframe::run_native(
        "ui_probe",
        options,
        Box::new(move |cc| {
            ui::preview_setup(&cc.egui_ctx);
            Ok(Box::new(ProbeApp { scene, out_path, frame: 0, requested: false, target_size: (w, h) }))
        }),
    )
}
