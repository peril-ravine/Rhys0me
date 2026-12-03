//! ACPI MCFG parsing — locate the PCIe ECAM base before
//! `ExitBootServices` (the UEFI config table is only valid during boot
//! services).
//!
//! MCFG is an ACPI table describing PCIe memory-mapped configuration
//! space segments. QEMU q35 exposes one segment covering bus 0–255 at
//! a firmware-assigned base (typically 0xB000_0000); the Flex 5 will
//! have its own — reading MCFG keeps both working with no hardcoding.

use uefi::table::cfg::ACPI2_GUID;

/// Result of parsing MCFG: ECAM base + bus range it covers.
#[derive(Clone, Copy, Debug)]
pub struct EcamRegion {
    /// Physical base of the ECAM memory window.
    pub base: u64,
    /// First PCI bus in this segment.
    pub start_bus: u8,
    /// Last PCI bus in this segment (inclusive).
    pub end_bus: u8,
}

/// Find the ECAM base via the UEFI config table → ACPI2 RSDP → XSDT →
/// "MCFG". Returns `None` when no MCFG table exists (pre-PCIe firmware —
/// not a target for Phase 2).
///
/// Must be called **before** `ExitBootServices`.
pub fn find_ecam() -> Option<EcamRegion> {
    with_acpi2(|xsdt| unsafe { parse_xsdt_mcfg(xsdt as *const u8) }).flatten()
}

/// MADT (ACPI "APIC" table) essentials for interrupt bring-up.
#[derive(Clone, Copy, Debug)]
pub struct MadtInfo {
    /// IOAPIC physical base (typically 0xFEC0_0000).
    pub ioapic_base: u64,
    /// First GSI the IOAPIC covers.
    pub ioapic_gsi_base: u32,
    /// Local APIC physical base (xAPIC, typically 0xFEE0_0000).
    pub lapic_base: u64,
    /// BSP local-APIC id — IOAPIC redirection entries target it.
    pub bsp_apic_id: u8,
    /// Interrupt Source Overrides: ISA IRQ → GSI. Indexed lookup via
    /// `gsi_for_irq`; entries not overridden map IRQ→GSI identically
    /// for IRQs < 16 on PC firmware.
    pub isos: [(u8, u32); 8],
    pub niso: usize,
}

impl MadtInfo {
    /// GSI for an ISA IRQ line (PCI config "interrupt line" values are
    /// ISA IRQs on PC firmware). Applies ISO overrides, else identity.
    pub fn gsi_for_irq(&self, irq: u8) -> u32 {
        for &(src, gsi) in self.isos.iter().take(self.niso) {
            if src == irq {
                return gsi;
            }
        }
        irq as u32
    }
}

/// Locate the ACPI2 RSDP via the UEFI config table, extract the XSDT
/// physical address, and hand it to `f`. The closure MUST run while
/// boot services are active — ACPI table memory can be reclaimed
/// afterwards, so callers parse inside `f`, never retain the
/// pointer.
fn with_acpi2<R>(f: impl Fn(u64) -> R) -> Option<R> {
    // SAFETY: `with_config_table` only runs the closure while boot
    // services are active; the RSDP address is a physical pointer we
    // only read inside the closure.
    uefi::system::with_config_table(|entries| {
        for e in entries {
            if e.guid != ACPI2_GUID {
                continue;
            }
            let rsdp = e.address as *const u8;
            // SAFETY: config-table entries point at firmware-owned
            // tables; the RSDP layout is fixed by the ACPI spec.
            let (sig_ok, xsdt) = unsafe {
                (
                    core::slice::from_raw_parts(rsdp, 8) == b"RSD PTR ",
                    if *rsdp.add(15) >= 2 {
                        (rsdp.add(24) as *const u64).read_unaligned()
                    } else {
                        0
                    },
                )
            };
            if sig_ok && xsdt != 0 {
                // SAFETY: `xsdt` comes from the firmware's RSDP.
                return Some(f(xsdt));
            }
        }
        None
    })
}

/// Find the MADT via XSDT → "APIC". Returns `None` on firmware without
/// an MADT (not a target for x86-64 bring-up).
///
/// Must be called **before** `ExitBootServices`.
pub fn find_madt() -> Option<MadtInfo> {
    with_acpi2(|xsdt| unsafe { parse_xsdt_madt(xsdt as *const u8) }).flatten()
}

/// Walk the XSDT for an "MCFG" entry and parse its first segment.
///
/// # Safety
/// `xsdt` must point at a valid ACPI XSDT (checked signature inside).
unsafe fn parse_xsdt_mcfg(xsdt: *const u8) -> Option<EcamRegion> {
    // XSDT layout: standard 36-byte ACPI header (sig[0..4], length
    // u32 @4, ...), then an array of u64 table pointers starting at
    // offset 36. Entry count = (length - 36) / 8 — XSDT has no count
    // field (unlike what RSDT/XSDT confusion suggests).
    // SAFETY: caller guarantees a valid XSDT pointer from firmware.
    let (sig_ok, length, entries) = unsafe {
        (
            core::slice::from_raw_parts(xsdt, 4) == b"XSDT",
            (xsdt.add(4) as *const u32).read_unaligned() as usize,
            xsdt.add(36) as *const u64,
        )
    };
    if !sig_ok || length < 36 {
        return None;
    }
    let count = (length - 36) / 8;
    for i in 0..count {
        // SAFETY: entries are within the XSDT's declared length; each
        // points at an ACPI table header (sig[0..4], length u32 @4).
        let table = unsafe { (entries.add(i).read_unaligned()) as *const u8 };
        let is_mcfg = unsafe { core::slice::from_raw_parts(table, 4) == b"MCFG" };
        if !is_mcfg {
            continue;
        }
        // MCFG entries are 16 bytes: base u64, seg u16, start_bus u8,
        // end_bus u8, reserved u32. Spec says they follow the 36-byte
        // header — but OVMF/q35 pads to a 44-byte header (observed:
        // table len 60 = 44 + one entry; base 0xE0000000, buses 0–255).
        // Disambiguate by which offset makes (len - off) a multiple of
        // 16, preferring the spec offset.
        let table_len = unsafe { (table.add(4) as *const u32).read_unaligned() } as usize;
        let entries_off = [36usize, 44]
            .into_iter()
            .find(|&off| table_len >= off && (table_len - off).is_multiple_of(16))
            .unwrap_or(36);
        // SAFETY: MCFG layout fixed; first record is what every
        // conforming firmware provides.
        let rec = unsafe { table.add(entries_off) };
        return Some(EcamRegion {
            base: unsafe { (rec as *const u64).read_unaligned() },
            start_bus: unsafe { *rec.add(10) },
            end_bus: unsafe { *rec.add(11) },
        });
    }
    None
}

/// Walk the XSDT for an "APIC" (MADT) entry and extract the pieces
/// interrupt bring-up needs.
///
/// # Safety
/// `xsdt` must point at a valid ACPI XSDT.
unsafe fn parse_xsdt_madt(xsdt: *const u8) -> Option<MadtInfo> {
    // Same XSDT walk as parse_xsdt_mcfg.
    let (sig_ok, length, entries) = unsafe {
        (
            core::slice::from_raw_parts(xsdt, 4) == b"XSDT",
            (xsdt.add(4) as *const u32).read_unaligned() as usize,
            xsdt.add(36) as *const u64,
        )
    };
    if !sig_ok || length < 36 {
        return None;
    }
    let count = (length - 36) / 8;
    for i in 0..count {
        // SAFETY: entries are within the XSDT's declared length.
        let table = unsafe { (entries.add(i).read_unaligned()) as *const u8 };
        if unsafe { core::slice::from_raw_parts(table, 4) } != b"APIC" {
            continue;
        }
        return unsafe { parse_madt(table) };
    }
    None
}

/// Parse a MADT body. Header is 44 bytes (36 std + lapic_addr u32 +
/// flags u32); entries follow: {type u8, length u8}.
///
/// # Safety
/// `madt` must point at a valid MADT (signature checked by caller's
/// XSDT walk context — we re-check cheaply anyway is skipped; the
/// XSDT entry pointed here is firmware-owned).
unsafe fn parse_madt(madt: *const u8) -> Option<MadtInfo> {
    let table_len = unsafe { (madt.add(4) as *const u32).read_unaligned() } as usize;
    // Local APIC address override lives at header offset 36 (u32).
    let mut lapic_base = 0xFEE0_0000u64;
    let mut ioapic_base = 0u64;
    let mut ioapic_gsi_base = 0u32;
    let mut bsp_apic_id = 0u8;
    let mut bsp_found = false;
    let mut isos = [(0u8, 0u32); 8];
    let mut niso = 0usize;

    let mut off = 44usize;
    while off + 2 <= table_len {
        // SAFETY: within declared table length.
        let (etype, elen) = unsafe { (*madt.add(off), *madt.add(off + 1)) };
        if elen < 2 || off + elen as usize > table_len {
            break;
        }
        match etype {
            // Processor Local APIC: {type,len,proc_id,apic_id,flags u32}
            0 => {
                // flags bit0 = enabled; first enabled entry is the BSP
                // on PC firmware (processor 0).
                if !bsp_found && off + 8 <= table_len {
                    // SAFETY: entry fields within table.
                    let enabled = unsafe { (madt.add(off + 4) as *const u32).read_unaligned() & 1 };
                    if enabled != 0 {
                        bsp_apic_id = unsafe { *madt.add(off + 3) };
                        bsp_found = true;
                    }
                }
            }
            // I/O APIC: {type,len,ioapic_id,u8 rsvd,addr u32,gsi_base u32}
            1 => {
                if off + 12 <= table_len {
                    // SAFETY: entry fields within table.
                    ioapic_base =
                        unsafe { (madt.add(off + 4) as *const u32).read_unaligned() } as u64;
                    ioapic_gsi_base = unsafe { (madt.add(off + 8) as *const u32).read_unaligned() };
                }
            }
            // Interrupt Source Override: {type,len,bus u8,src u8,
            // gsi u32,flags u16}
            2 => {
                if off + 10 <= table_len && niso < isos.len() {
                    // SAFETY: entry fields within table.
                    isos[niso] = unsafe {
                        (
                            *madt.add(off + 3),
                            (madt.add(off + 4) as *const u32).read_unaligned(),
                        )
                    };
                    niso += 1;
                }
            }
            // Local APIC Address Override: {type,len,addr u64}
            4 if off + 12 <= table_len => {
                lapic_base = unsafe { (madt.add(off + 4) as *const u64).read_unaligned() };
            }
            _ => {}
        }
        off += elen as usize;
    }

    if ioapic_base == 0 {
        return None;
    }
    Some(MadtInfo {
        ioapic_base,
        ioapic_gsi_base,
        lapic_base,
        bsp_apic_id,
        isos,
        niso,
    })
}
