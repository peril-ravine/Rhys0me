//! PL031 RTC driver for the QEMU `virt` machine (ARM PrimeCell PL031).
//!
//! Only RTCDR is needed: the counter free-runs from machine start and
//! needs no init or interrupt setup. QEMU seeds it from the host's
//! realtime clock, so reads are Unix-epoch seconds.

use trellis_kernel::Clock;

/// PL031 base address on QEMU `virt`.
const PL031_BASE: usize = 0x0901_0000;

/// Data Register — current time, seconds since the Unix epoch.
const RTCDR: usize = 0x000;

/// PL031 real-time clock. Zero-sized handle — all state lives in
/// hardware.
pub struct Pl031;

impl Pl031 {
    /// RTC at the QEMU virt PL031 base address.
    pub const fn new() -> Self {
        Self
    }
}

impl Clock for Pl031 {
    /// Read RTCDR — seconds since the Unix epoch (QEMU realtime base).
    fn now(&self) -> u64 {
        // SAFETY: PL031 is memory-mapped at a fixed architectural
        // address on QEMU virt; RTCDR reads are the defined way to get
        // the current time. Single core, no concurrent access.
        let secs = unsafe { ((PL031_BASE + RTCDR) as *const u32).read_volatile() };
        secs as u64
    }
}
