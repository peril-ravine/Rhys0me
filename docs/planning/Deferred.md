# Trellis OS — Deferred

Postponed items — deliberately not now, with enough context to pick them up
later. Phase assignments are from [spec.md](../../spec.md) §Roadmap.

## Deferred from Phase 0 (do not pull forward)

- ~~**Registry persistence format**~~ — **done in P1-1**: versioned
  fixed-layout snapshot + generation/CRC slot ring over `BlockDevice`;
  see [decisions/0002-persistence-and-manifest.md](decisions/0002-persistence-and-manifest.md).
- **Trust propagation algorithm** — spec open question; how taint flows
  through the resource graph. Direction confirmed (taint flows to
  dependents); mechanism Phase 2.
- ~~**Actor reputation scoring**~~ — **done in P1-5**:
  `resource-core/reputation.rs` fixed-point port; see
  `docs/planning/Explored-Map.md` (2026-12-03 entry). Remaining:
  snapshot persistence of reputation state (heuristic, rebuilt from
  events) and threshold enforcement — both later phases.
- **Crypto tokens** (`ReputationToken`, `TrustProof` HMAC equivalents) —
  Phase 2+ federation.
- **Gossip / federation message envelope** — Phase 3+; vocabulary borrow
  from platform `GossipMessage` constants when needed.
- **Driver hosting model validation on capable targets** — drivers-as-
  services vs in-process per-target; **evaluation scheduled at P2-3**
  per [ADR 0005](decisions/0005-userspace-and-x86-64.md) (registry stays
  kernel-resident; processes reach it via syscall gate).
- **Restorative-justice policy layer** — vision concept from
  `TrellisOS.md`; maps onto existing primitives: misbehavior opens a
  `RestorativeCase` (registry record), affected parties = enumerable
  circle, offender self-report = telemetry to verify, repair contract =
  recorded remediation terms, `Degraded` trust = probation, reintegration
  via verified repair. Hard boundary: quarantine/grant-revocation still
  fires immediately — RJ decides what happens *after* containment.
  Depends on P1-3 real time (case timelines, probation windows) and
  P1-5 reputation (outcomes feed actor standing; `TrustProof`-style
  attestations are the federated "circle" mechanism) — **both landed**;
  ready to draft as `decisions/0003-*.md` when prioritized.
- **Federated updates** — vision concept from `TrellisOS.md`: updates
  propagate via federation gossip; unverified packages are not
  forwarded; negative attestations alert the fleet; mitigation is
  coordinated rollback. Maps onto existing machinery — gossip envelope
  (`trellis-core` `GossipMessage`), verify-then-forward per hop,
  `TrustProof`-style signed attestations (inverted for alerts), and
  the snapshot slot-ring discipline (versioned images, generation
  counter, newest-valid-wins) as the A/B apply mechanism. This is also
  the mechanism behind the 2010 "system that creates itself" note in
  TrellisOS.md History. **Gaps:** needs asymmetric signature scheme
  (HMAC `TrustProof` is symmetric — CRC catches corruption, not
  malice); alert channel has a Sybil problem until reputation weights
  attestations — **P1-5 reputation now exists** (score/tier axes in
  place; enforcement still pending); propagation needs Phase 2+
  federation, but the update *format* + dual-slot discipline could be
  designed against virtio-blk. Candidate for `decisions/0004-*.md` when
  federation work starts.
- ~~**C20 Pro as host**~~ — **closed 2026-12-02**: RTL8763EWE, partner-
  gated SDK, signed BLE DFU. Rescoped to BLE *resource* (Phase 2+);
  see [c20-pro-investigation.md](c20-pro-investigation.md).

## Open spec questions (not yet deferred to a phase)

- Resource naming and discovery scheme — scheduled P2-6
- How user-selectable metaphors map onto the common resource model
- Restorative justice for irreversible operations (deletion) — the hard
  edge case of the RJ policy layer above; needs the case machinery first
- Mutual aid technical expression (resource lending? federated pools?)
- **Hardware-driven presence transitions** — P1-4 milestone item,
  blocked on QEMU virt: PL011 and virtio-mmio devices are sysbus and
  cannot be `device_del`'d. Real path = PCIe hotplug (`virtio-blk-pci`
  on the pciehp controller) — **scheduled at P2-4** per
  [ADR 0005](decisions/0005-userspace-and-x86-64.md) once PCI +
  virtio-pci drivers exist on x86-64. Until then presence changes are
  API-driven (`set_presence`) only.
