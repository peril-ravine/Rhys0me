//! virtio-blk device on QEMU virt's virtio-mmio bus, exposed as a
//! [`BlockDevice`] for registry snapshots (ADR 0002).
//!
//! QEMU `-M virt` places virtio-mmio transports at 0x0a00_0000 +
//! n*0x200. Our runner attaches exactly one `virtio-blk-device`, which
//! lands in slot 0; `probe` verifies the magic + device type before
//! handing the transport to `VirtIOBlk`.

use core::ptr::NonNull;
use resource_core::snapshot::BlockDevice;
use resource_core::KernelError;
use virtio_drivers::device::blk::VirtIOBlk;
use virtio_drivers::transport::mmio::{MmioTransport, VirtIOHeader};
use virtio_drivers::transport::{DeviceType, Transport};

use crate::virtio_hal::QemuHal;

/// virtio-mmio magic "virt" — precheck before constructing the transport
/// so a missing device degrades to `None` instead of a fault.
const MMIO_MAGIC: u32 = 0x7472_6976;
const MMIO_BASE: usize = 0x0a00_0000;
/// Transport register window size (virtio-mmio 1.0 spec: 0x200).
const MMIO_SIZE: usize = 0x200;
/// QEMU virt exposes 32 virtio-mmio transports; populated devices land
/// on the *highest* free slot, so all slots must be scanned.
const MAX_SLOTS: usize = 32;

/// A probed virtio-blk device.
pub struct BlkDevice {
    inner: VirtIOBlk<QemuHal, MmioTransport<'static>>,
}

impl BlkDevice {
    /// Scan the virtio-mmio bus for a block device. Returns `None` when
    /// no virtio device is present (all magics mismatch) or none is a
    /// block device.
    pub fn probe() -> Option<Self> {
        for slot in 0..MAX_SLOTS {
            let base = MMIO_BASE + slot * MMIO_SIZE;
            // SAFETY: the whole 0x0a000000..0x0a004000 window is mapped
            // virtio-mmio transports on QEMU virt; unpopulated slots
            // read magic 0. The volatile read only observes a register.
            let magic = unsafe { core::ptr::read_volatile(base as *const u32) };
            if magic != MMIO_MAGIC {
                continue;
            }
            if let Some(dev) = Self::probe_slot(base) {
                return Some(dev);
            }
        }
        None
    }

    /// Probe a single slot whose magic already verified.
    fn probe_slot(base: usize) -> Option<Self> {
        // SAFETY: magic verified — the region is a live virtio-mmio
        // transport; 'static is honest because MMIO registers are
        // permanently mapped for the machine's lifetime.
        let header = unsafe { NonNull::new_unchecked(base as *mut VirtIOHeader) };
        // SAFETY: `header` points at a valid, aligned virtio-mmio region
        // of MMIO_SIZE bytes (verified magic first).
        let transport = unsafe { MmioTransport::new(header, MMIO_SIZE) }.ok()?;

        if transport.device_type() != DeviceType::Block {
            return None;
        }
        let inner = VirtIOBlk::new(transport).ok()?;
        Some(Self { inner })
    }

    /// Capacity in 512-byte sectors.
    pub fn capacity_sectors(&self) -> u64 {
        self.inner.capacity()
    }
}

impl BlockDevice for BlkDevice {
    /// 512-byte sectors — matches `snapshot::BLOCK_SIZE`.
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
