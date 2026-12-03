//! `virtio_drivers::Hal` implementation for x86-64 UEFI.
//!
//! UEFI maps all of DRAM identity-style (physical == virtual) and its
//! page tables survive `ExitBootServices`, so `share` /
//! `mmio_phys_to_virt` are identity mappings. DMA buffers come from a
//! static bump-allocated arena — same pattern as the aarch64 target —
//! because boot-services allocation is gone by the time drivers probe.

use core::ptr::NonNull;
use core::sync::atomic::{AtomicUsize, Ordering};
use virtio_drivers::{BufferDirection, Hal, PhysAddr};

/// virtio PAGE_SIZE (4 KiB).
const PAGE: usize = 0x1000;
/// DMA arena — PCI virtqueue pairs + request headers; 1 MiB matches
/// the aarch64 target and is ample for a single blk device.
const ARENA_SIZE: usize = 1024 * 1024;

#[repr(align(4096))]
struct Arena([u8; ARENA_SIZE]);

static mut ARENA: Arena = Arena([0; ARENA_SIZE]);
static NEXT: AtomicUsize = AtomicUsize::new(0);

/// x86-64 UEFI HAL — zero-sized; state is the static arena.
pub struct X86Hal;

unsafe impl Hal for X86Hal {
    fn dma_alloc(pages: usize, _direction: BufferDirection) -> (PhysAddr, NonNull<u8>) {
        let size = pages * PAGE;
        let offset = NEXT.fetch_add(size, Ordering::Relaxed);
        if offset + size > ARENA_SIZE {
            return (0, NonNull::dangling());
        }
        // SAFETY: bounds checked; arena is 'static, 4096-aligned,
        // offset stays page-aligned. Single-core, bump-only — no
        // aliasing. `addr_of_mut!` avoids a reference to static mut.
        let base = unsafe { core::ptr::addr_of_mut!(ARENA.0) }.cast::<u8>();
        let ptr = unsafe { base.add(offset) };
        // SAFETY: `ptr` is non-null and valid for `size` bytes.
        let vaddr = unsafe { NonNull::new_unchecked(ptr) };
        // Identity map: the arena's virtual address IS its physical
        // address — DMA descriptors must carry the real paddr.
        (ptr as usize as PhysAddr, vaddr)
    }

    /// Queue allocations are one-time; freeing is a deliberate no-op
    /// (same tradeoff as the aarch64 target — document in P2-2 when a
    /// real page allocator lands).
    unsafe fn dma_dealloc(_paddr: PhysAddr, _vaddr: NonNull<u8>, _pages: usize) -> i32 {
        0
    }

    /// Identity map — UEFI virtual == physical for all RAM/ROM.
    unsafe fn mmio_phys_to_virt(paddr: PhysAddr, _size: usize) -> NonNull<u8> {
        // SAFETY: paddr comes from firmware-assigned BARs or the ECAM
        // window; UEFI identity-maps the whole address space.
        unsafe { NonNull::new_unchecked(paddr as *mut u8) }
    }

    /// Identity share — the buffer's virtual address equals its
    /// physical address, so DMA can use it directly.
    unsafe fn share(buffer: NonNull<[u8]>, _direction: BufferDirection) -> PhysAddr {
        buffer.as_ptr().cast::<u8>() as usize as PhysAddr
    }

    unsafe fn unshare(_paddr: PhysAddr, _buffer: NonNull<[u8]>, _direction: BufferDirection) {}
}
