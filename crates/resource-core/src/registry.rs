//! The resource registry — fixed-capacity, allocation-free.
//!
//! The kernel's primary job per spec.md: resource lifecycle — enumerate,
//! register, share, revoke, track trust. All state is plain data so the
//! graph stays inspectable (ADR 0001).
//!
//! `ResourceId::INVALID` is the kernel itself: it owns kernel resources
//! implicitly and may grant over anything. Phase 0 has no unregister —
//! lifecycle ends in `PresenceState::Absent`, not deletion.

use crate::grant::{CapabilitySet, ShareGrant};
use crate::{Capability, KernelError, PresenceState, ResourceId, ResourceType, TrustLevel};

/// Maximum simultaneously registered resources.
pub const MAX_RESOURCES: usize = 64;

/// Maximum simultaneously recorded share grants.
pub const MAX_GRANTS: usize = 64;

/// A registered resource — plain data, no behavior (drivers supply ops
/// behind the catalog abstraction).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Resource {
    /// Registry-issued handle (index + generation).
    pub id: ResourceId,
    /// What kind of resource this is.
    pub rtype: ResourceType,
    /// Operations this resource offers.
    pub capabilities: CapabilitySet,
    /// Character when present — see [`TrustLevel`].
    pub trust: TrustLevel,
    /// Location/availability — see [`PresenceState`].
    pub presence: PresenceState,
    /// Holding resource; `ResourceId::INVALID` = kernel-owned.
    pub owner: ResourceId,
}

#[derive(Clone, Copy)]
struct Entry {
    generation: u16,
    resource: Resource,
}

/// Fixed-capacity resource registry. `const`-constructible for static
/// kernel allocation; no heap, no async.
pub struct Registry {
    entries: [Option<Entry>; MAX_RESOURCES],
    grants: [Option<ShareGrant>; MAX_GRANTS],
    /// Monotonic counter — grant ids and logical ordering. Real
    /// timestamps arrive with a clock in later phases.
    seq: u32,
}

impl Registry {
    pub const fn new() -> Self {
        Self {
            entries: [None; MAX_RESOURCES],
            grants: [None; MAX_GRANTS],
            seq: 0,
        }
    }

    /// Register a resource and return its handle.
    ///
    /// `owner` is the holding resource; pass `ResourceId::INVALID` for
    /// kernel-owned. Kernel-owned resources are accessible only to the
    /// kernel until a grant delegates them.
    pub fn register(
        &mut self,
        rtype: ResourceType,
        capabilities: CapabilitySet,
        trust: TrustLevel,
        presence: PresenceState,
        owner: ResourceId,
    ) -> Result<ResourceId, KernelError> {
        let slot = self
            .entries
            .iter()
            .position(Option::is_none)
            .ok_or(KernelError::RegistryFull)?;

        // Slots are never freed in Phase 0, so generation is always 1;
        // the machinery exists for future slot recycling.
        let generation = 1u16;
        let id = ResourceId::new(slot as u16, generation);

        self.entries[slot] = Some(Entry {
            generation,
            resource: Resource {
                id,
                rtype,
                capabilities,
                trust,
                presence,
                owner,
            },
        });
        Ok(id)
    }

    /// Look up a resource by handle. Stale ids (wrong generation) miss.
    pub fn get(&self, id: ResourceId) -> Option<&Resource> {
        let entry = self.entries.get(id.index() as usize)?.as_ref()?;
        (entry.generation == id.generation()).then_some(&entry.resource)
    }

    fn get_mut(&mut self, id: ResourceId) -> Option<&mut Resource> {
        let entry = self.entries.get_mut(id.index() as usize)?.as_mut()?;
        if entry.generation != id.generation() {
            return None;
        }
        Some(&mut entry.resource)
    }

    /// Iterate all registered resources (for enumeration/logging).
    pub fn iter(&self) -> impl Iterator<Item = &Resource> {
        self.entries.iter().flatten().map(|entry| &entry.resource)
    }

    /// Update presence. Absence never touches trust — the spec's core
    /// invariant, enforced structurally: this method cannot see `trust`.
    pub fn set_presence(
        &mut self,
        id: ResourceId,
        presence: PresenceState,
    ) -> Result<(), KernelError> {
        self.get_mut(id)
            .map(|r| r.presence = presence)
            .ok_or(KernelError::UnknownResource)
    }

    /// Record observed misbehavior and demote trust one level.
    ///
    /// This is the *only* trust mutation path in Phase 0 — trust changes
    /// through observed misbehavior while present, never through absence
    /// (spec.md §Trust Levels & Presence). `Untrusted` is terminal.
    pub fn observe_misbehavior(&mut self, id: ResourceId) -> Result<(), KernelError> {
        let resource = self.get_mut(id).ok_or(KernelError::UnknownResource)?;
        resource.trust = match resource.trust {
            TrustLevel::Trusted => TrustLevel::Nominal,
            TrustLevel::Nominal => TrustLevel::Degraded,
            TrustLevel::Degraded | TrustLevel::Untrusted => TrustLevel::Untrusted,
        };
        Ok(())
    }

    /// Record a share grant. The granter must own the resource or hold
    /// `Share` over it; the kernel (`ResourceId::INVALID`) may grant
    /// anything. Grants are additive and never expire in Phase 0.
    pub fn grant(
        &mut self,
        granter: ResourceId,
        grantee: ResourceId,
        resource: ResourceId,
        capabilities: CapabilitySet,
    ) -> Result<u32, KernelError> {
        if self.get(resource).is_none() {
            return Err(KernelError::UnknownGrantParty);
        }
        if self.get(grantee).is_none() {
            return Err(KernelError::UnknownGrantParty);
        }
        // The granter itself need not be a registered resource — the
        // kernel (INVALID) is always a valid granter.
        if granter.is_valid() && self.get(granter).is_none() {
            return Err(KernelError::UnknownGrantParty);
        }
        if !self.holds_capability(granter, resource, Capability::Share) {
            return Err(KernelError::PermissionDenied);
        }

        let slot = self
            .grants
            .iter()
            .position(Option::is_none)
            .ok_or(KernelError::RegistryFull)?;

        self.seq = self.seq.wrapping_add(1).max(1);
        let grant = ShareGrant {
            id: self.seq,
            granter,
            grantee,
            resource,
            capabilities,
        };
        self.grants[slot] = Some(grant);
        Ok(grant.id)
    }

    /// Revoke a grant by id.
    pub fn revoke(&mut self, grant_id: u32) -> Result<(), KernelError> {
        let slot = self
            .grants
            .iter()
            .position(|g| g.is_some_and(|g| g.id == grant_id))
            .ok_or(KernelError::UnknownGrantParty)?;
        self.grants[slot] = None;
        Ok(())
    }

    /// Whether `holder` may perform `cap` on `resource` right now.
    ///
    /// Order of checks: resource exists → presence is `Present` →
    /// capability held (owner, kernel, or covering grant). Presence is
    /// enforced here because Phase 0 treats all registry operations as
    /// requiring a present resource; finer per-op presence policy is a
    /// later refinement.
    pub fn authorize(
        &self,
        holder: ResourceId,
        resource: ResourceId,
        cap: Capability,
    ) -> Result<&Resource, KernelError> {
        let resource_ref = self.get(resource).ok_or(KernelError::UnknownResource)?;
        if resource_ref.presence != PresenceState::Present {
            return Err(KernelError::BadPresence);
        }
        if self.holds_capability(holder, resource, cap) {
            Ok(resource_ref)
        } else {
            Err(KernelError::GrantMissing)
        }
    }

    /// Raw capability check without presence enforcement — used by
    /// `grant()` (you may delegate over an absent resource) and by
    /// callers that handle presence themselves.
    fn holds_capability(&self, holder: ResourceId, resource: ResourceId, cap: Capability) -> bool {
        // The kernel and the owner hold everything.
        if !holder.is_valid() || holder == self.owner_of(resource) {
            return true;
        }
        self.grants
            .iter()
            .flatten()
            .any(|g| g.grantee == holder && g.resource == resource && g.capabilities.contains(cap))
    }

    fn owner_of(&self, resource: ResourceId) -> ResourceId {
        self.get(resource)
            .map(|r| r.owner)
            .unwrap_or(ResourceId::INVALID)
    }
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}
