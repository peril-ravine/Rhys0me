# Trellis OS — Phase 1 Development Plan

**Status:** Draft — pending approval
**Scope:** Resource drivers, trust levels, persistence — on QEMU first;
RP2040 slots in when hardware arrives
**Source docs:** [vision.md](../vision.md) · [spec.md](../spec.md) ·
[guide.md](../guide.md) · [phase-0.md](phase-0.md)

## Context

Phase 0 delivered the skeleton: `resource-core` registry (resources,
grants, presence, static trust), `trellis-kernel` log facade, identical
vocabulary on QEMU (aarch64) and RP2040 (thumbv6m). Phase 1 per spec:
**real resource drivers, live trust levels, registry persistence.**

Two constraints shape the plan:

- **No Pico yet** — all Phase 1 dev runs on QEMU; RP2040-specific work
  (flash, real RTC) is written but verified only when hardware lands.
- **C20 Pro rescoped** — investigation
  ([c20-pro-investigation.md](c20-pro-investigation.md)) closed the host
  path; it's a Phase 2+ BLE *resource*, not a Phase 1 host.

Phase 1 should also start paying down `Deferred.md`: persistence format,
trust propagation direction, actor reputation scoring, and the catalog
manifest format that Phase 0 left implicit.

## Prior Art

| Platform concept | OS analog | Phase 1 use |
|---|---|---|
| `GrantRepositoryInterface` — grant lookup/persistence boundary | Registry snapshot store behind a `Storage` resource | Persistence |
| `ReputationCalculator` — pure scoring math (base+activity+reliability+contribution−penalties, decay, tiers) | Actor reputation in `resource-core` | P1-M6 |
| `DigitalCommonsPolicy` permission matrix | Capability checks already match; reputation becomes an input to grant policy | P1-M6 |
| Linux driver probe/remove lifecycle, Zephyr devicetree | Catalog manifest as declarative data | P1-M3 |
| Fuchsia driver-as-service | Still deferred — in-process drivers per ADR 0001 | — |

## Milestones

### Milestone P1-0 — Design spike (ADR 0002 output)

Resolve the three questions Phase 1 cannot start without:

- **Persistence format.** How registry state (resource records + grants)
  serializes. Candidates: fixed-layout binary records (no alloc, CRC per
  record — simplest, matches fixed-capacity registry), postcard/serde
  (needs `serde` no_std review), TLV. Must survive partial writes —
  decide record-vs-log-structured and CRC/recovery story.
- **Storage substrate.** Persistence needs a `Storage` resource. On QEMU:
  virtio-blk/mmio (realistic, some driver work) vs a RAM-backed block
  device resource (honest placeholder, codec still fully tested) vs
  memory-mapped "flash" region. Decide how much QEMU storage realism
  Phase 1 buys vs defers to the RP2040 flash driver.
- **Manifest format.** Board manifest as declarative data (name,
  compatible string, base address/IRQ, driver binding, quirks) vs the
  Phase 0 hardcoded approach. Zephyr devicetree is the precedent; keep it
  a flat table, not a DT parser.

Output: `decisions/0002-persistence-and-manifest.md` + spec Open
Questions updates (persistence format resolves there).

**Exit:** ADR accepted; format choices recorded with rationale.

### Milestone P1-1 — Storage resource + persistence codec

- `resource-core` (host-testable): snapshot encode/decode — resource
  records + grants → bytes → records; corruption/partial-write handling
  per ADR; round-trip property tests.
- `trellis-kernel`: `Storage` resource type already exists in
  `ResourceType`; kernel-side save/restore API (`snapshot()`,
  `restore()`), restore validates CRCs and rejects inconsistent state.
- QEMU: block-device resource (scope per P1-0) exposing read/write blocks
  behind the `Storage` capability set.

**Exit:** host tests cover codec incl. torn-write recovery; QEMU run
persists registry across a simulated reboot (state survives restart).

### Milestone P1-2 — Catalog manifest

- Manifest table format per ADR: static per-board arrays naming
  resources, addresses, driver bindings.
- QEMU manifest drives PL011 registration; RP2040 manifest drives
  UART0/LED — replacing Phase 0's imperative registration with data.
- Driver binding: catalog entry → init fn pointer table (in-process per
  ADR 0001), still no dynamic loading.

**Exit:** both targets' catalogs come from manifest data; adding a
resource = manifest row + driver, no kernel edits.

### Milestone P1-3 — Real time

- PL031 RTC on QEMU virt → kernel clock resource; `ShareGrant.id` keeps
  `seq` ordering but events/log lines gain wall-clock timestamps.
- Grant records gain `issued_at`/`expires_at` fields *optional* — expiry
  itself stays deferred unless trivial.
- `seq` remains authoritative for ordering (wall clock can jump).

**Exit:** QEMU log lines carry real timestamps; grant records carry
them; `seq` ordering tests still pass.

### Milestone P1-4 — Trust in anger

- Driver-reported degradation: UART overrun/framing errors →
  `observe_misbehavior` path exercised by real events, not just API
  calls.
- Presence transitions driven by hardware events (device unplug model —
  on QEMU, a second UART that can be "removed" via monitor or a
  removable-block device).
- `Untrusted` input path: a deliberately hostile test resource feeding
  bad data → verify trust demotion + logged accountability.

**Exit:** at least one real hardware-event → trust-demotion path on
QEMU; hostile-input exercise documented in tests/log.

### Milestone P1-5 — Actor reputation port

- Port `ReputationCalculator` scoring concepts into `resource-core`:
  continuous score, decay, conflict resolution, tiers — as a pure,
  host-testable module (`reputation.rs`).
- Wire minimally: kernel tracks per-actor scores from observed
  misbehavior; grant policy *consults* reputation but does not yet
  enforce thresholds (policy tuning deferred).
- Keep axes separate per ADR 0001 — reputation annotates actors;
  `TrustLevel` describes resources.

**Exit:** host tests port the platform's scoring cases; kernel logs
reputation on grant decisions; no conflation with `TrustLevel`.

### Milestone P1-6 — Phase 1 review & docs sync

- spec Open Questions: persistence resolved; trust propagation direction
  confirmed or refined; naming/discovery still open → Phase 2.
- Deferred.md: prune completed items, re-triage remainder.
- Progress docs current.

**Exit:** docs and code agree; all builds/tests green.

## Files to Create (execution)

- `docs/planning/phase-1.md` (this file), `decisions/0002-*.md`
- `resource-core/src/snapshot.rs` (codec), `resource-core/src/reputation.rs`
- `trellis-kernel`: snapshot save/restore, clock resource, reputation wiring
- `trellis-qemu`: storage device, PL031 RTC, second UART/removable device
- `hal-rp2040`: manifest table + flash groundwork (unverified until HW)

## Verification

- [x] `cargo test` — snapshot codec round-trips, torn-write recovery,
      reputation scoring cases (52 host tests total)
- [x] QEMU: persistence survives reboot (gen=1→2→3 verified); timestamps
      in every log line (`[YYYY-MM-DD HH:MM:SSZ]`); trust demotion on
      real device events (PL011 break test mode → DR_BE → demotion,
      persisted across boots)
- [x] `cargo build` clean for `thumbv6m-none-eabi` + `aarch64-unknown-none`;
      clippy/fmt clean
- [x] Manifest-driven registration on both targets (QEMU board+storage
      manifests; RP2040 example manifest)
- [x] No `unwrap`/`expect` in kernel paths; `// SAFETY:` on every `unsafe`

## Risks / Considerations

- **QEMU storage realism vs effort** — virtio drivers are a milestone of
  their own; the spike must bound this (RAM block device is an acceptable
  Phase 1 answer if codec+persistence semantics are fully tested).
- **RP2040 flash is the real persistence target** — QEMU work must not
  paint us into a corner; the codec/storage-resource split is the hedge.
- **Reputation scope creep** — port scoring math only; gossip propagation,
  signed tokens, and policy enforcement stay Phase 2+.
- **Hardware absence** — RP2040-specific items (QSPI flash driver,
  watchdog/RTC real behavior) are written against `rp2040-hal` APIs but
  unverifiable until a Pico arrives; keep them isolated behind the
  manifest/driver boundary.
- **Trust propagation** — direction is confirmed (taint flows to
  dependents) but the algorithm is still open; P1-4 exercises demotion
  paths without committing to a propagation design.
