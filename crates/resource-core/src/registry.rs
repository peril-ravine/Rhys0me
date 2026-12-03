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

/// Fixed capacity for a resource's catalog name — manifest names
/// ("uart0"), synthesized bus names ("pci:0a:1f.2"), process names.
/// Zero-padded; `Resource::name_str` reads up to the first NUL.
pub const NAME_LEN: usize = 16;

/// A registered resource — plain data, no behavior (drivers supply ops
/// behind the catalog abstraction).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Resource {
    /// Registry-issued handle (index + generation).
    pub id: ResourceId,
    /// Catalog name — zero-padded ASCII, empty = unnamed.
    pub name: [u8; NAME_LEN],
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
    /// Hardware identity for deduplication across snapshot restores —
    /// e.g. packed PCI BDF+VID+DID+class. `0` = no hardware identity
    /// (manifest/software resources). Lets re-enumeration find the
    /// restored record instead of double-registering (P2-4).
    pub hw_id: u64,
}

impl Resource {
    /// Catalog name as a string slice — bytes up to the first NUL.
    /// Names are manifest/synthesized ASCII; non-UTF8 tails read as "".
    pub fn name_str(&self) -> &str {
        let end = self.name.iter().position(|&b| b == 0).unwrap_or(NAME_LEN);
        core::str::from_utf8(&self.name[..end]).unwrap_or("")
    }

    /// Name length in bytes (excluding padding).
    pub fn name_len(&self) -> usize {
        self.name.iter().position(|&b| b == 0).unwrap_or(NAME_LEN)
    }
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
        self.register_hw(rtype, capabilities, trust, presence, owner, 0)
    }

    /// [`register`](Self::register) with a hardware identity tag —
    /// used by bus enumeration so re-scans (and snapshot restores)
    /// deduplicate on [`Resource::hw_id`] instead of double-registering.
    pub fn register_hw(
        &mut self,
        rtype: ResourceType,
        capabilities: CapabilitySet,
        trust: TrustLevel,
        presence: PresenceState,
        owner: ResourceId,
        hw_id: u64,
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
                name: [0; NAME_LEN],
                rtype,
                capabilities,
                trust,
                presence,
                owner,
                hw_id,
            },
        });
        Ok(id)
    }

    /// First resource carrying this hardware identity, if any.
    /// `hw_id == 0` never matches (software resources have no identity).
    pub fn find_by_hw_id(&self, hw_id: u64) -> Option<ResourceId> {
        if hw_id == 0 {
            return None;
        }
        self.entries
            .iter()
            .flatten()
            .find(|e| e.resource.hw_id == hw_id)
            .map(|e| e.resource.id)
    }

    /// Assign a catalog name — manifest names, synthesized bus names,
    /// process names. Truncates at NAME_LEN; empty string clears.
    /// Names are metadata for humans and discovery, never a security
    /// boundary: `ResourceId` remains the only capability token.
    pub fn set_name(&mut self, id: ResourceId, name: &str) -> Result<(), KernelError> {
        let r = self.get_mut(id).ok_or(KernelError::UnknownResource)?;
        r.name = [0; NAME_LEN];
        let n = name.len().min(NAME_LEN);
        r.name[..n].copy_from_slice(&name.as_bytes()[..n]);
        Ok(())
    }

    /// First resource with this catalog name — the discovery
    /// primitive for "find uart0" lookups. Names are not unique by
    /// contract; first match wins (manifest order is deterministic).
    pub fn find_by_name(&self, name: &str) -> Option<ResourceId> {
        self.entries
            .iter()
            .flatten()
            .find(|e| e.resource.name_str() == name)
            .map(|e| e.resource.id)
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

    /// Iterate all recorded share grants (for enumeration/persistence).
    pub fn grants(&self) -> impl Iterator<Item = &ShareGrant> {
        self.grants.iter().flatten()
    }

    /// Iterate all registered resources (for enumeration/logging).
    pub fn iter(&self) -> impl Iterator<Item = &Resource> {
        self.entries.iter().flatten().map(|entry| &entry.resource)
    }

    /// Replace the entire registry state with `resources` + `grants`.
    ///
    /// Used by snapshot restore: the caller has already validated the
    /// image (magic/version/CRC). This method performs *semantic*
    /// validation — well-formed ids, in-range slots, no duplicate
    /// resource slots — and drops grants that reference unknown parties
    /// rather than failing the whole restore. Returns what was applied.
    pub fn restore_records(
        &mut self,
        resources: &[Resource],
        grants: &[ShareGrant],
    ) -> RestoreOutcome {
        // Clear first — restore replaces state wholesale.
        self.entries = [None; MAX_RESOURCES];
        self.grants = [None; MAX_GRANTS];
        self.seq = 0;

        let mut outcome = RestoreOutcome::default();
        for resource in resources {
            let index = resource.id.index() as usize;
            if !resource.id.is_valid() || index >= MAX_RESOURCES || self.entries[index].is_some() {
                continue;
            }
            self.entries[index] = Some(Entry {
                generation: resource.id.generation(),
                resource: *resource,
            });
            outcome.resources += 1;
        }

        for grant in grants {
            // granter may be INVALID (kernel); grantee + resource must
            // resolve to restored entries.
            let parties_ok = self.get(grant.resource).is_some()
                && self.get(grant.grantee).is_some()
                && (!grant.granter.is_valid() || self.get(grant.granter).is_some());
            if !parties_ok {
                outcome.dropped_grants += 1;
                continue;
            }
            if let Some(slot) = self.grants.iter().position(Option::is_none) {
                self.grants[slot] = Some(*grant);
                self.seq = self.seq.max(grant.id);
                outcome.grants += 1;
            } else {
                outcome.dropped_grants += 1;
            }
        }
        outcome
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
    /// anything. Grants are additive and never expire. `issued_at` is
    /// the caller's wall-clock timestamp (0 = no clock) — the registry
    /// stays clock-free; ordering authority is `id`/`seq`.
    pub fn grant(
        &mut self,
        granter: ResourceId,
        grantee: ResourceId,
        resource: ResourceId,
        capabilities: CapabilitySet,
        issued_at: u64,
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
            issued_at,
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

/// What a snapshot restore actually applied — for logging/accountability.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct RestoreOutcome {
    /// Resource records placed into the registry.
    pub resources: usize,
    /// Grant records placed into the registry.
    pub grants: usize,
    /// Grant records dropped (unknown parties or grant table full).
    pub dropped_grants: usize,
}
