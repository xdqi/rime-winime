//! Linux v2 RPC transport and in-process Wine IME sessions.
//!
//! ABI-neutral modules are compiled once at the crate root. `imm` and `tsf`
//! are instantiated per Windows ABI side, and the generated bindings live in
//! `win64::{w, ime, tip}` / `win32::{w, ime, tip}` (emitted by the build
//! script next to this module).
mod launcher;
mod queue;
mod reactor;
mod registry_core;
mod service;
mod transport;
mod proto {
    pub mod rime_service_v2 {
        tonic::include_proto!("rime.service.v2");
    }
}
#[cfg(test)]
#[path = "tsf/editor/anchors.rs"]
mod anchors;
#[cfg(test)]
#[path = "imm/batch.rs"]
mod batch;
#[cfg(not(test))]
mod engine;
#[cfg(not(test))]
mod host;
#[cfg(not(test))]
#[winelib::for_abi(win32, win64)]
#[path = "imm/mod.rs"]
mod imm;
#[cfg(not(test))]
mod keys;
#[path = "../../src/session_id.rs"]
mod session_id;
#[cfg(all(not(test), not(winelib_target = "dual")))]
mod startup;
#[cfg(test)]
mod tests;
#[cfg(not(test))]
#[winelib::for_abi(win32, win64)]
#[path = "tsf/mod.rs"]
mod tsf;
#[cfg(not(test))]
#[path = "../../src/win_keymap.rs"]
mod win_keymap;
#[path = "../../src/win_menu.rs"]
mod win_menu;
#[path = "../../src/win_model.rs"]
mod win_model;
#[path = "../../src/win_rpc.rs"]
mod win_rpc;

// `../src/win_keymap.rs` calls two Win32 functions through `crate::w`. On
// `dual` the active ABI side is selected before Wine starts, so the shim
// dispatches through an atomic instead of compiling the keymap twice.
#[cfg(all(not(test), winelib_target = "dual"))]
#[allow(non_snake_case)]
mod w {
    use std::sync::atomic::{AtomicU8, Ordering};

    pub(crate) const ABI_WIN64: u8 = 1;
    pub(crate) const ABI_WIN32: u8 = 2;
    static ACTIVE_ABI: AtomicU8 = AtomicU8::new(0);

    pub(crate) fn set_active(abi: u8) {
        ACTIVE_ABI.store(abi, Ordering::Release);
    }

    fn active() -> u8 {
        let abi = ACTIVE_ABI.load(Ordering::Acquire);
        assert!(abi != 0, "no Windows ABI side selected");
        abi
    }

    pub unsafe fn MapVirtualKeyW(ucode: u32, umaptype: u32) -> u32 {
        match active() {
            ABI_WIN64 => unsafe { crate::win64::w::MapVirtualKeyW(ucode, umaptype) },
            _ => unsafe { crate::win32::w::MapVirtualKeyW(ucode, umaptype) },
        }
    }

    pub unsafe fn VkKeyScanW(ch: u16) -> i16 {
        match active() {
            ABI_WIN64 => unsafe { crate::win64::w::VkKeyScanW(ch) },
            _ => unsafe { crate::win32::w::VkKeyScanW(ch) },
        }
    }
}
#[cfg(all(not(test), winelib_target = "x86_64"))]
mod w {
    pub use crate::win64::w::{MapVirtualKeyW, VkKeyScanW};
}
#[cfg(all(not(test), winelib_target = "wow64"))]
mod w {
    pub use crate::win32::w::{MapVirtualKeyW, VkKeyScanW};
}

// Backends are zero-sized markers: sessions are created and dropped on their
// own Wine STA thread and never cross a thread boundary.
#[cfg(all(not(test), any(winelib_target = "dual", winelib_target = "x86_64")))]
#[derive(Clone, Copy)]
struct Win64Backend;
#[cfg(all(not(test), any(winelib_target = "dual", winelib_target = "x86_64")))]
impl engine::ImmSession for imm::win64::Session {
    fn key(&mut self, key: win_model::KeyEvent) -> Result<bool, String> {
        imm::win64::Session::key(self, key)
    }
    fn select(&mut self, index: u32) -> Result<bool, String> {
        imm::win64::Session::select(self, index)
    }
    fn context(&mut self) -> Result<win_model::Context, String> {
        imm::win64::Session::context(self)
    }
    fn take_commit(&mut self) -> Result<Option<String>, String> {
        imm::win64::Session::take_commit(self)
    }
}
#[cfg(all(not(test), any(winelib_target = "dual", winelib_target = "x86_64")))]
impl engine::TsfSession for tsf::win64::Session {
    fn key(&mut self, key: win_model::KeyEvent) -> Result<bool, String> {
        tsf::win64::Session::key(self, key)
    }
    fn select(&mut self, index: u32) -> Result<bool, String> {
        tsf::win64::Session::select(self, index)
    }
    fn context(&mut self) -> Result<win_model::Context, String> {
        tsf::win64::Session::context(self)
    }
    fn take_commit(&mut self) -> Option<String> {
        tsf::win64::Session::take_commit(self)
    }
    fn pump_edits(&self) {
        tsf::win64::Session::pump_edits(self);
    }
    fn park(&mut self) -> bool {
        tsf::win64::Session::park(self)
    }
    fn reopen(&mut self) -> bool {
        tsf::win64::Session::reopen(self)
    }
}
#[cfg(all(not(test), any(winelib_target = "dual", winelib_target = "x86_64")))]
impl engine::BackendOps for Win64Backend {
    type Imm = imm::win64::Session;
    type Tsf = tsf::win64::Session;

    fn open_imm(path: &str, show_window: bool) -> Result<Self::Imm, String> {
        imm::win64::Session::open(path, show_window)
    }
    fn open_tsf(
        clsid: u128,
        ui_less: bool,
        dll: Option<&str>,
        wine_compat: bool,
        show_window: bool,
    ) -> Result<Self::Tsf, String> {
        tsf::win64::Session::open(clsid, ui_less, dll, wine_compat, show_window)
    }
    fn resolve_tip(
        clsid: Option<&str>,
        name: Option<&str>,
        dll: Option<&str>,
    ) -> Result<registry_core::ResolvedTip, String> {
        tsf::win64::registry::resolve_tip(clsid, name, dll)
    }
    fn current_thread_id() -> u32 {
        unsafe { win64::w::GetCurrentThreadId() }
    }
    fn peek_send_message() {
        const PM_QS_SENDMESSAGE: u32 = 0x0040 << 16;
        if let Ok(mut msg) = win64::w::mem::new(win64::w::MSG::default()) {
            unsafe {
                win64::w::PeekMessageW(&mut *msg, Default::default(), 0, 0, PM_QS_SENDMESSAGE)
            };
        }
    }
    #[cfg(tsf_controls)]
    fn run_tsf_controls() -> Result<(), String> {
        tsf::win64::controls::run()
    }
}

#[cfg(all(not(test), any(winelib_target = "dual", winelib_target = "wow64")))]
#[derive(Clone, Copy)]
struct Win32Backend;
#[cfg(all(not(test), any(winelib_target = "dual", winelib_target = "wow64")))]
impl engine::ImmSession for imm::win32::Session {
    fn key(&mut self, key: win_model::KeyEvent) -> Result<bool, String> {
        imm::win32::Session::key(self, key)
    }
    fn select(&mut self, index: u32) -> Result<bool, String> {
        imm::win32::Session::select(self, index)
    }
    fn context(&mut self) -> Result<win_model::Context, String> {
        imm::win32::Session::context(self)
    }
    fn take_commit(&mut self) -> Result<Option<String>, String> {
        imm::win32::Session::take_commit(self)
    }
}
#[cfg(all(not(test), any(winelib_target = "dual", winelib_target = "wow64")))]
impl engine::TsfSession for tsf::win32::Session {
    fn key(&mut self, key: win_model::KeyEvent) -> Result<bool, String> {
        tsf::win32::Session::key(self, key)
    }
    fn select(&mut self, index: u32) -> Result<bool, String> {
        tsf::win32::Session::select(self, index)
    }
    fn context(&mut self) -> Result<win_model::Context, String> {
        tsf::win32::Session::context(self)
    }
    fn take_commit(&mut self) -> Option<String> {
        tsf::win32::Session::take_commit(self)
    }
    fn pump_edits(&self) {
        tsf::win32::Session::pump_edits(self);
    }
    fn park(&mut self) -> bool {
        tsf::win32::Session::park(self)
    }
    fn reopen(&mut self) -> bool {
        tsf::win32::Session::reopen(self)
    }
}
#[cfg(all(not(test), any(winelib_target = "dual", winelib_target = "wow64")))]
impl engine::BackendOps for Win32Backend {
    type Imm = imm::win32::Session;
    type Tsf = tsf::win32::Session;

    fn open_imm(path: &str, show_window: bool) -> Result<Self::Imm, String> {
        imm::win32::Session::open(path, show_window)
    }
    fn open_tsf(
        clsid: u128,
        ui_less: bool,
        dll: Option<&str>,
        wine_compat: bool,
        show_window: bool,
    ) -> Result<Self::Tsf, String> {
        tsf::win32::Session::open(clsid, ui_less, dll, wine_compat, show_window)
    }
    fn resolve_tip(
        clsid: Option<&str>,
        name: Option<&str>,
        dll: Option<&str>,
    ) -> Result<registry_core::ResolvedTip, String> {
        tsf::win32::registry::resolve_tip(clsid, name, dll)
    }
    fn current_thread_id() -> u32 {
        unsafe { win32::w::GetCurrentThreadId() }
    }
    fn peek_send_message() {
        const PM_QS_SENDMESSAGE: u32 = 0x0040 << 16;
        if let Ok(mut msg) = win32::w::mem::new(win32::w::MSG::default()) {
            unsafe {
                win32::w::PeekMessageW(&mut *msg, Default::default(), 0, 0, PM_QS_SENDMESSAGE)
            };
        }
    }
    #[cfg(tsf_controls)]
    fn run_tsf_controls() -> Result<(), String> {
        tsf::win32::controls::run()
    }
}

/// Shared post-Wine entry: verify the thread and run the selected mode.
#[cfg(not(test))]
fn run_backend<B: engine::BackendOps>(mode: launcher::LaunchMode) -> Result<(), String> {
    if B::current_thread_id() != winelib::startup_thread_id() {
        return Err("unexpected Wine thread".into());
    }
    match mode {
        #[cfg(tsf_controls)]
        launcher::LaunchMode::CheckTsf => B::run_tsf_controls(),
        launcher::LaunchMode::Serve(args) => {
            host::run::<B>(args)?;
            eprintln!("ELF64 finished: all Wine workers joined");
            Ok(())
        }
    }
}

#[cfg(all(not(test), winelib_target = "dual"))]
fn run_dual<B: engine::BackendOps>(abi: u8, mode: launcher::LaunchMode) -> Result<(), String> {
    w::set_active(abi);
    run_backend::<B>(mode)
}

#[cfg(all(not(test), winelib_target = "dual"))]
#[winelib::main]
fn main() -> winelib::Launch {
    match launcher::plan_dual_from_env() {
        launcher::DualPlan::Exit {
            code,
            stdout,
            stderr,
        } => {
            if let Some(out) = stdout {
                print!("{out}");
            }
            if let Some(err) = stderr {
                eprintln!("{err}");
            }
            winelib::Launch::exit(code)
        }
        launcher::DualPlan::Launch {
            arch,
            mode,
            wine_libdir,
            set_winearch_wow64,
        } => {
            launcher::apply_env_plan(wine_libdir.as_deref(), set_winearch_wow64);
            match arch {
                launcher::Arch::Win64 => {
                    winelib::Launch::win64(move || run_dual::<Win64Backend>(w::ABI_WIN64, mode))
                }
                launcher::Arch::Wow64 => {
                    winelib::Launch::wow64(move || run_dual::<Win32Backend>(w::ABI_WIN32, mode))
                }
            }
        }
    }
}

#[cfg(all(not(test), winelib_target = "x86_64"))]
type SingleBackend = Win64Backend;
#[cfg(all(not(test), winelib_target = "wow64"))]
type SingleBackend = Win32Backend;
#[cfg(all(not(test), not(winelib_target = "dual")))]
#[winelib::main]
fn main() -> Result<(), String> {
    let args = startup::arguments()?;
    let Some(mode) = launcher::parse_single_arch(args, launcher::COMPILED_ARCH)? else {
        return Ok(());
    };
    run_backend::<SingleBackend>(mode)
}
