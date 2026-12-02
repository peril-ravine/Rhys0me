# Trellis OS — Explored Map

Completed work archive. Newest first. Each entry: what was done, where it
lives, and anything a future reader needs to know.

---

## 2026-12-02 — M3 resource-core registry

- `crates/resource-core`: `Registry` (64 resources / 64 grants, fixed
  arrays, `const fn new()` for static kernel allocation, zero alloc),
  `Resource` record, `ResourceId` = index+generation packing (gen starts
  at 1 so id 0 is always invalid), `CapabilitySet` bitset,
  `ShareGrant` with monotonic `seq` as id+logical timestamp.
- Semantics per ADR 0001: kernel = `ResourceId::INVALID` (owns
  kernel resources, may grant anything); grants additive; granter needs
  `Share` capability or ownership; `authorize()` enforces
  Present-then-capability; `observe_misbehavior()` is the only trust
  mutation (demotes one level, `Untrusted` terminal).
- 15 host tests in `tests/registry.rs` — all pass; clippy clean on host
  + both bare-metal targets.
- Deferred as designed: slot recycling/generations beyond 1, grant
  expiry, per-op presence policy, trust propagation, persistence.

## 2026-12-02 — M2 QEMU bring-up

- `crates/trellis-qemu`: `no_std`/`no_main` aarch64 bin — naked `_start`
  (SP init before any prologue; QEMU leaves SP undefined), PL011 UART
  driver (`src/uart.rs`, polled MMIO, `// SAFETY:` comments), panic
  handler printing `file:line` then `wfi` halt.
- `link.x` at `0x40080000` (QEMU virt kernel convention), `build.rs`
  emits `-T` only for `aarch64-unknown-none` (host stub `main` keeps
  workspace builds green).
- `.cargo/config.toml`: `panic=abort` + QEMU runner for
  `aarch64-unknown-none`, `panic=abort` for `thumbv6m-none-eabi`.
- Verified live: banner over serial; deliberate panic prints location and
  halts. Gotcha recorded: `mov sp, imm` can't take arbitrary 64-bit
  immediates — used `movz`/`mov` in naked asm.
- QEMU 10.2.1 installed (`qemu-system-aarch64`).

## 2026-12-02 — M1 workspace & toolchain

- Cargo workspace at repo root: `crates/resource-core` (no_std resource
  vocabulary: `ResourceId`, `ResourceType`, `Capability`, `TrustLevel`,
  `PresenceState`, `KernelError`), `crates/trellis-kernel`,
  `crates/hal-rp2040` — all `#![no_std]`.
- `rust-toolchain.toml` (stable + rustfmt/clippy +
  `thumbv6m-none-eabi`/`aarch64-unknown-none`), `.cargo/config.toml`.
- QEMU arch chosen: **`aarch64-unknown-none`** (virt machine).
- Verified: `cargo test` (host), `cargo build --target
  thumbv6m-none-eabi` and `--target aarch64-unknown-none`, `cargo clippy`,
  `cargo fmt` — all clean.
- Environment note: Rust 1.100.1 installed via rustup to `~/.cargo`;
  QEMU not yet installed (needed for M2 — requires sudo/apt).

## 2026-12-02 — M0 design spike

- Wrote [decisions/0001-resource-model.md](decisions/0001-resource-model.md)
  (Accepted): **capability-flavored registry** paradigm — registry data +
  `ResourceId` handles + recorded `ShareGrant`s; actors rejected for Phase 0
  (may return as a resource type in Phase 2). Driver hosting: **in-process
  on MCU**, catalog abstraction preserves drivers-as-services for Phase 2+.
  Reputation vs `TrustLevel` kept as separate axes. Grant vocabulary keeps
  spec verbs (read/write/execute/share); platform contributes structure,
  not verbs.
- Updated `spec.md`: resolved paradigm + driver-hosting open questions,
  added actor-reputation axis note under Trust Levels.

## 2026-12-02 — Planning foundation

- Authored `vision.md`, `spec.md`, `guide.md` (pre-existing living docs).
- Reviewed Trellis platform docs (`01 TRELLIS/docs/Specs/*`,
  `Manuals/Trellis-Code-Guide.md`, `code/trellis-core/src/`) for borrowable
  trust/P2P concepts — see borrow map in [phase-0.md](phase-0.md).
- Wrote [phase-0.md](phase-0.md) — Phase 0 development plan (milestones
  M0–M6), adopted platform working agreements + progress-tracking
  convention.
- Established `decisions/` (ADRs), `Roadmap.md`, `Todo.md`,
  `Explored-Map.md`, `Deferred.md`.
