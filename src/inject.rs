#![cfg(windows)]

/// Virtual-key codes we inject as commands.
pub const VK_BACK: u16 = 0x08;
pub const VK_RETURN: u16 = 0x0D;
pub const VK_SHIFT: u16 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_MENU: u16 = 0x12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyStroke {
    pub scan: u16,
    pub vk: u16,
    pub unicode: bool,
    pub scancode: bool,
    pub up: bool,
}

use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, KEYBD_EVENT_FLAGS, VIRTUAL_KEY, MapVirtualKeyW, MAPVK_VK_TO_VSC,
    KEYEVENTF_SCANCODE,
};

/// VK codes whose scancode-mode injection (`key_down`/`key_up`, used for
/// game bindings) needs `KEYEVENTF_EXTENDEDKEY`. Without it, `MapVirtualKeyW`
/// still returns *a* scancode for these -- but it's the one shared with the
/// numpad cluster (e.g. Up and Numpad-8 map to the same base scancode), so
/// SendInput would inject indistinguishably from the numpad key, and any
/// app that treats them differently (or a user with Num Lock off) sees the
/// wrong thing. Matches the standard Win32 extended-key set for the
/// non-numpad companions of that cluster: Page Up/Down, End, Home, the four
/// arrows, Insert, Delete.
fn is_extended(vk: u16) -> bool {
    matches!(vk, 0x21..=0x28 | 0x2D | 0x2E)
}

/// Build the down+up strokes to type a character via Unicode injection
/// (layout-independent).
pub fn char_strokes(c: char) -> Vec<KeyStroke> {
    let mut out = Vec::new();
    let mut buf = [0u16; 2];
    for unit in c.encode_utf16(&mut buf).iter() {
        out.push(KeyStroke { scan: *unit, vk: 0, unicode: true, scancode: false, up: false });
        out.push(KeyStroke { scan: *unit, vk: 0, unicode: true, scancode: false, up: true });
    }
    out
}

/// Build the down+up strokes for a virtual key (e.g. VK_BACK, VK_RETURN).
pub fn vk_strokes(vk: u16) -> Vec<KeyStroke> {
    vec![
        KeyStroke { scan: 0, vk, unicode: false, scancode: false, up: false },
        KeyStroke { scan: 0, vk, unicode: false, scancode: false, up: true },
    ]
}

fn to_input(k: &KeyStroke) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if k.unicode {
        flags |= KEYEVENTF_UNICODE;
    }
    if k.up {
        flags |= KEYEVENTF_KEYUP;
    }

    let (wvk, wscan) = if k.scancode {
        flags |= KEYEVENTF_SCANCODE;
        if is_extended(k.vk) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        (VIRTUAL_KEY(0), unsafe { MapVirtualKeyW(k.vk as u32, MAPVK_VK_TO_VSC) } as u16)
    } else {
        (VIRTUAL_KEY(k.vk), k.scan)
    };

    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: wvk,
                wScan: wscan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Dispatch strokes to the focused window. Independent of the mouse hook.
pub fn send(strokes: &[KeyStroke]) {
    let inputs: Vec<INPUT> = strokes.iter().map(to_input).collect();
    if inputs.is_empty() {
        return;
    }
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Build a single key-down stroke in scancode mode (for games).
pub fn key_down(vk: u16) -> KeyStroke {
    KeyStroke { scan: 0, vk, unicode: false, scancode: true, up: false }
}

/// Build a single key-up stroke in scancode mode (for games).
pub fn key_up(vk: u16) -> KeyStroke {
    KeyStroke { scan: 0, vk, unicode: false, scancode: true, up: true }
}

/// Build strokes for a chord: mods down, key down, key up, mods up (reversed).
pub fn chord_strokes(mods: &[u16], key: u16) -> Vec<KeyStroke> {
    let mk = |vk: u16, up: bool| KeyStroke { scan: 0, vk, unicode: false, scancode: false, up };
    let mut out: Vec<KeyStroke> = mods.iter().map(|&m| mk(m, false)).collect();
    out.push(mk(key, false));
    out.push(mk(key, true));
    out.extend(mods.iter().rev().map(|&m| mk(m, true)));
    out
}

/// Build strokes for an Action (text, key, or chord).
pub fn action_strokes(a: &crate::action::Action) -> Vec<KeyStroke> {
    use crate::action::Action;
    match a {
        Action::Text(s) => s.chars().flat_map(char_strokes).collect(),
        Action::Key(vk) => vk_strokes(*vk),
        Action::Chord(mods, key) => chord_strokes(mods, *key),
    }
}

/// Compute key-set changes: downs for added keys, then ups for removed keys.
/// Output order is deterministic: downs ascending vk, then ups ascending vk.
pub fn key_set_diff(
    prev: &std::collections::HashSet<u16>,
    next: &std::collections::HashSet<u16>,
) -> Vec<KeyStroke> {
    let mut downs: Vec<u16> = next.difference(prev).copied().collect();
    let mut ups: Vec<u16> = prev.difference(next).copied().collect();
    downs.sort_unstable();
    ups.sort_unstable();
    downs.into_iter().map(key_down).chain(ups.into_iter().map(key_up)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_strokes_are_down_then_up_unicode() {
        let ks = char_strokes('h');
        assert_eq!(ks.len(), 2);
        assert_eq!(ks[0], KeyStroke { scan: 0x68, vk: 0, unicode: true, scancode: false, up: false });
        assert_eq!(ks[1], KeyStroke { scan: 0x68, vk: 0, unicode: true, scancode: false, up: true });
    }

    #[test]
    fn vk_strokes_are_down_then_up() {
        let ks = vk_strokes(VK_BACK);
        assert_eq!(ks.len(), 2);
        assert_eq!(ks[0], KeyStroke { scan: 0, vk: VK_BACK, unicode: false, scancode: false, up: false });
        assert_eq!(ks[1], KeyStroke { scan: 0, vk: VK_BACK, unicode: false, scancode: false, up: true });
    }

    #[test]
    fn extended_keys_cover_nav_cluster_not_wasd_or_shift() {
        for vk in [0x21u16, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2D, 0x2E] {
            assert!(is_extended(vk), "{vk:#04X} (PgUp/PgDn/End/Home/arrows/Insert/Delete) should be extended");
        }
        for vk in [0x57u16, 0x41, 0x53, 0x44, VK_SHIFT, VK_RETURN] {
            assert!(!is_extended(vk), "{vk:#04X} (WASD/Shift/Enter) should not be extended");
        }
    }

    #[test]
    fn game_key_strokes_use_scancode_mode() {
        let d = key_down(0x57);
        assert!(d.scancode && !d.up && d.vk == 0x57);
        let u = key_up(0x57);
        assert!(u.scancode && u.up);
    }

    #[test]
    fn chord_is_mods_down_key_updown_mods_up_reversed() {
        let ks = chord_strokes(&[VK_CONTROL, VK_SHIFT], 0x5A); // Ctrl+Shift+Z
        let sig: Vec<(u16, bool)> = ks.iter().map(|k| (k.vk, k.up)).collect();
        assert_eq!(sig, vec![
            (VK_CONTROL, false), (VK_SHIFT, false),
            (0x5A, false), (0x5A, true),
            (VK_SHIFT, true), (VK_CONTROL, true),
        ]);
    }

    #[test]
    fn action_strokes_cover_all_variants() {
        use crate::action::Action;
        assert_eq!(action_strokes(&Action::Text("hi".into())).len(), 4); // 2 chars × down+up
        let key = action_strokes(&Action::Key(VK_RETURN));
        assert_eq!((key[0].vk, key[0].up, key[1].up), (VK_RETURN, false, true));
        assert_eq!(action_strokes(&Action::Chord(vec![VK_CONTROL], 0x5A)).len(), 4);
    }

    #[test]
    fn key_set_diff_downs_then_ups_deterministic() {
        use std::collections::HashSet;
        let prev: HashSet<u16> = [0x57, 0x44].into_iter().collect(); // W,D
        let next: HashSet<u16> = [0x57, 0x41].into_iter().collect(); // W,A
        let ks = key_set_diff(&prev, &next);
        let sig: Vec<(u16, bool, bool)> = ks.iter().map(|k| (k.vk, k.up, k.scancode)).collect();
        assert_eq!(sig, vec![(0x41, false, true), (0x44, true, true)]); // down A, up D
    }
}
