//! Actor reputation — port of the Trellis platform's
//! `ReputationCalculator` (trellis-core, PHP) into `no_std` Rust.
//!
//! ADR 0001 keeps the axes separate: [`TrustLevel`](crate::TrustLevel)
//! describes a *resource's* character; reputation annotates an
//! *actor's* conduct. A resource can be Nominal-trust and still carry
//! a poor reputation (or vice versa) — they answer different questions.
//!
//! Representation is fixed-point: scores are centi-points (`u32`,
//! 100 = 1.00) so the math needs no FPU — important for `thumbv6m`
//! targets — and is bit-exact across hosts.
//!
//! The platform formula (docs/Specs/TrustSystem.md):
//!   score = 10.00 base
//!         + (success / total)      × 20.00  (activity)
//!         + (uptime% / 100)        × 15.00  (reliability)
//!         + min(contributions×0.5, 25.00)  (contribution)
//!         − accumulated penalties
//! clamped to [0, 100].
//!
//! Scope note: this module is pure scoring + a fixed-capacity table.
//! Persistence is intentionally absent for now — reputation is
//! heuristic state, rebuilt from events; snapshot integration is a
//! later decision.

use crate::ResourceId;

/// One centi-point — scores are stored ×100.
pub const CENTI: u32 = 100;
/// Baseline score every actor starts at (platform: 10.0).
pub const BASE_SCORE: u32 = 10 * CENTI;
/// Minimum possible score.
pub const MIN_SCORE: u32 = 0;
/// Maximum possible score.
pub const MAX_SCORE: u32 = 100 * CENTI;
/// Decay never takes an established actor below this (platform: 5.0).
pub const DECAY_FLOOR: u32 = 5 * CENTI;
/// P2P participation threshold (platform: ≥ 10.0).
pub const PARTICIPATION_THRESHOLD: u32 = BASE_SCORE;
/// Penalty applied per observed misbehavior event (1.00 point).
pub const PENALTY_MISBEHAVIOR: u32 = CENTI;

/// Clamp a centi-score into [0, 100.00].
pub fn clamp(score: i64) -> u32 {
    score.clamp(MIN_SCORE as i64, MAX_SCORE as i64) as u32
}

/// Raw inputs to the scoring formula — the OS-adapted equivalent of
/// the platform's `ReputableInterface` fields.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReputationInput {
    /// Successful interactions/operations observed.
    pub successful: u32,
    /// Failed interactions/operations observed.
    pub failed: u32,
    /// Uptime percentage 0–100 (drivers/devices report health here).
    pub uptime_pct: u16,
    /// Positive contributions (assists, verifications, repairs).
    pub contributions: u32,
    /// Accumulated penalties in centi-points.
    pub penalties: u32,
}

/// Compute a score from scratch — the platform formula, fixed-point.
pub fn score(input: &ReputationInput) -> u32 {
    let total = input.successful as u64 + input.failed as u64;
    // Activity: (success/total) × 20.00 → up to 2000 centi.
    let activity = ((input.successful as u64 * 2000)
        .checked_div(total)
        .unwrap_or(0)) as u32;
    // Reliability: (uptime/100) × 15.00 → uptime_pct × 15 centi.
    let reliability = (input.uptime_pct.min(100) as u32) * 15;
    // Contribution: min(n × 0.50, 25.00) → min(n × 50, 2500) centi.
    let contribution = input.contributions.saturating_mul(50).min(2500);

    clamp(
        BASE_SCORE as i64 + activity as i64 + reliability as i64 + contribution as i64
            - input.penalties.min(MAX_SCORE) as i64,
    )
}

/// Time-based decay for inactivity.
///
/// Platform: `penalty = days_inactive × 0.5 × (score / 100)` points,
/// floored at [`DECAY_FLOOR`]. In centi-points that is
/// `days × score / 200`. Scores at or below the floor never decay.
pub fn decay(score: u32, days_inactive: u32) -> u32 {
    let s = clamp(score as i64);
    if days_inactive == 0 || s <= DECAY_FLOOR {
        return s;
    }
    let penalty = (days_inactive as u64 * s as u64 / 200) as u32;
    s.saturating_sub(penalty).max(DECAY_FLOOR)
}

/// Resolve conflicting reputation reports by reputation-weighted
/// average — high-reputation reporters count more.
///
/// `reports` are `(reporter_score, reported_score)` pairs, both in
/// centi-points. Empty input → [`BASE_SCORE`]; zero total weight →
/// [`BASE_SCORE`] (matches the platform).
pub fn resolve_conflict(reports: &[(u32, u32)]) -> u32 {
    if reports.is_empty() {
        return BASE_SCORE;
    }
    let mut weighted = 0u128;
    let mut weight = 0u128;
    for &(reporter, reported) in reports {
        weighted += reported as u128 * reporter as u128;
        weight += reporter as u128;
    }
    if weight == 0 {
        return BASE_SCORE;
    }
    clamp((weighted / weight) as u64 as i64)
}

/// Named access tier — port of the platform's tier bands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReputationTier {
    /// score < 5.00
    Restricted,
    /// 5.00 – 9.99
    Limited,
    /// 10.00 – 24.99
    Standard,
    /// 25.00 – 49.99
    Trusted,
    /// 50.00 – 74.99
    HighlyTrusted,
    /// ≥ 75.00
    Elite,
}

impl ReputationTier {
    /// Stable log token matching the platform's tier names.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Restricted => "restricted",
            Self::Limited => "limited",
            Self::Standard => "standard",
            Self::Trusted => "trusted",
            Self::HighlyTrusted => "highly_trusted",
            Self::Elite => "elite",
        }
    }
}

/// Map a centi-score to its tier (platform bands, inclusive lower bound).
pub fn tier(score: u32) -> ReputationTier {
    let s = clamp(score as i64);
    if s >= 7500 {
        ReputationTier::Elite
    } else if s >= 5000 {
        ReputationTier::HighlyTrusted
    } else if s >= 2500 {
        ReputationTier::Trusted
    } else if s >= 1000 {
        ReputationTier::Standard
    } else if s >= 500 {
        ReputationTier::Limited
    } else {
        ReputationTier::Restricted
    }
}

/// Whether a score meets the participation threshold (platform: ≥ 10.0).
pub fn can_participate(score: u32) -> bool {
    clamp(score as i64) >= PARTICIPATION_THRESHOLD
}

/// Per-actor accumulated reputation inputs.
#[derive(Clone, Copy, Debug)]
pub struct ActorReputation {
    /// The actor's resource id.
    pub id: ResourceId,
    /// Successful interactions observed.
    pub successful: u32,
    /// Failed interactions observed.
    pub failed: u32,
    /// Positive contributions observed.
    pub contributions: u32,
    /// Accumulated penalties (centi-points).
    pub penalties: u32,
    /// Reported uptime percentage 0–100.
    pub uptime_pct: u16,
}

/// Fixed-capacity table of actor reputations — no alloc, `Copy` cells.
///
/// Actors appear on first recorded event; unknown actors score
/// [`BASE_SCORE`] (the platform's new-user baseline).
pub struct ReputationTable {
    slots: [Option<ActorReputation>; MAX_ACTORS],
}

/// Table capacity — matches the registry's scale.
pub const MAX_ACTORS: usize = 32;

impl ReputationTable {
    pub const fn new() -> Self {
        Self {
            slots: [None; MAX_ACTORS],
        }
    }

    /// Look up an actor's record.
    pub fn get(&self, id: ResourceId) -> Option<&ActorReputation> {
        self.slots.iter().flatten().find(|a| a.id == id)
    }

    /// Number of tracked actors.
    pub fn len(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    /// Whether no actors are tracked.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Get-or-create the actor's slot. `None` when the table is full —
    /// reputation for further actors is simply not tracked.
    fn slot(&mut self, id: ResourceId) -> Option<&mut ActorReputation> {
        let pos = self
            .slots
            .iter()
            .position(|s| s.is_some_and(|a| a.id == id))
            .or_else(|| self.slots.iter().position(Option::is_none))?;
        let slot = &mut self.slots[pos];
        if slot.is_none() {
            *slot = Some(ActorReputation {
                id,
                successful: 0,
                failed: 0,
                contributions: 0,
                penalties: 0,
                uptime_pct: 0,
            });
        }
        slot.as_mut()
    }

    /// Record a successful interaction.
    pub fn record_success(&mut self, id: ResourceId) -> bool {
        self.slot(id).map(|a| a.successful += 1).is_some()
    }

    /// Record a failed interaction.
    pub fn record_failure(&mut self, id: ResourceId) -> bool {
        self.slot(id).map(|a| a.failed += 1).is_some()
    }

    /// Record a positive contribution.
    pub fn add_contribution(&mut self, id: ResourceId) -> bool {
        self.slot(id).map(|a| a.contributions += 1).is_some()
    }

    /// Add to accumulated penalties (centi-points).
    pub fn add_penalty(&mut self, id: ResourceId, centi: u32) -> bool {
        self.slot(id)
            .map(|a| a.penalties = a.penalties.saturating_add(centi))
            .is_some()
    }

    /// Set the actor's reported uptime percentage.
    pub fn set_uptime(&mut self, id: ResourceId, pct: u16) -> bool {
        self.slot(id).map(|a| a.uptime_pct = pct).is_some()
    }

    /// The actor's current score — [`BASE_SCORE`] when untracked.
    pub fn score(&self, id: ResourceId) -> u32 {
        self.get(id).map_or(BASE_SCORE, |a| {
            score(&ReputationInput {
                successful: a.successful,
                failed: a.failed,
                uptime_pct: a.uptime_pct,
                contributions: a.contributions,
                penalties: a.penalties,
            })
        })
    }

    /// The actor's current tier — [`ReputationTier::Standard`] when
    /// untracked (baseline 10.00 lands in `standard`).
    pub fn tier(&self, id: ResourceId) -> ReputationTier {
        tier(self.score(id))
    }
}

impl Default for ReputationTable {
    fn default() -> Self {
        Self::new()
    }
}
