//! Trellis OS kernel — boot, panic handling, UART, resource registry.
//!
//! Phase 0 scope: bare-metal skeleton, UART output, resource registry.
//! All resource vocabulary lives in `resource-core`; this crate wires it
//! to hardware. `unsafe` is quarantined to HAL/driver boundaries per
//! guide.md.

#![no_std]

pub mod kernel;
pub mod log;
pub mod manifest;
pub mod time;

pub use kernel::Kernel;

/// Byte sink the kernel logs and console output through.
///
/// Implemented by board/HAL code (PL011 on QEMU, UART0 on RP2040).
pub trait Output {
    fn write_str(&mut self, s: &str);
}

/// Wall-clock source — seconds since the Unix epoch.
///
/// Implemented by board/HAL code (PL031 RTC on QEMU). Boards without a
/// clock simply never call `Kernel::set_clock`: log lines keep the
/// untimestamped format and grants record `issued_at = 0`.
pub trait Clock {
    fn now(&self) -> u64;
}
