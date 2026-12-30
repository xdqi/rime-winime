// Public Unicode IMM DDI. HIMC is an opaque pointer-sized value, never a
// pointer into the host heap. Bindgen projects usize/isize to the PE width.
#[repr(C)]
#[derive(Default)]
pub struct ImeInfo {
    pub private_data_size: u32,
    pub property: u32,
    pub conversion_caps: u32,
    pub sentence_caps: u32,
    pub ui_caps: u32,
    pub scs_caps: u32,
    pub select_caps: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct TransMsg {
    pub message: u32,
    pub wparam: usize,
    pub lparam: isize,
}

// TRANSMSGLIST with storage for the advertised number of messages.
#[repr(C)]
pub struct TransMsgList {
    pub count: u32,
    pub messages: [TransMsg; 256],
}

pub type Inquire = unsafe extern "system" fn(*mut ImeInfo, *mut u16, u32) -> i32;
pub type Select = unsafe extern "system" fn(usize, i32) -> i32;
pub type ProcessKey = unsafe extern "system" fn(usize, u32, u32, *const u8) -> i32;
pub type ToAsciiEx =
    unsafe extern "system" fn(u32, u32, *const u8, *mut TransMsgList, u32, usize) -> u32;

pub mod exports {
    pub use super::Inquire as ImeInquire;
    pub use super::ProcessKey as ImeProcessKey;
    pub use super::Select as ImeSelect;
    pub use super::Select as ImeSetActiveContext;
    pub use super::ToAsciiEx as ImeToAsciiEx;
}
