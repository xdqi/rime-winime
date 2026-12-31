//! Direct Unicode IMM on the session's Wine STA. No window or IMC is shared.

mod batch;
mod context;
mod dispatch;
mod messages;
mod selection;

use crate::w::mem;
use crate::{ime, w};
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

use crate::HWND_MESSAGE;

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

#[winelib::callback]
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
    himc: w::HIMC,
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
    pub(crate) fn open(path: &str) -> Result<Self, String> {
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
            himc: Default::default(),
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
        tracing::debug!(tid, "IMM session opened");
        Ok(session)
    }

    fn id(&self) -> usize {
        #[cfg(winelib_target = "wow64")]
        {
            self.himc.0
        }
        #[cfg(not(winelib_target = "wow64"))]
        {
            self.himc as usize
        }
    }

    fn activate(&mut self) -> Result<(), String> {
        unsafe {
            self.window = w::CreateWindowExW(
                0,
                self.class.as_ptr(),
                ptr::null(),
                0,
                0,
                0,
                800,
                600,
                HWND_MESSAGE,
                Default::default(),
                self.instance,
                ptr::null_mut(),
            );
            if self.window.is_null() {
                return Err(last_error("CreateWindowExW"));
            }
            self.himc = w::ImmCreateContext();
            if self.himc.is_null() {
                return Err("ImmCreateContext failed".into());
            }
            messages::attach(self.window, self.himc)?;
            w::ImmAssociateContext(self.window, self.himc);
            w::ImmAssociateContextEx(self.window, self.himc, 0);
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
                #[cfg(winelib_target = "wow64")]
                let token = self.id() as i32 as isize;
                #[cfg(not(winelib_target = "wow64"))]
                let token = self.id() as isize;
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
