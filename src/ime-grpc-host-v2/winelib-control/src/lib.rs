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

#[path = "../../winelib/src/queue.rs"]
mod queue;
#[path = "../../winelib/src/reactor.rs"]
mod reactor;
mod receive;
#[path = "../../winelib/src/service.rs"]
mod service;
#[path = "../../src/session_id.rs"]
mod session_id;
#[cfg(not(test))]
mod startup;
#[cfg(test)]
#[path = "../../winelib/src/tests.rs"]
mod tests;
#[path = "../../winelib/src/transport.rs"]
mod transport;
#[path = "../../src/win_model.rs"]
mod win_model;
#[path = "../../src/win_rpc.rs"]
mod win_rpc;
#[cfg(test)]
#[allow(dead_code)]
mod guest {
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}

#[cfg(not(test))]
#[winelib::main]
fn main() -> Result<(), String> {
    let tid = unsafe { windows::GetCurrentThreadId() };
    if tid != winelib::startup_thread_id() {
        return Err("unexpected Wine thread".into());
    }
    let argv = startup::arguments().map_err(|e| e.to_string())?;
    if argv[0] != "--serve" || argv[1] != r"Z:\app\i386-windows\ime_companion.dll" {
        return Err("expected --serve with the staged fixture DLL".into());
    }
    let api = unsafe { guest::Engine::load_resident(&argv[1]) }.map_err(|e| e.to_string())?;
    let signature = unsafe { api.ime_abi_v1() };
    if signature != 0x494d012008184c28 {
        return Err(format!("PE32 companion ABI mismatch: {signature:#x}"));
    }
    eprintln!(
        "ime-heap: exports prepare={} stats={}",
        api.has_ime_prepare_heap_v1(),
        api.has_ime_heap_stats_v1()
    );
    eprintln!(
        "ELF64 upstream tid={tid} signature={signature:#x} args={}",
        argv.len()
    );
    // The PE only echoes this address. Keep the cookie live for all reads.
    let cookie = guest::mem::new(std::cell::Cell::new(0u8)).map_err(|e| e.to_string())?;
    let engine = loader::Companion {
        api: &api,
        cookie: &cookie,
    };
    let result = if let Ok(which) = std::env::var("LAB_PROBE") {
        probe::fixture(&engine, which != "qq", which == "multiline")
    } else {
        host::run(
            &argv.iter().map(String::as_str).collect::<Vec<_>>(),
            &engine,
        )
    };
    let closed = api.close().map_err(|e| e.to_string());
    result?;
    closed?;
    eprintln!("ELF64 finished: resident binding retired");
    Ok(())
}
