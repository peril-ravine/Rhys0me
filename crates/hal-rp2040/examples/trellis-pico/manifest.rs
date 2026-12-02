//! Raspberry Pi Pico board manifest (RP2040, thumbv6m-none-eabi).
//!
//! Declarative catalog data per ADR 0002 Decision 3. uart0's driver
//! publishes its registry id so firmware can refer to it after manifest
//! registration — the registry stores no names yet.

use core::sync::atomic::{AtomicU32, Ordering};
use resource_core::{
    Capability, CapabilitySet, KernelError, PresenceState, ResourceId, ResourceType, TrustLevel,
};
use trellis_kernel::kernel::Kernel;
use trellis_kernel::manifest::{register_only, ManifestEntry};

/// uart0's registry id, stored by `drv_uart0` at manifest time.
static UART0_ID: AtomicU32 = AtomicU32::new(0);

/// uart0 driver: register the declared record, then publish the id.
fn drv_uart0(kernel: &mut Kernel<'_>, entry: &ManifestEntry) -> Result<ResourceId, KernelError> {
    let id = register_only(kernel, entry)?;
    UART0_ID.store(id.0, Ordering::Relaxed);
    Ok(id)
}

/// Fetch uart0's id after `register_manifest` has run.
pub fn uart0_id() -> ResourceId {
    ResourceId(UART0_ID.load(Ordering::Relaxed))
}

/// Always-present board devices.
pub static BOARD_MANIFEST: &[ManifestEntry] = &[
    ManifestEntry {
        name: "uart0",
        compatible: "raspberrypi,pico-uart0",
        rtype: ResourceType::Device,
        capabilities: CapabilitySet::EMPTY
            .with(Capability::Read)
            .with(Capability::Write),
        trust: TrustLevel::Nominal,
        presence: PresenceState::Present,
        param: 0, // UART0, GP0/GP1 @ 115200 8N1
        driver: drv_uart0,
    },
    ManifestEntry {
        name: "led",
        compatible: "raspberrypi,pico-led",
        rtype: ResourceType::Device,
        capabilities: CapabilitySet::EMPTY.with(Capability::Write),
        trust: TrustLevel::Nominal,
        presence: PresenceState::Present,
        param: 25, // GP25 — Pico onboard LED
        driver: register_only,
    },
];
