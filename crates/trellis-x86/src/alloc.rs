//! Minimal `#[global_allocator]` for the x86-64 kernel — page-granular
//! over the pmm (P3-1: `virtio-drivers`' input driver allocates its
//! event buffer with `alloc::boxed::Box`).
//!
//! Every allocation rounds up to whole 4 KiB pages (identity-mapped,
//! so the physical address IS the virtual one). `dealloc` returns the
//! pages to the pmm. Alignments above one page are unsupported —
//! virtio-drivers' allocations are all ≤ 16-byte aligned.

use crate::pmm;
use core::alloc::{GlobalAlloc, Layout};

const PAGE: usize = 4096;

struct PmmAlloc;

// SAFETY: pmm is single-threaded-safe today (bitmap ops are not
// atomic but IRQ handlers never allocate — the only alloc paths are
// driver probe and thread-context code, and IRQ gates clear IF so a
// fault inside an allocation can't recurse into another alloc).
unsafe impl GlobalAlloc for PmmAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > PAGE {
            return core::ptr::null_mut();
        }
        let pages = layout.size().div_ceil(PAGE);
        if pages == 0 {
            return core::ptr::null_mut();
        }
        match pmm::alloc_contiguous(pages) {
            Some(p) => p as *mut u8,
            None => core::ptr::null_mut(),
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let pages = layout.size().div_ceil(PAGE);
        for i in 0..pages {
            pmm::free(ptr as u64 + i as u64 * PAGE as u64);
        }
    }
}

#[global_allocator]
static GLOBAL: PmmAlloc = PmmAlloc;
