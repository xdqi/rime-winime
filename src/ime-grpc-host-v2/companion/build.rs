use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(ime_companion)");
    println!("cargo:rustc-cfg=ime_companion");
    if env::var_os("CARGO_FEATURE_HEAP_ROUTING").is_none()
        || env::var_os("CARGO_CFG_WINDOWS").is_none()
    {
        return;
    }
    let target = match env::var("TARGET").unwrap().as_str() {
        "i686-pc-windows-gnu" => "i686-w64-mingw32",
        "x86_64-pc-windows-gnu" => "x86_64-w64-mingw32",
        _ => panic!("heap routing requires a matching MinGW target"),
    };
    println!("cargo:rerun-if-env-changed=MIMALLOC_SRC");
    let src = PathBuf::from(
        env::var_os("MIMALLOC_SRC")
            .expect("set MIMALLOC_SRC to the mimalloc 3.0.1 source directory"),
    );
    assert!(src.is_absolute(), "use an absolute allocator source path");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for dir in ["src", "include"] {
        println!("cargo:rerun-if-changed={}", src.join(dir).display());
    }
    // MinGW's headers lack this forward declaration. Do not patch upstream.
    let compat = out.join("compat.h");
    std::fs::write(&compat, "typedef struct _TEB _TEB;\n").unwrap();
    let obj = out.join("mimalloc.o");
    // MinGW GCC emits emulated TLS, which its CRT can destroy before the
    // allocator's thread detach callback. Require native PE TLS instead.
    assert!(Command::new("clang")
        .arg(format!("--target={target}"))
        .args([
            "-c",
            "-O2",
            "-fno-emulated-tls",
            "-DMI_NO_GETENV",
            "-DNDEBUG",
            "-D_WIN32_WINNT=0x0a00",
            "-Wno-attributes",
            "-include"
        ])
        .arg(compat)
        .arg("-I")
        .arg(src.join("include"))
        .arg(src.join("src/static.c"))
        .arg("-o")
        .arg(&obj)
        .status()
        .unwrap()
        .success());
    assert!(Command::new(format!("{target}-ar"))
        .arg("rcs")
        .arg(out.join("libmimalloc.a"))
        .arg(obj)
        .status()
        .unwrap()
        .success());
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=mimalloc");
    println!("cargo:rustc-link-lib=advapi32");
}
