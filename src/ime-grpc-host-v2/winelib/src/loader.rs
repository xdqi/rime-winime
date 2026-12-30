//! Isolated ELF64 + PE32 compatibility experiment, not a production loader.
use crate::{abi as a, guest as g};
use std::{ffi::c_void, mem::size_of};
use winelib::{Ptr32, Wow64};
const _: () = {
    assert!(size_of::<g::Options>() == 40 && size_of::<g::Snapshot>() == 76);
    assert!(size_of::<g::Text>() == 8 && size_of::<g::Candidate>() == 24);
    assert!(
        std::mem::offset_of!(g::Candidate, quality) == 16
            && std::mem::offset_of!(g::Snapshot, flags) == 40
    );
};

pub struct Companion<'a> {
    pub api: g::Engine<'a>,
    pub wine: &'a Wow64,
}
impl From<(Ptr32<u8>, u32)> for g::Text {
    fn from((data, len): (Ptr32<u8>, u32)) -> Self {
        Self { data, len }
    }
}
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

impl Companion<'_> {
    pub unsafe fn prepare_heap(&self, cutoff: u32) -> Option<i32> {
        match unsafe { self.api.ime_prepare_heap_v1(cutoff) } {
            Ok(value) => value.map(|r| r.value),
            Err(e) => {
                eprintln!("heap prepare: {e} ({:?})", e.execution());
                Some(a::TERMINAL)
            }
        }
    }
    pub fn report_heap(&self, stage: &str) -> Result<(), String> {
        let stats = unsafe { self.api.ime_heap_stats_v1() }
            .map_err(|e| format!("heap stats: {e} ({:?})", e.execution()))?;
        if let Some(stats) = stats {
            eprintln!(
                "ime-heap: stage={stage} routed={} allocation-fallbacks={}",
                stats.value >> 32,
                stats.value as u32
            );
        }
        Ok(())
    }
    pub unsafe fn start(&self, startup: Startup<'_>, visible: bool) -> i32 {
        self.wine
            .with_arena(65536, |arena| {
                let (backend, flags, path, clsid, name, dll) = match startup {
                    Startup::Imm(path) => (a::IMM, 0, Some(path), None, None, None),
                    Startup::Tsf {
                        clsid,
                        name,
                        dll,
                        ui_less,
                        wine_compat,
                    } => (
                        a::TSF,
                        (u32::from(ui_less) * a::UI_LESS)
                            | (u32::from(wine_compat) * a::WINE_COMPAT),
                        None,
                        clsid,
                        name,
                        dll,
                    ),
                };
                let text = |s: Option<&str>| s.map(|s| arena.str(s)).transpose();
                let path = text(path)?;
                let clsid = text(clsid)?;
                let name = text(name)?;
                let dll = text(dll)?;
                let settings = arena.alloc(g::Options {
                    backend,
                    flags: flags | (u32::from(visible) * a::VISIBLE),
                    ime_path: path.as_ref().map(|s| s.view()).unwrap_or_default(),
                    tip_clsid: clsid.as_ref().map(|s| s.view()).unwrap_or_default(),
                    tip_name: name.as_ref().map(|s| s.view()).unwrap_or_default(),
                    tip_dll: dll.as_ref().map(|s| s.view()).unwrap_or_default(),
                })?;
                Ok(self.api.ime_start_v1(settings.as_ptr32())?.value)
            })
            .unwrap_or_else(|e| {
                eprintln!("{e}: {:?}", e.execution());
                a::TERMINAL
            })
    }
    pub fn key(&self, id: u64, code: u32, mask: u32) -> i64 {
        match unsafe { self.api.ime_key_v1(id, code, mask) } {
            Ok(Some(value)) => value.value,
            Ok(None) => self.scalar(a::KEY, id, code, mask),
            Err(e) => {
                eprintln!("{e}: {:?}", e.execution());
                a::TERMINAL.into()
            }
        }
    }
    pub fn scalar(&self, op: u32, id: u64, arg: u32, mask: u32) -> i64 {
        unsafe { self.api.ime_call_v1(op, id, arg, mask, None, Ptr32::null()) }
            .map(|r| r.value)
            .unwrap_or(a::TERMINAL as i64)
    }
    pub fn read(
        &self,
        op: u32,
        id: u64,
        accept: &dyn Fn() -> bool,
    ) -> (i64, Option<crate::receive::Owned>) {
        // The PE only echoes the non-null cookie. Rust state stays on the ELF64 stack.
        let token = Ptr32::<c_void>::from_addr(1);
        let receiver = crate::receive::Receiver::new(op, accept);
        let visit = |echo: Ptr32<c_void>, view: Ptr32<g::Snapshot>| {
            if echo.addr() != token.addr() {
                return a::TERMINAL;
            }
            // The companion lends all reachable data to this synchronous invocation.
            unsafe { receiver.observe(view) }
        };
        let status = unsafe { self.api.ime_call_v1(op, id, 0, 0, Some(&visit), token) }
            .map(|r| r.value)
            .unwrap_or_else(|e| {
                eprintln!("snapshot: {e} ({:?})", e.execution());
                i64::from(a::TERMINAL)
            });
        receiver.finish(status)
    }
}
