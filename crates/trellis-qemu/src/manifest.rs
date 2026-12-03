//! QEMU virt board manifest (aarch64-unknown-none).
//!
//! Declarative catalog data per ADR 0002 Decision 3. `BOARD_MANIFEST`
//! covers always-present devices; `STORAGE_MANIFEST` is applied only
//! when the virtio-blk probe succeeds — an absent device must not
//! produce a Present resource.

use resource_core::{Capability, CapabilitySet, PresenceState, ResourceType, TrustLevel};
use trellis_kernel::manifest::{register_only, ManifestEntry};

/// Always-present board devices.
pub static BOARD_MANIFEST: &[ManifestEntry] = &[
    ManifestEntry {
        name: "uart0",
        compatible: "qemu,pl011",
        rtype: ResourceType::Device,
        capabilities: CapabilitySet::EMPTY.with(Capability::Write),
        trust: TrustLevel::Nominal,
        presence: PresenceState::Present,
        param: 0x0900_0000, // PL011 UART0 MMIO base
        driver: register_only,
    },
    ManifestEntry {
        name: "uart1",
        compatible: "qemu,pl011",
        rtype: ResourceType::Device,
        // Read+Write distinguishes it from uart0 (write-only console) —
        // the health monitor finds it by capabilities since the
        // registry stores no names.
        capabilities: CapabilitySet::EMPTY
            .with(Capability::Read)
            .with(Capability::Write),
        trust: TrustLevel::Nominal,
        presence: PresenceState::Present,
        param: 0x0904_0000, // PL011 UART1 MMIO base (VIRT_UART1)
        driver: register_only,
    },
    ManifestEntry {
        name: "rtc0",
        compatible: "arm,pl031",
        rtype: ResourceType::Clock,
        capabilities: CapabilitySet::EMPTY.with(Capability::Read),
        trust: TrustLevel::Trusted,
        presence: PresenceState::Present,
        param: 0x0901_0000, // PL031 MMIO base
        driver: register_only,
    },
];

/// Storage device — registered only when virtio-blk probes online.
pub static STORAGE_MANIFEST: &[ManifestEntry] = &[ManifestEntry {
    name: "blk0",
    compatible: "virtio,blk",
    rtype: ResourceType::Storage,
    capabilities: CapabilitySet::EMPTY
        .with(Capability::Read)
        .with(Capability::Write),
    trust: TrustLevel::Nominal,
    presence: PresenceState::Present,
    param: 0, // virtio-mmio slot discovered by probe
    driver: register_only,
}];
