//! Catalog manifest types (ADR 0002, Decision 3).
//!
//! A board manifest is a `&'static [ManifestEntry]` — declarative data
//! naming each catalog resource, its capabilities/trust/presence, and
//! the driver binding that initializes it. Driver init is an in-process
//! fn pointer (ADR 0001: in-process on MCU); there is no dynamic
//! loading and no parsing — the tables are `const`-constructible.
//!
//! Adding hardware = one manifest row + a driver impl; the kernel is
//! untouched.

use crate::kernel::Kernel;
use crate::log::{error_str, Level};
use resource_core::{
    CapabilitySet, KernelError, PresenceState, ResourceId, ResourceType, TrustLevel,
};

/// Driver binding: an in-process init function.
///
/// Receives the kernel (to register resources and log) and the manifest
/// entry (name, compatible string, `param`); returns the registered
/// resource id. Real drivers do hardware init here; `register_only`
/// covers devices that need nothing beyond the declared record.
pub type DriverInit =
    for<'a, 'b, 'c> fn(&'a mut Kernel<'b>, &'c ManifestEntry) -> Result<ResourceId, KernelError>;

/// One catalog row: what the resource is and which driver brings it up.
///
/// `param` is driver-defined (MMIO base, pin number, slot index, ...).
/// `name`/`compatible` are manifest metadata used in logs — the registry
/// itself does not store names yet.
pub struct ManifestEntry {
    /// Catalog name, e.g. `"uart0"`.
    pub name: &'static str,
    /// Board/compatible string, e.g. `"qemu,pl011"`.
    pub compatible: &'static str,
    pub rtype: ResourceType,
    pub capabilities: CapabilitySet,
    pub trust: TrustLevel,
    pub presence: PresenceState,
    /// Driver-defined parameter (address, pin, slot, ...).
    pub param: u32,
    pub driver: DriverInit,
}

/// Driver for catalog resources needing no init work — registers the
/// entry's declared record directly. Hardware-facing drivers replace
/// this with real init + registration.
pub fn register_only(
    kernel: &mut Kernel<'_>,
    entry: &ManifestEntry,
) -> Result<ResourceId, KernelError> {
    kernel.register(
        entry.rtype,
        entry.capabilities,
        entry.trust,
        entry.presence,
        ResourceId::INVALID,
    )
}

impl<'a> Kernel<'a> {
    /// Register every entry in a board manifest via its driver binding.
    ///
    /// Per-entry failures are logged with the manifest name and do not
    /// abort the rest of the manifest — an absent device must not take
    /// down boot. Returns the number of resources registered.
    pub fn register_manifest(&mut self, manifest: &[ManifestEntry]) -> usize {
        let mut registered = 0;
        for entry in manifest {
            match (entry.driver)(self, entry) {
                Ok(id) => {
                    registered += 1;
                    // Catalog name lands on the record — discovery
                    // metadata, not a security boundary (P2-6).
                    let _ = self.set_name(id, entry.name);
                    self.log_fmt(
                        Level::Info,
                        format_args!(
                            "manifest: {} ({}) -> resource {}",
                            entry.name,
                            entry.compatible,
                            id.index()
                        ),
                    );
                }
                Err(err) => {
                    self.log_fmt(
                        Level::Error,
                        format_args!(
                            "manifest: {} ({}) init failed: {}",
                            entry.name,
                            entry.compatible,
                            error_str(err)
                        ),
                    );
                }
            }
        }
        registered
    }
}
