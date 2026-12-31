//! Read Windows argv while the allocation is live. Never treat PE32 argv as host pointers.
// `winelib_bindgen::app()` emits the Win32 table per ABI side instead of a
// single top-level `w` module.
#[cfg(winelib_target = "wow64")]
use crate::win32::w;
#[cfg(not(winelib_target = "wow64"))]
use crate::win64::w;

pub fn arguments() -> Result<Vec<String>, String> {
    let mut count = w::mem::new(0i32).map_err(|e| e.to_string())?;
    let argv = unsafe { w::CommandLineToArgvW(w::GetCommandLineW(), &mut *count) };
    if argv.is_null() {
        return Err(format!("CommandLineToArgvW: {}", unsafe {
            w::GetLastError()
        }));
    }
    let args = (|| -> Result<Vec<String>, String> {
        if !(1..=256).contains(&*count) {
            return Err("invalid argument count".into());
        }
        // Windows owns a single argv allocation with count target-sized slots.
        let slots = unsafe { std::slice::from_raw_parts(argv, *count as usize) };
        slots
            .iter()
            .map(|&slot| {
                #[cfg(winelib_target = "wow64")]
                let p = slot.as_ptr();
                #[cfg(not(winelib_target = "wow64"))]
                let p = slot;
                if p.is_null() {
                    return Err("null argument".into());
                }
                let len = unsafe { w::lstrlenW(p) };
                if !(0..=32767).contains(&len) {
                    return Err("invalid Windows argument length".into());
                }
                String::from_utf16(unsafe { std::slice::from_raw_parts(p, len as usize) })
                    .map_err(|e| e.to_string())
            })
            .collect()
    })();
    #[cfg(winelib_target = "wow64")]
    let allocation = winelib::wow64::Handle(argv.addr());
    #[cfg(not(winelib_target = "wow64"))]
    let allocation = argv.cast();
    if !unsafe { w::LocalFree(allocation) }.is_null() {
        return Err("LocalFree(argv) failed".into());
    }
    args
}
