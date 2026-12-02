//! The kernel: registry + log facade.
//!
//! Every registry operation that can fail is wrapped so the failure is
//! logged with the resource's trust level at the time — accountability
//! by construction (guide.md §Logging & Debug, vision principle 4).

use crate::log::{error_str, Level, Logger};
use crate::Output;
use resource_core::{
    Capability, CapabilitySet, KernelError, PresenceState, Registry, ResourceId, ResourceType,
    TrustLevel,
};

/// The kernel state: the resource registry plus the log sink.
pub struct Kernel<'a> {
    /// The registry — public so drivers/catalog code can enumerate.
    pub registry: Registry,
    logger: Logger<'a>,
}

impl<'a> Kernel<'a> {
    pub fn new(out: &'a mut dyn Output) -> Self {
        Self {
            registry: Registry::new(),
            logger: Logger::new(out),
        }
    }

    /// Plain log line.
    pub fn log(&mut self, level: Level, msg: &str) {
        self.logger.line(level, msg);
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

    /// Presence transition — logged on failure (unknown resource).
    pub fn set_presence(
        &mut self,
        id: ResourceId,
        presence: PresenceState,
    ) -> Result<(), KernelError> {
        let result = self.registry.set_presence(id, presence);
        self.note(id, "set_presence", result)
    }

    /// Record observed misbehavior — demotes trust one level.
    pub fn observe_misbehavior(&mut self, id: ResourceId) -> Result<(), KernelError> {
        let result = self.registry.observe_misbehavior(id);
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
        let result = self
            .registry
            .grant(granter, grantee, resource, capabilities);
        if let Err(err) = result {
            self.log_failure(resource, "grant", err);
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

/// Operation name for capability checks — stable log vocabulary.
fn cap_op(cap: Capability) -> &'static str {
    match cap {
        Capability::Read => "read",
        Capability::Write => "write",
        Capability::Execute => "execute",
        Capability::Share => "share",
    }
}
