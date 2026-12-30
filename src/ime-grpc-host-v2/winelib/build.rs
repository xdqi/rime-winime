fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let proto = "../../grpc-contract-v2/proto";
    tonic_build::configure()
        .build_client(false)
        .compile_protos(&[format!("{proto}/rime_service.proto")], &[proto])
        .expect("compile the v2 RPC contract");
    winelib_bindgen::builder()
        .filters([
            "GetLastError",
            "GetCurrentThreadId",
            "GetModuleHandleW",
            "GetModuleFileNameW",
            "GetCommandLineW",
            "CommandLineToArgvW",
            "LocalFree",
            "lstrlenW",
        ])
        .write();

    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    winelib_bindgen::builder()
        .abi(ime_companion_abi::ABI)
        .dynamic_library_name("Engine")
        .optional("ime_key_v1")
        .optional("ime_prepare_heap_v1")
        .optional("ime_heap_stats_v1")
        .output(out.join("companion.rs"))
        .write();
}
