//! Host test for P1-5 wiring: grant decisions log the grantee's
//! reputation tier, and misbehavior feeds the reputation axis.

use resource_core::{Capability, CapabilitySet, PresenceState, ResourceType, TrustLevel};
use trellis_kernel::kernel::Kernel;
use trellis_kernel::Output;

struct Capture {
    buf: String,
}

impl Output for Capture {
    fn write_str(&mut self, s: &str) {
        self.buf.push_str(s);
    }
}

#[test]
fn grant_logs_grantee_reputation_tier() {
    let mut cap = Capture { buf: String::new() };
    {
        let mut kernel = Kernel::new(&mut cap);
        let device = kernel
            .register(
                ResourceType::Device,
                CapabilitySet::EMPTY.with(Capability::Write),
                TrustLevel::Nominal,
                PresenceState::Present,
                resource_core::ResourceId::INVALID,
            )
            .unwrap();
        let client = kernel
            .register(
                ResourceType::Application,
                CapabilitySet::EMPTY,
                TrustLevel::Nominal,
                PresenceState::Present,
                resource_core::ResourceId::INVALID,
            )
            .unwrap();
        kernel
            .grant(
                resource_core::ResourceId::INVALID,
                client,
                device,
                CapabilitySet::EMPTY.with(Capability::Write),
            )
            .unwrap();
    }
    // Unknown actors sit at baseline 10.00 → "standard" tier.
    assert!(
        cap.buf.contains("grantee_rep=standard"),
        "log was: {}",
        cap.buf
    );
}

#[test]
fn misbehavior_penalizes_actor_reputation() {
    let mut cap = Capture { buf: String::new() };
    {
        let mut kernel = Kernel::new(&mut cap);
        let dev = kernel
            .register(
                ResourceType::Device,
                CapabilitySet::EMPTY.with(Capability::Write),
                TrustLevel::Nominal,
                PresenceState::Present,
                resource_core::ResourceId::INVALID,
            )
            .unwrap();
        let before = kernel.reputation.score(dev);
        kernel.observe_misbehavior(dev).unwrap();
        let after = kernel.reputation.score(dev);
        // One misbehavior = one failed interaction + 1.00 penalty.
        assert!(after < before, "before={} after={}", before, after);
        assert!(kernel.reputation.get(dev).is_some());
    }
}
