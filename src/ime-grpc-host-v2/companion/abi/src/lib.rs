//! Private ABI shared by the Winelib caller and its matching Windows DLL.
//! All pointers are borrowed for one synchronous call. No allocation crosses it.
#![no_std]

use core::{
    ffi::c_void,
    mem::{align_of, offset_of, size_of},
    slice, str,
};

/// Only bounded explicit policies cross the optional preparation ABI.
pub const fn valid_heap_cutoff(bytes: u32) -> bool {
    matches!(bytes, 16 | 40 | 64 | 128 | 256)
}

pub const IMM: u32 = 1;
pub const TSF: u32 = 2;
pub const VISIBLE: u32 = 1;
pub const UI_LESS: u32 = 2;
pub const WINE_COMPAT: u32 = 4;

pub const OPEN: u32 = 1;
pub const KEY: u32 = 2;
pub const SELECT: u32 = 3;
pub const CONTEXT: u32 = 4;
pub const COMMIT: u32 = 5;
pub const CLOSE: u32 = 6;
pub const STOP: u32 = 7;

// Optional ime_key_v1 returns 0, 1 or accepted | request_release. The
// original ime_call_v1(KEY, ...) always retains its boolean result.
pub const ACCEPTED_WITH_RELEASE: i64 = 3;

pub const INVALID: i32 = -1;
pub const FAILED: i32 = -2;
pub const TERMINAL: i32 = -3;
pub const REJECTED: i32 = -4;
pub const UNACKED: i32 = -5;
pub const BUSY: i32 = -6;
pub const UNKNOWN_SESSION: i32 = -7;

pub const HAS_COMPOSITION: u32 = 1;
pub const HAS_MENU: u32 = 2;
pub const HAS_COMMIT: u32 = 4;
pub const LAST_PAGE: u32 = 8;

#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Text {
    pub data: *const u8,
    pub len: usize,
}

impl Text {
    pub fn borrowed(s: &str) -> Self {
        Self {
            data: s.as_ptr(),
            len: s.len(),
        }
    }

    /// # Safety
    /// A non-null, in-range buffer must be readable and immutable for the borrow.
    pub unsafe fn read(&self) -> Result<Option<&str>, i32> {
        if self.data.is_null() && self.len == 0 {
            return Ok(None);
        }
        let bytes = unsafe { checked_slice(self.data, self.len)? };
        str::from_utf8(bytes).map(Some).map_err(|_| INVALID)
    }
}

/// # Safety
/// For valid dimensions, the caller guarantees one initialized, readable
/// allocation, not mutated or freed for the lifetime of the returned slice.
pub unsafe fn checked_slice<'a, T>(p: *const T, n: usize) -> Result<&'a [T], i32> {
    if n == 0 {
        return Ok(&[]);
    }
    let bytes = n.checked_mul(size_of::<T>()).ok_or(INVALID)?;
    if p.is_null()
        || !p.is_aligned()
        || bytes > isize::MAX as usize
        || (p as usize).checked_add(bytes).is_none()
    {
        return Err(INVALID);
    }
    Ok(unsafe { slice::from_raw_parts(p, n) })
}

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

pub const SIGNATURE: u64 = u64::from_be_bytes([
    b'I',
    b'M',
    1,
    usize::BITS as u8,
    size_of::<Text>() as u8,
    size_of::<Candidate>() as u8,
    size_of::<Snapshot>() as u8,
    size_of::<Options>() as u8,
]);

const _: () = {
    const P: usize = size_of::<usize>();
    assert!(P == 4 || P == 8);
    assert!(size_of::<Text>() == 2 * P && align_of::<Text>() == P && offset_of!(Text, len) == P);
    assert!(size_of::<Candidate>() == 4 * P + 8 && align_of::<Candidate>() == 8);
    assert!(offset_of!(Candidate, comment) == 2 * P && offset_of!(Candidate, quality) == 4 * P);
    assert!(size_of::<Options>() == 8 + 8 * P && align_of::<Options>() == P);
    assert!(offset_of!(Options, backend) == 0 && offset_of!(Options, flags) == 4);
    assert!(offset_of!(Options, ime_path) == 8 && offset_of!(Options, tip_dll) == 8 + 6 * P);
    assert!(
        offset_of!(Options, tip_clsid) == 8 + 2 * P && offset_of!(Options, tip_name) == 8 + 4 * P
    );
    assert!(size_of::<Snapshot>() == if P == 4 { 76 } else { 120 });
    assert!(align_of::<Snapshot>() == P);
    assert!(offset_of!(Snapshot, preedit) == 0 && offset_of!(Snapshot, preview) == 2 * P);
    assert!(offset_of!(Snapshot, commit) == 4 * P && offset_of!(Snapshot, select_keys) == 6 * P);
    assert!(offset_of!(Snapshot, items) == 8 * P && offset_of!(Snapshot, count) == 9 * P);
    const F: usize = 10 * P;
    assert!(offset_of!(Snapshot, flags) == F && offset_of!(Snapshot, length) == F + 4);
    assert!(offset_of!(Snapshot, cursor) == F + 8 && offset_of!(Snapshot, start) == F + 12);
    assert!(offset_of!(Snapshot, end) == F + 16 && offset_of!(Snapshot, page_size) == F + 20);
    assert!(offset_of!(Snapshot, page) == F + 24 && offset_of!(Snapshot, highlight) == F + 28);
    assert!(offset_of!(Snapshot, total) == F + 32);
};

macro_rules! signatures {
    ($abi:literal) => {
        pub type Abi = unsafe extern $abi fn() -> u64;
        // Optional counters: high 32 bits = routed allocations, low = fallbacks.
        pub type HeapStats = unsafe extern $abi fn() -> u64;
        pub type PrepareHeap = unsafe extern $abi fn(u32) -> i32;
        pub type Start = unsafe extern $abi fn(*const Options) -> i32;
        pub type Key = unsafe extern $abi fn(u64, u32, u32) -> i64;
        pub type Observe = unsafe extern $abi fn(*mut c_void, *const Snapshot) -> i32;
        pub type Call = unsafe extern $abi fn(u32, u64, u32, u32, Option<Observe>, *mut c_void) -> i64;
    };
}
#[cfg(target_arch = "x86")]
signatures!("stdcall");
#[cfg(target_arch = "x86_64")]
signatures!("win64");
#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
compile_error!("companion v1 requires i686 or x86_64");

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr;
    #[test]
    fn preserves_absence_and_rejects_invalid_views() {
        unsafe {
            assert_eq!(Text::default().read(), Ok(None));
            assert_eq!(Text::borrowed("").read(), Ok(Some("")));
            assert_eq!(Text::borrowed("你好\0").read(), Ok(Some("你好\0")));
            assert_eq!(
                Text {
                    data: ptr::null(),
                    len: 1
                }
                .read(),
                Err(INVALID)
            );
            assert_eq!(
                Text {
                    data: [0xff].as_ptr(),
                    len: 1
                }
                .read(),
                Err(INVALID)
            );
            assert!(checked_slice::<Candidate>(ptr::dangling(), usize::MAX).is_err());
            assert!(checked_slice::<Candidate>(ptr::without_provenance(1), 1).is_err());
        }
    }
}
