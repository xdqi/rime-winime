// Shared Windows declarations. Keep helpers and conditional code outside this file.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Text {
    pub data: *const u8,
    pub len: usize,
}

#[derive(Default)]
#[repr(C, align(8))]
pub struct Candidate {
    pub text: Text,
    pub comment: Text,
    pub quality: f64,
}

#[derive(Default)]
#[repr(C)]
pub struct Snapshot {
    pub preedit: Text,
    pub preview: Text,
    pub commit: Text,
    pub select_keys: Text,
    pub items: *const Candidate,
    pub count: usize,
    pub flags: u32,
    pub length: i32,
    pub cursor: i32,
    pub start: i32,
    pub end: i32,
    pub page_size: i32,
    pub page: i32,
    pub highlight: i32,
    pub total: i32,
}

#[repr(C)]
#[derive(Default)]
pub struct Options {
    pub backend: u32,
    pub flags: u32,
    pub ime_path: Text,
    pub tip_clsid: Text,
    pub tip_name: Text,
    pub tip_dll: Text,
}

pub type Abi = unsafe extern "system" fn() -> u64;
// Optional counters: high 32 bits = routed allocations, low = fallbacks.
pub type HeapStats = unsafe extern "system" fn() -> u64;
pub type PrepareHeap = unsafe extern "system" fn(u32) -> i32;
pub type Start = unsafe extern "system" fn(*const Options) -> i32;
pub type Key = unsafe extern "system" fn(u64, u32, u32) -> i64;
pub type Observe = unsafe extern "system" fn(*mut core::ffi::c_void, *const Snapshot) -> i32;
pub type Call =
    unsafe extern "system" fn(u32, u64, u32, u32, Option<Observe>, *mut core::ffi::c_void) -> i64;

pub mod exports {
    pub use super::Abi as ime_abi_v1;
    pub use super::Call as ime_call_v1;
    pub use super::HeapStats as ime_heap_stats_v1;
    pub use super::Key as ime_key_v1;
    pub use super::PrepareHeap as ime_prepare_heap_v1;
    pub use super::Start as ime_start_v1;
}
