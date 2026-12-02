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

        let mut kernel = Kernel::new(&mut console);
        kernel.log(Level::Info, "Trellis OS — Zen Zero");
        kernel.log(Level::Info, "Phase 0 QEMU bring-up (aarch64 virt)");
        kernel.log(Level::Info, "resource registry online");

        // The console UART becomes the first catalog resource: a Device
        // offering Write, Nominal trust, kernel-owned.
        let write_only = CapabilitySet::EMPTY.with(Capability::Write);
        let uart_id = match kernel.register(
            ResourceType::Device,
            write_only,
            TrustLevel::Nominal,
            PresenceState::Present,
            ResourceId::INVALID,
        ) {
            Ok(id) => id,
            Err(_) => halt(&mut kernel, "fatal: uart resource registration failed"),
        };
        kernel.log(Level::Info, "resource registered: uart0 (device, nominal)");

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
            Err(_) => halt(&mut kernel, "fatal: client resource registration failed"),
        };

        // Unauthorized write attempt — must fail and log the resource's
        // trust level (accountability principle).
        let _ = kernel.authorize(client, uart_id, Capability::Write);

        // Kernel grants the client write access over the UART.
        if kernel
            .grant(ResourceId::INVALID, client, uart_id, write_only)
            .is_err()
        {
            halt(&mut kernel, "fatal: grant failed");
        }
        kernel.log(Level::Info, "grant recorded: uart-client -> uart0 write");

        // Now the same operation succeeds.
        match kernel.authorize(client, uart_id, Capability::Write) {
            Ok(()) => kernel.log(Level::Info, "uart-client authorized: write ok"),
            Err(_) => kernel.log(Level::Error, "unexpected: authorized write denied"),
        }

        kernel.log(Level::Info, "kernel idle");
        loop {
            // SAFETY: wfe is always safe; just halts until an event.
            unsafe { asm!("wfe", options(nomem, nostack)) };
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
