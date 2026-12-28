#[cfg(not(ime_companion))]
pub mod channel_adapter;
mod dispatch;
pub mod imm_ops;
pub mod keys;
mod messages;
mod selection;
pub mod session;
pub mod thread_pump;
pub mod vk_map;

use crate::win_backend::WindowsBackend;
use crate::win_imm::imm_ops::ImeFunctions;
use crate::win_model::{Context, KeyEvent};
use std::collections::HashMap;
use std::sync::OnceLock;
use windows::Win32::Foundation::{BOOL, LPARAM, WPARAM};
use windows::Win32::UI::Input::Ime::{
    ImmGetDefaultIMEWnd, ImmSetOpenStatus, IMN_SETCONVERSIONMODE, IMN_SETOPENSTATUS, ISC_SHOWUIALL,
};
use windows::Win32::UI::WindowsAndMessaging::SendMessageW;

/// Owner of the IMM engine and its active input context.
pub struct ImmRimeAdapter {
    ime_functions: Option<ImeFunctions>,
    sessions: HashMap<usize, session::WinImmSession>,
    last_session_id: usize,
    active_session: Option<usize>,
    show_window: bool,
}

static IME_FUNCS: OnceLock<Option<ImeFunctions>> = OnceLock::new();

impl Default for ImmRimeAdapter {
    fn default() -> Self {
        Self::new("C:\\windows\\system32\\QQPinyin.ime", false)
    }
}

impl ImmRimeAdapter {
    pub fn new(ime_path: &str, show_window: bool) -> Self {
        let ime_path_owned = ime_path.to_string();
        let ime_functions = *IME_FUNCS.get_or_init(move || {
            use windows::core::{HSTRING, PCWSTR};
            let hstring_path = HSTRING::from(ime_path_owned.as_str());
            match crate::win_imm::imm_ops::load_ime_dll(PCWSTR::from_raw(hstring_path.as_ptr())) {
                Ok(funcs) => {
                    unsafe {
                        let mut ime_info = std::mem::zeroed();
                        let mut class_name = [0u16; 256];
                        let ok = (funcs.inquire)(&mut ime_info, class_name.as_mut_ptr(), 0);
                        // The DLL promises explicit startup and open results; keep
                        // the control EXE's legacy best-effort behavior separate.
                        if cfg!(ime_companion) && !ok.as_bool() {
                            return None;
                        }
                    }
                    Some(funcs)
                }
                Err(e) => {
                    println!("Failed to load IME from {}: {:?}", ime_path_owned, e);
                    None
                }
            }
        });

        if show_window {
            tracing::info!("show_window flag is enabled for IME sessions");
        }

        Self {
            ime_functions,
            sessions: HashMap::new(),
            last_session_id: 0,
            active_session: None,
            show_window,
        }
    }

    fn activate_ime_context(session: &mut session::WinImmSession, ime: &ImeFunctions) -> bool {
        unsafe {
            let selected = (ime.select)(session.himc, BOOL(1)).as_bool();
            if cfg!(ime_companion) && !selected {
                return false;
            }
            let activated = ime
                .set_active_context
                .map(|set_active| set_active(session.himc, BOOL(1)).as_bool())
                .unwrap_or(false);
            let open = ImmSetOpenStatus(session.himc, true).as_bool();
            let native_mode =
                crate::win_imm::imm_ops::imm_set_native_conversion_status(session.himc);
            tracing::info!(
                "activate_ime_context: hwnd=0x{:X} target=0x{:X} himc=0x{:X} select={} active={} open={} native_mode={}",
                session.hwnd.0 as usize,
                session.target_hwnd.0 as usize,
                session.himc.0 as usize,
                selected,
                activated,
                open,
                native_mode
            );

            let _ = SendMessageW(
                session.target_hwnd,
                windows::Win32::UI::WindowsAndMessaging::WM_IME_SETCONTEXT,
                WPARAM(1),
                LPARAM(ISC_SHOWUIALL as isize),
            );

            let def_ime_wnd = ImmGetDefaultIMEWnd(session.target_hwnd);
            tracing::info!(
                "activate_ime_context: default_ime_wnd=0x{:X}",
                def_ime_wnd.0 as usize
            );
            if def_ime_wnd.0 != std::ptr::null_mut() && def_ime_wnd != session.target_hwnd {
                let _ = SendMessageW(
                    def_ime_wnd,
                    windows::Win32::UI::WindowsAndMessaging::WM_IME_SETCONTEXT,
                    WPARAM(1),
                    LPARAM(ISC_SHOWUIALL as isize),
                );
                let _ = SendMessageW(
                    def_ime_wnd,
                    windows::Win32::UI::WindowsAndMessaging::WM_IME_SELECT,
                    WPARAM(1),
                    LPARAM(session.himc.0 as isize),
                );
                let _ = SendMessageW(
                    def_ime_wnd,
                    windows::Win32::UI::WindowsAndMessaging::WM_IME_NOTIFY,
                    WPARAM(IMN_SETOPENSTATUS as usize),
                    LPARAM(0),
                );
                let _ = SendMessageW(
                    def_ime_wnd,
                    windows::Win32::UI::WindowsAndMessaging::WM_IME_NOTIFY,
                    WPARAM(IMN_SETCONVERSIONMODE as usize),
                    LPARAM(0),
                );
            }
        }

        let _ = messages::pump_window_messages(session);
        true
    }

    fn set_active_session(&mut self, next: Option<usize>) {
        if self.active_session == next {
            return;
        }
        if let Some(activate) = self.ime_functions.and_then(|ime| ime.set_active_context) {
            for (id, active) in [(self.active_session, false), (next, true)] {
                if let Some(session) = id.and_then(|id| self.sessions.get_mut(&id)) {
                    unsafe {
                        let _ = activate(session.himc, BOOL::from(active));
                    }
                    messages::harvest_window_messages(session, "activation");
                }
            }
        }
        self.active_session = next;
    }

    fn active_session_mut(&mut self, id: usize) -> Option<&mut session::WinImmSession> {
        if !self.sessions.contains_key(&id) {
            return None;
        }
        self.set_active_session(Some(id));
        self.sessions.get_mut(&id)
    }
}

impl Drop for ImmRimeAdapter {
    fn drop(&mut self) {
        self.set_active_session(None);
        for (_, session) in self.sessions.drain() {
            if let Some(ime) = &self.ime_functions {
                unsafe {
                    let _ = (ime.select)(session.himc, BOOL(0));
                }
            }
            session.destroy();
        }
    }
}

impl WindowsBackend for ImmRimeAdapter {
    fn open(&mut self) -> Option<usize> {
        // Never recycle a handle: a late RPC for a closed session must not reach
        // another client, even when a lower-numbered session was closed first.
        let id = self.last_session_id.checked_add(1)?;
        let ime = self.ime_functions?;
        match session::WinImmSession::create(id, ime.h_module, self.show_window) {
            Ok(mut session) => {
                let previous = self.active_session;
                self.set_active_session(None);
                if !Self::activate_ime_context(&mut session, &ime) {
                    // ImeSelect(TRUE) failed; the context was never selected.
                    session.destroy();
                    self.set_active_session(previous);
                    return None;
                }
                self.active_session = Some(id);
                self.last_session_id = id;
                self.sessions.insert(id, session);
                Some(id)
            }
            Err(_) => None,
        }
    }

    fn close(&mut self, session_id: usize) {
        if self.active_session == Some(session_id) {
            self.set_active_session(None);
        }
        if let Some(session) = self.sessions.remove(&session_id) {
            if let Some(ime) = &self.ime_functions {
                unsafe {
                    let _ = (ime.select)(session.himc, BOOL(0));
                }
            }
            session.destroy();
        }
    }

    fn key(&mut self, session_id: usize, key: &KeyEvent) -> bool {
        self.dispatch_key(session_id, key)
    }

    fn context(&mut self, session_id: usize) -> Context {
        if let Some(session) = self.sessions.get_mut(&session_id) {
            messages::harvest_window_messages(session, "get_context");
            let comp_str = crate::win_imm::imm_ops::get_composition_string(session.himc);
            let mut menu = imm_ops::candidate_menu(session.himc);
            if let Some(menu) = &mut menu {
                session.pages.apply(menu);
            }

            let mut context = Context {
                composition: None,
                menu,
                commit_text_preview: String::new(),
            };

            if let Some(comp_data) = comp_str {
                context.composition = Some(crate::win_model::Composition {
                    length: comp_data.text.len() as i32,
                    cursor_pos: comp_data.cursor_pos,
                    sel_start: comp_data.sel_start,
                    sel_end: comp_data.sel_end,
                    preedit: comp_data.text,
                });
            }

            return context;
        }

        Context {
            composition: None,
            menu: None,
            commit_text_preview: String::new(),
        }
    }

    fn take_commit(&mut self, session_id: usize) -> Option<String> {
        self.sessions.get_mut(&session_id).and_then(|session| {
            messages::harvest_window_messages(session, "get_commit");
            session.pending_commit.take()
        })
    }

    fn select(&mut self, session_id: usize, index: usize) -> bool {
        self.select_on_page(session_id, index)
    }
}

#[cfg(ime_companion)]
impl crate::Companion for ImmRimeAdapter {
    fn ready(&self) -> bool {
        self.ime_functions.is_some()
    }

    fn delivery(&mut self, id: usize) -> Option<&mut Option<String>> {
        self.sessions.get_mut(&id).map(|s| &mut s.delivery)
    }
}
