//! Test and dispatch keys on the session STA, then collect this key's edits.

use super::TsfSession;
use crate::win_keymap;
use crate::win_model::KeyEvent;
use crate::win_tsf::{apartment::Apartment, diag::tsf_step, readiness::FULL_WAIT};
use std::time::Instant;
use windows::core::Interface;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetKeyboardState, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::TextServices::ITfKeystrokeMgr;
use xkeysym::key;

impl Apartment {
    fn build_key_state(&self, keycode: u32, modifier: u32) -> [u8; 256] {
        let mut key_state = [0u8; 256];
        let is_keyup = (modifier & (1 << 30)) != 0;
        let is_shift = (modifier & 1) != 0 || win_keymap::is_shifted_char(keycode);
        let is_ctrl = (modifier & 4) != 0;
        let is_alt = (modifier & 8) != 0;
        let vk = win_keymap::rime_to_vk(keycode);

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

        let idx = vk.0 as usize;
        if idx < key_state.len() && !is_keyup {
            key_state[idx] = 0x80;
        }

        key_state
    }

    fn install_key_state(&self, keycode: u32, modifier: u32) {
        let key_state = self.build_key_state(keycode, modifier);
        unsafe {
            let _ = SetKeyboardState(&key_state);
        }
    }
}

impl TsfSession {
    pub(in crate::win_tsf) fn process_key(&mut self, key: &KeyEvent) -> bool {
        self.sta.pump_thread_messages("process_key_pre");
        let down = key.modifier & (1 << 30) == 0;
        let navigation = matches!(
            key.keycode,
            key::Prior
                | key::Next
                | key::equal
                | key::minus
                | key::Left
                | key::Right
                | key::Up
                | key::Down
        );
        let before = if down && navigation && key.modifier & (1 | 4 | 8) == 0 {
            self.snapshot()
        } else {
            None
        };
        let preedit = self.text.snapshot_utf8();
        if down {
            self.recover_readiness(&preedit);
        }
        let handled = self.dispatch_key(key, &preedit);
        if handled && key.keycode == key::BackSpace && key.modifier == 0 {
            self.release_pending = true;
        }
        if handled && down {
            if preedit != self.text.snapshot_utf8() {
                self.pages = Default::default();
            } else if let Some(before) = before {
                if let Some(after) = self.snapshot() {
                    self.pages.observe(key.keycode, &before.menu, &after.menu);
                } else {
                    self.pages = Default::default();
                }
            }
        }
        handled
    }

    fn dispatch_key(&mut self, key: &KeyEvent, prior: &str) -> bool {
        let text = &self.text;
        let rime_mod = key.modifier;
        let is_keyup = (rime_mod & (1 << 30)) != 0;
        let is_alt = (rime_mod & 8) != 0;
        let is_ctrl = (rime_mod & 4) != 0;
        if (is_ctrl || is_alt) && !(is_ctrl && is_alt) {
            tsf_step("[tsf] process_key: plain Ctrl/Alt chord ignored");
            return false;
        }

        let vk = win_keymap::rime_to_vk(key.keycode);
        let lparam = win_keymap::make_l_key_data(vk, is_keyup, is_alt);
        let wparam = windows::Win32::Foundation::WPARAM(vk.0 as usize);
        self.sta.install_key_state(key.keycode, key.modifier);

        let ks: ITfKeystrokeMgr = match self.sta.thread_mgr.cast() {
            Ok(k) => k,
            Err(e) => {
                tsf_step(format!(
                    "[tsf] process_key: QI(ITfKeystrokeMgr) failed: {:?}",
                    e
                ));
                return false;
            }
        };

        if unsafe { self.sta.thread_mgr.GetFocus() }.as_ref().ok() != Some(&self.doc_mgr) {
            tracing::warn!("TSF document lost focus, refusing key");
            return false;
        }

        let lparam = windows::Win32::Foundation::LPARAM(lparam as isize);
        let activity = &self.sta.state.activity;
        let before = activity.revision();
        let tested = unsafe {
            if is_keyup {
                let result = ks.TestKeyUp(wparam, lparam);
                // A successful test can end repeat even when it declines the
                // up. A filtered chord, lost focus or COM failure cannot.
                if key.keycode == key::BackSpace && rime_mod == 1 << 30 && result.is_ok() {
                    self.release_pending = false;
                }
                result
            } else {
                ks.TestKeyDown(wparam, lparam)
            }
        }
        .map(|b| b.as_bool())
        .unwrap_or(false);

        tsf_step(format!(
            "[tsf] process_key: vk=0x{:X} test_{} -> {}",
            vk.0,
            if is_keyup { "up" } else { "down" },
            tested
        ));

        if !tested {
            return false;
        }

        // An IME can finish a composition by pasting into the focused control
        // instead of writing the text store. Sample only this key's edit, not
        // ambient clipboard contents or text left over from an earlier key.
        let capture_edit = self.capture_editor && !is_keyup && text.is_composing();
        if capture_edit && !text.begin_editor_input() {
            // The TIP may paste to another session even when its own TSF
            // document still has focus. Do not dispatch an unrouteable key.
            tracing::warn!("TSF editor unavailable, refusing key");
            return false;
        }
        let handled = unsafe {
            if is_keyup {
                ks.KeyUp(wparam, lparam)
            } else {
                ks.KeyDown(wparam, lparam)
            }
        }
        .map(|b| b.as_bool())
        .unwrap_or(false);

        let current = text.snapshot_utf8();
        tsf_step(format!(
            "[tsf] process_key: key_{} -> {} text='{}'",
            if is_keyup { "up" } else { "down" },
            handled,
            current
        ));

        if is_keyup || !handled {
            self.sta.pump_thread_messages("process_key_post");
        } else if let Some(readiness) = &mut self.readiness {
            let dispatched = activity.revision();
            let changed = !current.is_empty() && prior != current && text.is_composing();
            let mut wait =
                readiness.wait_after_down(key, before, dispatched, changed, Instant::now());
            // Never sleep through a queued edit, even on the fast path.
            self.sta.pump_thread_messages("process_key_post");
            if activity.revision() != dispatched {
                wait = FULL_WAIT;
            }
            if !wait.is_zero() {
                std::thread::sleep(wait);
                self.sta.pump_thread_messages("process_key_post+sleep");
            }
        } else {
            self.sta.settle_focus_async("process_key_post");
        }
        let edited = if capture_edit && handled {
            text.take_editor_input()
        } else {
            None
        };
        self.collect_commit(edited);
        handled
    }
}
