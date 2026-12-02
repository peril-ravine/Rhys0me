//! Share grants — explicit, recorded capability delegation.
//!
//! A [`ShareGrant`] is data in the registry (accountability by
//! construction, vision principle 4): who granted, to whom, over which
//! resource, which capabilities, and when (logical sequence — real
//! timestamps arrive with a clock in later phases).
//!
//! Capability vocabulary is the spec's primitive set (read/write/
//! execute/share) — ADR 0001 §4.

use crate::{Capability, ResourceId};

/// Fixed-capacity bitset over [`Capability`]. No alloc, `Copy`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct CapabilitySet(pub u8);

impl CapabilitySet {
    pub const EMPTY: Self = Self(0);
    pub const ALL: Self = Self(0b1111);

    pub const fn contains(self, cap: Capability) -> bool {
        self.0 & Self::bit(cap) != 0
    }

    pub const fn with(self, cap: Capability) -> Self {
        Self(self.0 | Self::bit(cap))
    }

    /// Whether every capability in `other` is present in `self`.
    pub const fn covers(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    const fn bit(cap: Capability) -> u8 {
        match cap {
            Capability::Read => 1 << 0,
            Capability::Write => 1 << 1,
            Capability::Execute => 1 << 2,
            Capability::Share => 1 << 3,
        }
    }
}

/// A recorded grant of capabilities over a resource.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ShareGrant {
    /// Monotonic registry sequence number — unique grant id, doubles as
    /// logical timestamp (ordering only; wall-clock comes later).
    pub id: u32,
    /// Resource that issued the grant (must hold `Share` or own it).
    pub granter: ResourceId,
    /// Resource receiving the grant.
    pub grantee: ResourceId,
    /// Resource the capabilities apply to.
    pub resource: ResourceId,
    /// Capabilities delegated.
    pub capabilities: CapabilitySet,
}
