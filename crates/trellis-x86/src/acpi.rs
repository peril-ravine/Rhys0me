//! ACPI MCFG parsing — locate the PCIe ECAM base before
//! `ExitBootServices` (the UEFI config table is only valid during boot
//! services).
//!
//! MCFG is an ACPI table describing PCIe memory-mapped configuration
//! space segments. QEMU q35 exposes one segment covering bus 0–255 at
//! a firmware-assigned base (typically 0xB000_0000); the Flex 5 will
//! have its own — reading MCFG keeps both working with no hardcoding.

use uefi::mem::memory_map::MemoryMap;
use uefi::table::cfg::{ACPI2_GUID, ACPI_GUID};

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

/// Locate the ACPI RSDP — via the UEFI config table (ACPI2 GUID,
/// falling back to the legacy ACPI GUID some EFI 1.x firmware
/// publishes), else by scanning RAM-backed memory regions for the
/// "RSD PTR " signature (MBP10,x's EFI 1.10 config table is
/// nonstandard — see mbp-2013-investigation.md). Extract the XSDT
/// physical address and hand it to `f`. The closure MUST run while
/// boot services are active — ACPI table memory can be reclaimed
/// afterwards, so callers parse inside `f`, never retain the
/// pointer.
fn with_acpi2<R>(f: impl Fn(u64) -> R) -> Option<R> {
    // SAFETY: `with_config_table` only runs the closure while boot
    // services are active; RSDP/XSDT addresses are physical pointers
    // we only read inside the closure (firmware identity-maps them,
    // same assumption the config-table path already makes).
    let guid_rsdp = |guid: uefi::Guid| {
        uefi::system::with_config_table(|entries| {
            entries
                .iter()
                .find(|e| e.guid == guid)
                .map(|e| e.address as *const u8)
        })
    };
    // Physical scan only runs when the config table has no usable
    // ACPI entry — zero cost on normal firmware.
    let try_one = |rsdp: *const u8| -> Option<u64> {
        // SAFETY: `rsdp` is a firmware config-table pointer or a
        // signature+checksum-validated scan hit; the RSDP layout is
        // fixed by the ACPI spec.
        unsafe {
            if core::slice::from_raw_parts(rsdp, 8) != b"RSD PTR " {
                return None;
            }
            if *rsdp.add(15) < 2 {
                return None; // rev 1 has RSDT, no XSDT
            }
            let xsdt = (rsdp.add(24) as *const u64).read_unaligned();
            (xsdt != 0).then_some(xsdt)
        }
    };
    if let Some(xsdt) = guid_rsdp(ACPI2_GUID).and_then(try_one) {
        return Some(f(xsdt));
    }
    if let Some(xsdt) = guid_rsdp(ACPI_GUID).and_then(try_one) {
        return Some(f(xsdt));
    }
    // Physical scan only runs when the config table has no usable
    // ACPI entry — zero cost on normal firmware.
    if let Some(xsdt) = scan_rsdp().and_then(try_one) {
        return Some(f(xsdt));
    }
    None
}

/// "RSD PTR " as a little-endian u64 for fast signature compares.
const RSDP_SIG: u64 = u64::from_le_bytes(*b"RSD PTR ");

/// UEFI memory types that are RAM-backed — safe to read during the
/// RSDP scan. RESERVED is included: on PC firmware it marks
/// firmware-owned RAM (where ACPI tables actually live), not MMIO —
/// real apertures come back as MMIO/MMIO_PORT_SPACE, which stay
/// excluded. UNUSABLE, MMIO*, PAL_CODE, and OEM-reserved ranges are
/// still skipped: touching a hole can hang the machine.
fn scannable(ty: uefi::mem::memory_map::MemoryType) -> bool {
    use uefi::mem::memory_map::MemoryType as T;
    matches!(
        ty,
        T::RESERVED
            | T::LOADER_CODE
            | T::LOADER_DATA
            | T::BOOT_SERVICES_CODE
            | T::BOOT_SERVICES_DATA
            | T::RUNTIME_SERVICES_CODE
            | T::RUNTIME_SERVICES_DATA
            | T::CONVENTIONAL
            | T::ACPI_RECLAIM
            | T::ACPI_NON_VOLATILE
            | T::PERSISTENT_MEMORY
            | T::UNACCEPTED
    )
}

/// Validate an RSDP candidate: revision ≥ 2 (XSDT present), sane
/// length, and the byte-sum checksum over `length` bytes == 0.
///
/// # Safety
/// `p` must point at readable memory.
unsafe fn rsdp_valid(p: *const u8) -> bool {
    if *p.add(15) < 2 {
        return false;
    }
    let len = (p.add(20) as *const u32).read_unaligned() as usize;
    if !(20..=256).contains(&len) {
        return false;
    }
    let mut sum = 0u32;
    for i in 0..len {
        sum = sum.wrapping_add(unsafe { *p.add(i) } as u32);
    }
    sum & 0xFF == 0
}

/// Probe one region for the RSDP signature at 4-byte alignment —
/// firmware doesn't always 16-align it (OVMF's sits at ...014) and
/// u32 fields make 4 the sane floor. Returns the RSDP address on a
/// signature + checksum-valid hit.
///
/// # Safety
/// `start..end` must be firmware-declared RAM (see `scannable`),
/// identity-mapped while boot services run.
unsafe fn scan_region(start: usize, end: usize) -> Option<*const u8> {
    let mut p = start;
    while p + 16 <= end {
        // SAFETY: caller guarantees a RAM-backed region; identity
        // -mapped while boot services run. Read-only probe.
        let sig = unsafe { (p as *const u64).read_unaligned() };
        // SAFETY: `p..p+8` is inside the caller's RAM region.
        if sig == RSDP_SIG && unsafe { rsdp_valid(p as *const u8) } {
            return Some(p as *const u8);
        }
        p += 4;
    }
    None
}

/// Scan RAM-backed UEFI memory regions for the RSDP signature.
/// Runs only when the config table has no usable ACPI entry — zero
/// cost on normal firmware.
///
/// Two passes: ACPI-table regions + low memory first (where firmware
/// actually puts the RSDP — found in milliseconds), then the rest
/// of RAM as a catch-all. Keeps the common fallback fast even under
/// emulation; bare-metal hardware chews through everything anyway.
fn scan_rsdp() -> Option<*const u8> {
    let map = uefi::boot::memory_map(uefi::mem::memory_map::MemoryType::LOADER_DATA).ok()?;
    for pass in 0..2 {
        for d in map.entries() {
            if !scannable(d.ty) {
                continue;
            }
            let start = d.phys_start as usize;
            let likely = matches!(
                d.ty,
                uefi::mem::memory_map::MemoryType::ACPI_RECLAIM
                    | uefi::mem::memory_map::MemoryType::ACPI_NON_VOLATILE
                    | uefi::mem::memory_map::MemoryType::RESERVED
            ) || start < 0x10_0000; // first 1 MiB — EBDA/BIOS area
            if (pass == 0) != likely {
                continue;
            }
            let end = start.saturating_add(d.page_count as usize * 4096);
            // SAFETY: `d` passed `scannable` — RAM-backed region.
            if let Some(p) = unsafe { scan_region(start, end) } {
                return Some(p);
            }
        }
    }
    None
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
