fn main() {
    // Linker setup applies only to the RP2040 bare-metal target.
    // `-Tlink.x` resolves via cortex-m-rt's link-search path (its build
    // script writes link.x into OUT_DIR and exports it). link.x does
    // `INCLUDE memory.x`, which the linker resolves through -L paths —
    // so this crate's manifest dir is added as a link-search path.
    if std::env::var("TARGET").as_deref() == Ok("thumbv6m-none-eabi") {
        let manifest_dir =
            std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR set by cargo");
        println!("cargo:rustc-link-search=native={manifest_dir}");
        println!("cargo:rustc-link-arg=-Tlink.x");
        println!("cargo:rerun-if-changed=memory.x");
    }
}
