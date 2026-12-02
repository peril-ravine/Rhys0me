//! Host tests for catalog manifest registration (ADR 0002 Decision 3).

use resource_core::{
    Capability, CapabilitySet, KernelError, PresenceState, ResourceId, ResourceType, TrustLevel,
};
use trellis_kernel::kernel::Kernel;
use trellis_kernel::manifest::{register_only, ManifestEntry};
use trellis_kernel::Output;

struct Sink;

impl Output for Sink {
    fn write_str(&mut self, _s: &str) {}
}

const fn device_entry(
    name: &'static str,
    driver: trellis_kernel::manifest::DriverInit,
) -> ManifestEntry {
    ManifestEntry {
        name,
        compatible: "test,device",
        rtype: ResourceType::Device,
        capabilities: CapabilitySet::EMPTY.with(Capability::Write),
        trust: TrustLevel::Nominal,
        presence: PresenceState::Present,
        param: 0,
        driver,
    }
}

#[test]
fn manifest_registers_every_entry() {
    static MANIFEST: &[ManifestEntry] = &[
        device_entry("dev-a", register_only),
        device_entry("dev-b", register_only),
    ];
    let mut out = Sink;
    let mut kernel = Kernel::new(&mut out);

    assert_eq!(kernel.register_manifest(MANIFEST), 2);
    assert_eq!(kernel.registry.iter().count(), 2);
}

#[test]
fn failing_driver_does_not_abort_manifest() {
    fn bad_driver(
        _kernel: &mut Kernel<'_>,
        _entry: &ManifestEntry,
    ) -> Result<ResourceId, KernelError> {
        Err(KernelError::RegistryFull)
    }
    static MANIFEST: &[ManifestEntry] = &[
        device_entry("bad", bad_driver),
        device_entry("good", register_only),
    ];
    let mut out = Sink;
    let mut kernel = Kernel::new(&mut out);

    // One failure, one success — boot continues past the bad entry.
    assert_eq!(kernel.register_manifest(MANIFEST), 1);
    assert_eq!(kernel.registry.iter().count(), 1);
}

#[test]
fn custom_driver_receives_entry_and_returns_id() {
    use core::sync::atomic::{AtomicU32, Ordering};
    static SEEN_NAME: AtomicU32 = AtomicU32::new(0);

    fn named_driver(
        kernel: &mut Kernel<'_>,
        entry: &ManifestEntry,
    ) -> Result<ResourceId, KernelError> {
        // Prove the driver sees its manifest row: name len as a marker.
        SEEN_NAME.store(entry.name.len() as u32, Ordering::Relaxed);
        register_only(kernel, entry)
    }
    static MANIFEST: &[ManifestEntry] = &[device_entry("custom-name", named_driver)];
    let mut out = Sink;
    let mut kernel = Kernel::new(&mut out);

    assert_eq!(kernel.register_manifest(MANIFEST), 1);
    assert_eq!(SEEN_NAME.load(Ordering::Relaxed), 11); // "custom-name".len()
}
