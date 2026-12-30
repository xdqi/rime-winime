//! Rime modifiers and Win32 key data shared by both direct engines.
use crate::{win_keymap, win_model::KeyEvent};

pub fn vk(keycode: u32) -> u32 {
    win_keymap::rime_to_vk(keycode).0.into()
}

pub fn lparam(vk: u32, up: bool, alt: bool) -> u32 {
    let mut data = win_keymap::make_l_key_data(win_keymap::VirtualKey(vk as u16), up, alt);
    if matches!(vk, 0x21..=0x28 | 0x2d | 0x2e | 0xa3 | 0xa5) {
        data |= 1 << 24;
    }
    data
}

pub fn state(key: KeyEvent) -> [u8; 256] {
    let mut state = [0; 256];
    for (set, generic, left) in [
        (
            key.modifier & 1 != 0 || win_keymap::is_shifted_char(key.keycode),
            0x10,
            0xa0,
        ),
        (key.modifier & 4 != 0, 0x11, 0xa2),
        (key.modifier & 8 != 0, 0x12, 0xa4),
    ] {
        if set {
            state[generic] = 0x80;
            state[left] = 0x80;
        }
    }
    if key.modifier & (1 << 30) == 0 {
        if let Some(byte) = state.get_mut(vk(key.keycode) as usize) {
            *byte = 0x80;
        }
    }
    state
}
