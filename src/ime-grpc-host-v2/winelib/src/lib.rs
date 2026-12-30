//! Default Linux Winelib entry point. Only --serve starts a Linux RPC reactor.
// Bindings cover both DLL variants; offline tests use only the record types.
#[allow(dead_code)]
#[cfg_attr(test, allow(unused_imports))]
mod abi;
mod heap;
#[cfg(not(test))]
mod host;
mod proto {
    pub mod rime_service_v2 {
        tonic::include_proto!("rime.service.v2");
    }
}
#[cfg(not(test))]
mod loader;
#[cfg(not(test))]
mod probe;
mod queue;
mod reactor;
mod receive;
mod service;
#[path = "../../src/session_id.rs"]
mod session_id;
#[cfg(test)]
mod tests;
mod transport;
#[path = "../../src/win_model.rs"]
mod win_model;
#[path = "../../src/win_rpc.rs"]
mod win_rpc;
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
fn arguments() -> Result<Vec<String>, String> {
    // Wine's narrow CRT argv uses the active Windows code page, not UTF-8.
    let mut count = 0;
    let argv = unsafe { sys::CommandLineToArgvW(sys::GetCommandLineW(), &mut count) };
    if argv.is_null() {
        return Err(format!("CommandLineToArgvW failed: {}", unsafe {
            sys::GetLastError()
        }));
    }
    let result = (1..count)
        .map(|i| unsafe {
            let text = *argv.add(i as usize);
            let units = std::slice::from_raw_parts(text, sys::lstrlenW(text) as usize);
            String::from_utf16(units).map_err(|e| e.to_string())
        })
        .collect();
    unsafe {
        sys::LocalFree(argv.cast());
    }
    result
}

#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(_: i32, _: *const *const std::ffi::c_char) -> i32 {
    match std::panic::catch_unwind(|| {
        let owned = arguments()?;
        let args: Vec<_> = owned.iter().map(String::as_str).collect();
        if args.first() == Some(&"--probe") {
            probe::run(&args)
        } else {
            host::run(&args)
        }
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
