//! Load on the Wine entry thread only. Never unload a DLL with native windows,
//! callbacks or TIP workers that might still refer to its code.
use crate::abi;
use crate::receive::{self, Owned};

pub struct Companion(abi::Engine);

#[derive(Clone, Copy)]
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

impl Companion {
    /// # Safety
    /// Must be called on the Wine entry thread with a trusted, matching PE DLL.
    pub unsafe fn load(path: &str) -> Result<Self, String> {
        let bytes = path.as_bytes();
        if bytes.len() < 3
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || !matches!(bytes[2], b'\\' | b'/')
            || bytes.contains(&0)
        {
            return Err("expected an absolute Windows drive path to the companion".into());
        }
        let engine = unsafe { abi::Engine::load_resident(path) }.map_err(|e| e.to_string())?;
        let actual = unsafe { engine.ime_abi_v1() };
        if actual != abi::SIGNATURE {
            return Err(format!(
                "companion ABI mismatch: {actual:#x}, expected {:#x}",
                abi::SIGNATURE
            ));
        }
        Ok(Self(engine))
    }

    /// # Safety
    /// Only before startup, with no other thread entering Windows.
    pub unsafe fn prepare_heap(&self, cutoff: u32) -> Option<i32> {
        unsafe { self.0.ime_prepare_heap_v1(cutoff) }
    }

    pub fn heap_stats(&self) -> Option<u64> {
        unsafe { self.0.ime_heap_stats_v1() }
    }

    /// # Safety
    /// Trust the selected IME and runtime, including any TIP resolved by COM.
    /// Wine compatibility requires supported factory bindings and exclusive
    /// access to the module's imports during patching.
    pub unsafe fn start(&self, startup: Startup<'_>, visible: bool) -> i32 {
        let text = |s: Option<&str>| s.map(abi::Text::borrowed).unwrap_or_default();
        let mut options = abi::Options::default();
        match startup {
            Startup::Imm(path) => {
                options.backend = abi::IMM;
                options.ime_path = abi::Text::borrowed(path);
            }
            Startup::Tsf {
                clsid,
                name,
                dll,
                ui_less,
                wine_compat,
            } => {
                options.backend = abi::TSF;
                options.tip_clsid = text(clsid);
                options.tip_name = text(name);
                options.tip_dll = text(dll);
                if ui_less {
                    options.flags |= abi::UI_LESS;
                }
                if wine_compat {
                    options.flags |= abi::WINE_COMPAT;
                }
            }
        }
        if visible {
            options.flags |= abi::VISIBLE;
        }
        // The PE copies all borrowed strings before returning.
        unsafe { self.0.ime_start_v1(&options) }
    }

    pub fn key(&self, id: u64, keycode: u32, mask: u32) -> i64 {
        // None means the export was absent at load time, never a failed key.
        unsafe { self.0.ime_key_v1(id, keycode, mask) }
            .unwrap_or_else(|| self.scalar(abi::KEY, id, keycode, mask))
    }

    pub fn scalar(&self, op: u32, id: u64, arg: u32, mask: u32) -> i64 {
        unsafe {
            self.0
                .ime_call_v1(op, id, arg, mask, None, std::ptr::null_mut())
        }
    }

    pub fn read(&self, op: u32, id: u64, accept: &dyn Fn() -> bool) -> (i64, Option<Owned>) {
        receive::capture(op, accept, |observe, cookie| unsafe {
            self.0.ime_call_v1(op, id, 0, 0, Some(observe), cookie)
        })
    }
}
