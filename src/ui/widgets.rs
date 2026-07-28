//! Shared editing widgets used by three of the five product pages
//! (Characters' "Add symbol" card, and Task 17's Gestures/Game Mode
//! bindings): a curated virtual-key picker (`VK_CHOICES`/`vk_combo`) and
//! the full `Action` editor built on top of it (`action_editor`). Pulled
//! out into their own module specifically so `characters.rs`'s old
//! Task-16 placeholder (`inline_action_editor`, a Text/Key-only stand-in
//! over a six-key curated list) has exactly one real implementation to be
//! swapped in for, rather than three near-duplicate editors across
//! Characters/Gestures/Game Mode.

use crate::action::{vk_name, Action};
use eframe::egui;

/// Every virtual-key code the UI offers a human a choice of, paired with
/// the display name `action::vk_name` gives that same code. Deliberately
/// *not* computed by calling `vk_name` at this list's construction site:
/// the two are kept as independent literals and reconciled instead by
/// `vk_choices_match_vk_name` below, so a typo here shows up as a failing
/// test rather than (if this were somehow built from a subtly-wrong index
/// into `vk_name`'s own tables) silently agreeing with itself.
///
/// Order is display order in every `vk_combo` dropdown: common
/// editing/navigation keys first, then the three letter/digit/function-key
/// runs `action::vk_name` itself covers contiguously.
pub const VK_CHOICES: &[(u16, &str)] = &[
    (0x0D, "Enter"),
    (0x09, "Tab"),
    (0x08, "Backspace"),
    (0x2E, "Delete"),
    (0x1B, "Esc"),
    (0x20, "Space"),
    (0x10, "Shift"),
    (0x11, "Ctrl"),
    (0x12, "Alt"),
    (0x25, "Left"),
    (0x26, "Up"),
    (0x27, "Right"),
    (0x28, "Down"),
    (0x41, "A"),
    (0x42, "B"),
    (0x43, "C"),
    (0x44, "D"),
    (0x45, "E"),
    (0x46, "F"),
    (0x47, "G"),
    (0x48, "H"),
    (0x49, "I"),
    (0x4A, "J"),
    (0x4B, "K"),
    (0x4C, "L"),
    (0x4D, "M"),
    (0x4E, "N"),
    (0x4F, "O"),
    (0x50, "P"),
    (0x51, "Q"),
    (0x52, "R"),
    (0x53, "S"),
    (0x54, "T"),
    (0x55, "U"),
    (0x56, "V"),
    (0x57, "W"),
    (0x58, "X"),
    (0x59, "Y"),
    (0x5A, "Z"),
    (0x30, "0"),
    (0x31, "1"),
    (0x32, "2"),
    (0x33, "3"),
    (0x34, "4"),
    (0x35, "5"),
    (0x36, "6"),
    (0x37, "7"),
    (0x38, "8"),
    (0x39, "9"),
    (0x70, "F1"),
    (0x71, "F2"),
    (0x72, "F3"),
    (0x73, "F4"),
    (0x74, "F5"),
    (0x75, "F6"),
    (0x76, "F7"),
    (0x77, "F8"),
    (0x78, "F9"),
    (0x79, "F10"),
    (0x7A, "F11"),
    (0x7B, "F12"),
];

/// A dropdown over `VK_CHOICES`. `id_salt` must be unique among every
/// widget shown on the same page this frame (egui's usual id-clash rule);
/// callers pair this with their own `ui.label(...)` for the field name
/// rather than getting one from the combo itself, since `ComboBox`'s own
/// label would duplicate whatever the caller already writes ("Up:",
/// "Sprint key:", ...). Returns whether `*vk` was changed this frame.
pub fn vk_combo(ui: &mut egui::Ui, id_salt: &str, vk: &mut u16) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_source(id_salt)
        .selected_text(vk_name(*vk))
        .show_ui(ui, |ui| {
            for &(choice_vk, name) in VK_CHOICES {
                if ui.selectable_value(&mut *vk, choice_vk, name).changed() {
                    changed = true;
                }
            }
        });
    changed
}

/// Which `Action` variant is currently selected -- kept separate from
/// `Action` itself so the three-way switch below can compare "what's
/// selected" against "what the action already is" without having to
/// pattern-match payloads it doesn't care about.
#[derive(Clone, Copy, PartialEq)]
enum ActionKind {
    Text,
    Key,
    Chord,
}

impl ActionKind {
    fn of(action: &Action) -> Self {
        match action {
            Action::Text(_) => Self::Text,
            Action::Key(_) => Self::Key,
            Action::Chord(_, _) => Self::Chord,
        }
    }
}

/// Modifier VK codes `action_editor`'s Chord checkboxes offer -- the same
/// three `action::vk_name` gives short names for (Ctrl/Shift/Alt), in the
/// order the checkboxes are drawn.
const CHORD_MODIFIERS: [u16; 3] = [0x11, 0x10, 0x12];

/// The full `Action` editor: a Text | Key | Chord radio group, then
/// whatever fields that variant needs (a text field; a `vk_combo`; three
/// modifier checkboxes plus a `vk_combo` for the final key). Shared by the
/// Characters "Add symbol" card and Task 17's Gestures/Game Mode binding
/// rows, so a symbol's action and a gesture's action are always edited the
/// same way. Returns whether `action` was changed this frame -- including
/// by switching variants, which seeds a sensible default for the new
/// variant (`Text("")` -> `Key(Enter)` -> `Chord([Ctrl], C)`) rather than
/// leaving something nonsensical like an empty modifier list.
pub fn action_editor(ui: &mut egui::Ui, id_salt: &str, action: &mut Action) -> bool {
    let mut changed = false;
    let mut kind = ActionKind::of(action);

    ui.horizontal(|ui| {
        ui.selectable_value(&mut kind, ActionKind::Text, "Text");
        ui.selectable_value(&mut kind, ActionKind::Key, "Key");
        ui.selectable_value(&mut kind, ActionKind::Chord, "Chord");
    });

    // Source of truth for "did the variant change" is this comparison, not
    // `selectable_value`'s own `changed()` -- simpler, and it can't
    // disagree with the seeding logic below since it's the same check.
    if kind != ActionKind::of(action) {
        *action = match kind {
            ActionKind::Text => Action::Text(String::new()),
            ActionKind::Key => Action::Key(0x0D),
            ActionKind::Chord => Action::Chord(vec![0x11], 0x43),
        };
        changed = true;
    }

    match action {
        Action::Text(s) => {
            ui.horizontal(|ui| {
                ui.label("Types:");
                if ui.add(egui::TextEdit::singleline(s)).changed() {
                    changed = true;
                }
            });
        }
        Action::Key(vk) => {
            ui.horizontal(|ui| {
                ui.label("Key:");
                if vk_combo(ui, &format!("{id_salt}_key"), vk) {
                    changed = true;
                }
            });
        }
        Action::Chord(mods, vk) => {
            ui.horizontal(|ui| {
                for &m in &CHORD_MODIFIERS {
                    let mut held = mods.contains(&m);
                    if ui.checkbox(&mut held, vk_name(m)).changed() {
                        if held {
                            mods.push(m);
                        } else {
                            mods.retain(|&x| x != m);
                        }
                        changed = true;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Key:");
                if vk_combo(ui, &format!("{id_salt}_chordkey"), vk) {
                    changed = true;
                }
            });
        }
    }

    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every entry `vk_combo` can ever show must (a) be a code `vk_name`
    /// actually recognizes -- not the "?" fallback, which would render as
    /// a useless dropdown row -- and (b) display the exact same string
    /// `vk_name` would, so a config file edited outside the UI (or a
    /// gesture's `describe()` text elsewhere on the same page) never
    /// disagrees with what the dropdown shows for that code.
    #[test]
    fn vk_choices_match_vk_name_and_none_are_unknown() {
        for &(vk, name) in VK_CHOICES {
            assert_ne!(name, "?", "VK_CHOICES has an unrecognized code {vk:#04x}");
            assert_eq!(
                vk_name(vk),
                name,
                "VK_CHOICES entry {vk:#04x} says {name:?} but vk_name says {:?}",
                vk_name(vk)
            );
        }
    }
}
