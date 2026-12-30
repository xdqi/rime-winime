//! Only the foreign storage representation varies. The editor stays shared.
use super::Obj;
use std::rc::Rc;

// A native face can live in the shared allocation. In mixed mode only its
// contents must be in low memory, not the host's ownership bookkeeping.
#[cfg(not(winelib_target = "wow64"))]
pub(super) type SharedFace<T> = Rc<T>;
#[cfg(winelib_target = "wow64")]
pub(super) type SharedFace<T> = Rc<winelib::Wow64Box<T>>;

pub(super) fn shared_face<T>(value: T) -> SharedFace<T> {
    #[cfg(winelib_target = "wow64")]
    let value = super::mem::new(value).unwrap();
    Rc::new(value)
}

#[cfg(winelib_target = "wow64")]
pub(super) use winelib::{
    wow64::{Handle as Window, Handle32 as StoredWindow},
    ConstPtr32 as ConstSlot,
};
#[cfg(winelib_target = "wow64")]
pub(super) type Slot = winelib::Ptr32<core::ffi::c_void>;
#[cfg(not(winelib_target = "wow64"))]
pub(super) type Window = super::w::HWND;
#[cfg(not(winelib_target = "wow64"))]
pub(super) type StoredWindow = Window;
#[cfg(not(winelib_target = "wow64"))]
pub(super) type ConstSlot<T> = *const T;
#[cfg(not(winelib_target = "wow64"))]
pub(super) type Slot = Obj;

pub(super) fn unpack(p: Slot) -> Obj {
    #[cfg(winelib_target = "wow64")]
    return p.as_ptr();
    #[cfg(not(winelib_target = "wow64"))]
    p
}

// The caller guarantees a readable buffer for the duration of the closure.
pub(super) unsafe fn with_units<T>(
    p: *const u16,
    len: u32,
    f: impl FnOnce(&[u16]) -> T,
) -> Option<T> {
    #[cfg(winelib_target = "wow64")]
    return ConstSlot::try_from_ptr(p)
        .and_then(|p| p.try_with_slice(len, f))
        .ok();
    #[cfg(not(winelib_target = "wow64"))]
    {
        if p.is_null() || !p.is_aligned() || std::alloc::Layout::array::<u16>(len as usize).is_err()
        {
            return None;
        }
        Some(f(std::slice::from_raw_parts(p, len as usize)))
    }
}
