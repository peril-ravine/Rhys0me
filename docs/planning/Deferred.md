# OS0 — Deferred

Postponed items — deliberately not now, with enough context to pick them up
later. Phase assignments are from [spec.md](../../spec.md) §Roadmap.

## Deferred from Phase 0 (do not pull forward)

- ~~**Registry persistence format**~~ — **done in P1-1**: versioned
  fixed-layout snapshot + generation/CRC slot ring over `BlockDevice`;
  see [decisions/0002-persistence-and-manifest.md](decisions/0002-persistence-and-manifest.md).
- ~~**Trust propagation algorithm**~~ — **deferred to Phase 3 at
  P2-6; revisit scheduled at P3-5** (ADR 0006): mechanism is policy
  over the grant graph (which dependents inherit taint on misbehavior),
  not plumbing. P2-3 per-process attribution + P1-5 reputation give it
  somewhere to land; Phase 3 adds the question of whether taint flows
  through the display/input graph.
- ~~**Actor reputation scoring**~~ — **done in P1-5**:
  `resource-core/reputation.rs` fixed-point port; see
  `docs/planning/Explored-Map.md` (2026-12-03 entry). Remaining:
  snapshot persistence of reputation state (heuristic, rebuilt from
  events) and threshold enforcement — both later phases.
- **Crypto tokens** (`ReputationToken`, `TrustProof` HMAC equivalents) —
  Phase 3.5 federation: signing-scheme decision lands in the P35-0
  spike (`decisions/0004-*.md`); asymmetric scheme is the flagged gap.
- ~~**Gossip / federation message envelope**~~ — **scheduled Phase 3.5**
  ([phase-3.5.md](phase-3.5.md) P35-0/P35-2): envelope vocabulary borrows
  from platform `GossipMessage` constants; wire format decided by ADR 0004.
- **Driver hosting model validation on capable targets** — drivers-as-
  services vs in-process per-target; **evaluation scheduled at P2-3**
  per [ADR 0005](decisions/0005-userspace-and-x86-64.md) (registry stays
  kernel-resident; processes reach it via syscall gate).
- **Restorative-justice policy layer** — vision concept from
  `OS0.md`; maps onto existing primitives: misbehavior opens a
  `RestorativeCase` (registry record), affected parties = enumerable
  circle, offender self-report = telemetry to verify, repair contract =
  recorded remediation terms, `Degraded` trust = probation, reintegration
  via verified repair. Hard boundary: quarantine/grant-revocation still
  fires immediately — RJ decides what happens *after* containment.
  Depends on P1-3 real time (case timelines, probation windows) and
  P1-5 reputation (outcomes feed actor standing; `TrustProof`-style
  attestations are the federated "circle" mechanism) — **both landed**;
  ready to draft as `decisions/0003-*.md` when prioritized.
- **Federated updates** — vision concept from `OS0.md`: updates
  propagate via federation gossip; unverified packages are not
  forwarded; negative attestations alert the fleet; mitigation is
  coordinated rollback. Maps onto existing machinery — gossip envelope
  (`trellis-core` `GossipMessage`), verify-then-forward per hop,
  `TrustProof`-style signed attestations (inverted for alerts), and
  the snapshot slot-ring discipline (versioned images, generation
  counter, newest-valid-wins) as the A/B apply mechanism. This is also
  the mechanism behind the 2010 "system that creates itself" note in
  OS0.md History. **Gaps:** needs asymmetric signature scheme
  (HMAC `TrustProof` is symmetric — CRC catches corruption, not
  malice); alert channel has a Sybil problem until reputation weights
  attestations — **P1-5 reputation now exists** (score/tier axes in
  place; enforcement still pending). **Scheduled Phase 3.5** —
  [phase-3.5.md](phase-3.5.md) P35-0 (format + signing decision) and
  P35-3 (propagation + verify-then-forward + dual-slot apply);
  federation bridge-*app* delivery stays deferred past 3.5 — but note
  the **debug telemetry bridge** (OS0→dev-host logs/panics/dumps +
  signed fix push-back) IS scheduled at P35-1.5; it's a different
  thing from the deferred bridge app.
- ~~**C20 Pro as host**~~ — **closed 2026-12-02**: RTL8763EWE, partner-
  gated SDK, signed BLE DFU. Rescoped to BLE *resource* (Phase 2+);
  see [c20-pro-investigation.md](c20-pro-investigation.md).

## Open spec questions (not yet deferred to a phase)

- ~~Resource naming and discovery scheme~~ — **done at P2-6**: flat
  catalog names (≤16 B) on `Resource`, `find_by_name`, `reg_name`
  syscall; hierarchical paths deferred to federation era.
- How user-selectable metaphors map onto the common resource model
- Restorative justice for irreversible operations (deletion) — the hard
  edge case of the RJ policy layer above; needs the case machinery first
- Mutual aid technical expression (resource lending? federated pools?)
- ~~**Hardware-driven presence transitions**~~ — **done at P2-4** on
  x86-64: pciehp hotplug on QEMU q35 drives real `Present`/`Absent`
  transitions (native PCIe slot registers — q35 has no ACPI PCIHP
  I/O window). aarch64/QEMU-virt still lacks a hotplug path;
  `set_presence` remains the only mechanism there.
- **Blocking input wait** — `input_poll`/`input_read` (syscalls
  11/12) are polled; a ring-3 process spins to notice events. IRQ →
  thread wakeup (or a wait queue keyed on the event ring) is P3-2+
  shell work — the display server will want to block on input, not
  burn a core. Event rings drop-oldest on overflow by design.
- **Absolute pointing verification** — virtio-tablet registers as
  `mouse0` and is classified correctly (EV_ABS before EV_KEY), and
  P3-2's shell blits its cursor — but QEMU's HMP `mouse_move` is
  relative and produces no tablet events; absolute-axis *delivery*
  is still unverified until a tablet injection path exists.
- **MSI/MSI-X for input** — P3-1 routes legacy INTx through IOAPIC;
  virtio-input MSI-X would drop the shared-IRQ-line coupling and the
  spurious-IRQ masking dance. Not needed until interrupt load or
  correctness demands it.
