//! Load on the Wine entry thread only. Never unload a DLL with native windows,
//! callbacks or TIP workers that might still refer to its code.
use crate::sys;
use ime_companion_abi as abi;
use std::{
    ffi::{c_void, CStr},
    marker::PhantomData,
    rc::Rc,
};

pub struct Companion {
    pub heap_stats: Option<abi::HeapStats>,
    pub prepare_heap: Option<abi::PrepareHeap>,
    start: abi::Start,
    call: abi::Call,
    key: Option<abi::Key>,
    _owner: PhantomData<Rc<()>>,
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
        let name: Vec<_> = path.encode_utf16().chain([0]).collect();
        let handle = unsafe { sys::LoadLibraryW(name.as_ptr()) };
        if handle.is_null() {
            return Err(format!("LoadLibraryW failed: {}", unsafe {
                sys::GetLastError()
            }));
        }
        let symbol = |name: &CStr| {
            unsafe { sys::GetProcAddress(handle, name.as_ptr().cast()) }
                .ok_or_else(|| format!("missing export {name:?}"))
        };
        let signature: abi::Abi = unsafe { std::mem::transmute(symbol(c"ime_abi_v1")?) };
        let actual = unsafe { signature() };
        if actual != abi::SIGNATURE {
            return Err(format!(
                "companion ABI mismatch: {actual:#x}, expected {:#x}",
                abi::SIGNATURE
            ));
        }
        let start: abi::Start = unsafe { std::mem::transmute(symbol(c"ime_start_v1")?) };
        let call: abi::Call = unsafe { std::mem::transmute(symbol(c"ime_call_v1")?) };
        // Negotiate before dispatch. Never retry a key to discover support.
        let key = symbol(c"ime_key_v1")
            .ok()
            .map(|p| unsafe { std::mem::transmute::<_, abi::Key>(p) });
        let prepare_heap = symbol(c"ime_prepare_heap_v1")
            .ok()
            .map(|p| unsafe { std::mem::transmute::<_, abi::PrepareHeap>(p) });
        let heap_stats = symbol(c"ime_heap_stats_v1")
            .ok()
            .map(|p| unsafe { std::mem::transmute::<_, abi::HeapStats>(p) });
        Ok(Self {
            heap_stats,
            prepare_heap,
            start,
            call,
            key,
            _owner: PhantomData,
        })
    }

    /// # Safety
    /// All options buffers must be live and readable until start returns.
    pub unsafe fn start(&self, options: &abi::Options) -> i32 {
        unsafe { (self.start)(options) }
    }

    pub fn key(&self, id: u64, keycode: u32, mask: u32) -> i64 {
        match self.key {
            Some(key) => unsafe { key(id, keycode, mask) },
            None => self.scalar(abi::KEY, id, keycode, mask),
        }
    }

    pub fn scalar(&self, op: u32, id: u64, arg: u32, mask: u32) -> i64 {
        unsafe { (self.call)(op, id, arg, mask, None, std::ptr::null_mut()) }
    }

    /// # Safety
    /// The callback and cookie must be paired and valid for this entire call.
    pub unsafe fn read(&self, op: u32, id: u64, observe: abi::Observe, cookie: *mut c_void) -> i64 {
        unsafe { (self.call)(op, id, 0, 0, Some(observe), cookie) }
    }
}
