//! Keep Windows-owned arguments and low Rust-owned startup data separate.
use crate::{abi, guest as g, windows};
use winelib::{wow64::Handle, ConstPtr32};

pub fn arguments() -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut count = windows::mem::new(0i32)?;
    // The count is writable PE32 storage. Windows owns the single argv allocation.
    let argv = unsafe { windows::CommandLineToArgvW(windows::GetCommandLineW(), &mut *count) };
    if argv.is_null() {
        let error = unsafe { windows::GetLastError() };
        return Err(format!("CommandLineToArgvW failed: {error}").into());
    }
    let args = (|| -> Result<Vec<String>, Box<dyn std::error::Error>> {
        if !(3..128).contains(&*count) {
            return Err("expected --serve and a fixture DLL path".into());
        }
        let slots = ConstPtr32::try_from_ptr(argv)?;
        // The pointer slots and all NUL-terminated strings stay immutable until LocalFree.
        unsafe {
            slots.try_with_slice(*count as u32, |args| {
                args[1..]
                    .iter()
                    .map(|text| {
                        let len = u32::try_from(windows::lstrlenW(text.as_ptr()))?;
                        Ok(text.try_with_slice(len, String::from_utf16)??)
                    })
                    .collect()
            })?
        }
    })();
    // End every borrow before freeing, including on a count or conversion error.
    let freed = unsafe { windows::LocalFree(Handle(argv.addr())) };
    if !freed.is_null() {
        return Err("LocalFree(argv) failed".into());
    }
    args
}

pub enum Startup<'a> {
    Imm(&'a str),
    Tsf {
        clsid: Option<&'a str>,
        name: Option<&'a str>,
        dll: Option<&'a str>,
        ui_less: bool,
        wine_compat: bool,
    },
}

impl Startup<'_> {
    /// # Safety
    /// The prefix, resolved IME and any selected compatibility path must be trusted.
    pub unsafe fn start(self, api: &g::Engine, visible: bool) -> Result<(), String> {
        let status = unsafe { self.call(api, visible) }
            .map_err(|e| format!("companion startup storage: {e}"))?;
        if status != 1 {
            return Err(format!("companion startup failed: {status}"));
        }
        Ok(())
    }

    unsafe fn call(self, api: &g::Engine, visible: bool) -> winelib::Result<i32> {
        let (backend, flags, path, clsid, name, dll) = match self {
            Self::Imm(path) => (abi::IMM, 0, Some(path), None, None, None),
            Self::Tsf {
                clsid,
                name,
                dll,
                ui_less,
                wine_compat,
            } => (
                abi::TSF,
                (u32::from(ui_less) * abi::UI_LESS) | (u32::from(wine_compat) * abi::WINE_COMPAT),
                None,
                clsid,
                name,
                dll,
            ),
        };
        // A present empty argument still needs a non-null pointer. v1 counts UTF-8
        // bytes without the terminator and rejects interior NULs.
        let text = |s: Option<&str>| s.map(g::mem::cstr).transpose();
        let path = text(path)?;
        let clsid = text(clsid)?;
        let name = text(name)?;
        let dll = text(dll)?;
        let view = |s: &Option<g::mem::ZString<u8>>| {
            s.as_ref()
                .map(|s| {
                    winelib::abi!(g::Text {
                        data: s.as_ptr(),
                        len: s.len()
                    })
                })
                .unwrap_or_default()
        };
        let settings = g::mem::new(g::Options {
            backend,
            flags: flags | (u32::from(visible) * abi::VISIBLE),
            ime_path: view(&path),
            tip_clsid: view(&clsid),
            tip_name: view(&name),
            tip_dll: view(&dll),
        })?;
        // The low record and every pointee remain live until the synchronous return.
        Ok(unsafe { api.ime_start_v1(&*settings) })
    }
}
