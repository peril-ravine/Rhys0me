//! The kernel: registry + log facade.
//!
//! Every registry operation that can fail is wrapped so the failure is
//! logged with the resource's trust level at the time — accountability
//! by construction (guide.md §Logging & Debug, vision principle 4).

use crate::log::{error_str, Level, LineBuf, Logger};
use crate::{Clock, Output};
use core::fmt::Write;
use resource_core::reputation::{ReputationTable, PENALTY_MISBEHAVIOR};
use resource_core::snapshot::{self, BlockDevice, RestoreInfo, SnapshotError};
use resource_core::{
    Capability, CapabilitySet, KernelError, PresenceState, Registry, ResourceId, ResourceType,
    TrustLevel,
};

/// The kernel state: the resource registry, actor reputations, and the
/// log sink.
pub struct Kernel<'a> {
    /// The registry — public so drivers/catalog code can enumerate.
    pub registry: Registry,
    /// Actor reputation scores (ADR 0001: separate axis from resource
    /// `TrustLevel`). Not yet persisted — rebuilt from events.
    pub reputation: ReputationTable,
    logger: Logger<'a>,
}

impl<'a> Kernel<'a> {
    pub fn new(out: &'a mut dyn Output) -> Self {
        Self {
            registry: Registry::new(),
            reputation: ReputationTable::new(),
            logger: Logger::new(out),
        }
    }

    /// Attach a wall clock — log lines gain UTC timestamps and new
    /// grants record `issued_at`. Call before the first `log` to stamp
    /// the whole boot. Boards without a clock never call this.
    pub fn set_clock(&mut self, clock: &'a dyn Clock) {
        self.logger.set_clock(clock);
    }

    /// Wall-clock seconds, or 0 when no clock is fitted.
    fn now(&self) -> u64 {
        self.logger.now()
    }

    /// Plain log line.
    pub fn log(&mut self, level: Level, msg: &str) {
        self.logger.line(level, msg);
    }

    /// Formatted log line — `format_args!` for composed messages.
    pub fn log_fmt(&mut self, level: Level, args: core::fmt::Arguments<'_>) {
        self.logger.line_fmt(level, args);
    }

    /// Register a resource. Registration failure (registry full) is
    /// logged without a resource context.
    pub fn register(
        &mut self,
        rtype: ResourceType,
        capabilities: CapabilitySet,
        trust: TrustLevel,
        presence: PresenceState,
        owner: ResourceId,
    ) -> Result<ResourceId, KernelError> {
        let result = self
            .registry
            .register(rtype, capabilities, trust, presence, owner);
        if let Err(err) = result {
            let msg = match err {
                KernelError::RegistryFull => "register failed: registry_full",
                _ => "register failed",
            };
            self.log(Level::Error, msg);
        }
        result
    }

    /// [`register`](Self::register) with a hardware identity tag —
    /// bus enumeration uses this so re-scans deduplicate restored
    /// records via [`Registry::find_by_hw_id`].
    pub fn register_hw(
        &mut self,
        rtype: ResourceType,
        capabilities: CapabilitySet,
        trust: TrustLevel,
        presence: PresenceState,
        owner: ResourceId,
        hw_id: u64,
    ) -> Result<ResourceId, KernelError> {
        let result = self
            .registry
            .register_hw(rtype, capabilities, trust, presence, owner, hw_id);
        if let Err(err) = result {
            let msg = match err {
                KernelError::RegistryFull => "register_hw failed: registry_full",
                _ => "register_hw failed",
            };
            self.log(Level::Error, msg);
        }
        result
    }

    /// Assign a catalog name — manifest names, synthesized bus names,
    /// process names (P2-6). Metadata for humans/discovery; `ResourceId`
    /// remains the only capability token.
    pub fn set_name(&mut self, id: ResourceId, name: &str) -> Result<(), KernelError> {
        self.registry.set_name(id, name)
    }

    /// Presence transition — logged when the state actually changes
    /// (hotplug events are rare; the log is the audit trail).
    pub fn set_presence(
        &mut self,
        id: ResourceId,
        presence: PresenceState,
    ) -> Result<(), KernelError> {
        let before = self.registry.get(id).map(|r| r.presence);
        let result = self.registry.set_presence(id, presence);
        if let (Ok(()), Some(was)) = (&result, before) {
            if was != presence {
                self.log_fmt(
                    Level::Info,
                    format_args!(
                        "presence: resource=0x{:08x} {} -> {}",
                        id.0,
                        crate::log::presence_str(was),
                        crate::log::presence_str(presence)
                    ),
                );
            }
        }
        self.note(id, "set_presence", result)
    }

    /// Record observed misbehavior — demotes the resource's trust one
    /// level AND feeds the actor-reputation axis (a failed interaction
    /// plus a penalty). The two axes stay separate per ADR 0001.
    pub fn observe_misbehavior(&mut self, id: ResourceId) -> Result<(), KernelError> {
        let result = self.registry.observe_misbehavior(id);
        if result.is_ok() {
            self.reputation.record_failure(id);
            self.reputation.add_penalty(id, PENALTY_MISBEHAVIOR);
        }
        self.note(id, "observe_misbehavior", result)
    }

    /// Record a share grant.
    pub fn grant(
        &mut self,
        granter: ResourceId,
        grantee: ResourceId,
        resource: ResourceId,
        capabilities: CapabilitySet,
    ) -> Result<u32, KernelError> {
        let issued_at = self.now();
        let result = self
            .registry
            .grant(granter, grantee, resource, capabilities, issued_at);
        match result {
            // Grant decisions log the grantee's reputation tier —
            // consulted, not yet enforced (P1-5).
            Ok(gid) => self.log_fmt(
                Level::Info,
                format_args!(
                    "grant {} grantee_rep={}",
                    gid,
                    self.reputation.tier(grantee).as_str()
                ),
            ),
            Err(err) => self.log_failure(resource, "grant", err),
        }
        result
    }

    /// Revoke a grant by id.
    pub fn revoke(&mut self, grant_id: u32) -> Result<(), KernelError> {
        let result = self.registry.revoke(grant_id);
        if let Err(err) = result {
            self.log(Level::Error, error_str(err));
        }
        result
    }

    /// Authorize an operation: presence + capability, failure logged
    /// with the resource's trust level.
    pub fn authorize(
        &mut self,
        holder: ResourceId,
        resource: ResourceId,
        cap: Capability,
    ) -> Result<(), KernelError> {
        let result = self.registry.authorize(holder, resource, cap).map(|_| ());
        if let Err(err) = result {
            self.log_failure(resource, cap_op(cap), err);
        }
        result
    }

    /// Save the registry as a snapshot image on `dev` (ADR 0002 slot
    /// ring). Returns the generation written. Failures are logged.
    pub fn save_snapshot(&mut self, dev: &mut dyn BlockDevice) -> Result<u32, SnapshotError> {
        let result = snapshot::save_to_device(dev, &self.registry);
        match result {
            Ok(gen) => {
                let mut b = LineBuf::new();
                let _ = write!(b, "snapshot saved gen={}", gen);
                self.logger.line(Level::Info, b.as_str());
            }
            Err(err) => self.log(Level::Error, snapshot_err(err)),
        }
        result
    }

    /// Restore the newest valid snapshot from `dev` into the registry.
    /// `NoValidImage` is reported, not logged as an error — an empty
    /// ring on first boot is normal.
    pub fn restore_snapshot(
        &mut self,
        dev: &mut dyn BlockDevice,
    ) -> Result<RestoreInfo, SnapshotError> {
        let result = snapshot::restore_from_device(dev, &mut self.registry);
        match result {
            Ok(info) => {
                // Counts go in the message — restore outcome is
                // accountability-relevant (dropped grants especially).
                let mut b = LineBuf::new();
                let _ = write!(
                    b,
                    "snapshot restored: res={} grants={} dropped={}",
                    info.resources, info.grants, info.dropped_grants
                );
                self.logger.line(Level::Info, b.as_str());
            }
            Err(SnapshotError::NoValidImage) => {
                self.log(Level::Info, "no snapshot found — fresh boot");
            }
            Err(err) => self.log(Level::Error, snapshot_err(err)),
        }
        result
    }

    /// Run a registry op and log its failure against `id`.
    fn note<T>(
        &mut self,
        id: ResourceId,
        op: &str,
        result: Result<T, KernelError>,
    ) -> Result<T, KernelError> {
        if let Err(err) = result {
            self.log_failure(id, op, err);
        }
        result
    }

    /// Structured failure log: what failed, which resource, its trust
    /// level *at the time*, and the error.
    fn log_failure(&mut self, resource: ResourceId, op: &str, err: KernelError) {
        let trust = self.registry.get(resource).map(|r| r.trust);
        self.logger
            .event(Level::Error, resource, trust, op, error_str(err));
    }
}

/// SnapshotError as a stable log token.
fn snapshot_err(err: SnapshotError) -> &'static str {
    match err {
        SnapshotError::BufferTooSmall => "snapshot_buffer_too_small",
        SnapshotError::BadHeader => "snapshot_bad_header",
        SnapshotError::UnsupportedVersion => "snapshot_unsupported_version",
        SnapshotError::SectionCrc => "snapshot_section_crc",
        SnapshotError::Malformed => "snapshot_malformed",
        SnapshotError::NoValidImage => "snapshot_no_valid_image",
        SnapshotError::Device => "snapshot_device_error",
    }
}

/// Operation name for capability checks — stable log vocabulary.
fn cap_op(cap: Capability) -> &'static str {
    match cap {
        Capability::Read => "read",
        Capability::Write => "write",
        Capability::Execute => "execute",
        Capability::Share => "share",
    }
}
