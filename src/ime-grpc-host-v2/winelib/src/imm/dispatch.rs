//! Translate the Rime key once and dispatch on the HIMC owner thread.

use super::context::GCS_COMPSTR;
use super::Session;
use super::w;
use crate::{keys, win_model::KeyEvent};
use xkeysym::key as xk;

const RELEASE: u32 = 1 << 30;
const VK_SHIFT: usize = 0x10;
const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYUP: u32 = 0x0101;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_SYSKEYUP: u32 = 0x0105;

impl Session {
    pub(crate) fn key(&mut self, key: KeyEvent) -> Result<bool, String> {
        let up = key.modifier & RELEASE != 0;
        let ctrl = key.modifier & 4 != 0;
        let alt = key.modifier & 8 != 0;
        if ctrl != alt {
            return Ok(false);
        }
        // Some IMEs keep consuming Backspace after composition ends.
        if key.keycode == xk::BackSpace
            && self.text(GCS_COMPSTR)?.is_none()
            && self.menu()?.is_none()
        {
            return Ok(false);
        }

        // IMM wants only modifiers in the state array, unlike TSF. Request
        // the shared map without the pressed-key bit; the message and DDI
        // still receive the actual down/up flag below.
        *self.state = keys::state(KeyEvent {
            modifier: key.modifier | RELEASE,
            ..key
        });
        let direction = if up || ctrl || alt || self.state[VK_SHIFT] != 0 {
            0
        } else {
            match key.keycode {
                xk::Next | xk::equal | xk::Right | xk::Down => 1,
                xk::Prior | xk::minus | xk::Left | xk::Up => -1,
                _ => 0,
            }
        };
        let previous = if direction != 0 { self.menu()? } else { None };
        let vk = keys::vk(key.keycode);
        let data = keys::lparam(vk, up, alt);
        let scan = (data >> 16) & 0xff;
        let chars = unsafe {
            if w::SetKeyboardState(self.state.as_mut_ptr()) == 0 {
                return Err(super::last_error("SetKeyboardState"));
            }
            w::ToUnicode(
                vk,
                scan,
                self.state.as_ptr(),
                self.unicode.as_mut_ptr(),
                self.unicode.len() as i32,
                0,
            )
        };
        // The FE DDI consumes the translated character in HIWORD(uVirtKey).
        let uvirt = if chars > 0 {
            vk | (u32::from(self.unicode[0]) << 16)
        } else {
            vk
        };
        let message = match (up, alt) {
            (false, false) => WM_KEYDOWN,
            (false, true) => WM_SYSKEYDOWN,
            (true, false) => WM_KEYUP,
            (true, true) => WM_SYSKEYUP,
        };
        unsafe { w::SendMessageW(self.window, message, vk as usize, data as i32 as isize) };
        let handled = self.process(vk, data, uvirt);
        if !up {
            // Pair the down even if reading a notification failed. This up
            // goes only to the window; it is not a second DDI request.
            let release = if alt { WM_SYSKEYUP } else { WM_KEYUP };
            let data = keys::lparam(vk, true, alt);
            unsafe { w::SendMessageW(self.window, release, vk as usize, data as i32 as isize) };
            self.pump()?;
        }
        let handled = handled?;
        if handled && !up {
            if let Some(before) = previous {
                let after = self.menu()?;
                // An arrow that moved the highlight within the same page
                // does not establish that we reached the last page.
                if matches!(key.keycode, xk::Next | xk::Prior | xk::equal | xk::minus)
                    || after
                        .as_ref()
                        .is_none_or(|m| m.candidates != before.candidates)
                {
                    self.pages.navigate(&before, after.as_ref(), direction);
                }
            } else if !matches!(key.keycode, xk::Shift_L | xk::Shift_R) {
                self.pages = Default::default();
            }
        }
        Ok(handled)
    }

    fn process(&mut self, vk: u32, data: u32, uvirt: u32) -> Result<bool, String> {
        self.pump()?;
        // Address the explicitly loaded IME, not an unrelated keyboard
        // layout selected by Wine. Do not replay a rejected key locally.
        let consumed = unsafe {
            self.api
                .ImeProcessKey(self.id(), vk, data, self.state.as_ptr())
        } != 0;
        if consumed {
            self.translate(uvirt)?;
        } else {
            // A synchronous notification can be the only delivery, even
            // when there is no translation step. Finish it before key-up.
            self.finish_process()?;
        }
        Ok(consumed)
    }
}
