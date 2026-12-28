fn main() {
    println!("cargo:rustc-check-cfg=cfg(ime_companion)");
    println!("cargo:rustc-cfg=ime_companion");
}
