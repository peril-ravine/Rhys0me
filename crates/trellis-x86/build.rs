//! Builds the ring-3 demo binary and stages it for `include_bytes!`.
//!
//! `user-demo` is a standalone package (detached from the workspace —
//! it only builds for `x86_64-unknown-none`). We invoke cargo with a
//! *separate* `CARGO_TARGET_DIR` so the nested build can't deadlock
//! on the outer build's target-dir lock, and pass the non-PIE linker
//! flags that give the ELF its fixed vaddrs.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    // Only the UEFI target consumes the ELF — host stub builds skip it.
    if std::env::var("TARGET").unwrap_or_default() != "x86_64-unknown-uefi" {
        return;
    }

    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let pkg = PathBuf::from(&manifest_dir).join("../user-demo");
    let pkg_shell = PathBuf::from(&manifest_dir).join("../user-shell");
    let out_dir = std::env::var("OUT_DIR").unwrap();
    let target_dir = PathBuf::from(&manifest_dir).join("../../target/user-demo-build");

    println!("cargo:rerun-if-changed={}/src/main.rs", pkg.display());
    println!("cargo:rerun-if-changed={}/Cargo.toml", pkg.display());
    println!(
        "cargo:rerun-if-changed={}/src/main.rs",
        pkg_shell.display()
    );
    println!(
        "cargo:rerun-if-changed={}/Cargo.toml",
        pkg_shell.display()
    );
    println!("cargo:rerun-if-changed=../user-rt/src/lib.rs");

    // GOP rotation fix-up for panels whose firmware scans the
    // framebuffer sideways (Flex 5: letter tops point left → 90).
    // make-usb.sh sets TRELLIS_GOP_ROT; QEMU builds leave it unset.
    println!("cargo:rerun-if-env-changed=TRELLIS_GOP_ROT");
    println!("cargo::rustc-check-cfg=cfg(gop_rot90)");
    println!("cargo::rustc-check-cfg=cfg(gop_rot180)");
    println!("cargo::rustc-check-cfg=cfg(gop_rot270)");
    match std::env::var("TRELLIS_GOP_ROT").as_deref() {
        Ok("90") => println!("cargo:rustc-cfg=gop_rot90"),
        Ok("180") => println!("cargo:rustc-cfg=gop_rot180"),
        Ok("270") => println!("cargo:rustc-cfg=gop_rot270"),
        _ => {}
    }

    // P3-2: two ring-3 images — slot 0 gets the shell (display
    // server composite), slot 1 the syscall demo. Same target dir is
    // fine: cargo keys builds by package, not directory.
    for (pkg, elf_name) in [(&pkg, "user-demo"), (&pkg_shell, "user-shell")] {
        let status = Command::new("cargo")
            .arg("build")
            .arg("--manifest-path")
            .arg(pkg.join("Cargo.toml"))
            .arg("--target")
            .arg("x86_64-unknown-none")
            .current_dir(pkg)
            .env("CARGO_TARGET_DIR", &target_dir)
            // Cargo exports the OUTER build's rustflags to build
            // scripts as CARGO_ENCODED_RUSTFLAGS, which overrides
            // RUSTFLAGS for this nested invocation — drop it so our
            // linker flags apply.
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env(
                "RUSTFLAGS",
                // pic (not static): every process slot loads the same
                // ELF at a different base, so all data access must
                // be RIP-relative — absolute 0x2000xxx references
                // would resolve into slot 0's image for every other
                // slot.
                "-C relocation-model=pic -C link-args=-no-pie -C link-args=--image-base=0x2000000",
            )
            .status()
            .expect("build.rs: failed to spawn cargo for user binary");
        assert!(status.success(), "build.rs: user binary build failed");

        let elf = target_dir
            .join("x86_64-unknown-none/debug")
            .join(elf_name);
        std::fs::copy(&elf, PathBuf::from(&out_dir).join(format!("{elf_name}.elf")))
            .expect("build.rs: failed to stage user ELF");
    }
}
