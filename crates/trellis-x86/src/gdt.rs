//! GDT + TSS for ring-3 transitions (P2-2).
//!
//! Layout (8-byte entries unless noted):
//!   0x00 null
//!   0x08 kernel code64 (DPL0, L=1)
//!   0x10 kernel data  (DPL0)
//!   0x18 user data    (DPL3)
//!   0x20 user code64  (DPL3, L=1)
//!   0x28 TSS descriptor (16 bytes, occupies 0x28–0x37)
//!
//! Ring-3 software uses `cs = 0x23`, `ss/ds = 0x1b` (selector | RPL3).
//! `TSS.rsp0` is the syscall/fault stack — every ring3→ring0 interrupt
//! gate lands there with the iret frame already pushed.

use crate::idt;
use core::arch::{asm, global_asm};

pub const KERNEL_CS: u16 = 0x08;
pub const KERNEL_DS: u16 = 0x10;
pub const USER_CS_RPL3: u16 = 0x23;
pub const USER_DS_RPL3: u16 = 0x1b;
const TR: u16 = 0x28;

// GDT entry encoders — 64-bit flat segments, base 0.
fn code64(dpl: u8) -> u64 {
    // access: P=1 S=1 type=1010(exec/read) DPL=dpl ; flags: G=1 L=1
    seg(0x9A | ((dpl as u64) << 5), 0xA)
}
fn data(dpl: u8) -> u64 {
    // access: P=1 S=1 type=0010(RW) DPL=dpl ; flags: G=1
    seg(0x92 | ((dpl as u64) << 5), 0xC)
}
fn seg(access: u64, flags: u64) -> u64 {
    // limit=0xFFFFF (4 GiB with G=1), base=0
    0xFFFF | (access << 40) | ((flags << 4) << 48)
}

/// 64-bit TSS descriptor pair (system segment, type=1001 available).
fn tss_desc(base: u64) -> (u64, u64) {
    let access = 0x89u64; // P=1, DPL=0, type=available-64-bit-TSS
    let limit = 103u64; // sizeof(Tss)-1
    let lo = (limit & 0xFFFF)
        | ((base & 0xFFFF) << 16)
        | (((base >> 16) & 0xFF) << 32)
        | (access << 40)
        | (((limit >> 16) & 0xF) << 48)
        | (((base >> 24) & 0xFF) << 56);
    let hi = (base >> 32) & 0xFFFF_FFFF;
    (lo, hi)
}

/// Minimal 64-bit TSS — only `rsp0` (ring3→ring0 stack) is used.
#[repr(C, packed)]
pub struct Tss {
    _reserved0: u32,
    pub rsp0: u64,
    pub rsp1: u64,
    pub rsp2: u64,
    _reserved1: u64,
    _ist: [u64; 7],
    _reserved2: u64,
    _reserved3: u16,
    pub iomap_base: u16,
}

// lgdt operand is 10 bytes: u16 limit + u64 base, NO padding.
#[repr(C, packed)]
struct GdtPtr {
    limit: u16,
    base: u64,
}

// GDT: 5 segment entries + 2 TSS descriptor slots.
static mut GDT: [u64; 8] = [0; 8];

static mut TSS: Tss = Tss {
    _reserved0: 0,
    rsp0: 0,
    rsp1: 0,
    rsp2: 0,
    _reserved1: 0,
    _ist: [0; 7],
    _reserved2: 0,
    _reserved3: 0,
    iomap_base: core::mem::size_of::<Tss>() as u16,
};

/// Build GDT+TSS and load them. Must run after paging (tables must be
/// active so `ltr`/`lgdt` see final addresses — identity map makes
/// phys==virt anyway) and before `idt::init` uses `rsp0`.
pub unsafe fn init() {
    // SAFETY: boot-time single-threaded setup; all statics are ours.
    unsafe {
        let tss_addr = &raw mut TSS as u64;
        let (tss_lo, tss_hi) = tss_desc(tss_addr);
        GDT = [
            0,
            code64(0), // 0x08 kernel code
            data(0),   // 0x10 kernel data
            data(3),   // 0x18 user data
            code64(3), // 0x20 user code
            tss_lo,    // 0x28 TSS (lo)
            tss_hi,    // 0x30 TSS (hi)
            0,
        ];
        TSS.rsp0 = idt::syscall_stack_top();

        let ptr = GdtPtr {
            limit: (core::mem::size_of::<[u64; 8]>() - 1) as u16,
            base: core::ptr::addr_of!(GDT).cast::<u64>() as u64,
        };
        asm!(
            "lgdt [{ptr}]",
            "mov ds, ax",
            "mov es, ax",
            "mov ss, ax",
            "mov ax, cx",
            "ltr ax",
            ptr = in(reg) &ptr,
            in("ax") KERNEL_DS,
            in("cx") TR,
            options(nostack, preserves_flags),
        );

        // Reload CS with a far return — see gdt_reload_cs. UEFI leaves
        // CS at its own selector (0x38 on OVMF); lgdt swaps the table
        // but CS keeps the stale selector, which now indexes our null
        // descriptor. Execution survives on the cached hidden
        // descriptor, but interrupt/iret frames push the bogus
        // selector and #GP on return.
        unsafe { gdt_reload_cs() };
    }
}

extern "C" {
    /// Far-return through CS=0x08 to force a CS reload after lgdt.
    /// Naked: it must see the call-site stack and `ret` back normally.
    fn gdt_reload_cs();
}

global_asm!(
    ".globl gdt_reload_cs",
    "gdt_reload_cs:",
    // retf pops rip then cs — push cs first, rip on top. REX.W
    // (0x48) forces the 64-bit operand size so it pops 8-byte rip+cs;
    // a bare retf (0xcb) defaults to 32-bit and corrupts the stack.
    "  push 0x8",
    "  lea rax, [rip + 1f]",
    "  push rax",
    "  .byte 0x48, 0xcb",
    "1:",
    "  ret",
);

/// Install an IST stack top into the TSS (`_ist[idx]`, 0-based —
/// IDT gate `ist` field N uses `_ist[N-1]`). Called by idt::init,
/// which runs after gdt::init.
pub fn set_ist(idx: usize, top: u64) {
    debug_assert!(idx < 7);
    // SAFETY: single-threaded boot; idx bounds-checked above.
    unsafe { TSS._ist[idx] = top };
}
