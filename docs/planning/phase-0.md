# Trellis OS — Phase 0 Development Plan

**Status:** Approved — ready to execute
**Scope:** QEMU + RP2040 bare-metal Rust skeleton, UART, resource registry
**Source docs:** [vision.md](../vision.md) · [spec.md](../spec.md) · [guide.md](../guide.md)

## Context

Phase 0 scope is defined in `spec.md` §Roadmap. The core vocabulary
(`Resource`, `TrustLevel`, presence state, `ShareGrant`) and coding rules
exist. Two spec open questions are resolved by an early design spike rather
than up front:

- Resource model paradigm (OO / capability / actor)
- Driver hosting model on MCUs (in-process vs drivers-as-services)

The Trellis platform (`../01 TRELLIS`) supplies proven prior art for the
trust/sharing side and a development process adopted here.

## Prior Art — Borrow Map (Trellis platform → Trellis OS)

| Platform concept (`trellis-core`, PHP) | OS analog (Rust) | Phase |
|---|---|---|
| Framework-agnostic pure core crate (`Trellis\Core\*`, no framework deps) | `resource-core` — `no_std`-safe, host-testable | 0 |
| `ReputationCalculator` — pure scoring math (base + activity + reliability + contribution − penalties, decay, conflict resolution, tiers) | Actor reputation scoring in `resource-core` | 1+ (design in spike) |
| `ReputationToken` — HMAC-signed score token, TTL 3600 | Signed grant/reputation tokens for federation | 2+ |
| `TrustProof` — signed pairwise attestation, order-independent pair, TTL | Verifiable `ShareGrant` attestations between devices | 2+ |
| `GossipMessage` envelope — `type/message_id/timestamp/from_peer_id/hop_count/ttl/reputation_token/payload` + signature; constants TTL=3600, MAX_HOPS=3, FAN_OUT=5, MIN_REPUTATION=10 | Resource-discovery / federation message envelope | 3+ |
| `DigitalCommonsPolicy` + `GrantRepositoryInterface` — permission matrix (public/private/collaborative × view/download/edit/delete/share), additive explicit grants | Capability check over `ShareGrant`; capability vocabulary can reuse these verbs | 0–1 |
| Contracts (`ResourceInterface`, `PermissionSubjectInterface`, `ReputableInterface`) | Rust traits at crate boundaries | 0 |

**Key reconciliation:** the platform models *actor reputation* (continuous
0–100 score, decay, gossip propagation). The OS spec models *resource
character* (`TrustLevel` enum: Trusted/Nominal/Degraded/Untrusted,
orthogonal to presence). These are different axes — actors (users,
processes, drivers, peers) hold reputation; resources carry `TrustLevel`; a
`ShareGrant`/policy decision can consult both. Phase 0 keeps `TrustLevel`
static; reputation math is ported later.

## Milestones

### Milestone 0 — Design spike (ADR output, minimal committed code)

Goal: pick the resource-model paradigm and MCU driver-hosting model with
evidence.

- Compare OO / capability / actor paradigms against spec requirements:
  trust propagation through the graph, explicit recorded share grants,
  composite resources (user profiles), `no_std` + 264 KB RAM on RP2040.
- Consult precedents named in spec (seL4, Cap'n Proto, E; Fuchsia drivers)
  **and** the platform's own pattern: contracts + pure-core value objects +
  policy classes is essentially a capability-flavored model already proven
  in PHP.
- Resolve: how actor reputation (platform model) attaches to
  actor-resources alongside resource `TrustLevel`; whether `ShareGrant`
  borrows the DigitalCommons permission-level vocabulary.
- Driver hosting: in-process on MCU vs drivers-as-services — spec already
  leans in-process for RP2040; validate.
- Output: `docs/planning/decisions/0001-resource-model.md` (ADR) + updates
  to spec Open Questions.

**Exit:** ADR merged; paradigm and driver-hosting decisions recorded.

### Milestone 1 — Workspace & toolchain

- Cargo workspace: `resource-core` (platform-independent model:
  `Resource`, `ResourceId`, `ResourceType`, `TrustLevel`, `PresenceState`,
  `ShareGrant`, `KernelError`, traits mirroring the platform's Contracts),
  `trellis-kernel` (`no_std`: boot, panic, UART, registry), `hal-rp2040`
  (UART, GPIO/LED via `embedded-hal`; evaluate `rp-hal` vs `embassy` — pick
  lighter), QEMU target.
- `rust-toolchain.toml` + `.cargo/config.toml`.
- **Target reconciliation:** RP2040 is `thumbv6m-none-eabi` (Cortex-M0+),
  not the `thumbv7em`/`riscv32imac` in guide.md. QEMU:
  `aarch64-unknown-none` or `riscv32imac-unknown-none-none` (avoid x86_64
  bare-metal pain). Update guide.md.

**Exit:** `cargo test` green (host, `resource-core`); `cargo build` green
for bare-metal targets.

### Milestone 2 — QEMU bring-up

- Minimal `no_std` binary: boot, UART banner, panic handler, linker script.
  QEMU run script.

**Exit:** banner over serial; deliberate panic handled.

### Milestone 3 — Resource core & registry

- `resource-core`: resource type/identity/capabilities/trust/presence;
  registry ops (enumerate, register, lookup, grant recording, revoke);
  static `TrustLevel` only (propagation deferred — TODO + spec note).
- Design `ShareGrant` + capability vocabulary informed by
  `DigitalCommonsPolicy` (view/download/edit/delete/share or OS-adapted
  equivalents) — final shape per spike ADR.
- Host unit tests: registration, grant recording, presence transitions,
  absence-is-not-trust-violation invariant.

**Exit:** `cargo test` covers the model; zero kernel deps.

### Milestone 4 — Kernel integration: UART as first resource

- UART driver wrapped as catalog resource (identified, write capability,
  `Nominal` trust, presence tracked).
- Kernel log facade per guide.md; failed ops log resource + trust level;
  `KernelError` enum.

**Exit:** boot → UART resource registered → deliberate failed op produces
structured log with trust level.

### Milestone 5 — RP2040 bring-up

- Same kernel on `thumbv6m-none-eabi`; board manifest = first catalog entry
  (UART0 + LED GPIO, fixed addresses).
- Flash via `picotool`/`probe-rs`; verify banner.

**Exit:** same registry vocabulary on QEMU and Pico, board-specific
instances.

### Milestone 6 — Phase 0 review & docs sync

- Update spec Open Questions (resolved/unresolved); spec catalog section
  with first real entries if spike settled their shape.
- Update guide.md target list; working agreements + progress-tracking
  convention already in place from this commit.
- Progress docs current (`Roadmap.md`, `Todo.md`, `Explored-Map.md`).

**Exit:** docs and code agree; all builds/tests green.

## Files to Create (execution)

- `Cargo.toml` (workspace), `rust-toolchain.toml`, `.cargo/config.toml`
- `crates/resource-core/`, `crates/trellis-kernel/`, `crates/hal-rp2040/`,
  QEMU bin/example
- `docs/planning/decisions/0001-resource-model.md` — spike ADR
- Linker scripts, QEMU runner, board manifest (format per spike)

## Verification

Status as of M6 (2026-12-02):

- [x] `cargo test` — host tests for `resource-core` (15 tests: registry,
      grants, presence/trust invariants)
- [x] `cargo build --target thumbv6m-none-eabi` + QEMU target;
      `cargo clippy` clean; `cargo fmt --check`
- [x] QEMU: banner over serial, panic path exercised
- [ ] Pico: banner over UART, LED resource toggleable — **blocked on
      hardware** (no Pico attached, no picotool/probe-rs installed)
- [x] No `unwrap`/`expect` in kernel paths; every `unsafe` has
      `// SAFETY:` comment
- [x] "Done means verified": each milestone exercised end-to-end before
      advancing (per working agreements) — except M5's hardware half,
      explicitly deferred pending a Pico

## Risks / Considerations

- **Paradigm choice is highest-leverage** — spike before core code;
  platform prior art reduces risk but doesn't eliminate it.
- **Reputation vs TrustLevel conflation** — the biggest conceptual trap;
  spike must keep actor reputation and resource character separate.
- **RP2040 RAM (264 KB)** — keep `resource-core` allocation-light
  (fixed-capacity tables / `heapless`); decide in spike.
- **Guide/spec target mismatch** (thumbv7em vs thumbv6m) — fixed in guide.md.
- **Scope discipline:** persistence, trust propagation, crypto tokens,
  gossip/federation are Phase 1+ — resist pulling forward. Platform code is
  PHP: concepts port, code doesn't.
