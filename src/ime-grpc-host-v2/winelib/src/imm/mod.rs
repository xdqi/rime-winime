//! Direct Unicode IMM on the session's Wine STA. No window or IMC is shared.

mod batch;
mod context;
mod dispatch;
mod messages;
mod selection;

use super::api;
use api::{ime, w};
use w::mem;
use context::PageState;
use std::marker::PhantomData;
use std::ptr;
use std::sync::OnceLock;

const WM_IME_SETCONTEXT: u32 = 0x0281;
const WM_IME_NOTIFY: u32 = 0x0282;
const WM_IME_SELECT: u32 = 0x0285;
const ISC_SHOWUIALL: isize = 0xc000_000fu32 as i32 as isize;
const IMN_SETCONVERSIONMODE: usize = 6;
const IMN_SETOPENSTATUS: usize = 8;
const IME_CMODE_NATIVE: u32 = 1;
const IACE_DEFAULT: u32 = 0x10;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const SW_SHOW: i32 = 5;
const SWP_SHOWWINDOW: u32 = 0x0040;

// Pseudo-handles differ only in width; the sign extension is implicit in PE32+.
api::on_win32! {
    const HWND_MESSAGE: w::HWND = winelib::wow64::Handle(-3isize as usize);
    const HWND_TOPMOST: w::HWND = winelib::wow64::Handle(-1isize as usize);
}
api::on_win64! {
    const HWND_MESSAGE: w::HWND = -3isize as w::HWND;
    const HWND_TOPMOST: w::HWND = -1isize as w::HWND;
}

// The generated loader pins the DLL even if resolution fails. Cache the
// binding and inquiry once per host, not one LoadLibrary reference per client.
fn library(path: &str) -> Result<&'static ime::Imm, String> {
    static LIBRARY: OnceLock<(String, Result<ime::Imm, String>)> = OnceLock::new();
    let (loaded, api) = LIBRARY.get_or_init(|| (path.to_owned(), inquire(path)));
    if loaded != path {
        return Err("the IMM host is already configured for another DLL".into());
    }
    api.as_ref().map_err(Clone::clone)
}

fn inquire(path: &str) -> Result<ime::Imm, String> {
    let mut info = mem::new(ime::ImeInfo::default()).map_err(allocation)?;
    let mut ui_class = mem::new([0u16; 256]).map_err(allocation)?;
    // The deployment supplies one trusted IME of the selected PE width.
    let api = unsafe { ime::Imm::load_resident(path) }.map_err(|e| format!("load IME: {e}"))?;
    if unsafe { api.ImeInquire(&mut *info, ui_class.as_mut_ptr(), 0) } == 0 {
        return Err("ImeInquire failed".into());
    }
    Ok(api)
}

fn allocation(error: winelib::Error) -> String {
    format!("IMM buffer: {error}")
}

fn last_error(operation: &str) -> String {
    let code = unsafe { w::GetLastError() };
    format!("{operation} failed (Win32 {code})")
}

#[api::callback]
fn window_proc(hwnd: w::HWND, message: u32, wp: usize, lp: isize) -> isize {
    if messages::observe(hwnd, message, wp, lp) {
        return 0;
    }
    unsafe { w::DefWindowProcW(hwnd, message, wp, lp) }
}

pub(crate) struct Session {
    api: &'static ime::Imm,
    class: mem::ZString<u16>,
    instance: w::HINSTANCE,
    window: w::HWND,
    target: w::HWND,
    himc: w::HIMC,
    show_window: bool,
    selected: bool,
    // In mixed mode even short-lived PE output buffers must be low owners.
    message: mem::Box<w::MSG>,
    translated: mem::Box<ime::TransMsgList>,
    state: mem::Box<[u8; 256]>,
    unicode: mem::Box<[u16; 2]>,
    pages: PageState,
    pending: Option<String>,
    _sta: PhantomData<*mut ()>,
}

impl Session {
    pub(crate) fn open(path: &str, show_window: bool) -> Result<Self, String> {
        let api = library(path)?;
        let instance = unsafe { w::GetModuleHandleW(ptr::null()) };
        if instance.is_null() {
            return Err(last_error("GetModuleHandleW"));
        }
        // The class namespace is process-wide; an STA must be able to tear
        // down its registration without affecting another session's window.
        let tid = unsafe { w::GetCurrentThreadId() };
        let class = mem::wstr(&format!("ImeHostWindow_{tid}")).map_err(allocation)?;
        let wc = mem::new(winelib::abi!(w::WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        }))
        .map_err(allocation)?;
        let message = mem::new(w::MSG::default()).map_err(allocation)?;
        let translated = mem::new(ime::TransMsgList {
            count: 0,
            messages: [ime::TransMsg::default(); 256],
        })
        .map_err(allocation)?;
        let state = mem::new([0u8; 256]).map_err(allocation)?;
        let unicode = mem::new([0u16; 2]).map_err(allocation)?;
        if unsafe { w::RegisterClassW(&*wc) } == 0 {
            return Err(last_error("RegisterClassW"));
        }
        // From the first successful registration on, Drop rolls back every
        // acquired resource, including an IMC rejected by ImeSelect.
        let mut session = Self {
            api,
            class,
            instance,
            window: Default::default(),
            target: Default::default(),
            himc: Default::default(),
            show_window,
            selected: false,
            message,
            translated,
            state,
            unicode,
            pages: PageState::default(),
            pending: None,
            _sta: PhantomData,
        };
        session.activate()?;
        tracing::debug!(tid, show_window, "IMM session opened");
        Ok(session)
    }

    fn id(&self) -> usize {
        api::select_abi! {
            win32 => self.himc.0,
            win64 => self.himc as usize,
        }
    }

    fn activate(&mut self) -> Result<(), String> {
        let title = if self.show_window {
            Some(mem::wstr("ImeHostWindow").map_err(allocation)?)
        } else {
            None
        };
        let edit_class = if self.show_window {
            Some(mem::wstr("EDIT").map_err(allocation)?)
        } else {
            None
        };
        let empty = if self.show_window {
            Some(mem::wstr("").map_err(allocation)?)
        } else {
            None
        };
        unsafe {
            let (style, parent) = if self.show_window {
                (WS_VISIBLE, Default::default())
            } else {
                (0, HWND_MESSAGE)
            };
            self.window = w::CreateWindowExW(
                0,
                self.class.as_ptr(),
                title.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                style,
                0,
                0,
                800,
                600,
                parent,
                Default::default(),
                self.instance,
                ptr::null_mut(),
            );
            if self.window.is_null() {
                return Err(last_error("CreateWindowExW"));
            }
            self.target = if self.show_window {
                let child = w::CreateWindowExW(
                    0,
                    edit_class.as_ref().unwrap().as_ptr(),
                    empty.as_ref().unwrap().as_ptr(),
                    WS_CHILD | WS_VISIBLE,
                    0,
                    0,
                    8,
                    8,
                    self.window,
                    Default::default(),
                    self.instance,
                    ptr::null_mut(),
                );
                if child.is_null() {
                    self.window
                } else {
                    child
                }
            } else {
                self.window
            };
            self.himc = w::ImmCreateContext();
            if self.himc.is_null() {
                return Err("ImmCreateContext failed".into());
            }
            messages::attach(self.window, self.himc)?;
            if self.target != self.window {
                w::ImmAssociateContext(self.target, self.himc);
                w::ImmAssociateContextEx(self.target, self.himc, 0);
            }
            w::ImmAssociateContext(self.window, self.himc);
            w::ImmAssociateContextEx(self.window, self.himc, 0);
            if self.show_window {
                w::ShowWindow(self.window, SW_SHOW);
                w::SetWindowPos(
                    self.window,
                    HWND_TOPMOST,
                    -32000,
                    -32000,
                    8,
                    8,
                    SWP_SHOWWINDOW,
                );
                w::SetForegroundWindow(self.window);
                w::SetFocus(self.target);
            }
            if self.api.ImeSelect(self.id(), 1) == 0 {
                return Err("ImeSelect(TRUE) failed".into());
            }
            self.selected = true;
            let _ = self.api.ImeSetActiveContext(self.id(), 1);
            w::ImmSetOpenStatus(self.himc, 1);
            w::ImmSetConversionStatus(self.himc, IME_CMODE_NATIVE, 0);
            w::SendMessageW(self.window, WM_IME_SETCONTEXT, 1, ISC_SHOWUIALL);
            let default = w::ImmGetDefaultIMEWnd(self.window);
            if !default.is_null() && default != self.window {
                // Preserve the Wine DDI activation sequence. LPARAM is signed
                // even when the PE32 token has its high bit set.
                let token = api::select_abi! {
                    win32 => self.id() as i32 as isize,
                    win64 => self.id() as isize,
                };
                w::SendMessageW(default, WM_IME_SETCONTEXT, 1, ISC_SHOWUIALL);
                w::SendMessageW(default, WM_IME_SELECT, 1, token);
                w::SendMessageW(default, WM_IME_NOTIFY, IMN_SETOPENSTATUS, 0);
                w::SendMessageW(default, WM_IME_NOTIFY, IMN_SETCONVERSIONMODE, 0);
            }
        }
        // Initialization traffic is not input from the new client.
        self.pump()?;
        self.pending = None;
        Ok(())
    }

    pub(crate) fn take_commit(&mut self) -> Result<Option<String>, String> {
        self.pump()?;
        Ok(self.pending.take())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            if self.selected {
                let _ = self.api.ImeSetActiveContext(self.id(), 0);
                self.api.ImeSelect(self.id(), 0);
            }
            if !self.himc.is_null() {
                messages::detach(self.window);
                if !self.target.is_null() && self.target != self.window {
                    w::ImmAssociateContextEx(self.target, Default::default(), IACE_DEFAULT);
                }
                w::ImmAssociateContextEx(self.window, Default::default(), IACE_DEFAULT);
                w::ImmDestroyContext(self.himc);
            }
            if !self.window.is_null() {
                w::DestroyWindow(self.window);
            }
            w::UnregisterClassW(self.class.as_ptr(), self.instance);
        }
    }
}
