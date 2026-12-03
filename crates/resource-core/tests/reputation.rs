//! Host tests for actor reputation — ports the platform's
//! ReputationCalculatorTest cases (trellis-core, PHP) to fixed-point.

use resource_core::reputation::ReputationTier::*;
use resource_core::reputation::{
    can_participate, decay, resolve_conflict, score, tier, ReputationInput, ReputationTable,
    BASE_SCORE, DECAY_FLOOR, MAX_SCORE, PENALTY_MISBEHAVIOR,
};
use resource_core::Registry;
use resource_core::{ResourceId, ResourceType};

fn input(successful: u32, failed: u32, uptime: u16, contributions: u32) -> ReputationInput {
    ReputationInput {
        successful,
        failed,
        uptime_pct: uptime,
        contributions,
        penalties: 0,
    }
}

// --- Formula (ports PHP ReputationCalculatorTest) ---

#[test]
fn calculate_applies_the_full_formula() {
    // Base 10 + activity(80/100*20=16) + reliability(15) + contribution(10*0.5=5) = 46
    assert_eq!(score(&input(80, 20, 100, 10)), 4600);
}

#[test]
fn calculate_caps_at_formula_max() {
    // The formula tops out at 10+20+15+25 = 70.00 — contribution is
    // capped at 25, so 100 is unreachable by design (platform parity).
    let i = input(1000, 0, 100, 1000);
    assert_eq!(score(&i), 7000);
    assert!(score(&i) <= MAX_SCORE);
}

#[test]
fn calculate_handles_zero_tasks_without_division_error() {
    // Base 10 + 0 activity + reliability(15) + 0 contribution = 25
    assert_eq!(score(&input(0, 0, 100, 0)), 2500);
}

#[test]
fn penalties_reduce_score() {
    let mut i = input(80, 20, 100, 10);
    i.penalties = 600; // -6.00
    assert_eq!(score(&i), 4000);
}

#[test]
fn penalties_clamp_at_zero() {
    let mut i = input(0, 0, 0, 0);
    i.penalties = 50_000;
    assert_eq!(score(&i), 0);
}

// --- Decay ---

#[test]
fn decay_floors_at_5() {
    assert_eq!(decay(1000, 100), DECAY_FLOOR);
    assert_eq!(decay(600, 365), DECAY_FLOOR);
}

#[test]
fn decay_leaves_active_actors_unchanged() {
    assert_eq!(decay(4000, 0), 4000);
}

#[test]
fn decay_scales_with_inactivity() {
    // score 50.00, 10 days: penalty = 10*5000/200 = 250 → 4750
    assert_eq!(decay(5000, 10), 4750);
}

// --- Tiers ---

#[test]
fn tier_mapping_matches_platform_bands() {
    assert_eq!(tier(300), Restricted);
    assert_eq!(tier(700), Limited);
    assert_eq!(tier(1500), Standard);
    assert_eq!(tier(3000), Trusted);
    assert_eq!(tier(6000), HighlyTrusted);
    assert_eq!(tier(9000), Elite);
    // Band edges are inclusive lower bounds.
    assert_eq!(tier(500), Limited);
    assert_eq!(tier(1000), Standard);
    assert_eq!(tier(2500), Trusted);
    assert_eq!(tier(5000), HighlyTrusted);
    assert_eq!(tier(7500), Elite);
}

#[test]
fn can_participate_requires_10() {
    assert!(!can_participate(999));
    assert!(can_participate(1000));
}

// --- Conflict resolution ---

#[test]
fn resolve_conflict_is_reputation_weighted() {
    // High-rep reporter (90) says 20, low-rep reporter (10) says 80
    // → weighted toward 20 → (2000*9000 + 8000*1000)/10000 = 2600
    let result = resolve_conflict(&[(9000, 2000), (1000, 8000)]);
    assert!(result < 5000);
    assert_eq!(result, 2600);
}

#[test]
fn resolve_conflict_empty_and_zero_weight() {
    assert_eq!(resolve_conflict(&[]), BASE_SCORE);
    assert_eq!(resolve_conflict(&[(0, 5000)]), BASE_SCORE);
}

// --- Table ---

fn rid(n: u16) -> ResourceId {
    ResourceId::new(n, 1)
}

#[test]
fn unknown_actor_scores_baseline() {
    let t = ReputationTable::new();
    assert_eq!(t.score(rid(1)), BASE_SCORE);
    assert_eq!(t.tier(rid(1)), Standard);
    assert!(t.is_empty());
}

#[test]
fn events_accumulate_into_score() {
    let mut t = ReputationTable::new();
    let id = rid(1);
    for _ in 0..8 {
        t.record_success(id);
    }
    for _ in 0..2 {
        t.record_failure(id);
    }
    t.set_uptime(id, 100);
    t.add_contribution(id);
    // activity 8/10*20=16, reliability 15, contribution 0.5, base 10 → 41.50
    assert_eq!(t.score(id), 4150);
}

#[test]
fn misbehavior_penalty_demotes_reputation() {
    let mut t = ReputationTable::new();
    let id = rid(2);
    t.set_uptime(id, 100);
    // Baseline-ish: base 10 + reliability 15 = 25 → 2500
    assert_eq!(t.score(id), 2500);
    for _ in 0..20 {
        t.add_penalty(id, PENALTY_MISBEHAVIOR);
    }
    // 2500 - 20*100 = 500 → floor edge, tier limited
    assert_eq!(t.score(id), 500);
    assert_eq!(t.tier(id), Limited);
}

#[test]
fn table_capacity_is_bounded() {
    let mut t = ReputationTable::new();
    for i in 0..64u16 {
        t.record_success(rid(i));
    }
    assert_eq!(t.len(), 32);
}

#[test]
fn actor_record_exposes_inputs() {
    let mut t = ReputationTable::new();
    let id = rid(3);
    t.record_success(id);
    t.record_failure(id);
    t.add_contribution(id);
    t.add_penalty(id, 250);
    t.set_uptime(id, 80);
    let a = t.get(id).expect("actor");
    assert_eq!(a.successful, 1);
    assert_eq!(a.failed, 1);
    assert_eq!(a.contributions, 1);
    assert_eq!(a.penalties, 250);
    assert_eq!(a.uptime_pct, 80);
    assert_eq!(a.id, id);
}

// --- Registry interop (ResourceId keys) ---

#[test]
fn resource_ids_key_reputation() {
    let mut reg = Registry::new();
    let r = reg
        .register(
            ResourceType::Application,
            resource_core::CapabilitySet::EMPTY,
            resource_core::TrustLevel::Nominal,
            resource_core::PresenceState::Present,
            ResourceId::INVALID,
        )
        .unwrap();
    let mut t = ReputationTable::new();
    t.record_failure(r);
    assert!(t.score(r) < BASE_SCORE || t.get(r).is_some());
}
