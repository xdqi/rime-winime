//! Only the foreign storage representation varies. The editor stays shared.
use super::{api, Obj};
use std::rc::Rc;

// A native face can live in the shared allocation. In mixed mode only its
// contents must be in low memory, not the host's ownership bookkeeping.
api::on_win64! {
    pub(super) type SharedFace<T> = Rc<T>;
}
api::on_win32! {
    pub(super) type SharedFace<T> = Rc<winelib::Wow64Box<T>>;
}

pub(super) fn shared_face<T>(value: T) -> SharedFace<T> {
    api::select_abi! {
        win32 => Rc::new(super::mem::new(value).unwrap()),
        win64 => Rc::new(value),
    }
}

api::on_win32! {
    pub(super) use winelib::{
        wow64::{Handle as Window, Handle32 as StoredWindow},
        ConstPtr32 as ConstSlot,
    };
    pub(super) type Slot = winelib::Ptr32<core::ffi::c_void>;
}
api::on_win64! {
    pub(super) type Window = super::w::HWND;
    pub(super) type StoredWindow = Window;
    pub(super) type ConstSlot<T> = *const T;
    pub(super) type Slot = Obj;
}

pub(super) fn unpack(p: Slot) -> Obj {
    api::select_abi! {
        win32 => p.as_ptr(),
        win64 => p,
    }
}

// The caller guarantees a readable buffer for the duration of the closure.
pub(super) unsafe fn with_units<T>(
    p: *const u16,
    len: u32,
    f: impl FnOnce(&[u16]) -> T,
) -> Option<T> {
    api::select_abi! {
        win32 => ConstSlot::try_from_ptr(p)
            .and_then(|p| p.try_with_slice(len, f))
            .ok(),
        win64 => {
            if p.is_null() || !p.is_aligned() || std::alloc::Layout::array::<u16>(len as usize).is_err()
            {
                return None;
            }
            Some(f(std::slice::from_raw_parts(p, len as usize)))
        }
    }
}
