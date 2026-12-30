//! Disposable WoW64 fixture host, not a deployment entry point.
use ime_companion_abi as abi;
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
#[cfg(test)]
include!(concat!(env!("OUT_DIR"), "/winelib.rs"));
#[cfg(not(test))]
#[winelib::main(wow64)]
fn main(wine: &winelib::Wow64) -> Result<(), String> {
    let windows = windows::bind(wine);
    let argv = wine
        .with_arena(4096, |arena| unsafe {
            assert_eq!(
                windows.GetCurrentThreadId()?.value,
                wine.current_thread_id()
            );
            let mut count = arena.alloc(0i32)?;
            let command = windows.GetCommandLineW()?.value;
            let argv = windows
                .CommandLineToArgvW(command, count.as_mut_ptr32())?
                .value;
            assert!(!argv.is_null() && *count > 1 && *count < 128);
            let mut arguments = Vec::new();
            for i in 1..*count {
                let text = *argv.as_ptr().add(i as usize);
                let n = windows.lstrlenW(text)?.value as usize;
                arguments.push(
                    String::from_utf16(std::slice::from_raw_parts(text.as_ptr(), n)).unwrap(),
                );
            }
            assert!(windows
                .LocalFree(winelib::Ptr32::from_addr(argv.addr()))?
                .value
                .is_null());
            Ok(arguments)
        })
        .map_err(|e| e.to_string())?;
    assert_eq!(argv[0], "--serve");
    assert_eq!(argv[1], r"Z:\app\i386-windows\ime_companion.dll");
    let api = unsafe { guest::Engine::load_resident(wine, &argv[1]) }.map_err(|e| e.to_string())?;
    let signature = unsafe { api.ime_abi_v1() }
        .map_err(|e| e.to_string())?
        .value;
    assert_eq!(signature, 0x494d012008184c28);
    eprintln!(
        "ime-heap: exports prepare={} stats={}",
        api.has_ime_prepare_heap_v1(),
        api.has_ime_heap_stats_v1()
    );
    eprintln!(
        "ELF64 upstream tid={} signature={signature:#x} args={}",
        wine.current_thread_id(),
        argv.len()
    );
    let engine = loader::Companion { api, wine };
    if let Ok(which) = std::env::var("LAB_PROBE") {
        probe::fixture(&engine, which != "qq", which == "multiline")?;
    } else {
        host::run(
            &argv.iter().map(String::as_str).collect::<Vec<_>>(),
            &engine,
        )?;
    }
    engine.api.close().map_err(|e| e.to_string())?;
    eprintln!("ELF64 finished: resident binding retired");
    Ok(())
}
