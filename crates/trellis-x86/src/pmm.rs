//! 4 KiB page-frame allocator over UEFI `CONVENTIONAL` memory.
//!
//! Bitmap over `[1 MiB, 4 GiB)` — the low 1 MiB stays reserved for
//! firmware/boot leftovers, and everything above 4 GiB is out of scope
//! until a target needs it (the Flex 5 will; QEMU's 512 MiB VM won't).
//! Kernel image pages are `LOADER_*`, never `CONVENTIONAL`, so they
//! can never be handed out.

use crate::memmap;

const PAGE: u64 = 4096;
/// First allocatable address — skip legacy low memory.
const START: u64 = 0x10_0000;
/// Allocator coverage limit.
const LIMIT: u64 = 0x1_0000_0000;

const BITS: usize = ((LIMIT - START) / PAGE) as usize;
const WORDS: usize = BITS / 64;

static mut BITMAP: [u64; WORDS] = [0; WORDS];

fn bit_index(phys: u64) -> Option<usize> {
    if !(START..LIMIT).contains(&phys) || !phys.is_multiple_of(PAGE) {
        return None;
    }
    Some(((phys - START) / PAGE) as usize)
}

// SAFETY for all bitmap accessors: single-threaded kernel, no
// concurrent alloc/free paths exist yet (P2-3 adds locking if needed).
unsafe fn test(i: usize) -> bool {
    (BITMAP[i / 64] >> (i % 64)) & 1 == 1
}
unsafe fn set(i: usize) {
    BITMAP[i / 64] |= 1 << (i % 64);
}
unsafe fn clear(i: usize) {
    BITMAP[i / 64] &= !(1 << (i % 64));
}

/// Build the free map from the stored memory map: everything starts
/// allocated, then `CONVENTIONAL` pages inside `[START, LIMIT)` are
/// freed.
pub fn init() {
    // SAFETY: boot-time init, single-threaded. addr_of_mut! + raw
    // deref avoids references to the mutable static.
    unsafe {
        let bm = &mut *core::ptr::addr_of_mut!(BITMAP);
        for w in bm.iter_mut() {
            *w = u64::MAX;
        }
        for r in memmap::regions() {
            if r.ty != memmap::TY_CONVENTIONAL {
                continue;
            }
            let begin = r.phys.max(START);
            let end = (r.phys + r.pages * PAGE).min(LIMIT);
            let mut p = begin - (begin % PAGE);
            while p < end {
                if let Some(i) = bit_index(p) {
                    clear(i);
                }
                p += PAGE;
            }
        }

        // The live kernel stack may sit in CONVENTIONAL memory the
        // loop above just freed — page-table pages or later kernel
        // allocations must never land on it. Reserve a window around
        // the current rsp (generous: ~9 MiB covers any firmware stack).
        let sp: u64;
        core::arch::asm!("mov {}, rsp", out(reg) sp, options(nomem, nostack, preserves_flags));
        let lo = sp.saturating_sub(0x10_0000) & !0xFFF; // 1 MiB below
        let hi = ((sp + 0x800_000) & !0xFFF).min(LIMIT); // 8 MiB above
        if hi > lo {
            reserve(lo, ((hi - lo) / PAGE) as usize);
        }
    }
}

/// Allocate one 4 KiB page. Returns the physical address (= identity
/// virtual address).
pub fn alloc() -> Option<u64> {
    // SAFETY: single-threaded.
    unsafe {
        let bm = &*core::ptr::addr_of!(BITMAP);
        for (wi, &w) in bm.iter().enumerate() {
            if w == u64::MAX {
                continue;
            }
            for b in 0..64 {
                let i = wi * 64 + b;
                if i >= BITS {
                    return None;
                }
                if !test(i) {
                    set(i);
                    return Some(START + i as u64 * PAGE);
                }
            }
        }
        None
    }
}

/// Allocate one page and zero it — the page-table path wants this.
pub fn alloc_zeroed() -> Option<u64> {
    let p = alloc()?;
    // SAFETY: p is a fresh conventional page we own; writing 4 KiB is
    // in-bounds by construction.
    unsafe { core::ptr::write_bytes(p as *mut u8, 0, PAGE as usize) };
    Some(p)
}

/// Allocate `n` physically contiguous pages (for the user image).
pub fn alloc_contiguous(n: usize) -> Option<u64> {
    if n == 0 || n > BITS {
        return None;
    }
    // SAFETY: single-threaded.
    unsafe {
        'outer: for start in 0..=BITS - n {
            for k in 0..n {
                if test(start + k) {
                    continue 'outer;
                }
            }
            for k in 0..n {
                set(start + k);
            }
            return Some(START + start as u64 * PAGE);
        }
        None
    }
}

/// Mark `pages` pages starting at `phys` as used without handing them
/// out — e.g. reserving the user image's fixed vaddr range.
pub fn reserve(phys: u64, pages: usize) {
    // SAFETY: single-threaded.
    unsafe {
        for k in 0..pages {
            if let Some(i) = bit_index(phys + k as u64 * PAGE) {
                set(i);
            }
        }
    }
}

/// Return a page to the free pool.
#[allow(dead_code)] // P2-3 process teardown will use this
pub fn free(phys: u64) {
    // SAFETY: single-threaded.
    unsafe {
        if let Some(i) = bit_index(phys) {
            clear(i);
        }
    }
}

/// Is this page currently free in the allocator?
#[allow(dead_code)] // diagnostic helper for later milestones
pub fn is_free(phys: u64) -> bool {
    match bit_index(phys) {
        // SAFETY: read-only probe.
        Some(i) => unsafe { !test(i) },
        None => false,
    }
}
