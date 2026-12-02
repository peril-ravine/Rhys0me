//! `virtio_drivers::Hal` implementation for QEMU `virt` (aarch64).
//!
//! The kernel runs with the MMU off on QEMU's identity-mapped DRAM, so
//! physical == virtual addresses throughout — `share`/`mmio_phys_to_virt`
//! are identity mappings, and DMA memory is a bump-allocated arena carved
//! from a static buffer. `dma_dealloc` is a deliberate no-op: queue
//! allocations are one-time and never freed (documented Phase 1 tradeoff).

use core::ptr::NonNull;
use core::sync::atomic::{AtomicUsize, Ordering};
use virtio_drivers::{BufferDirection, Hal, PhysAddr};

/// virtio PAGE_SIZE (4 KiB) — must match `virtio_drivers::PAGE_SIZE`.
const PAGE: usize = 0x1000;
/// DMA arena size — virtio queues + request buffers are a few pages.
const ARENA_SIZE: usize = 1024 * 1024;

/// Page-aligned static DMA arena. `static mut` access is quarantined to
/// the `unsafe` blocks below with SAFETY comments (single-core, no
/// preemption — critical sections unnecessary in Phase 1).
#[repr(align(4096))]
struct Arena([u8; ARENA_SIZE]);

static mut ARENA: Arena = Arena([0; ARENA_SIZE]);
static NEXT: AtomicUsize = AtomicUsize::new(0);

/// QEMU virt HAL — zero-sized; all state is the static arena.
pub struct QemuHal;

unsafe impl Hal for QemuHal {
    fn dma_alloc(pages: usize, _direction: BufferDirection) -> (PhysAddr, NonNull<u8>) {
        let size = pages * PAGE;
        let offset = NEXT.fetch_add(size, Ordering::Relaxed);
        if offset + size > ARENA_SIZE {
            return (0, NonNull::dangling());
        }
        // SAFETY: `offset + size <= ARENA_SIZE` checked above; the arena
        // is 'static, 4096-aligned, and `offset` stays page-aligned
        // because every allocation is a multiple of PAGE. No other
        // reference aliases this range — bump allocations are unique.
        // `addr_of_mut!` avoids creating a reference to the static mut.
        // SAFETY: `addr_of_mut!` yields a raw pointer without creating
        // a reference; the arena is 'static and exclusively owned by
        // this allocator (single-core, bump-only).
        let base = unsafe { core::ptr::addr_of_mut!(ARENA.0) }.cast::<u8>();
        let ptr = unsafe { base.add(offset) };
        // SAFETY: same range proof as above; zeroing `size` bytes that
        // are inside the arena.
        unsafe { core::ptr::write_bytes(ptr, 0, size) };
        // SAFETY: ptr is non-null, aligned, and valid for `size` bytes.
        (ptr as PhysAddr, unsafe { NonNull::new_unchecked(ptr) })
    }

    /// No-op: arena memory is never reclaimed. One-time queue allocations
    /// make leaks impossible in practice for Phase 1.
    ///
    /// # Safety
    /// Contract honored trivially — nothing is deallocated.
    unsafe fn dma_dealloc(_paddr: PhysAddr, _vaddr: NonNull<u8>, _pages: usize) -> i32 {
        0
    }

    /// Identity map: MMU is off, physical addresses are directly
    /// dereferenceable.
    ///
    /// # Safety
    /// Caller guarantees `paddr`/`size` describe a valid MMIO region;
    /// on QEMU virt that region is memory-mapped at its physical
    /// address.
    unsafe fn mmio_phys_to_virt(paddr: PhysAddr, _size: usize) -> NonNull<u8> {
        // SAFETY: identity-mapped machine — paddr is a valid virtual
        // address for the MMIO region the caller described.
        unsafe { NonNull::new_unchecked(paddr as *mut u8) }
    }

    /// Identity share: the buffer's virtual address IS its physical
    /// address (MMU off). Callers must pass RAM buffers — stack/static —
    /// never MMIO.
    ///
    /// # Safety
    /// Caller guarantees `buffer` is valid RAM not concurrently accessed.
    unsafe fn share(buffer: NonNull<[u8]>, _direction: BufferDirection) -> PhysAddr {
        buffer.as_ptr() as *mut u8 as PhysAddr
    }

    /// No-op: identity mapping means nothing was remapped.
    ///
    /// # Safety
    /// `paddr`/`buffer` must match a prior `share` call — trivially true
    /// since share did nothing.
    unsafe fn unshare(_paddr: PhysAddr, _buffer: NonNull<[u8]>, _direction: BufferDirection) {}
}
