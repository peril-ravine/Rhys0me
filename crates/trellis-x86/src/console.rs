//! Debugcon console — port 0x402 (QEMU `isa-debugcon`).
//!
//! Chosen over the 16550 UART for P2-1 because it needs no hardware
//! handshake and works identically in QEMU and on real firmware
//! debugging paths; the 16550 `uart0` resource is registered separately
//! as a catalog device.

use core::arch::asm;
use trellis_kernel::Output;

/// QEMU isa-debugcon I/O port.
const DEBUGCON_PORT: u16 = 0x402;

/// Write one byte to the debugcon port.
pub fn write_byte(b: u8) {
    // SAFETY: port 0x402 is the QEMU debugcon device; `out` to it is
    // always valid while the machine runs (harmless on real hardware —
    // reads as open bus, writes dropped).
    unsafe { asm!("out dx, al", in("dx") DEBUGCON_PORT, in("al") b, options(nomem, nostack)) };
}

/// `Output` impl for the kernel logger — writes each byte, CR/LF pass
/// through untouched (debugcon treats 0x0a as newline).
pub struct Debugcon;

/// Write a string to ALL kernel consoles (debugcon + COM1 + GOP
/// screen) — used by paths that bypass the `Kernel` logger (gate
/// handlers, user-mode bring-up messages, panic).
pub fn write_hex(v: u64) {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut started = false;
    for i in (0..16).rev() {
        let nib = ((v >> (i * 4)) & 0xF) as usize;
        if nib != 0 || started || i == 0 {
            write_byte(D[nib]);
            started = true;
        }
    }
}

pub fn write_str(s: &str) {
    for &b in s.as_bytes() {
        write_byte(b);
        crate::uart16550::write_byte(b);
    }
    crate::gop::write_str(s);
}

impl Output for Debugcon {
    fn write_str(&mut self, s: &str) {
        for &b in s.as_bytes() {
            write_byte(b);
        }
    }
}

/// Fan-out `Output` — mirrors every line to two sinks. Used so the
/// kernel log lands on both QEMU's debugcon and the real 16550 COM1
/// (the `uart0` catalog device doubles as the physical console path).
pub struct Dual<A: Output, B: Output> {
    pub a: A,
    pub b: B,
}

impl<A: Output, B: Output> Output for Dual<A, B> {
    fn write_str(&mut self, s: &str) {
        self.a.write_str(s);
        self.b.write_str(s);
    }
}

/// Minimal panic reporting — location only, then halt. Mirrors the
/// aarch64 target's behavior; full panic info needs a formatter that
/// pulls in too much for bring-up.
pub fn panic_exit(info: &core::panic::PanicInfo) -> ! {
    let msg = b"TRELLIS-X86 PANIC\n";
    for &b in msg {
        write_byte(b);
    }
    // Force-write: a panic must reach the screen even after the
    // display server muted the kernel text console (P3-2).
    crate::gop::write_str_force("TRELLIS-X86 PANIC\n");
    if let Some(loc) = info.location() {
        let prefix = b"  at ";
        for &b in prefix {
            write_byte(b);
        }
        for &b in loc.file().as_bytes() {
            write_byte(b);
        }
        write_byte(b':');
        // Line/column as decimal — tiny helper, no fmt machinery.
        let mut line = loc.line();
        let mut digits = [0u8; 10];
        let mut i = digits.len();
        loop {
            i -= 1;
            digits[i] = b'0' + (line % 10) as u8;
            line /= 10;
            if line == 0 {
                break;
            }
        }
        for &d in &digits[i..] {
            write_byte(d);
        }
        write_byte(b'\n');
    }
    loop {
        core::hint::spin_loop();
    }
}
