//! AHCI (SATA) over PCI — the real-hardware storage path (P3-4).
//!
//! The MBP's 2.5" bay is a standard Intel AHCI controller
//! (8086:1e03, class 01.06 prog-if 01) — the same shape virtio-blk
//! already proved, minus the virtio queue. This driver is deliberately
//! minimal: poll the first port that reports a SATA device, IDENTIFY
//! it for capacity, then serve `BlockDevice` reads/writes through a
//! single command slot (slot 0) with a bounce buffer.
//!
//! No IRQs — completion is polled off PxCI/PxTFD, matching the
//! polled virtio-blk model. Snapshot I/O is rare and bulk; polling
//! is honest and simple. MSI/IRQ-driven completion is a later
//! optimization if profiling ever asks for it.
//!
//! DMA buffers (command list, FIS buffer, command table, bounce)
//! come from `pmm::alloc_zeroed` — conventional RAM, identity-mapped
//! in our page tables, so physical == virtual.

use resource_core::snapshot::BlockDevice;
use resource_core::KernelError;
use virtio_drivers::transport::pci::bus::{Cam, MmioCam, PciRoot};

use crate::{paging, pmm};

// PCI class: mass storage / SATA / AHCI.
const CLASS_MASS: u8 = 0x01;
const SUB_SATA: u8 = 0x06;
const PROG_AHCI: u8 = 0x01;

// HBA registers (ABAR-relative).
const HBA_CAP: usize = 0x00; // bit31 S64A, bits8-15 NP-1
const HBA_GHC: usize = 0x04; // bit0 HR, bit31 AE
const HBA_PI: usize = 0x0C; // ports implemented
const HBA_BOHC: usize = 0x28; // bit0 OOS — claim from BIOS/firmware
const PORT_OFF: usize = 0x100;
const PORT_STRIDE: usize = 0x80;

// Port registers.
const P_CLB: usize = 0x00;
const P_CLBU: usize = 0x04;
const P_FB: usize = 0x08;
const P_FBU: usize = 0x0C;
const P_IS: usize = 0x10;
const P_CMD: usize = 0x18;
const P_TFD: usize = 0x20;
const P_SIG: usize = 0x24;
const P_SSTS: usize = 0x28;
const P_SCTL: usize = 0x2C;
const P_SERR: usize = 0x30;
const P_CI: usize = 0x38;

const CMD_ST: u32 = 0x01; // PxCMD start
const CMD_FRE: u32 = 0x10; // PxCMD FIS receive enable
const GHC_HR: u32 = 0x01; // HBA reset
const GHC_AE: u32 = 0x8000_0000; // AHCI enable
const BOHC_OOS: u32 = 0x01;

const SSTS_DET_MASK: u32 = 0xF;
const DET_PRESENT: u32 = 0x1;
const DET_PHY: u32 = 0x3;
const SIG_SATA: u32 = 0x0000_0101;

// Command header DW0 bits (single u32: flags low16, PRDTL high16).
const CH_CFL: u32 = 5; // 20-byte register FIS = 5 dwords
const CH_W: u32 = 1 << 6; // write (H2D); clear = read (D2H)
const CH_PRDTL_SHIFT: u32 = 16;

// FIS/command encodings.
const FIS_H2D_REG: u8 = 0x27;
const ATA_IDENTIFY: u8 = 0xEC;
const ATA_READ_DMA_EXT: u8 = 0x25;
const ATA_WRITE_DMA_EXT: u8 = 0x35;

const PAGE: usize = 0x1000;
/// One command's data lands in a shared bounce buffer — 16 pages
/// (64 KiB) covers a snapshot slot image (SLOT_SIZE = 4.5 KiB) many
/// times over and keeps every transfer to a single PRDT entry.
const BOUNCE_PAGES: usize = 16;
const BOUNCE_SECTORS: u32 = (BOUNCE_PAGES * PAGE / 512) as u32;

/// Poll budget for one command — ~100 ms of spins at a few GHz;
/// real transfers finish in <1 ms, this only bounds a hung device.
const CMD_TIMEOUT: u32 = 30_000_000;

#[inline]
unsafe fn rd32(a: usize) -> u32 {
    // SAFETY: callers pass valid MMIO/register addresses.
    unsafe { (a as *const u32).read_volatile() }
}

#[inline]
unsafe fn wr32(a: usize, v: u32) {
    // SAFETY: callers pass valid MMIO/register addresses.
    unsafe { (a as *mut u32).write_volatile(v) }
}

#[inline]
fn delay(spins: u32) {
    for _ in 0..spins {
        core::hint::spin_loop();
    }
}

/// A probed AHCI SATA device — one port, one disk.
pub struct AhciBlk {
    /// ABAR physical base (== virtual, identity map).
    abar: usize,
    /// Port index within the HBA.
    port: usize,
    /// Command list base (1 page, slot 0 used).
    clb: u64,
    /// FIS receive buffer (1 page).
    _fb: u64,
    /// Command table (1 page).
    ct: u64,
    /// Shared data bounce buffer (BOUNCE_PAGES).
    bounce: u64,
    /// Capacity in 512-byte sectors.
    capacity: u64,
}

impl AhciBlk {
    /// Scan PCI for an AHCI SATA controller and bring up its first
    /// disk. Returns the device plus its `hw_id` for the claimed
    /// list (same contract as `pci_blk::PciBlk::probe`).
    ///
    /// # Safety
    /// `ecam_base` must point at a valid, firmware-assigned ECAM
    /// region — same contract as pci_blk/input probes.
    pub unsafe fn probe(ecam_base: u64) -> Option<(Self, u64)> {
        // SAFETY: caller guarantees a valid ECAM window.
        let cam = unsafe { MmioCam::new(ecam_base as *mut u8, Cam::Ecam) };
        let mut root = PciRoot::new(cam);

        for bus in crate::pci::bus_range() {
            for (df, info) in root.enumerate_bus(bus) {
                if info.class != CLASS_MASS
                    || info.subclass != SUB_SATA
                    || info.prog_if != PROG_AHCI
                {
                    continue;
                }
                crate::pci::map_bars(&mut root, df);
                let Ok(bars) = root.bars(df) else {
                    continue;
                };
                // BAR5 = ABAR (AHCI base address register).
                let Some((abar, _size)) = bars[5]
                    .as_ref()
                    .and_then(|b| b.memory_address_size())
                else {
                    continue;
                };
                if abar == 0 {
                    continue;
                }
                // map_bars sized the BAR, but the port block can run
                // past a single page on wide HBAs — map 8 KiB to be
                // sure (idempotent over map_bars' work).
                // SAFETY: ABAR is firmware-assigned MMIO.
                paging::map_range(abar & !0xFFF, 0x2000, false);
                let hid = crate::pci::hw_id_for(df).unwrap_or(0);
                // SAFETY: ABAR is now mapped uncached; init only
                // touches HBA/port registers and pmm DMA pages.
                if let Some(d) = unsafe { Self::init(abar) } {
                    return Some((d, hid));
                }
            }
        }
        None
    }

    /// Capacity in 512-byte sectors.
    pub fn capacity_sectors(&self) -> u64 {
        self.capacity
    }

    fn port_base(&self) -> usize {
        self.abar + PORT_OFF + self.port * PORT_STRIDE
    }

    /// HBA bring-up: claim ownership, reset, scan ports for the
    /// first SATA device, allocate its command structures, IDENTIFY.
    ///
    /// # Safety
    /// `abar` must be a mapped AHCI ABAR.
    unsafe fn init(abar: u64) -> Option<Self> {
        let abar = abar as usize;
        let cap = unsafe { rd32(abar + HBA_CAP) };
        let np = (((cap >> 8) & 0xFF) as usize + 1).min(32);

        // Claim the HBA from firmware, then reset it — ports and
        // DMA state come up clean regardless of what the boot chain
        // left behind (macOS EFI uses AHCI for its own boot).
        unsafe {
            wr32(abar + HBA_BOHC, rd32(abar + HBA_BOHC) | BOHC_OOS);
            wr32(abar + HBA_GHC, rd32(abar + HBA_GHC) | GHC_HR);
        }
        let mut spins = 0u32;
        while unsafe { rd32(abar + HBA_GHC) } & GHC_HR != 0 && spins < CMD_TIMEOUT {
            spins += 1;
        }
        delay(10_000_000);
        // AHCI enable must be (re)set after the reset.
        unsafe { wr32(abar + HBA_GHC, rd32(abar + HBA_GHC) | GHC_AE) };

        let pi = unsafe { rd32(abar + HBA_PI) };
        for i in 0..np {
            if pi & (1 << i) == 0 {
                continue;
            }
            let Some(d) = (unsafe { Self::setup_port(abar, i) }) else {
                continue;
            };
            return Some(d);
        }
        None
    }

    /// Bring up one port: link check (+COMRESET if needed), SATA
    /// signature check, command structures, IDENTIFY → capacity.
    ///
    /// # Safety
    /// `abar` must be a mapped AHCI ABAR; `i` a valid port index.
    unsafe fn setup_port(abar: usize, i: usize) -> Option<Self> {
        let p = abar + PORT_OFF + i * PORT_STRIDE;

        // Link state — DET=0 means no established link; issue a
        // COMRESET and give the device time to come up.
        let ssts = unsafe { rd32(p + P_SSTS) };
        let det = ssts & SSTS_DET_MASK;
        if det != DET_PRESENT && det != DET_PHY {
            unsafe {
                wr32(p + P_SCTL, 0x1); // DET=1: initiate COMRESET
            }
            delay(2_000_000); // ≥1 ms assert
            unsafe {
                wr32(p + P_SCTL, 0x0);
            }
            delay(50_000_000); // ~150 ms settle
        }
        let ssts = unsafe { rd32(p + P_SSTS) };
        let det = ssts & SSTS_DET_MASK;
        if det != DET_PRESENT && det != DET_PHY {
            return None;
        }

        // Command structures — all pmm pages, identity-mapped.
        let clb = pmm::alloc_zeroed()?;
        let fb = pmm::alloc_zeroed()?;
        let ct = pmm::alloc_zeroed()?;
        let bounce = pmm::alloc_contiguous(BOUNCE_PAGES)?;

        unsafe {
            // CLB/FIS bases — upper dwords only matter with S64A,
            // but writing them unconditionally is harmless.
            wr32(p + P_CLBU, (clb >> 32) as u32);
            wr32(p + P_CLB, clb as u32);
            wr32(p + P_FBU, (fb >> 32) as u32);
            wr32(p + P_FB, fb as u32);
            wr32(p + P_SERR, 0xFFFF_FFFF);
            wr32(p + P_IS, 0xFFFF_FFFF);
            wr32(p + P_CI, 0);
            // FRE before ST per spec; two writes so the HBA sees
            // the intermediate state.
            wr32(p + P_CMD, CMD_FRE);
            delay(1_000_000);
            wr32(p + P_CMD, CMD_FRE | CMD_ST);
            // Wait for the port to leave BSY (device spinning up).
            let mut s = 0u32;
            while rd32(p + P_TFD) & 0x80 != 0 && s < CMD_TIMEOUT {
                s += 1;
            }
        }

        // SATA signature only — skip ATAPI optical, port multipliers,
        // enclosure devices. Read AFTER port start: PxSIG is only
        // meaningful once the HBA has run interface detection.
        let sig = unsafe { rd32(p + P_SIG) };
        if sig != SIG_SATA {
            return None;
        }

        let mut dev = Self {
            abar,
            port: i,
            clb,
            _fb: fb,
            ct,
            bounce,
            capacity: 0,
        };

        // IDENTIFY DEVICE — 512-byte data-in, no LBA, device 0xA0.
        if !unsafe { dev.issue(false, 0, ATA_IDENTIFY, 0, 0xA0, 512) } {
            return None;
        }
        let sectors = unsafe { identify_capacity(dev.bounce as *const u8) };
        if sectors == 0 {
            return None;
        }
        dev.capacity = sectors;
        Some(dev)
    }

    /// Issue one command through slot 0 and wait for completion.
    /// `lba` is the 48-bit LBA; `count` is the sector count (0 for
    /// IDENTIFY); `device` is the ATA device byte (0x40 LBA mode,
    /// 0xA0 for IDENTIFY); `bytes` is the PRDT data length — always
    /// ≤ BOUNCE_PAGES*PAGE, always one PRDT entry.
    ///
    /// # Safety
    /// Caller guarantees the port is running and `bounce` is a valid
    /// DMA buffer of `bytes` bytes.
    unsafe fn issue(
        &mut self,
        write: bool,
        lba: u64,
        cmd: u8,
        count: u16,
        device: u8,
        bytes: u32,
    ) -> bool {
        let p = self.port_base();
        const PRDTL: u32 = 1;

        // Command header, slot 0: opts = CFL|W?|PRDTL, PRDBC left
        // for the HBA, CTBA = command table.
        unsafe {
            let hdr = self.clb as *mut u8;
            let opts = CH_CFL
                | if write { CH_W } else { 0 }
                | (PRDTL << CH_PRDTL_SHIFT);
            (hdr as *mut u32).write_volatile(opts);
            (hdr.add(4) as *mut u32).write_volatile(0); // PRDBC
            (hdr.add(8) as *mut u64).write_volatile(self.ct);
            // bytes 16..32 reserved — page was alloc_zeroed.

            // Command table: H2D register FIS at +0, PRDT at +0x80.
            let ct = self.ct as *mut u8;
            let cfis = ct;
            cfis.write_volatile(FIS_H2D_REG); // 0x27
            cfis.add(1).write_volatile(0x80); // C=1
            cfis.add(2).write_volatile(cmd);
            cfis.add(3).write_volatile(0); // features lo — DMA cmds use count, not features
            cfis.add(4).write_volatile(lba as u8);
            cfis.add(5).write_volatile((lba >> 8) as u8);
            cfis.add(6).write_volatile((lba >> 16) as u8);
            cfis.add(7).write_volatile(device);
            cfis.add(8).write_volatile((lba >> 24) as u8);
            cfis.add(9).write_volatile((lba >> 32) as u8);
            cfis.add(10).write_volatile((lba >> 40) as u8);
            cfis.add(11).write_volatile(0); // features exp
            cfis.add(12).write_volatile((count & 0xFF) as u8); // sector count lo
            cfis.add(13).write_volatile((count >> 8) as u8); // sector count exp
            // bytes 12..20 already zero (control + reserved).

            let prdt = ct.add(0x80);
            (prdt as *mut u64).write_volatile(self.bounce);
            (prdt.add(8) as *mut u32).write_volatile(0);
            // DBC = byte count - 1; IOC on the last (only) entry.
            (prdt.add(12) as *mut u32).write_volatile(bytes - 1 | 0x8000_0000);

            // Kick: clear pending status, then issue slot 0.
            wr32(p + P_SERR, 0xFFFF_FFFF);
            wr32(p + P_IS, 0xFFFF_FFFF);
            wr32(p + P_CI, 0);
            core::arch::asm!("mfence", options(nomem, nostack));
            wr32(p + P_CI, 0x1);
        }

        // Poll for slot 0 to complete (PxCI bit clears) or timeout.
        let mut spins = 0u32;
        while unsafe { rd32(p + P_CI) } & 0x1 != 0 && spins < CMD_TIMEOUT {
            spins += 1;
        }
        if spins >= CMD_TIMEOUT {
            unsafe { wr32(p + P_IS, 0xFFFF_FFFF) };
            return false;
        }

        let tfdfd = unsafe { rd32(p + P_TFD) };
        let is = unsafe { rd32(p + P_IS) };
        let serr = unsafe { rd32(p + P_SERR) };
        unsafe { wr32(p + P_IS, 0xFFFF_FFFF) };
        core::arch::asm!("mfence", options(nomem, nostack));

        // TFD bit0 = ERR; IS bit30 = TFES (task-file error); SERR
        // low 21 bits = interface errors.
        (tfdfd & 0x1) == 0 && (is & (1 << 30)) == 0 && (serr & 0x001F_FFFF) == 0
    }

    /// Transfer `buf.len()` bytes at `lba` — `write` selects
    /// H2D (device write) vs D2H (device read). Chunks at
    /// BOUNCE_SECTORS sectors per command through the bounce buffer.
    fn xfer(&mut self, write: bool, lba: u64, buf: &mut [u8]) -> Result<(), KernelError> {
        let mut done = 0usize;
        while done < buf.len() {
            let chunk = (buf.len() - done).min(BOUNCE_SECTORS as usize * 512);
            let sectors = (chunk / 512) as u16;
            let cmd = if write {
                ATA_WRITE_DMA_EXT
            } else {
                ATA_READ_DMA_EXT
            };
            let lba64 = lba + (done / 512) as u64;

            if write {
                // SAFETY: bounce is a valid DMA buffer of BOUNCE bytes.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        buf[done..done + chunk].as_ptr(),
                        self.bounce as *mut u8,
                        chunk,
                    );
                }
            }
            // SAFETY: port running, bounce valid for `chunk` bytes.
            if !unsafe { self.issue(write, lba64, cmd, sectors, 0x40, chunk as u32) } {
                return Err(KernelError::BadPresence);
            }
            if !write {
                // SAFETY: device wrote `chunk` bytes into bounce.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        self.bounce as *const u8,
                        buf[done..done + chunk].as_mut_ptr(),
                        chunk,
                    );
                }
            }
            done += chunk;
        }
        Ok(())
    }

    /// Write path for `&[u8]` sources — same chunking as `xfer`
    /// but the source is immutable so it can't share the &mut loop.
    fn xfer_write(&mut self, lba: u64, buf: &[u8]) -> Result<(), KernelError> {
        let mut done = 0usize;
        while done < buf.len() {
            let chunk = (buf.len() - done).min(BOUNCE_SECTORS as usize * 512);
            let sectors = (chunk / 512) as u16;
            // SAFETY: bounce is a valid DMA buffer.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    buf[done..done + chunk].as_ptr(),
                    self.bounce as *mut u8,
                    chunk,
                );
            }
            // SAFETY: port running, bounce valid for `chunk` bytes.
            if !unsafe {
                self.issue(
                    true,
                    lba + (done / 512) as u64,
                    ATA_WRITE_DMA_EXT,
                    sectors,
                    0x40,
                    chunk as u32,
                )
            } {
                return Err(KernelError::BadPresence);
            }
            done += chunk;
        }
        Ok(())
    }
}

impl BlockDevice for AhciBlk {
    fn block_count(&self) -> u32 {
        self.capacity.min(u32::MAX as u64) as u32
    }

    fn read_blocks(&mut self, lba: u32, buf: &mut [u8]) -> Result<(), KernelError> {
        self.xfer(false, lba as u64, buf)
    }

    fn write_blocks(&mut self, lba: u32, buf: &[u8]) -> Result<(), KernelError> {
        self.xfer_write(lba as u64, buf)
    }
}

/// Parse sector capacity out of a 512-byte IDENTIFY DEVICE image.
/// Words 100-103 (bytes 200-207) hold the 48-bit LBA capacity;
/// fall back to words 60-61 (28-bit) when the drive reports 0.
///
/// # Safety
/// `p` must point at ≥512 readable bytes (the bounce buffer).
unsafe fn identify_capacity(p: *const u8) -> u64 {
    // SAFETY: caller contract — 512-byte identify image.
    let b = unsafe { core::slice::from_raw_parts(p, 512) };
    let lba48 = u64::from_le_bytes(b[200..208].try_into().unwrap());
    if lba48 != 0 {
        return lba48;
    }
    u32::from_le_bytes(b[120..124].try_into().unwrap()) as u64
}
