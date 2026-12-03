//! 16550 UART on COM1 (0x3F8) — the x86-64 `uart0` catalog device.
//!
//! Real-hardware serial: QEMU `-serial stdio` lands here, and it is
//! also the bring-up console path on machines without debugcon.
//! Write-only for now — RX polling arrives with the health-monitor
//! pattern from P1-4 when a second UART exists.

use core::arch::asm;
use trellis_kernel::Output;

const UART_BASE: usize = 0x3F8;

// 16550 register offsets.
const RBR_THR_DLL: usize = 0;
const IER_DLH: usize = 1;
const IIR_FCR: usize = 2;
const LCR: usize = 3;
const LSR: usize = 5;

/// LSR bits.
const LSR_THRE: u8 = 0x20;

/// Initialize COM1: 8N1, FIFO on, interrupts off, DLAB sequence.
/// Idempotent — safe to call once at boot.
pub fn init() {
    // SAFETY: 0x3F8 is the standard COM1 window; port I/O is valid in
    // UEFI/ring-0 context. QEMU and real UARTs both tolerate this init.
    unsafe {
        // Disable interrupts.
        outb(IER_DLH, 0x00);
        // DLAB on → set divisor 1 (115200 baud).
        outb(LCR, 0x80);
        outb(RBR_THR_DLL, 0x01);
        outb(IER_DLH, 0x00);
        // 8N1, DLAB off.
        outb(LCR, 0x03);
        // FIFO enable + reset.
        outb(IIR_FCR, 0xC7);
    }
}

unsafe fn inb(off: usize) -> u8 {
    let port = (UART_BASE + off) as u16;
    let v: u8;
    // SAFETY: caller guarantees UART_BASE+off is a valid UART register.
    asm!("in al, dx", out("al") v, in("dx") port, options(nomem, nostack));
    v
}

unsafe fn outb(off: usize, v: u8) {
    let port = (UART_BASE + off) as u16;
    // SAFETY: caller guarantees UART_BASE+off is a valid UART register.
    asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack));
}

/// Blocking single-byte transmit.
pub fn write_byte(b: u8) {
    // Wait for THR empty (with a bounded spin — a dead UART would
    // otherwise hang the kernel; 16550s drain in µs).
    for _ in 0..1_000_000 {
        // SAFETY: LSR is a read-only status register.
        if unsafe { inb(LSR) } & LSR_THRE != 0 {
            break;
        }
        core::hint::spin_loop();
    }
    // SAFETY: THR write.
    unsafe { outb(RBR_THR_DLL, b) };
}

/// `Output` impl for anything that wants COM1 as its sink.
pub struct Uart16550;

impl Output for Uart16550 {
    fn write_str(&mut self, s: &str) {
        for &b in s.as_bytes() {
            write_byte(b);
        }
    }
}
