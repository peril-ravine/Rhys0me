//! Host-side tests for the resource registry — the spec invariants that
//! must hold before any kernel code depends on them.

use resource_core::grant::CapabilitySet;
use resource_core::{
    Capability, KernelError, PresenceState, Registry, ResourceId, ResourceType, TrustLevel,
    MAX_GRANTS, MAX_RESOURCES,
};

const CAPS_RW: CapabilitySet = CapabilitySet(0b0011); // read + write

fn kernel_owned(reg: &mut Registry, rtype: ResourceType) -> ResourceId {
    reg.register(
        rtype,
        CAPS_RW,
        TrustLevel::Nominal,
        PresenceState::Present,
        ResourceId::INVALID,
    )
    .expect("register")
}

#[test]
fn register_and_lookup() {
    let mut reg = Registry::new();
    let id = kernel_owned(&mut reg, ResourceType::Sensor);

    let r = reg.get(id).expect("registered resource");
    assert_eq!(r.id, id);
    assert_eq!(r.rtype, ResourceType::Sensor);
    assert_eq!(r.trust, TrustLevel::Nominal);
    assert_eq!(r.presence, PresenceState::Present);
    assert_eq!(r.owner, ResourceId::INVALID);
}

#[test]
fn invalid_id_misses() {
    let reg = Registry::new();
    assert!(reg.get(ResourceId::INVALID).is_none());
    assert!(reg.get(ResourceId::new(0, 99)).is_none());
}

#[test]
fn registry_full_returns_error() {
    let mut reg = Registry::new();
    for _ in 0..MAX_RESOURCES {
        kernel_owned(&mut reg, ResourceType::Other);
    }
    assert_eq!(
        reg.register(
            ResourceType::Other,
            CAPS_RW,
            TrustLevel::Nominal,
            PresenceState::Present,
            ResourceId::INVALID,
        ),
        Err(KernelError::RegistryFull)
    );
}

#[test]
fn presence_transitions_do_not_touch_trust() {
    let mut reg = Registry::new();
    let id = kernel_owned(&mut reg, ResourceType::Storage);

    // The spec invariant: absence is a state, not a judgment.
    for state in [
        PresenceState::Absent,
        PresenceState::Stale,
        PresenceState::Unreachable,
        PresenceState::Present,
    ] {
        reg.set_presence(id, state).expect("set presence");
        assert_eq!(reg.get(id).expect("resource").trust, TrustLevel::Nominal);
        assert_eq!(reg.get(id).expect("resource").presence, state);
    }
}

#[test]
fn unknown_resource_errors() {
    let mut reg = Registry::new();
    let bogus = ResourceId::new(200, 1);
    assert_eq!(
        reg.set_presence(bogus, PresenceState::Absent),
        Err(KernelError::UnknownResource)
    );
    assert_eq!(
        reg.observe_misbehavior(bogus),
        Err(KernelError::UnknownResource)
    );
}

#[test]
fn misbehavior_demotes_trust_stepwise() {
    let mut reg = Registry::new();
    let id = kernel_owned(&mut reg, ResourceType::Network);

    reg.observe_misbehavior(id).expect("misbehavior");
    assert_eq!(reg.get(id).unwrap().trust, TrustLevel::Degraded);
    reg.observe_misbehavior(id).expect("misbehavior");
    assert_eq!(reg.get(id).unwrap().trust, TrustLevel::Untrusted);
    reg.observe_misbehavior(id).expect("misbehavior");
    assert_eq!(reg.get(id).unwrap().trust, TrustLevel::Untrusted); // terminal
}

#[test]
fn kernel_owns_and_authorizes() {
    let mut reg = Registry::new();
    let id = kernel_owned(&mut reg, ResourceType::Memory);

    // Kernel (INVALID holder) may do anything to a kernel resource.
    assert!(reg
        .authorize(ResourceId::INVALID, id, Capability::Write)
        .is_ok());

    // A random registered resource may not.
    let other = kernel_owned(&mut reg, ResourceType::Sensor);
    assert_eq!(
        reg.authorize(other, id, Capability::Read),
        Err(KernelError::GrantMissing)
    );
}

#[test]
fn absent_resource_denies_authorization() {
    let mut reg = Registry::new();
    let id = kernel_owned(&mut reg, ResourceType::Storage);
    reg.set_presence(id, PresenceState::Absent).unwrap();

    assert_eq!(
        reg.authorize(ResourceId::INVALID, id, Capability::Read),
        Err(KernelError::BadPresence)
    );
}

#[test]
fn grant_enables_capability_for_grantee() {
    let mut reg = Registry::new();
    let sensor = kernel_owned(&mut reg, ResourceType::Sensor);
    let reader = kernel_owned(&mut reg, ResourceType::Application);

    let grant_id = reg
        .grant(
            ResourceId::INVALID, // kernel grants
            reader,
            sensor,
            CapabilitySet(0b0001), // read only
            0,
        )
        .expect("grant");

    // Grantee can read...
    assert!(reg.authorize(reader, sensor, Capability::Read).is_ok());
    // ...but not write.
    assert_eq!(
        reg.authorize(reader, sensor, Capability::Write),
        Err(KernelError::GrantMissing)
    );
    // ...and not share onward (no Share capability granted).
    let fourth = kernel_owned(&mut reg, ResourceType::Other);
    assert_eq!(
        reg.grant(reader, fourth, sensor, CapabilitySet::ALL, 0),
        Err(KernelError::PermissionDenied)
    );

    // Revoke removes the capability.
    reg.revoke(grant_id).expect("revoke");
    assert_eq!(
        reg.authorize(reader, sensor, Capability::Read),
        Err(KernelError::GrantMissing)
    );
}

#[test]
fn non_owner_cannot_grant_without_share_capability() {
    let mut reg = Registry::new();
    let sensor = kernel_owned(&mut reg, ResourceType::Sensor);
    let app = kernel_owned(&mut reg, ResourceType::Application);
    let third = kernel_owned(&mut reg, ResourceType::Other);

    // `app` holds no capabilities over `sensor` — cannot grant.
    assert_eq!(
        reg.grant(app, third, sensor, CapabilitySet::ALL, 0),
        Err(KernelError::PermissionDenied)
    );
}

#[test]
fn grant_with_share_capability_can_sublicense() {
    let mut reg = Registry::new();
    let sensor = kernel_owned(&mut reg, ResourceType::Sensor);
    let app = kernel_owned(&mut reg, ResourceType::Application);
    let third = kernel_owned(&mut reg, ResourceType::Other);

    // Kernel grants app read+share over sensor.
    reg.grant(
        ResourceId::INVALID,
        app,
        sensor,
        CapabilitySet(0b1001), // read + share
        0,
    )
    .unwrap();

    // app can now sublicense read to third.
    reg.grant(app, third, sensor, CapabilitySet(0b0001), 0)
        .expect("sublicense");
    assert!(reg.authorize(third, sensor, Capability::Read).is_ok());
}

#[test]
fn grant_rejects_unknown_parties() {
    let mut reg = Registry::new();
    let sensor = kernel_owned(&mut reg, ResourceType::Sensor);
    let app = kernel_owned(&mut reg, ResourceType::Application);

    assert_eq!(
        reg.grant(
            ResourceId::INVALID,
            app,
            ResourceId::new(250, 1),
            CapabilitySet::ALL,
            0
        ),
        Err(KernelError::UnknownGrantParty)
    );
    assert_eq!(
        reg.grant(
            ResourceId::INVALID,
            ResourceId::new(251, 1),
            sensor,
            CapabilitySet::ALL,
            0
        ),
        Err(KernelError::UnknownGrantParty)
    );
    assert_eq!(
        reg.grant(ResourceId::new(252, 1), app, sensor, CapabilitySet::ALL, 0),
        Err(KernelError::UnknownGrantParty)
    );
}

#[test]
fn grants_table_full_returns_error() {
    let mut reg = Registry::new();
    let sensor = kernel_owned(&mut reg, ResourceType::Sensor);
    let app = kernel_owned(&mut reg, ResourceType::Application);

    for _ in 0..MAX_GRANTS {
        reg.grant(ResourceId::INVALID, app, sensor, CapabilitySet::ALL, 0)
            .expect("grant");
    }
    assert_eq!(
        reg.grant(ResourceId::INVALID, app, sensor, CapabilitySet::ALL, 0),
        Err(KernelError::RegistryFull)
    );
}

#[test]
fn revoke_unknown_grant_errors() {
    let mut reg = Registry::new();
    assert_eq!(reg.revoke(999), Err(KernelError::UnknownGrantParty));
}

#[test]
fn iteration_covers_all_entries() {
    let mut reg = Registry::new();
    kernel_owned(&mut reg, ResourceType::Sensor);
    kernel_owned(&mut reg, ResourceType::Memory);
    kernel_owned(&mut reg, ResourceType::Driver);
    assert_eq!(reg.iter().count(), 3);
}
