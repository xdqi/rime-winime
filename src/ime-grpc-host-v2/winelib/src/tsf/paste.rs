//! Collect actual edits made by the TIP in a private headless Wine desktop,
//! or an explicit `--show-window` top-level EDIT on a dedicated desktop.
//! Never consult clipboard contents or synthesize the TIP's paste shortcut.
use super::{mem, ptr, w, Window};

const SW_SHOW: i32 = 5;

pub(super) struct Target {
    window: Window,
    empty: mem::ZString<u16>,
    visible: bool,
}

impl Target {
    pub fn open(show_window: bool) -> Result<Option<Self>, String> {
        if !show_window
            && ["DISPLAY", "WAYLAND_DISPLAY"]
                .iter()
                .any(|key| std::env::var_os(key).is_some_and(|s| !s.is_empty()))
        {
            return Ok(None);
        }
        let class = mem::wstr("EDIT").map_err(|e| e.to_string())?;
        let empty = mem::wstr("").map_err(|e| e.to_string())?;
        const MULTILINE_AUTO_VSCROLL: u32 = 0x0004 | 0x0040;
        let instance = unsafe { w::GetModuleHandleW(ptr::null()) };
        let window = if show_window {
            let top = unsafe {
                w::CreateWindowExW(
                    0,
                    class.as_ptr(),
                    empty.as_ptr(),
                    MULTILINE_AUTO_VSCROLL,
                    100,
                    100,
                    800,
                    600,
                    Default::default(),
                    Default::default(),
                    instance,
                    ptr::null_mut(),
                )
            };
            if !top.is_null() {
                top
            } else {
                tracing::debug!(
                    gle = unsafe { w::GetLastError() },
                    "top-level EDIT creation failed; falling back to HWND_MESSAGE"
                );
                unsafe {
                    w::CreateWindowExW(
                        0,
                        class.as_ptr(),
                        empty.as_ptr(),
                        MULTILINE_AUTO_VSCROLL,
                        0,
                        0,
                        800,
                        600,
                        super::HWND_MESSAGE,
                        Default::default(),
                        instance,
                        ptr::null_mut(),
                    )
                }
            }
        } else {
            unsafe {
                w::CreateWindowExW(
                    0,
                    class.as_ptr(),
                    empty.as_ptr(),
                    MULTILINE_AUTO_VSCROLL,
                    0,
                    0,
                    800,
                    600,
                    super::HWND_MESSAGE,
                    Default::default(),
                    instance,
                    ptr::null_mut(),
                )
            }
        };
        if window.is_null() {
            return Err(format!("create EDIT window: {}", unsafe {
                w::GetLastError()
            }));
        }
        Ok(Some(Self {
            window,
            empty,
            visible: show_window,
        }))
    }

    pub fn show_and_focus(&self) {
        if !self.visible {
            return;
        }
        unsafe {
            w::ShowWindow(self.window, SW_SHOW);
            w::SetForegroundWindow(self.window);
            w::SetFocus(self.window);
        }
    }

    pub fn hwnd(&self) -> Window {
        self.window
    }
    fn focused(&self) -> bool {
        unsafe { w::GetFocus() == self.window && w::GetForegroundWindow() == self.window }
    }

    pub fn begin(&self) -> bool {
        // TSF document focus is STA-local. The Wine foreground queue is not.
        unsafe {
            if !self.focused() {
                if self.visible {
                    w::SetForegroundWindow(self.window);
                }
                w::SetFocus(self.window);
            }
            self.focused() && w::SetWindowTextW(self.window, self.empty.as_ptr()) != 0
        }
    }

    pub fn take(&self) -> Result<Option<String>, String> {
        if !self.focused() {
            return Ok(None);
        }
        unsafe {
            let n = w::GetWindowTextLengthW(self.window);
            if n == 0 {
                return Ok(None);
            }
            if !(1..=1 << 20).contains(&n) {
                return Err("invalid EDIT length".into());
            }
            let mut text = mem::vec![0u16; n as usize + 1].map_err(|e| e.to_string())?;
            let count = w::GetWindowTextW(self.window, text.as_mut_ptr(), n + 1);
            if count != n
                || !self.focused()
                || w::SetWindowTextW(self.window, self.empty.as_ptr()) == 0
            {
                return Err("incomplete EDIT delivery".into());
            }
            Ok(Some(String::from_utf16_lossy(&text[..n as usize])))
        }
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        unsafe { w::DestroyWindow(self.window) };
    }
}
