fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|o| o == "macos") {
        println!("cargo:rustc-link-arg-bins=-Wl,-stack_size,0x4000000");
    }
}
