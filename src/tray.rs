#![cfg(windows)]
//! System tray icon + menu. Must be built on the same thread that runs the
//! Win32 message loop (`tray-icon`/`muda`'s requirement) — in this app,
//! that's the eframe/winit thread, so `Tray::new()` is called from
//! `ProductApp::new()`, not spawned elsewhere.
//!
//! No reply channel, same shape as `runtime::RuntimeMsg`: `poll()` is
//! called once a frame and hands back at most one `TrayCmd`, which the
//! caller (`ui::ProductApp::update`) turns into a `RuntimeMsg` send or a
//! window-visibility change.

use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// One user action taken through the tray icon or its menu, for
/// `ProductApp::update` to act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCmd {
    OpenSettings,
    ToggleHandwriting,
    ToggleGame,
    TogglePause,
    Quit,
}

/// Owns the live tray icon (dropping it removes the icon from the shell)
/// plus the ids of the menu items `poll()` needs to recognize. IDs are
/// generated per-item by `MenuItem::with_id` at `new()` time and stored
/// here rather than re-typed as string literals in `poll()`, so the two
/// can never drift apart.
pub struct Tray {
    _icon: TrayIcon,
    open_settings: MenuId,
    toggle_handwriting: MenuId,
    toggle_game: MenuId,
    toggle_pause: MenuId,
    quit: MenuId,
}

impl Tray {
    pub fn new() -> Result<Tray, String> {
        let open_settings_item = MenuItem::with_id("open_settings", "Open Settings", true, None);
        let toggle_handwriting_item =
            MenuItem::with_id("toggle_handwriting", "Toggle Handwriting", true, None);
        let toggle_game_item = MenuItem::with_id("toggle_game", "Toggle Game Mode", true, None);
        // "Pause / Resume": the item is a toggle but tray-icon menu items are
        // built once -- a static "Pause" would lie while paused (clicking it
        // resumes). The dual label is honest in both states.
        let toggle_pause_item = MenuItem::with_id("toggle_pause", "Pause / Resume", true, None);
        let quit_item = MenuItem::with_id("quit", "Quit", true, None);

        let menu = Menu::new();
        menu.append(&open_settings_item).map_err(|e| format!("tray menu: {e}"))?;
        menu.append(&PredefinedMenuItem::separator()).map_err(|e| format!("tray menu: {e}"))?;
        menu.append(&toggle_handwriting_item).map_err(|e| format!("tray menu: {e}"))?;
        menu.append(&toggle_game_item).map_err(|e| format!("tray menu: {e}"))?;
        menu.append(&toggle_pause_item).map_err(|e| format!("tray menu: {e}"))?;
        menu.append(&PredefinedMenuItem::separator()).map_err(|e| format!("tray menu: {e}"))?;
        menu.append(&quit_item).map_err(|e| format!("tray menu: {e}"))?;

        let icon_img = icon_rgba()?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_icon(icon_img)
            .with_tooltip("Trackpad Handwriting")
            .build()
            .map_err(|e| format!("tray icon: {e}"))?;

        Ok(Tray {
            _icon: icon,
            open_settings: open_settings_item.id().clone(),
            toggle_handwriting: toggle_handwriting_item.id().clone(),
            toggle_game: toggle_game_item.id().clone(),
            toggle_pause: toggle_pause_item.id().clone(),
            quit: quit_item.id().clone(),
        })
    }

    /// Non-blocking, called once a frame. Fully drains BOTH event channels
    /// every call (not just one `try_recv` each) — menu clicks are rare
    /// enough that this hardly matters, but the tray icon channel also
    /// carries `Enter`/`Move`/`Leave` on every pixel of mouse movement over
    /// the icon, which would otherwise queue up faster than a 100ms poll
    /// can consume and delay a real `DoubleClick` behind a growing
    /// backlog while the user's cursor sits over the tray. Returns the
    /// most recent recognized command from this call's batch, if any.
    pub fn poll(&self) -> Option<TrayCmd> {
        let mut cmd = None;

        while let Ok(event) = MenuEvent::receiver().try_recv() {
            let id = &event.id;
            let mapped = if id == &self.open_settings {
                Some(TrayCmd::OpenSettings)
            } else if id == &self.toggle_handwriting {
                Some(TrayCmd::ToggleHandwriting)
            } else if id == &self.toggle_game {
                Some(TrayCmd::ToggleGame)
            } else if id == &self.toggle_pause {
                Some(TrayCmd::TogglePause)
            } else if id == &self.quit {
                Some(TrayCmd::Quit)
            } else {
                None
            };
            if mapped.is_some() {
                cmd = mapped;
            }
        }

        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if matches!(event, TrayIconEvent::DoubleClick { .. }) {
                cmd = Some(TrayCmd::OpenSettings);
            }
        }

        cmd
    }
}

/// 32x32 RGBA tray icon, decoded from the same committed amber pen-nib
/// `assets/icon.png` the main window uses, downscaled to tray size so the
/// tray icon and the taskbar/titlebar icon read as one brand (the old
/// hand-drawn blue square predated the amber theme and never matched it).
/// Returns `Result` (rather than panicking) so `Tray::new()` can fold a
/// decode or `CreateIcon` failure into its own existing graceful-degrade
/// path instead of crashing the whole app at startup.
fn icon_rgba() -> Result<Icon, String> {
    let img = image::load_from_memory(include_bytes!("../assets/icon.png"))
        .map_err(|e| format!("tray icon decode: {e}"))?
        .resize_exact(32, 32, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).map_err(|e| format!("tray icon image: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_icon_decodes_and_resizes_to_32x32() {
        // The committed amber pen-nib asset must decode and downscale to the
        // tray's 32x32 RGBA cleanly, so the tray never starts with a broken or
        // missing icon. Doesn't touch the Win32 shell -- `Icon::from_rgba`'s
        // live `CreateIcon` call is exercised only in a real session, not here.
        let img = image::load_from_memory(include_bytes!("../assets/icon.png"))
            .expect("icon.png decodes")
            .resize_exact(32, 32, image::imageops::FilterType::Lanczos3)
            .to_rgba8();
        assert_eq!(img.dimensions(), (32, 32));
        assert_eq!(img.as_raw().len(), 32 * 32 * 4);
        assert!(img.as_raw().iter().any(|&b| b != 0), "icon must not be all-transparent/zero");
        // And the real constructor path succeeds -- `icon_rgba` decodes the
        // asset AND runs `Icon::from_rgba`'s live `CreateIcon`, which a pure
        // buffer check wouldn't cover.
        icon_rgba().expect("icon_rgba builds the tray Icon in a normal test env");
    }
}
