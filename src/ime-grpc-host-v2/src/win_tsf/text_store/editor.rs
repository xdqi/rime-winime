//! Win32 EDIT operations for the text store's owning STA.
//! The window is destroyed before the store releases its fields, including the sink.

use super::TextStoreInner;
use crate::win_tsf::{diag::tsf_step, wine_compat};
use windows::core::w;
use windows::Win32::Foundation::{GetLastError, HINSTANCE, HWND, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetForegroundWindow, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, SetForegroundWindow, SetWindowTextW, ShowWindow, ES_AUTOVSCROLL, ES_MULTILINE,
    HWND_MESSAGE, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE,
};

pub(super) fn create_host_window() -> (HWND, bool) {
    unsafe {
        let hinstance: HINSTANCE = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
            .unwrap_or_default()
            .into();
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL) as u32),
            100,
            100,
            800,
            600,
            None,
            None,
            hinstance,
            None,
        )
        .unwrap_or_default();
        if !hwnd.is_invalid() {
            tsf_step(format!("[tsf-text] create_host_window hwnd={:?}", hwnd));
            return (hwnd, false);
        }
        tsf_step(format!(
            "[tsf-text] create_host_window failed gle={:?}, falling back to HWND_MESSAGE",
            GetLastError()
        ));
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL) as u32),
            0,
            0,
            800,
            600,
            HWND_MESSAGE,
            None,
            hinstance,
            None,
        )
        .unwrap_or_default();
        tsf_step(format!("[tsf-text] create_host_window hwnd={:?}", hwnd));
        (hwnd, true)
    }
}

impl TextStoreInner {
    // A hidden top-level EDIT may be on a shared desktop. Only the message-only
    // fallback in a headless Wine service is eligible for automatic focus.
    pub(in crate::win_tsf) fn is_headless_editor(&self) -> bool {
        self.message_only
            && !self.hwnd.is_invalid()
            && wine_compat::is_x64_wine()
            && ["DISPLAY", "WAYLAND_DISPLAY"]
                .iter()
                .all(|name| std::env::var_os(name).is_none_or(|value| value.is_empty()))
    }

    pub(in crate::win_tsf) fn show_and_focus(&self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(self.hwnd);
                let _ = SetFocus(self.hwnd);
            }
        }
    }

    pub(in crate::win_tsf) fn begin_editor_input(&self) -> bool {
        if self.hwnd.is_invalid() {
            return false;
        }
        // TSF document focus is per STA; a paste shortcut goes to the Win32
        // foreground queue. Another session may have been active on the last key.
        unsafe {
            if GetFocus() != self.hwnd || GetForegroundWindow() != self.hwnd {
                let _ = SetFocus(self.hwnd);
            }
            GetFocus() == self.hwnd
                && GetForegroundWindow() == self.hwnd
                && SetWindowTextW(self.hwnd, w!("")).is_ok()
        }
    }

    /// Only trust actual text inserted into our focused EDIT during a completed
    /// composition. Never read the clipboard or synthesize a paste shortcut.
    pub(in crate::win_tsf) fn take_editor_input(&self) -> Option<String> {
        if *self.composition_active.lock().unwrap() {
            return None;
        }
        unsafe {
            if GetFocus() != self.hwnd || GetForegroundWindow() != self.hwnd {
                return None;
            }
            let n = GetWindowTextLengthW(self.hwnd);
            if n <= 0 {
                return None;
            }
            let mut buf = vec![0; n as usize + 1];
            let count = GetWindowTextW(self.hwnd, &mut buf);
            if count <= 0 {
                return None;
            }
            SetWindowTextW(self.hwnd, w!("")).ok()?;
            tsf_step(format!("[tsf-edit] received {count} UTF-16 units"));
            Some(String::from_utf16_lossy(&buf[..count as usize]))
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub(super) fn screen_rect(&self) -> RECT {
        unsafe {
            let mut rect = RECT::default();
            if self.hwnd.is_invalid() {
                return rect;
            }
            let _ = GetWindowRect(self.hwnd, &mut rect);
            rect
        }
    }
}

impl Drop for TextStoreInner {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_invalid() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}
