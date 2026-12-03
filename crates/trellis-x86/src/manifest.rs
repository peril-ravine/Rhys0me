//! x86-64 QEMU board manifest (ADR 0002) — the PC-equivalent of the
//! aarch64 `BOARD_MANIFEST` + `STORAGE_MANIFEST` pair.
//!
//! `uart0`: 16550 serial @ COM1 — write-only console-capable device.
//! `blk0`: virtio-blk over PCI — applied only when the probe succeeds,
//! same conditional-manifest pattern as the aarch64 target.

use resource_core::{Capability, CapabilitySet, PresenceState, ResourceType, TrustLevel};
use trellis_kernel::manifest::{register_only, ManifestEntry};

/// Always-present board devices.
pub static BOARD_MANIFEST: &[ManifestEntry] = &[ManifestEntry {
    name: "uart0",
    compatible: "pc,uart16550",
    rtype: ResourceType::Device,
    capabilities: CapabilitySet::EMPTY.with(Capability::Write),
    trust: TrustLevel::Nominal,
    presence: PresenceState::Present,
    param: 0,
    driver: register_only,
}];

/// virtio-blk storage — populated only when `PciBlk::probe` finds a
/// device, so an absent disk never becomes a Present resource.
pub static STORAGE_MANIFEST: &[ManifestEntry] = &[ManifestEntry {
    name: "blk0",
    compatible: "virtio,blk-pci",
    rtype: ResourceType::Storage,
    capabilities: CapabilitySet::EMPTY
        .with(Capability::Read)
        .with(Capability::Write),
    trust: TrustLevel::Nominal,
    presence: PresenceState::Present,
    param: 0,
    driver: register_only,
}];
