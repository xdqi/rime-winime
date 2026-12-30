//! Keep the host's COM identity but delegate client IDs and message filtering.
use super::*;

impl com::ITfClientId_Impl for Host {
    unsafe fn GetClientId(&self, clsid: *const GUID, client: *mut u32) -> i32 {
        match self.state.inner_tm.cast::<com::ITfClientId>() {
            Ok(inner) => w::ITfClientId_GetClientId(inner.as_raw(), clsid, client),
            Err(hr) => hr,
        }
    }
}

macro_rules! pump {
    ($method:ident, $call:ident $(, $remove:ident)?) => {
        unsafe fn $method(
            &self,
            msg: *mut w::MSG,
            hwnd: Window,
            min: u32,
            max: u32,
            $($remove: u32,)?
            result: *mut i32,
        ) -> i32 {
            match self.state.inner_tm.cast::<com::ITfMessagePump>() {
                Ok(inner) => w::$call(inner.as_raw(), msg, hwnd, min, max, $($remove,)? result),
                Err(hr) => hr,
            }
        }
    };
}

impl com::ITfMessagePump_Impl for Host {
    pump!(PeekMessageA, ITfMessagePump_PeekMessageA, remove);
    pump!(GetMessageA, ITfMessagePump_GetMessageA);
    pump!(PeekMessageW, ITfMessagePump_PeekMessageW, remove);
    pump!(GetMessageW, ITfMessagePump_GetMessageW);
}
