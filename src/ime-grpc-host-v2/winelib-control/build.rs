fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let proto = "../../grpc-contract-v2/proto";
    tonic_build::configure()
        .build_client(false)
        .compile_protos(&[format!("{proto}/rime_service.proto")], &[proto])
        .expect("compile the v2 RPC contract");
    // The runtime only knows its guest address range after Wine startup.
    // Generate the same layouts with width-only pointer checks for Linux tests.
    winelib_bindgen::builder()
        .abi(ime_companion_abi::ABI)
        .guest32()
        .write();
    let mut dll = winelib_bindgen::builder();
    dll.abi(ime_companion_abi::ABI)
        .dynamic_library_name("Engine")
        .optional("ime_key_v1")
        .optional("ime_prepare_heap_v1")
        .optional("ime_heap_stats_v1");
    winelib_bindgen::wow64_app()
        .bindings(
            "windows",
            winelib_bindgen::builder().filters([
                "GetCurrentThreadId",
                "GetCommandLineW",
                "GetLastError",
                "CommandLineToArgvW",
                "LocalFree",
                "lstrlenW",
            ]),
        )
        .bindings("guest", &dll)
        .write();
}
