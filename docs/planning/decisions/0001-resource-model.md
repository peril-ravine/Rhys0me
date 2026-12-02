# ADR 0001: Resource Model Paradigm & MCU Driver Hosting

**Status:** Accepted
**Date:** 2026-12-02
**Deciders:** Bruce + Devin (Phase 0 spike, [phase-0.md](../phase-0.md) M0)
**Resolves:** spec.md Open Questions — resource model paradigm; driver
hosting model on microcontrollers.

## Context

Trellis OS's central abstraction is the **Resource**: everything — CPU
time, memory, files, drivers, users, the UI — is a resource with identity,
type, capabilities, a `TrustLevel`, a presence state, and sharing state.
The kernel is a registry, not a hierarchy; all resources are peers in a
graph.

Two decisions block the `resource-core` crate design:

1. **Paradigm** — should resources be plain objects, capability tokens, or
   actors?
2. **Driver hosting on MCUs** — Fuchsia-style drivers-as-services is likely
   too heavy for an RP2040 (264 KB RAM). In-process? Per-target?

A third question surfaced while mining the Trellis platform prior art
(`../01 TRELLIS/code/trellis-core`): the platform models *actor reputation*
(continuous 0–100 score) while the spec models *resource character*
(`TrustLevel` enum). How do these coexist?

Constraints: `no_std`, host-testable core, 264 KB RAM ceiling on the
reference MCU, explicit recorded sharing (accountability), trust that
propagates through the graph, graceful degradation by absence.

## Decision

### 1. Paradigm: capability-flavored registry (not pure OO, not actor)

Resources are **entries in a central registry**, manipulated through
**capability-like handles** (`ResourceId` + `ShareGrant` records). Concretely:

- A `Resource` is a plain data record in the registry: id, type,
  capabilities, `TrustLevel`, `PresenceState`, owner/holder, dependents.
  Behavior (probe, read, write) is provided by **driver code behind the
  registry's vtable-free trait boundary** — resources are data + a typed
  operation set, not fat objects.
- `ResourceId` is an unforgeable-ish handle (index + generation counter)
  issued only by the registry. Holding an id *is* holding a capability —
  the seL4/Cap'n Proto/E lineage the spec cites, simplified for Phase 0:
  no derivation trees, no CSpace, just registry-issued ids + recorded
  grants.
- `ShareGrant` is a first-class recorded record: granter id, grantee id,
  resource id, capability set, timestamp. Grants are data in the registry
  (accountability by construction), checked on every operation. This is
  the platform's `GrantRepositoryInterface`/`DigitalCommonsPolicy` pattern
  ported to Rust — grants are additive and explicit.
- **Actor model rejected for Phase 0.** Mailboxes + schedulers are heavy
  machinery we don't need yet; processes arrive in Phase 2 where actors
  can be introduced as a *resource type* (a process is a resource that
  happens to be an actor) without changing the registry.
- **Pure OO/trait-object model rejected** as the *access* model. `dyn
  Resource` trait objects may still appear at driver boundaries, but
  identity, sharing, and trust live in registry data — not in object
  identity — so the graph stays inspectable and auditable.

### 2. Driver hosting: in-process on MCU, catalog abstraction hides it

- **Phase 0/1 (MCU):** drivers are in-process — catalog entries compiled
  into the kernel image, instantiated as resources at boot from the board
  manifest. No IPC, no driver processes. This is the only model that fits
  264 KB RAM.
- **Phase 2+ (capable targets):** drivers may become services/processes
  (Fuchsia-style) *behind the same catalog abstraction*. The registry
  doesn't care whether a resource's operations run in-process or over IPC
  — that's a per-target driver-hosting detail, not an architectural layer.
- Validation path: if Phase 1 shows in-process drivers causing unacceptable
  coupling or fault isolation problems on the Pico, revisit via a new ADR.

### 3. Reputation vs TrustLevel: two axes, one registry

- **`TrustLevel`** (Trusted/Nominal/Degraded/Untrusted) stays exactly as
  spec'd: the *character* of a resource — how reliable it is when present.
  Orthogonal to `PresenceState`. Phase 0: static, set at registration,
  changed only by observed misbehavior (propagation algorithm deferred).
- **Actor reputation** is a property of *actor-resources* — users,
  processes, drivers, peers — ported later from the platform's
  `ReputationCalculator` (base + activity + reliability + contribution −
  penalties, decay, conflict resolution, 0–100 tiers).
- The reconciliation: a driver is a resource (has `TrustLevel`) *and* an
  actor (can accumulate reputation). A user profile is a composite
  resource that carries reputation. `ShareGrant` policy decisions may
  consult both axes — but they are stored and evolved independently.
  Conflating them (e.g., "low reputation → Untrusted resource") is
  explicitly rejected: reputation describes the *actor's history*,
  TrustLevel describes the *resource's reliability*.

### 4. Grant vocabulary: keep spec verbs, borrow platform structure

`ShareGrant.capabilities` uses the spec's primitive set — `read`, `write`,
`execute`, `share` — not the platform's finer-grained
view/download/edit/delete/share. Rationale: the OS spec already names its
vocabulary and `guide.md` requires matching it; finer verbs (download vs
read) belong to composite resource types that define their own capability
semantics on top of the primitives. The platform's *structure* (additive
explicit grants, grant repository lookup, permission matrix over
public/private/collaborative) is what we borrow — not its verb list.

## Consequences

- `resource-core` shape is now determined: registry data structures +
  `ResourceId`/`ShareGrant` types + pure functions, `no_std`-compatible,
  host-testable. No async, no alloc required in Phase 0 (fixed-capacity
  tables).
- Trust propagation, reputation scoring, crypto tokens, and gossip are
  explicitly out of Phase 0 scope (see `Deferred.md`).
- The catalog abstraction must be designed so driver hosting can vary per
  target without touching the registry — Phase 0 only exercises the
  in-process path.
- Spec Open Questions: paradigm and driver-hosting items are resolved by
  this ADR; naming/discovery, persistence, metaphor mapping, restorative
  justice, and mutual-aid mechanics remain open.

## Alternatives considered

- **Pure actor model** — rejected: scheduler/mailbox cost on MCU; actors
  can still be introduced later as a resource type.
- **Fuchsia-style drivers-as-services everywhere** — rejected for MCU
  (RAM/process overhead); retained as the Phase 2+ option behind the
  catalog abstraction.
- **Platform verb set for capabilities** (view/download/edit/delete/share)
  — rejected: spec vocabulary wins; platform structure borrowed instead.
- **Single trust axis** (merge reputation into TrustLevel) — rejected:
  loses the actor/resource distinction the spec's graph model needs.
