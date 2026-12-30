//! Isolated ELF64 + PE32 compatibility experiment, not a production loader.
use crate::{abi, guest, receive};
use std::{cell::Cell, ffi::c_void, mem::size_of, ptr};

const _: () = {
    assert!(size_of::<guest::Options>() == 40 && size_of::<guest::Snapshot>() == 76);
    assert!(size_of::<guest::Text>() == 8 && size_of::<guest::Candidate>() == 24);
    assert!(
        std::mem::offset_of!(guest::Candidate, quality) == 16
            && std::mem::offset_of!(guest::Snapshot, flags) == 40
    );
};

// The generated DLL owner can be shared, but this engine is thread-affine.
pub struct Companion<'a> {
    pub api: &'a guest::Engine,
    pub cookie: &'a Cell<u8>,
}

#[winelib::callback]
unsafe fn observe(cookie: *mut c_void, view: *const guest::Snapshot) -> i32 {
    // The companion lends all reachable data to this synchronous invocation.
    unsafe { receive::observe(cookie, view) }
}

impl Companion<'_> {
    pub fn report_heap(&self, stage: &str) {
        if let Some(stats) = unsafe { self.api.ime_heap_stats_v1() } {
            eprintln!(
                "ime-heap: stage={stage} routed={} allocation-fallbacks={}",
                stats >> 32,
                stats as u32
            );
        }
    }
    pub fn key(&self, id: u64, code: u32, mask: u32) -> i64 {
        unsafe { self.api.ime_key_v1(id, code, mask) }
            .unwrap_or_else(|| self.scalar(abi::KEY, id, code, mask))
    }
    pub fn scalar(&self, op: u32, id: u64, arg: u32, mask: u32) -> i64 {
        unsafe {
            self.api
                .ime_call_v1(op, id, arg, mask, None, ptr::null_mut())
        }
    }
    pub fn stop(&self) -> Result<(), String> {
        match self.scalar(abi::STOP, 0, 0, 0) {
            1 => Ok(()),
            status => Err(format!("companion stop failed: {status}")),
        }
    }
    pub fn read(
        &self,
        op: u32,
        id: u64,
        accept: &dyn Fn() -> bool,
    ) -> (i64, Option<receive::Owned>) {
        let token = self.cookie.as_ptr().cast();
        receive::dispatch(op, accept, token, || unsafe {
            self.api.ime_call_v1(op, id, 0, 0, Some(observe), token)
        })
    }
}
