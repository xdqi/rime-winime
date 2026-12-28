//! Opt-in Winelib companion probe. This is not a gRPC listener.
#[cfg(not(test))]
mod loader;
#[cfg(not(test))]
mod probe;
mod receive;
#[cfg_attr(test, allow(dead_code))]
#[path = "../../src/win_model.rs"]
mod win_model;
#[cfg(not(test))]
#[allow(
    non_snake_case,
    non_camel_case_types,
    dead_code,
    clippy::upper_case_acronyms
)]
mod sys {
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}

#[cfg(not(test))]
use std::ffi::{c_char, CStr};

#[cfg(not(test))]
/// # Safety
/// The Wine CRT supplies argc valid, NUL-terminated strings including argv[0].
#[no_mangle]
pub unsafe extern "C" fn main(argc: i32, argv: *const *const c_char) -> i32 {
    match std::panic::catch_unwind(|| {
        let mut args = Vec::new();
        for i in 1..argc {
            args.push(
                unsafe { CStr::from_ptr(*argv.add(i as usize)) }
                    .to_str()
                    .map_err(|e| e.to_string())?,
            );
        }
        probe::run(&args)
    }) {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => {
            eprintln!("{e}");
            1
        }
        Err(payload) => {
            std::mem::forget(payload);
            2
        }
    }
}
