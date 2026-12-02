//! PL011 UART driver for the QEMU `virt` machine.
//!
//! Register map per the ARM PrimeCell UART (PL011) TRM. All access is
//! volatile MMIO — every `unsafe` block carries its SAFETY justification
//! per guide.md.

/// PL011 UART base address on QEMU `virt`.
const PL011_BASE: usize = 0x0900_0000;

// Register offsets.
const UARTDR: usize = 0x000; // data register
const UARTFR: usize = 0x018; // flag register
const UARTIBRD: usize = 0x024; // integer baud rate divisor
const UARTFBRD: usize = 0x028; // fractional baud rate divisor
const UARTLCR_H: usize = 0x02C; // line control
const UARTCR: usize = 0x030; // control

// UARTFR bits.
const FR_TXFF: u32 = 1 << 5; // transmit FIFO full

// UARTLCR_H bits.
const LCR_H_WLEN_8BIT: u32 = 0b11 << 5; // 8-bit word length

// UARTCR bits.
const CR_UARTEN: u32 = 1 << 0; // UART enable
const CR_TXE: u32 = 1 << 8; // transmit enable
const CR_RXE: u32 = 1 << 9; // receive enable

/// Kernel output sink — the console *is* the UART resource's write path.
impl trellis_kernel::Output for Pl011 {
    fn write_str(&mut self, s: &str) {
        Pl011::write_str(self, s);
    }
}

/// PL011 console. Zero-sized handle — all state lives in hardware.
pub struct Pl011 {
    base: usize,
}

impl Pl011 {
    /// Console at the QEMU virt PL011 base address.
    pub const fn new() -> Self {
        Self { base: PL011_BASE }
    }

    #[inline]
    fn reg(&self, offset: usize) -> *mut u32 {
        (self.base + offset) as *mut u32
    }

    /// Enable the UART: 8N1, TX+RX on. Baud divisor left at reset values —
    /// QEMU's PL011 model does not gate output on baud rate.
    pub fn init(&self) {
        // SAFETY: PL011 is memory-mapped at a fixed architectural address
        // on QEMU virt; writes to these registers are the defined way to
        // configure the device. No concurrent access exists yet (single
        // core, pre-scheduler).
        unsafe {
            self.reg(UARTIBRD).write_volatile(0x0000_0001);
            self.reg(UARTFBRD).write_volatile(0x0000_0000);
            self.reg(UARTLCR_H).write_volatile(LCR_H_WLEN_8BIT);
            self.reg(UARTCR).write_volatile(CR_UARTEN | CR_TXE | CR_RXE);
        }
    }

    /// Blocking single-character transmit.
    pub fn putc(&self, byte: u8) {
        // SAFETY: same MMIO invariant as `init`; polling FR then writing
        // DR is the architecturally defined transmit sequence.
        unsafe {
            while self.reg(UARTFR).read_volatile() & FR_TXFF != 0 {}
            self.reg(UARTDR).write_volatile(byte as u32);
        }
    }

    /// Write a byte slice, translating `\n` to CRLF for terminal display.
    pub fn write_bytes(&self, bytes: &[u8]) {
        for &b in bytes {
            if b == b'\n' {
                self.putc(b'\r');
            }
            self.putc(b);
        }
    }

    /// Write a `&str`.
    pub fn write_str(&self, s: &str) {
        self.write_bytes(s.as_bytes());
    }

    /// Write a `u32` as decimal.
    pub fn write_u32(&self, mut n: u32) {
        let mut buf = [0u8; 10];
        let mut i = buf.len();
        if n == 0 {
            self.putc(b'0');
            return;
        }
        while n > 0 {
            i -= 1;
            buf[i] = b'0' + (n % 10) as u8;
            n /= 10;
        }
        self.write_bytes(&buf[i..]);
    }
}
