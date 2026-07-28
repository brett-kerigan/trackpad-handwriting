use serde::{Deserialize, Serialize};

/// What a recognized symbol or gesture produces when triggered.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Action {
    /// Inject literal text (one char or a string).
    Text(String),
    /// Press+release a single virtual key (VK code).
    Key(u16),
    /// Hold modifiers, press key, release all. (modifiers, key)
    Chord(Vec<u16>, u16),
}

impl Action {
    /// Human-readable description for the UI. Invisible payloads get words:
    /// a lone space would render as `types " "` (unreadable on a card) and an
    /// empty string as `types ""` (looks like a bug) -- say "types Space" /
    /// "not set" instead. Chord carries the same "presses" verb as Key so the
    /// three variants read as a parallel set.
    pub fn describe(&self) -> String {
        match self {
            Action::Text(s) if s == " " => "types Space".to_string(),
            Action::Text(s) if s.is_empty() => "not set".to_string(),
            Action::Text(s) => format!("types {s:?}"),
            Action::Key(vk) => format!("presses {}", vk_name(*vk)),
            Action::Chord(mods, vk) => {
                let mut parts: Vec<&str> = mods.iter().map(|m| vk_name(*m)).collect();
                parts.push(vk_name(*vk));
                format!("presses {}", parts.join("+"))
            }
        }
    }
}

/// Display name for the VK codes the UI offers.
pub fn vk_name(vk: u16) -> &'static str {
    match vk {
        0x08 => "Backspace", 0x09 => "Tab", 0x0D => "Enter", 0x10 => "Shift",
        0x11 => "Ctrl", 0x12 => "Alt", 0x1B => "Esc", 0x20 => "Space",
        0x25 => "Left", 0x26 => "Up", 0x27 => "Right", 0x28 => "Down",
        0x2E => "Delete",
        0x30..=0x39 => DIGIT_NAMES[(vk - 0x30) as usize],
        0x41..=0x5A => LETTER_NAMES[(vk - 0x41) as usize],
        0x70..=0x7B => F_NAMES[(vk - 0x70) as usize],
        _ => "?",
    }
}

const LETTER_NAMES: [&str; 26] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M",
    "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
];
const DIGIT_NAMES: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
const F_NAMES: [&str; 12] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_text() {
        assert_eq!(Action::Text("a".into()).describe(), "types \"a\"");
        // Invisible payloads get words, not quoted whitespace/emptiness.
        assert_eq!(Action::Text(" ".into()).describe(), "types Space");
        assert_eq!(Action::Text(String::new()).describe(), "not set");
    }

    #[test]
    fn describe_key_and_chord() {
        assert_eq!(Action::Key(0x0D).describe(), "presses Enter");
        assert_eq!(Action::Chord(vec![0x11], 0x5A).describe(), "presses Ctrl+Z");
    }

    #[test]
    fn vk_names_cover_ui_set() {
        assert_eq!(vk_name(0x57), "W");
        assert_eq!(vk_name(0x39), "9");
        assert_eq!(vk_name(0x7B), "F12");
        assert_eq!(vk_name(0x03), "?");
    }

    #[test]
    fn action_round_trips_through_ron() {
        let a = Action::Chord(vec![0x11, 0x10], 0x53);
        let s = ron::to_string(&a).unwrap();
        let back: Action = ron::from_str(&s).unwrap();
        assert_eq!(a, back);
    }
}
