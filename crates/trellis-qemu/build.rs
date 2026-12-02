fn main() {
    // Linker script only applies to the bare-metal aarch64 target —
    // host builds of this crate (stub main) must link normally.
    if std::env::var("TARGET").as_deref() == Ok("aarch64-unknown-none") {
        let manifest_dir =
            std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR set by cargo");
        println!("cargo:rustc-link-arg=-T{manifest_dir}/link.x");
        println!("cargo:rerun-if-changed=link.x");
    }
}
