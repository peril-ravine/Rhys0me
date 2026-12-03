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
    #[allow(dead_code)] // parsed for completeness; probe scans all buses
    pub start_bus: u8,
    /// Last PCI bus in this segment (inclusive).
    #[allow(dead_code)]
    pub end_bus: u8,
}

/// Find the ECAM base via the UEFI config table → ACPI2 RSDP → XSDT →
/// "MCFG". Returns `None` when no MCFG table exists (pre-PCIe firmware —
/// not a target for Phase 2).
///
/// Must be called **before** `ExitBootServices`.
pub fn find_ecam() -> Option<EcamRegion> {
    // SAFETY: `with_config_table` only runs the closure while boot
    // services are active; the returned value is copied out before
    // returning — no firmware pointers escape.
    uefi::system::with_config_table(|entries| {
        for e in entries {
            if e.guid != ACPI2_GUID {
                continue;
            }
            // RSDP: "RSD PTR " sig, revision at +15, XSDT addr (rev≥2)
            // at +24 as u64 physical address.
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
                return unsafe { parse_xsdt_mcfg(xsdt as *const u8) };
            }
        }
        None
    })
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
