//! Trellis OS — x86-64 bring-up (x86_64-unknown-uefi, QEMU + OVMF).
//!
//! P2-1 scope per ADR 0005: UEFI application boot, ExitBootServices,
//! debugcon console, 16550 uart0, PCI/virtio-blk snapshot persistence.
//! Userspace/paging/ring3 land in P2-2+ — this milestone proves the
//! boot path and storage on the new architecture.
//!
//! Like trellis-qemu, the crate compiles to a stub `main` off-target
//! so workspace host builds stay green. The real entry is gated on
//! `target_os = "uefi"` (host x86_64 Linux builds must not see it).

#![cfg_attr(all(target_arch = "x86_64", target_os = "uefi"), no_std)]
#![cfg_attr(all(target_arch = "x86_64", target_os = "uefi"), no_main)]
#![cfg_attr(
    not(all(target_arch = "x86_64", target_os = "uefi")),
    allow(unused_crate_dependencies)
)]

#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod acpi;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod console;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod manifest;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod pci_blk;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod uart16550;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod x86_hal;

#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod x86 {
    use crate::{acpi, console, manifest, pci_blk, uart16550};
    use core::arch::asm;
    use core::panic::PanicInfo;
    use resource_core::{
        Capability, CapabilitySet, PresenceState, ResourceId, ResourceType, TrustLevel,
    };
    use trellis_kernel::log::Level;
    use trellis_kernel::Kernel;
    use uefi::Status;

    /// UEFI entry point — runs in boot-services context.
    #[uefi::entry]
    #[allow(unreachable_code)] // kernel_main diverges; Status return is for the ABI
    pub fn uefi_main() -> Status {
        if uefi::helpers::init().is_err() {
            return Status::ABORTED;
        }

        // Everything we need from boot services must be grabbed BEFORE
        // ExitBootServices: the ACPI config table (→ MCFG → ECAM base)
        // is only valid while boot services run.
        let ecam_base = acpi::find_ecam().map(|r| r.base);

        // Take over the machine. UEFI's page tables (identity map) and
        // long mode carry over — kernel proper runs from here on.
        // SAFETY: standard ExitBootServices contract; we hold no boot-
        // services pointers after this call. The returned memory map is
        // kept for the P2-2 page allocator.
        let _memory_map = unsafe { uefi::boot::exit_boot_services(None) };

        kernel_main(ecam_base);
        Status::SUCCESS
    }

    /// Kernel proper — post-boot-services, ring 0, identity-mapped.
    fn kernel_main(ecam_base: Option<u64>) -> ! {
        uart16550::init();
        // Mirror the log to debugcon AND COM1 — debugcon is the QEMU
        // dev path; uart0/COM1 is the real-hardware path (P2-5).
        let mut out = console::Dual {
            a: console::Debugcon,
            b: uart16550::Uart16550,
        };
        let mut kernel = Kernel::new(&mut out);
        kernel.log(Level::Info, "Trellis OS — Zen Zero");
        kernel.log(Level::Info, "Phase 2 x86-64 bring-up (UEFI/QEMU)");
        kernel.log(Level::Info, "resource registry online");
        kernel.log_fmt(
            Level::Info,
            format_args!("ecam base = 0x{:x}", ecam_base.unwrap_or(0)),
        );
        // No Clock resource yet on x86-64 — HPET/MC146818 RTC driver is
        // a later milestone; log lines stay unstamped until then.

        // PCI storage: ECAM → PciRoot → virtio-blk. Absent ECAM or
        // absent device both degrade to "persistence offline".
        let mut blk = match ecam_base {
            Some(base) => {
                // SAFETY: `base` came from the firmware's own MCFG
                // table; UEFI identity-maps the ECAM window.
                match unsafe { pci_blk::PciBlk::probe(base) } {
                    Some(b) => {
                        kernel.log_fmt(
                            Level::Info,
                            format_args!("virtio-blk-pci online: {} sectors", b.capacity_sectors()),
                        );
                        Some(b)
                    }
                    None => {
                        kernel.log(Level::Warn, "no virtio-blk-pci — persistence offline");
                        None
                    }
                }
            }
            None => {
                kernel.log(Level::Warn, "no ACPI MCFG — PCI storage offline");
                None
            }
        };

        let restored = match blk.as_mut() {
            Some(b) => kernel.restore_snapshot(b).is_ok(),
            None => false,
        };

        if restored {
            kernel.log(
                Level::Info,
                "registry restored — demo resources already present",
            );
            verify_restored(&mut kernel);
        } else {
            run_demo(&mut kernel, blk.as_mut());
        }

        kernel.log(Level::Info, "kernel idle");
        loop {
            // No interrupt controller yet — same busy-idle as aarch64.
            for _ in 0..500_000 {
                // SAFETY: nop has no memory effects.
                unsafe { asm!("nop", options(nomem, nostack)) };
            }
        }
    }

    /// Fresh-boot path: board manifest, client grant demo, hostile
    /// input, storage manifest + snapshot save — same shape as the
    /// aarch64 target so behavior is comparable across arches.
    fn run_demo(kernel: &mut Kernel, blk: Option<&mut pci_blk::PciBlk>) {
        kernel.register_manifest(manifest::BOARD_MANIFEST);

        let client = match kernel.register(
            ResourceType::Application,
            CapabilitySet::EMPTY,
            TrustLevel::Nominal,
            PresenceState::Present,
            ResourceId::INVALID,
        ) {
            Ok(id) => id,
            Err(_) => halt(kernel, "fatal: client resource registration failed"),
        };

        // uart0 is the only Device on this board for now — write-only.
        let uart_id = kernel
            .registry
            .iter()
            .find(|r| r.rtype == ResourceType::Device)
            .map(|r| r.id);
        let uart_id = match uart_id {
            Some(id) => id,
            None => halt(kernel, "fatal: manifest produced no uart0"),
        };
        let write_only = CapabilitySet::EMPTY.with(Capability::Write);

        // Unauthorized write attempt — must fail and log trust level.
        let _ = kernel.authorize(client, uart_id, Capability::Write);

        if kernel
            .grant(ResourceId::INVALID, client, uart_id, write_only)
            .is_err()
        {
            halt(kernel, "fatal: grant failed");
        }
        kernel.log(Level::Info, "grant recorded: uart-client -> uart0 write");

        match kernel.authorize(client, uart_id, Capability::Write) {
            Ok(()) => kernel.log(Level::Info, "uart-client authorized: write ok"),
            Err(_) => kernel.log(Level::Error, "unexpected: authorized write denied"),
        }

        // Hostile input path — corrupt snapshot data rejected by the
        // codec, feeder demoted (same exercise as aarch64).
        let hostile = match kernel.register(
            ResourceType::Sensor,
            CapabilitySet::EMPTY.with(Capability::Read),
            TrustLevel::Nominal,
            PresenceState::Present,
            ResourceId::INVALID,
        ) {
            Ok(id) => id,
            Err(_) => halt(kernel, "fatal: hostile0 registration failed"),
        };
        let bad = [0xA5u8; resource_core::snapshot::SLOT_SIZE];
        match resource_core::snapshot::decode_image(&bad) {
            Err(_) => {
                let _ = kernel.observe_misbehavior(hostile);
                kernel.log(
                    Level::Warn,
                    "hostile0 fed corrupt data — rejected, trust demoted",
                );
            }
            Ok(_) => kernel.log(Level::Error, "unexpected: hostile data decoded"),
        }

        if blk.is_some() {
            kernel.register_manifest(manifest::STORAGE_MANIFEST);
            if let Some(b) = blk {
                let _ = kernel.save_snapshot(b);
            }
        }
    }

    /// Post-restore verification: grant survived the round-trip.
    fn verify_restored(kernel: &mut Kernel) {
        let mut uart_id = None;
        let mut client_id = None;
        for r in kernel.registry.iter() {
            match r.rtype {
                ResourceType::Device if uart_id.is_none() => uart_id = Some(r.id),
                ResourceType::Application if client_id.is_none() => client_id = Some(r.id),
                _ => {}
            }
        }
        match (uart_id, client_id) {
            (Some(u), Some(c)) => match kernel.authorize(c, u, Capability::Write) {
                Ok(()) => kernel.log(Level::Info, "restored grant verified: write authorized"),
                Err(_) => kernel.log(Level::Error, "restored grant failed authorize"),
            },
            _ => kernel.log(Level::Warn, "restored registry missing demo resources"),
        }
    }

    fn halt(kernel: &mut Kernel, msg: &str) -> ! {
        kernel.log(Level::Error, msg);
        loop {
            // SAFETY: hlt halts until interrupt; safe in a fatal path.
            unsafe { asm!("hlt", options(nomem, nostack)) };
        }
    }

    #[panic_handler]
    fn panic(info: &PanicInfo) -> ! {
        console::panic_exit(info)
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "uefi")))]
fn main() {
    println!("trellis-x86 is an x86_64-unknown-uefi target; nothing to run here.");
}
