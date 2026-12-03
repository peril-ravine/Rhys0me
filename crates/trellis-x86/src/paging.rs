//! Kernel page tables — built from scratch after `ExitBootServices`
//! (ADR 0005: per-process address spaces staged pragmatically — one
//! shared kernel half today, `U/S`-split pages for ring 3).
//!
//! Layout: 4-level x86-64 paging, **identity map** (VA == PA) for the
//! whole firmware memory map — every `CONVENTIONAL`/`LOADER_*`/ACPI
//! region writable, MMIO uncached. All pages start supervisor-only;
//! `set_user` flips `U/S` on the specific pages a ring-3 process owns.
//! No NX yet — `EFER.NXE` stays clear until a use case needs it.

use crate::{memmap, pmm};
use core::arch::asm;

/// Root of our page tables — kept so `map_range` can extend the map
/// after the CR3 switch (e.g. the PCIe ECAM window, which firmware
/// memory maps don't always describe).
static mut PML4: u64 = 0;

// PTE/PDE/PDPTE/PML4E flag bits.
const P: u64 = 1 << 0; // present
const RW: u64 = 1 << 1; // writable
const US: u64 = 1 << 2; // user accessible
const PWT: u64 = 1 << 3;
const PCD: u64 = 1 << 4;
const A: u64 = 1 << 5; // accessed
const D: u64 = 1 << 6; // dirty

/// UEFI `MemoryType` discriminants that should be cached WB; anything
/// else (MMIO, reserved, port space) maps uncached via PCD|PWT.
fn is_cacheable(ty: u32) -> bool {
    matches!(
        ty,
        1 | 2 | 3 | 4 | 5 | 6 | 7 | 9 | 10 | 14 // LOADER..PERSISTENT_MEMORY
    )
}

fn entry_addr(entry: u64) -> u64 {
    entry & !0xFFF
}

/// Get-or-create the next-level table page for `table_phys` at index
/// `idx`. Returns the physical address of the child table.
fn child_table(table_phys: u64, idx: usize) -> u64 {
    // SAFETY: table_phys is a page we allocated and zeroed; the entry
    // slot is in-bounds by the caller's index math (< 512).
    let entry = unsafe { &mut *(table_phys as *mut u64).add(idx) };
    if *entry & P == 0 {
        let child = pmm::alloc_zeroed().expect("paging: out of memory building page tables");
        *entry = child | P | RW | A | D;
    }
    entry_addr(*entry)
}

/// Map one 4 KiB page `phys` (== vaddr, identity) with the given flags.
fn map_page(pml4: u64, phys: u64, flags: u64) {
    let pml4_i = ((phys >> 39) & 0x1FF) as usize;
    let pdpt_i = ((phys >> 30) & 0x1FF) as usize;
    let pd_i = ((phys >> 21) & 0x1FF) as usize;
    let pt_i = ((phys >> 12) & 0x1FF) as usize;

    let pdpt = child_table(pml4, pml4_i);
    let pd = child_table(pdpt, pdpt_i);
    let pt = child_table(pd, pd_i);
    // SAFETY: pt is a fresh table page; pt_i < 512 by construction.
    let pte = unsafe { &mut *(pt as *mut u64).add(pt_i) };
    *pte = (phys & !0xFFF) | P | RW | A | D | flags;
}

/// Flip `U/S` on the page containing `vaddr` (identity → phys == vaddr).
/// Used to hand specific pages to ring 3.
pub fn set_user(vaddr: u64) {
    let pml4_i = ((vaddr >> 39) & 0x1FF) as usize;
    let pdpt_i = ((vaddr >> 30) & 0x1FF) as usize;
    let pd_i = ((vaddr >> 21) & 0x1FF) as usize;
    let pt_i = ((vaddr >> 12) & 0x1FF) as usize;

    // SAFETY: tables were built by init() and are stable; walk is
    // read-then-write on entries we own. U/S must be set at EVERY
    // level — a supervisor bit anywhere in the chain makes the whole
    // subtree supervisor-only regardless of the leaf PTE.
    unsafe {
        let pml4 = Cr3::load() as *mut u64;
        let e = pml4.add(pml4_i);
        if *e & P == 0 {
            return;
        }
        *e |= US;
        let pdpt = entry_addr(*e) as *mut u64;
        let e = pdpt.add(pdpt_i);
        if *e & P == 0 {
            return;
        }
        *e |= US;
        let pd = entry_addr(*e) as *mut u64;
        let e = pd.add(pd_i);
        if *e & P == 0 {
            return;
        }
        *e |= US;
        let pt = entry_addr(*e) as *mut u64;
        let pte = pt.add(pt_i);
        if *pte & P != 0 {
            *pte |= US;
            asm!("invlpg [{}]", in(reg) vaddr, options(nostack, preserves_flags));
        }
    }
}

/// Root of the current page tables (our own, post-switch).
struct Cr3;
impl Cr3 {
    fn load() -> u64 {
        let v: u64;
        // SAFETY: mov from cr3 is always valid in ring 0.
        unsafe { asm!("mov {}, cr3", out(reg) v, options(nomem, nostack, preserves_flags)) };
        v
    }
}

/// Build the full identity map from the stored firmware memory map
/// and switch CR3. Everything the kernel touches must be covered —
/// that includes LOADER_* (kernel image), ACPI, and all MMIO windows.
pub fn init_and_switch() {
    let pml4 = pmm::alloc_zeroed().expect("paging: out of memory for PML4");

    for r in memmap::regions() {
        // Map every descriptor — including UNUSABLE: the firmware's
        // own stack can legitimately live in a region it marked
        // unusable-for-OS, and an unmapped stack = instant #PF.
        if r.pages == 0 {
            continue;
        }
        let cache = if is_cacheable(r.ty) { 0 } else { PWT | PCD };
        let begin = r.phys & !0xFFF;
        let end = r.phys + r.pages * 4096;
        let mut p = begin;
        while p < end {
            map_page(pml4, p, cache);
            p += 4096;
        }
    }

    // Remember the root for post-switch map_range calls.
    // SAFETY: single-threaded boot path.
    unsafe { PML4 = pml4 };

    // Switch to our tables. UEFI's are abandoned but their memory
    // stays mapped — nothing we use disappears.
    // SAFETY: tables are complete and self-consistent; the switch is
    // a single privileged instruction with no memory access in flight.
    unsafe {
        asm!("mov cr3, {}", in(reg) pml4, options(nostack, preserves_flags));
    }
}

/// Map `[base, base+len)` after the initial build — for apertures the
/// firmware map doesn't cover (PCIe ECAM). `cacheable=false` maps
/// uncached, which MMIO requires.
pub fn map_range(base: u64, len: u64, cacheable: bool) {
    let flags = if cacheable { 0 } else { PWT | PCD };
    // SAFETY: PML4 was stored by init_and_switch; map_page only
    // touches table pages allocated from the pmm.
    unsafe {
        let pml4 = PML4;
        let mut p = base & !0xFFF;
        let end = base + len;
        while p < end {
            map_page(pml4, p, flags);
            p += 4096;
        }
    }
}
