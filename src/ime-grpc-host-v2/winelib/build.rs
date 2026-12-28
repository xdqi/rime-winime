fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    winelib_bindgen::builder()
        .filters([
            "LoadLibraryW",
            "GetProcAddress",
            "GetLastError",
            "GetCurrentThreadId",
            "GetModuleHandleW",
            "GetModuleFileNameW",
        ])
        .write();
}
