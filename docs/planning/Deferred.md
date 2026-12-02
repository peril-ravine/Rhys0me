# Trellis OS — Deferred

Postponed items — deliberately not now, with enough context to pick them up
later. Phase assignments are from [spec.md](../../spec.md) §Roadmap.

## Deferred from Phase 0 (do not pull forward)

- **Registry persistence format** — spec open question; Phase 1. Needs a
  storage story first (flash layout on RP2040, wear-leveling?).
- **Trust propagation algorithm** — spec open question; how taint flows
  through the resource graph. Phase 1+.
- **Actor reputation scoring** — port of platform `ReputationCalculator`
  concepts (decay, conflict resolution, tiers). Phase 1+; design captured
  in the M0 spike ADR.
- **Crypto tokens** (`ReputationToken`, `TrustProof` HMAC equivalents) —
  Phase 2+ federation.
- **Gossip / federation message envelope** — Phase 3+; vocabulary borrow
  from platform `GossipMessage` constants when needed.
- **Driver hosting model validation on capable targets** — drivers-as-
  services vs in-process per-target; Phase 1/2 question.
- ~~**C20 Pro as host**~~ — **closed 2026-12-02**: RTL8763EWE, partner-
  gated SDK, signed BLE DFU. Rescoped to BLE *resource* (Phase 2+);
  see [c20-pro-investigation.md](c20-pro-investigation.md).

## Open spec questions (not yet deferred to a phase)

- Resource naming and discovery scheme
- How user-selectable metaphors map onto the common resource model
- Restorative justice for irreversible operations (deletion)
- Mutual aid technical expression (resource lending? federated pools?)
- Whether the resource model ends up OO, capability-based, or actor-based —
  resolves via `decisions/0001-resource-model.md`
