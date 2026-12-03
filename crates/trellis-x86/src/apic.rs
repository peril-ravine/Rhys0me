//! Local APIC + I/O APIC bring-up — the project's first interrupt
//! controllers (P3-1, ADR 0006).
//!
//! xAPIC mode only (no x2APIC): QEMU q35 and the MBP both run xAPIC.
//! The LAPIC lives at a firmware-assigned MMIO page (MADT override or
//! the 0xFEE0_0000 default); the IOAPIC routes GSIs to vectors. We only
//! route the GSIs our input devices actually assert — every other line
//! stays masked in the IOAPIC so undrained devices (virtio-blk polls,
//! virtio-net) can't storm us.
//!
//! IRQ delivery: device INTx → IOAPIC → LAPIC → vector 0x30 (single
//! vector for all routed GSIs — the handler drains every input
//! device, so it doesn't need to know which line fired). LAPIC EOI
//! follows the drain ack.

use crate::acpi::MadtInfo;
use core::ptr::{read_volatile, write_volatile};

/// IRQ vector for all routed device interrupts.
pub const IRQ_VECTOR: u8 = 0x30;
/// LAPIC spurious-interrupt vector (needs an IDT gate that just
/// returns — spurious IRQs are not real and must not be EOI'd).
pub const SPURIOUS_VECTOR: u8 = 0xFF;

static mut LAPIC: u64 = 0;
static mut IOAPIC: u64 = 0;
static mut IOAPIC_GSI_BASE: u32 = 0;

// LAPIC register offsets (xAPIC, 4 KiB page).
const LAPIC_SVR: usize = 0xF0; // Spurious Vector Register
const LAPIC_TPR: usize = 0x80; // Task Priority
const LAPIC_EOI: usize = 0xB0; // End Of Interrupt

// IOAPIC register window.
const IOAPIC_IOREGSEL: u64 = 0x00;
const IOAPIC_IOWIN: u64 = 0x10;
const IOAPIC_REG_VERSION: u8 = 0x01;

/// RTE (Redirection Table Entry) index for GSI `g`.
fn rte_index(g: u32) -> u8 {
    // RTEs are 64-bit, two 32-bit IO regs each: even=low, odd=high.
    // Index into IOREGSEL is 0x10 + 2*(g - gsi_base).
    let rel = g.wrapping_sub(unsafe { IOAPIC_GSI_BASE });
    (0x10 + rel * 2) as u8
}

fn lapic_write(off: usize, val: u32) {
    // SAFETY: LAPIC set by init; MMIO write.
    unsafe { write_volatile((LAPIC + off as u64) as *mut u32, val) };
}

fn ioapic_read(idx: u8) -> u32 {
    // SAFETY: IOAPIC set by init; register-window protocol.
    unsafe {
        write_volatile((IOAPIC + IOAPIC_IOREGSEL) as *mut u32, idx as u32);
        read_volatile((IOAPIC + IOAPIC_IOWIN) as *const u32)
    }
}

fn ioapic_write(idx: u8, val: u32) {
    // SAFETY: IOAPIC set by init; register-window protocol.
    unsafe {
        write_volatile((IOAPIC + IOAPIC_IOREGSEL) as *mut u32, idx as u32);
        write_volatile((IOAPIC + IOAPIC_IOWIN) as *mut u32, val);
    }
}

/// Install the APICs and route `gsis` (absolute GSI numbers) to
/// IRQ_VECTOR. Call AFTER page tables map the MMIO pages — init
/// does that itself via `paging::map_range`.
pub fn init(madt: &MadtInfo, gsis: &[u32]) {
    // SAFETY: single-threaded boot path; statics written once.
    unsafe {
        LAPIC = madt.lapic_base;
        IOAPIC = madt.ioapic_base;
        IOAPIC_GSI_BASE = madt.ioapic_gsi_base;
    }
    // APIC MMIO lives outside the UEFI memory map's usable regions —
    // map explicitly, uncached (same lesson as ECAM/GOP fb).
    crate::paging::map_range(madt.lapic_base & !0xFFF, 0x1000, false);
    crate::paging::map_range(madt.ioapic_base & !0xFFF, 0x1000, false);

    // LAPIC: spurious vector 0xFF, enabled; TPR=0 accepts all.
    lapic_write(LAPIC_SVR, 0x100 | SPURIOUS_VECTOR as u32);
    lapic_write(LAPIC_TPR, 0);

    // IOAPIC: route each requested GSI → IRQ_VECTOR, physical
    // delivery to the BSP, fixed delivery, active-low level
    // (PCI INTx semantics — our only routed devices are PCI).
    for &g in gsis {
        let idx = rte_index(g);
        // RTE low dword: vector | deliv=fixed(0) | dest_mode=phys(0)
        //   | polarity=active-low(1)<<13 | trigger=level(1)<<14 |
        //   mask=0 (unmasked) — bit15 stays 0.
        let lo = IRQ_VECTOR as u32 | (1 << 13) | (1 << 14);
        // RTE high dword: destination APIC id in bits 63:56 →
        // (id << 24) of the high word.
        let hi = (madt.bsp_apic_id as u32) << 24;
        ioapic_write(idx, lo);
        ioapic_write(idx + 1, hi);
    }
}

/// EOI the highest in-service interrupt — call at the end of every
/// IRQ_VECTOR dispatch.
pub fn eoi() {
    lapic_write(LAPIC_EOI, 0);
}

/// Mask all IOAPIC redirection entries — defensive cleanup path.
#[allow(dead_code)]
pub fn mask_all() {
    // IOAPIC version reg tells the max GSI; mask 0..=max.
    let ver = ioapic_read(IOAPIC_REG_VERSION);
    let max_gsi = ((ver >> 16) & 0xFF) + unsafe { IOAPIC_GSI_BASE };
    for g in unsafe { IOAPIC_GSI_BASE }..=max_gsi {
        let idx = rte_index(g);
        let lo = ioapic_read(idx) | (1 << 15); // set mask bit
        ioapic_write(idx, lo);
    }
}
