//! Post-`ExitBootServices` memory map — descriptor snapshot for the
//! P2-2 page allocator and page-table builder (ADR 0005).
//!
//! `uefi::boot::exit_boot_services` returns a `MemoryMapOwned` whose
//! buffer we copy out of before it drops; from here on the kernel owns
//! the machine and this table is the authoritative RAM/MMIO map.

use uefi::mem::memory_map::MemoryMap;

/// One firmware memory descriptor, reduced to what the allocator and
/// page-table builder need. `ty` is the raw UEFI `MemoryType`
/// discriminant (CONVENTIONAL = 7, UNUSABLE = 8, MMIO = 11, ...).
#[derive(Clone, Copy)]
pub struct Region {
    pub ty: u32,
    pub phys: u64,
    pub pages: u64,
}

// OVMF produces well over 64 descriptors (every firmware/MMIO hole);
// truncating dropped the high-memory regions — including the kernel
// stack — which page-faulted the moment we switched CR3. Real
// firmware (Insyde/Aptio on the Flex 5) can exceed 256, so keep
// headroom — each entry is 24 bytes.
const MAX_REGIONS: usize = 512;

static mut REGIONS: [Region; MAX_REGIONS] = [Region {
    ty: 0,
    phys: 0,
    pages: 0,
}; MAX_REGIONS];
static mut LEN: usize = 0;

/// Snapshot `map` into the static table. Called once, right after
/// `exit_boot_services`, before the `MemoryMapOwned` is dropped.
pub fn init<M: MemoryMap>(map: &M) {
    // SAFETY: single-threaded boot path; REGIONS/LEN are only touched
    // here and afterwards read via `regions()`.
    unsafe {
        LEN = 0;
        for d in map.entries() {
            if LEN >= MAX_REGIONS {
                break;
            }
            REGIONS[LEN] = Region {
                ty: d.ty.0,
                phys: d.phys_start,
                pages: d.page_count,
            };
            LEN += 1;
        }
    }
}

/// All snapshot regions, in firmware order.
pub fn regions() -> &'static [Region] {
    // SAFETY: LEN is written once in init() before any reader runs;
    // addr_of! avoids creating a reference to the mutable static.
    unsafe { core::slice::from_raw_parts(core::ptr::addr_of!(REGIONS).cast::<Region>(), LEN) }
}

/// UEFI `MemoryType::CONVENTIONAL` discriminant.
pub const TY_CONVENTIONAL: u32 = 7;
