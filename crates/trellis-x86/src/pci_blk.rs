//! virtio-blk over PCI on x86-64 — the Phase 2 storage path.
//!
//! Unlike the aarch64 target's fixed virtio-mmio window, x86-64 reaches
//! virtio devices through PCI: ECAM config space (base from ACPI MCFG)
//! → `PciRoot` enumeration → `PciTransport` → `VirtIOBlk`. UEFI/OVMF
//! assigns BARs during its own PCI enumeration, so devices come up
//! ready; `PciTransport::new` requires that precondition.

use resource_core::snapshot::BlockDevice;
use resource_core::KernelError;
use virtio_drivers::device::blk::VirtIOBlk;
use virtio_drivers::transport::pci::bus::{Cam, MmioCam, PciRoot};
use virtio_drivers::transport::pci::PciTransport;
use virtio_drivers::transport::{DeviceType, Transport};

use crate::x86_hal::X86Hal;

/// A probed virtio-blk PCI device.
pub struct PciBlk {
    inner: VirtIOBlk<X86Hal, PciTransport>,
}

impl PciBlk {
    /// Scan PCI bus 0 for a virtio block device.
    ///
    /// `ecam_base` is the physical base of the PCIe ECAM window (from
    /// ACPI MCFG). Returns `None` when no virtio-blk function exists.
    ///
    /// # Safety
    /// `ecam_base` must point at a valid, firmware-assigned ECAM region
    /// (256 MiB for `Cam::Ecam`). UEFI identity-maps it.
    pub unsafe fn probe(ecam_base: u64) -> Option<Self> {
        // SAFETY: caller guarantees a valid ECAM window; the pointer is
        // identity-mapped so physical == virtual.
        let cam = unsafe { MmioCam::new(ecam_base as *mut u8, Cam::Ecam) };
        let mut root = PciRoot::new(cam);

        for bus in 0..=255u8 {
            for (df, info) in root.enumerate_bus(bus) {
                if info.vendor_id != 0x1af4 {
                    continue;
                }
                // Firmware-assigned BARs live outside the UEFI memory
                // map, so our rebuilt page tables don't cover them —
                // QEMU parks 64-bit prefetchable windows very high
                // (e.g. 0xC000000000). Map them uncached before the
                // transport touches them.
                if let Ok(bars) = root.bars(df) {
                    for bar in bars.iter().flatten() {
                        if let Some((addr, size)) = bar.memory_address_size() {
                            if addr != 0 && size != 0 {
                                let len = size.next_multiple_of(4096);
                                crate::paging::map_range(addr & !0xFFF, len, false);
                            }
                        }
                    }
                }
                // device_type() would need the transport; try building
                // it — non-blk virtio functions fail inside new().
                if let Ok(transport) = PciTransport::new::<X86Hal, _>(&mut root, df) {
                    if transport.device_type() == DeviceType::Block {
                        if let Ok(inner) = VirtIOBlk::new(transport) {
                            return Some(Self { inner });
                        }
                    }
                }
            }
        }
        None
    }

    /// Capacity in 512-byte sectors.
    pub fn capacity_sectors(&self) -> u64 {
        self.inner.capacity()
    }
}

impl BlockDevice for PciBlk {
    fn block_count(&self) -> u32 {
        self.inner.capacity() as u32
    }

    fn read_blocks(&mut self, lba: u32, buf: &mut [u8]) -> Result<(), KernelError> {
        self.inner
            .read_blocks(lba as usize, buf)
            .map_err(|_| KernelError::BadPresence)
    }

    fn write_blocks(&mut self, lba: u32, buf: &[u8]) -> Result<(), KernelError> {
        self.inner
            .write_blocks(lba as usize, buf)
            .map_err(|_| KernelError::BadPresence)
    }
}
