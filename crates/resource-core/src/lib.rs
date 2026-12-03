//! Platform-independent resource model for Trellis OS.
//!
//! Everything the OS manages is a [`Resource`]: identity, type,
//! capabilities, a [`TrustLevel`], a [`PresenceState`], and sharing state.
//! This crate holds the data model and registry logic only — no kernel
//! dependencies, no hardware, `no_std` and allocation-free.
//!
//! See `docs/spec.md` (Resource Model) and
//! `docs/planning/decisions/0001-resource-model.md` (ADR 0001).

#![no_std]

pub mod grant;
pub mod registry;
pub mod reputation;
pub mod snapshot;

pub use grant::{CapabilitySet, ShareGrant};
pub use registry::{Registry, Resource, RestoreOutcome, MAX_GRANTS, MAX_RESOURCES};

/// Unique, stable handle for a resource.
///
/// Issued only by the registry (index + generation); holding an id is
/// holding a capability — see ADR 0001. The null id is never valid.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ResourceId(pub u32);

/// Packed id layout: high 16 bits = generation, low 16 bits = slot index.
/// Generation starts at 1 so `ResourceId(0)` is always invalid.
const GENERATION_SHIFT: u32 = 16;
const INDEX_MASK: u32 = 0xFFFF;

impl ResourceId {
    /// The null/invalid id — never a registry entry.
    pub const INVALID: Self = Self(0);

    /// Pack a slot index and generation into an id.
    pub const fn new(index: u16, generation: u16) -> Self {
        Self(((generation as u32) << GENERATION_SHIFT) | (index as u32))
    }

    /// Slot index within the registry table.
    pub const fn index(self) -> u16 {
        (self.0 & INDEX_MASK) as u16
    }

    /// Generation counter — bumped when a slot is recycled.
    pub const fn generation(self) -> u16 {
        (self.0 >> GENERATION_SHIFT) as u16
    }

    /// Whether this id can never name a registry entry.
    pub const fn is_valid(self) -> bool {
        self.0 != 0
    }
}

/// What kind of resource it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ResourceType {
    /// Compute time, CPU scheduling slots.
    Compute,
    /// Addressable memory regions.
    Memory,
    /// Block/byte storage (files, volumes, config stores).
    Storage,
    /// Network links and endpoints.
    Network,
    /// Sensors and actuators.
    Sensor,
    /// Memory-mapped hardware blocks (UART, GPIO, timers).
    Device,
    /// Applications and services.
    Application,
    /// A user profile — a composite resource (identity, preferences,
    /// metaphor, grant history, reputation).
    User,
    /// A driver or kernel service — itself a resource per spec.
    Driver,
    /// A time source (RTC, system timer) — P1-3.
    Clock,
    /// Catch-all for types not yet named; composites refine this.
    Other,
}

/// Primitive operations a holder may perform on a resource.
///
/// Spec vocabulary (read/write/execute/share). Finer-grained verbs are a
/// composite-resource concern, not registry primitives — ADR 0001 §4.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Capability {
    Read,
    Write,
    Execute,
    Share,
}

/// The resource's *character*: how reliable and verified it is when
/// present. Orthogonal to [`PresenceState`]. Phase 0: static, changed only
/// by observed misbehavior (propagation deferred — see Deferred.md).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum TrustLevel {
    /// May return bad data or act hostile (network peers, removable media).
    Untrusted,
    /// Works but with known issues (failing disk, noisy sensor).
    Degraded,
    /// Expected to work, not verified (RAM, local storage).
    Nominal,
    /// Verified, stable, controlled (on-chip ROM, signed kernel resources).
    Trusted,
}

/// The resource's *location/availability* — a state, not a judgment.
/// Absence is never a trust violation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PresenceState {
    /// Currently available.
    Present,
    /// Not currently available (unplugged, powered down).
    Absent,
    /// Present but data may be out of date.
    Stale,
    /// Known to exist but cannot be reached right now.
    Unreachable,
}

/// Kernel-wide error type. One enum, variants per failure domain —
/// no string errors in the core (guide.md §Errors).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KernelError {
    /// No registry entry for this id.
    UnknownResource,
    /// Registry capacity exhausted.
    RegistryFull,
    /// Operation not permitted by the resource's capability set.
    PermissionDenied,
    /// Resource exists but is not in a state that allows the operation
    /// (e.g. Absent/Stale/Unreachable where Present is required).
    BadPresence,
    /// Share grant references an unknown resource or party.
    UnknownGrantParty,
    /// Grant does not cover the requested capability.
    GrantMissing,
}
