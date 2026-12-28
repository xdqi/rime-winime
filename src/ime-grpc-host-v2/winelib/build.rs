fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let proto = "../../grpc-contract-v2/proto";
    tonic_build::configure()
        .build_client(false)
        .compile_protos(&[format!("{proto}/rime_service.proto")], &[proto])
        .expect("compile the v2 RPC contract");
    winelib_bindgen::builder()
        .filters([
            "LoadLibraryW",
            "GetProcAddress",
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
}
