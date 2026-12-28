//! Translate Rime input and dispatch a virtual key on the IMM owner thread.

use super::messages::{self, KeyBatch};
use super::{imm_ops, vk_map, ImmRimeAdapter};
use crate::proto::rime_service_v2::KeyEvent;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, SetKeyboardState, ToUnicode, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DOWN,
    VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_MENU, VK_NEXT, VK_OEM_MINUS, VK_OEM_PLUS,
    VK_PRIOR, VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowThreadProcessId, SendMessageW, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

const IPHK_PROCESSBYIME: u32 = 0x00000002;

impl ImmRimeAdapter {
    pub(super) async fn dispatch_key(&mut self, session_id: usize, key: &KeyEvent) -> bool {
        let rime_mod = key.modifier;
        let is_keyup = (rime_mod & (1 << 30)) != 0;

        let is_alt = (rime_mod & 8) != 0;
        let is_ctrl = (rime_mod & 4) != 0;
        if (is_ctrl || is_alt) && !(is_ctrl && is_alt) {
            return false;
        }

        let is_shift = (rime_mod & 1) != 0 || vk_map::is_shifted_char(key.keycode);

        let mut win_mod = 0u32;
        if is_shift {
            win_mod |= 1;
        }
        if is_ctrl {
            win_mod |= 2;
        }
        if is_alt {
            win_mod |= 4;
        }

        self.process_vk(
            session_id,
            vk_map::rime_to_vk(key.keycode),
            win_mod,
            is_keyup,
        )
        .await
    }

    pub async fn process_vk(
        &mut self,
        session_id: usize,
        vk: VIRTUAL_KEY,
        modifiers: u32,
        is_keyup: bool,
    ) -> bool {
        let Some(ime) = self.ime_functions else {
            return false;
        };
        let Some(session) = self.active_session_mut(session_id) else {
            return false;
        };

        // Some IMEs keep consuming Backspace after the last preedit character
        // is gone. With no composition or candidates, the application owns it.
        if vk == VK_BACK
            && imm_ops::get_composition_string(session.himc).is_none()
            && imm_ops::get_candidate_list(session.himc).is_none()
        {
            return false;
        }

        let direction = match vk {
            VK_NEXT | VK_OEM_PLUS | VK_RIGHT | VK_DOWN if modifiers == 0 => 1,
            VK_PRIOR | VK_OEM_MINUS | VK_LEFT | VK_UP if modifiers == 0 => -1,
            _ => 0,
        };
        let previous_page = if direction != 0 && !is_keyup {
            imm_ops::get_candidate_list(session.himc)
        } else {
            None
        };

        let mut key_state = [0u8; 256];
        let is_shift = (modifiers & 1) != 0;
        let is_ctrl = (modifiers & 2) != 0;
        let is_alt = (modifiers & 4) != 0;

        if is_shift {
            key_state[VK_SHIFT.0 as usize] = 0x80;
            key_state[VK_LSHIFT.0 as usize] = 0x80;
        }
        if is_ctrl {
            key_state[VK_CONTROL.0 as usize] = 0x80;
            key_state[VK_LCONTROL.0 as usize] = 0x80;
        }
        if is_alt {
            key_state[VK_MENU.0 as usize] = 0x80;
            key_state[VK_LMENU.0 as usize] = 0x80;
        }

        let vk_u32 = vk.0 as u32;
        let l_key_data = vk_map::make_l_key_data(vk, is_keyup, is_alt);
        let scan_code = (l_key_data >> 16) & 0xFF;
        let key_message = match (is_keyup, is_alt) {
            (true, true) => WM_SYSKEYUP,
            (false, true) => WM_SYSKEYDOWN,
            (true, false) => WM_KEYUP,
            (false, false) => WM_KEYDOWN,
        };

        tracing::debug!(
            "process_vk: vk=0x{:X} modifiers={} keyup={} message=0x{:X}",
            vk_u32,
            modifiers,
            is_keyup,
            key_message
        );

        unsafe {
            let _ = SetKeyboardState(&key_state);
        }

        let mut unicode_buf = [0u16; 2];
        let unicode_len =
            unsafe { ToUnicode(vk_u32, scan_code, Some(&key_state), &mut unicode_buf, 0) };
        // NT's FE IME path consumes HIWORD(uVirtKey) as the translated character
        // and LOBYTE(uVirtKey) as the physical virtual-key code.
        let ime_uvirt = if unicode_len > 0 {
            vk_u32 | ((unicode_buf[0] as u32) << 16)
        } else {
            vk_u32
        };

        unsafe {
            let _ = SendMessageW(
                session.target_hwnd,
                key_message,
                WPARAM(vk_u32 as usize),
                LPARAM(l_key_data as isize),
            );
        }

        let mut process_id = 0u32;
        let thread_id = unsafe {
            GetWindowThreadProcessId(session.target_hwnd, Some(&mut process_id as *mut u32))
        };
        let hkl = unsafe { GetKeyboardLayout(thread_id) };
        let imm_flags = imm_ops::imm_process_key(session.target_hwnd, hkl, vk_u32, l_key_data);

        tracing::debug!("ImmProcessKey => 0x{:X}", imm_flags);

        let accepted = (imm_flags & IPHK_PROCESSBYIME) != 0;
        if accepted {
            let translated = imm_ops::imm_translate_message(
                session.target_hwnd,
                key_message,
                vk_u32 as usize,
                l_key_data,
            );
            tracing::debug!("ImmTranslateMessage => {}", translated);
        }

        let pumped = messages::pump_window_messages(session);
        messages::apply_key_batch(session, &pumped, KeyBatch::Window);

        let direct_consumed = unsafe {
            (ime.process_key)(session.himc, vk_u32, l_key_data, key_state.as_ptr()).as_bool()
        };
        tracing::debug!("ImeProcessKey => {}", direct_consumed);

        if direct_consumed {
            let direct = messages::dispatch_ime_transmsgs(session, &ime, ime_uvirt, &key_state);
            messages::apply_key_batch(session, &direct, KeyBatch::Direct);
            let post_direct = messages::pump_window_messages(session);
            messages::apply_key_batch(session, &post_direct, KeyBatch::PostDirect);
        }

        if !is_keyup {
            let keyup_lparam = vk_map::make_l_key_data(vk, true, is_alt);
            let keyup_message = if is_alt { WM_SYSKEYUP } else { WM_KEYUP };
            unsafe {
                let _ = SendMessageW(
                    session.target_hwnd,
                    keyup_message,
                    WPARAM(vk_u32 as usize),
                    LPARAM(keyup_lparam as isize),
                );
            }
            let keyup_pumped = messages::pump_window_messages(session);
            messages::apply_key_batch(session, &keyup_pumped, KeyBatch::KeyUp);
        }

        let handled = accepted || direct_consumed;
        if !is_keyup && handled {
            if let Some(before) = previous_page {
                let after = imm_ops::get_candidate_list(session.himc);
                // Arrows can cross a page boundary, but staying on the same
                // page is not evidence that it is the last page.
                if matches!(vk, VK_NEXT | VK_PRIOR | VK_OEM_PLUS | VK_OEM_MINUS)
                    || after
                        .as_ref()
                        .map_or(true, |m| m.candidates != before.candidates)
                {
                    session.pages.navigate(&before, after.as_ref(), direction);
                }
            } else if !matches!(vk, VK_SHIFT | VK_LSHIFT) {
                session.pages = Default::default();
            }
        }
        handled
    }
}
