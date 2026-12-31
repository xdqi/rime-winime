//! Linux v2 RPC transport and in-process Wine IME sessions.
mod queue;
mod reactor;
mod service;
mod transport;
mod proto {
    pub mod rime_service_v2 {
        tonic::include_proto!("rime.service.v2");
    }
}
#[cfg(test)]
#[path = "tsf/editor/anchors.rs"]
mod anchors;
#[cfg(test)]
#[path = "imm/batch.rs"]
mod batch;
#[cfg(test)]
#[path = "tsf/registry.rs"]
mod registry;
#[cfg(not(test))]
mod engine;
#[cfg(not(test))]
mod host;
#[cfg(not(test))]
mod imm;
#[cfg(not(test))]
mod keys;
#[path = "../../src/session_id.rs"]
mod session_id;
#[cfg(not(test))]
mod startup;
#[cfg(test)]
mod tests;
#[cfg(not(test))]
mod tsf;
#[cfg(not(test))]
#[path = "../../src/win_keymap.rs"]
mod win_keymap;
#[path = "../../src/win_menu.rs"]
mod win_menu;
#[path = "../../src/win_model.rs"]
mod win_model;
#[path = "../../src/win_rpc.rs"]
mod win_rpc;
#[cfg(all(not(test), not(winelib_target = "wow64")))]
#[allow(
    dead_code,
    non_snake_case,
    non_camel_case_types,
    non_upper_case_globals,
    clippy::upper_case_acronyms,
    clippy::type_complexity
)]
mod w {
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}
#[cfg(all(not(test), not(winelib_target = "wow64")))]
#[allow(
    dead_code,
    non_snake_case,
    non_camel_case_types,
    non_upper_case_globals,
    clippy::upper_case_acronyms,
    clippy::type_complexity
)]
mod ime {
    include!(concat!(env!("OUT_DIR"), "/ime.rs"));
}
#[cfg(all(not(test), not(winelib_target = "wow64")))]
#[allow(
    dead_code,
    non_snake_case,
    non_camel_case_types,
    non_upper_case_globals,
    clippy::upper_case_acronyms,
    clippy::type_complexity
)]
mod tip {
    include!(concat!(env!("OUT_DIR"), "/tip.rs"));
}
#[cfg(all(not(test), winelib_target = "wow64"))]
const HWND_MESSAGE: w::HWND = winelib::wow64::Handle(-3isize as usize);
#[cfg(all(not(test), not(winelib_target = "wow64")))]
const HWND_MESSAGE: w::HWND = -3isize as w::HWND;
#[cfg(all(not(test), winelib_target = "wow64"))]
const HWND_TOPMOST: w::HWND = winelib::wow64::Handle(-1isize as usize);
#[cfg(all(not(test), not(winelib_target = "wow64")))]
const HWND_TOPMOST: w::HWND = -1isize as w::HWND;

#[cfg(not(test))]
#[winelib::main]
fn main() -> Result<(), String> {
    if unsafe { w::GetCurrentThreadId() } != winelib::startup_thread_id() {
        return Err("unexpected Wine thread".into());
    }
    let args = startup::arguments()?;
    #[cfg(tsf_controls)]
    if args.len() == 2 && args[1] == "--check-tsf" {
        return tsf::controls::run();
    }
    host::run(args)?;
    eprintln!("ELF64 finished: all Wine workers joined");
    Ok(())
}
