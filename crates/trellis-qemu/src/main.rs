//! Trellis OS — QEMU virt bring-up (aarch64-unknown-none, Cortex-A53).
//!
//! M2 scope: boot, PL011 UART banner, panic handler. The resource
//! registry lands in M3/M4.
//!
//! This crate only has real content on `aarch64`; on other targets it
//! compiles to a stub `main` so workspace-wide host builds stay green.

#![cfg_attr(target_arch = "aarch64", no_std)]
#![cfg_attr(target_arch = "aarch64", no_main)]

extern crate resource_core;
extern crate trellis_kernel;

#[cfg(target_arch = "aarch64")]
#[path = "uart.rs"]
mod uart;

#[cfg(target_arch = "aarch64")]
#[path = "virtio_hal.rs"]
mod virtio_hal;

#[cfg(target_arch = "aarch64")]
#[path = "virtio_blk.rs"]
mod virtio_blk;

#[cfg(target_arch = "aarch64")]
#[path = "rtc.rs"]
mod rtc;

#[cfg(target_arch = "aarch64")]
#[path = "manifest.rs"]
mod manifest;

#[cfg(target_arch = "aarch64")]
mod aarch64 {
    use crate::uart;
    use core::arch::asm;
    use core::panic::PanicInfo;
    use resource_core::{
        Capability, CapabilitySet, PresenceState, ResourceId, ResourceType, TrustLevel,
    };
    use trellis_kernel::log::Level;
    use trellis_kernel::Kernel;

    /// Kernel entry point — first code executed after reset.
    ///
    /// Naked: no prologue may touch the stack before SP is initialized
    /// (QEMU leaves SP undefined for `-kernel` ELF loads). SP is set to
    /// the top of the virt machine's 128 MiB DRAM: 0x4000_0000 +
    /// 0x800_0000.
    #[no_mangle]
    #[unsafe(naked)]
    pub unsafe extern "C" fn _start() -> ! {
        core::arch::naked_asm!(
            // Enable EL0/EL1 FP+SIMD (CPACR_EL1.FPEN=0b11) — the
            // compiler emits NEON for large copies (virtio buffers);
            // without this they trap as undefined instructions.
            "mrs x0, cpacr_el1",
            "orr x0, x0, #(3 << 20)",
            "msr cpacr_el1, x0",
            "isb",
            "movz x9, #0x4800, lsl #16", // x9 = 0x4800_0000 (RAM top)
            "mov sp, x9",
            "b {main}",
            main = sym kernel_main,
        );
    }

    /// Kernel proper — runs with a valid stack.
    fn kernel_main() -> ! {
        let mut console = uart::Pl011::new();
        console.init();

        // Wall clock first — every log line from here on is stamped.
        let rtc = crate::rtc::Pl031::new();

        // Second PL011 — the health-monitored diagnostic port. Its
        // chardev is a unix socket (run-qemu.sh); the monitor only
        // reads its RX FIFO for error flags, so no client is needed.
        let uart1 = uart::Pl011::new_at(0x0904_0000);
        uart1.init();

        let mut kernel = Kernel::new(&mut console);
        kernel.set_clock(&rtc);
        kernel.log(Level::Info, "Trellis OS — Zen Zero");
        kernel.log(Level::Info, "Phase 1 QEMU bring-up (aarch64 virt)");
        kernel.log(Level::Info, "resource registry online");

        // Probe the snapshot block device (virtio-blk on the mmio bus).
        let mut blk = crate::virtio_blk::BlkDevice::probe();
        match blk.as_ref() {
            Some(b) => kernel.log_fmt(
                Level::Info,
                format_args!("virtio-blk online: {} sectors", b.capacity_sectors()),
            ),
            None => kernel.log(Level::Warn, "no virtio-blk — persistence offline"),
        }

        // Restore before registering anything: a previous boot's
        // snapshot should repopulate the registry on its own.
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

        // uart1 health monitor id — the Read+Write Device (uart0 is
        // write-only). Works on both fresh and restored registries.
        let uart1_id = kernel
            .registry
            .iter()
            .find(|r| r.rtype == ResourceType::Device && r.capabilities.contains(Capability::Read))
            .map(|r| r.id);
        if uart1_id.is_none() {
            kernel.log(Level::Warn, "uart1 absent — health monitor offline");
        }

        // uart1 loopback self-test: two break injections → two RX error
        // events → trust demotion Nominal→Degraded→Untrusted, then
        // persisted so the demoted state survives the next boot.
        uart1.inject_break();
        uart1.inject_break();
        poll_uart1(&mut kernel, &uart1, uart1_id);
        if let Some(b) = blk.as_mut() {
            let _ = kernel.save_snapshot(b);
        }

        kernel.log(Level::Info, "kernel idle");
        loop {
            poll_uart1(&mut kernel, &uart1, uart1_id);
            // Busy-poll delay — no interrupt controller fitted yet, so
            // wfe could sleep through RX events. ~sub-ms per pass.
            for _ in 0..500_000 {
                // SAFETY: nop has no memory effects; safe in a delay loop.
                unsafe { asm!("nop", options(nomem, nostack)) };
            }
        }
    }

    /// Drain uart1's RX FIFO: entries carrying error flags are
    /// hardware-reported misbehavior → `observe_misbehavior` on the
    /// uart1 resource (trust demotion, logged with post-demotion trust).
    fn poll_uart1(kernel: &mut Kernel, uart1: &uart::Pl011, uart1_id: Option<ResourceId>) {
        let Some(id) = uart1_id else { return };
        while let Some(dr) = uart1.read_dr() {
            let errs = dr & uart::DR_ERROR_MASK;
            if errs == 0 {
                continue; // clean data byte — nothing to act on yet
            }
            let _ = kernel.observe_misbehavior(id);
            let trust = kernel.registry.get(id).map(|r| r.trust);
            kernel.log_fmt(
                Level::Warn,
                format_args!(
                    "uart1 rx error flags=0x{:03x} trust={}",
                    errs,
                    trellis_kernel::log::trust_str(trust)
                ),
            );
        }
    }

    /// Fresh-boot path: register the demo resources, the storage
    /// resource backing snapshots, then persist the registry.
    fn run_demo(kernel: &mut Kernel, blk: Option<&mut crate::virtio_blk::BlkDevice>) {
        // Board catalog comes from the manifest (ADR 0002): uart0 is
        // always present; blk0 joins only when the device probed.
        kernel.register_manifest(crate::manifest::BOARD_MANIFEST);

        // A client application resource — the unprivileged actor in the
        // grant demo below.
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

        // uart0 is the write-only Device (uart1 offers Read too) —
        // recover its id for the grant demo; the registry stores no
        // names, so capabilities are the discriminator.
        let uart_id = kernel
            .registry
            .iter()
            .find(|r| r.rtype == ResourceType::Device && !r.capabilities.contains(Capability::Read))
            .map(|r| r.id);
        let uart_id = match uart_id {
            Some(id) => id,
            None => halt(kernel, "fatal: manifest produced no uart0"),
        };
        let write_only = CapabilitySet::EMPTY.with(Capability::Write);

        // Unauthorized write attempt — must fail and log the resource's
        // trust level (accountability principle).
        let _ = kernel.authorize(client, uart_id, Capability::Write);

        // Kernel grants the client write access over the UART.
        if kernel
            .grant(ResourceId::INVALID, client, uart_id, write_only)
            .is_err()
        {
            halt(kernel, "fatal: grant failed");
        }
        kernel.log(Level::Info, "grant recorded: uart-client -> uart0 write");

        // Now the same operation succeeds.
        match kernel.authorize(client, uart_id, Capability::Write) {
            Ok(()) => kernel.log(Level::Info, "uart-client authorized: write ok"),
            Err(_) => kernel.log(Level::Error, "unexpected: authorized write denied"),
        }

        // Hostile input path (P1-4): hostile0 "feeds" corrupt data —
        // the snapshot codec's header check rejects it, and the kernel
        // demotes the feeder. Real validation, simulated source.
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

        // The snapshot block device joins the catalog via the storage
        // manifest — only when the probe found hardware.
        if blk.is_some() {
            kernel.register_manifest(crate::manifest::STORAGE_MANIFEST);

            if let Some(b) = blk {
                let _ = kernel.save_snapshot(b);
            }
        }
    }

    /// Post-restore verification: find the restored uart + client and
    /// prove the grant survived the round-trip.
    fn verify_restored(kernel: &mut Kernel) {
        let mut uart_id = None;
        let mut client_id = None;
        for r in kernel.registry.iter() {
            match r.rtype {
                // uart0 = the write-only Device (uart1 has Read too).
                ResourceType::Device
                    if uart_id.is_none() && !r.capabilities.contains(Capability::Read) =>
                {
                    uart_id = Some(r.id)
                }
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

    /// Log a fatal message and halt — used instead of unwrap/expect in
    /// kernel paths (guide.md §Safety).
    fn halt(kernel: &mut Kernel, msg: &str) -> ! {
        kernel.log(Level::Error, msg);
        loop {
            // SAFETY: wfi halts the core until interrupt; safe here.
            unsafe { asm!("wfi", options(nomem, nostack)) };
        }
    }

    #[panic_handler]
    fn panic(info: &PanicInfo) -> ! {
        let console = uart::Pl011::new();
        console.write_str("\r\nkernel panic: ");
        if let Some(loc) = info.location() {
            console.write_str("at ");
            // Minimal formatting without fmt machinery weight: file:line.
            write_file_line(&console, loc.file(), loc.line());
        }
        console.write_str("\r\nhalted.\r\n");
        loop {
            // SAFETY: wfi halts the core until interrupt; safe in panic.
            unsafe { asm!("wfi", options(nomem, nostack)) };
        }
    }

    /// Write `file:line` without pulling in full fmt machinery.
    fn write_file_line(console: &uart::Pl011, file: &str, line: u32) {
        console.write_str(file);
        console.write_str(":");
        console.write_u32(line);
    }
}

#[cfg(not(target_arch = "aarch64"))]
fn main() {
    println!("trellis-qemu is an aarch64-unknown-none target; nothing to run here.");
}
