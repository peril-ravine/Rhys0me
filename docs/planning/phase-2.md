# Trellis OS — Phase 2 Development Plan

**Status:** Draft — pending approval
**Scope:** x86-64 bring-up (QEMU first, Lenovo Flex 5 via USB), userspace,
processes — the first step off single-address-space bare metal
**Source docs:** [vision.md](../vision.md) · [spec.md](../spec.md) ·
[guide.md](../guide.md) · [phase-0.md](phase-0.md) ·
[phase-1.md](phase-1.md)

## Context

Phases 0–1 delivered the resource model end-to-end on two bare-metal
targets: `resource-core` registry + snapshot codec + reputation,
`trellis-kernel` manifest/log/clock/persistence, working on QEMU
aarch64 and (unverified) RP2040 thumbv6m. Everything so far runs as one
privileged image — no address-space isolation, no userspace.

Phase 2 per spec: **Lenovo Flex 5 via USB: x86-64 bring-up, userspace,
processes.** This is the largest architectural step in the project so
far — it introduces virtual memory, ring 3, context switching, IPC, and
the first real question of *where the registry lives* once multiple
address spaces exist.

Two constraints shape the plan:

- **QEMU first, hardware second** — standing convention. All Phase 2 dev
  runs on QEMU; the Flex 5 lands at the end of the phase as a port, not
  a rewrite.
- **RP2040 line stays green** — the MCU targets are maintained, not
  abandoned; workspace must keep building for `thumbv6m`/`aarch64`
  throughout.

Phase 2 also pays down `Deferred.md`: PCIe hotplug (real presence
transitions), the naming/discovery scheme, the trust-propagation
mechanism, and the drivers-as-services question ADR 0001 deferred.

## Prior Art

| Platform concept | OS analog | Phase 2 use |
|---|---|---|
| `trellis-core` `GossipMessage` envelope | Inter-device message format | P2-5 federation groundwork (envelope only) |
| `ReputationToken` / `TrustProof` (HMAC) | Signed attestation tokens | Still symmetric-key; asymmetric crypto stays Phase 3+ |
| seL4 / Cap'n Proto / E capability model | Unforgeable handles + rights | Process capability passing — spec's "users as resources" precedent |
| Fuchsia driver-as-process | Drivers serving resources over IPC | Evaluated at P2-3; in-process drivers remain default per ADR 0001 |
| Linux/Zephyr driver probe/remove | PCI enumeration + hotplug | virtio-pci + pciehp |
| UEFI (edk2/OVMF) | Boot services → ExitBootServices | x86-64 boot path for QEMU *and* Flex 5 — one code path |

## Milestones

### Milestone P2-0 — Design spike (ADR output)

Resolve the questions Phase 2 cannot start without:

- **x86-64 boot strategy.** Candidates: UEFI application
  (`x86_64-unknown-uefi` — stable target, `no_std`-capable, identical
  path in QEMU+OVMF and real USB boot; recommended), custom bootloader
  (more control, more work), multiboot (legacy, awkward on modern
  firmware). UEFI hands us the memory map and long mode for free.
- **Registry residency.** Once processes exist, does the registry stay
  kernel-resident with syscalls as the only interface (simplest —
  "kernel as resource broker"), or do capability handles get passed to
  userspace (faster, harder, closer to seL4)? Recommend kernel-resident
  for Phase 2; revisit at drivers-as-services evaluation.
- **Process memory model.** Per-process address spaces with a shared
  kernel half (standard), vs single shared space with protection keys.
  Per-process is the honest answer; the spike sizes the page-allocator
  and syscall-gate work.
- **Scheduler policy.** Cooperative first (processes yield explicitly)
  vs preemptive timer tick from day one. Recommend cooperative for P2-2,
  preemptive when a second CPU-hungry process exists.
- **ADR numbering.** `0003`/`0004` are reserved candidates for the
  restorative-justice and federated-updates designs in `Deferred.md`;
  this spike's ADR takes **0005** to keep those slots free.

Output: `decisions/0005-userspace-and-x86-64.md` + spec Open Questions
updates (naming/discovery gets its answer or stays Phase 3).

### Milestone P2-1 — x86-64 UEFI bring-up on QEMU

- `x86_64-unknown-uefi` target in `rust-toolchain.toml`; `trellis-x86`
  crate (UEFI app: `#![no_main]`, exit-boot-services, serial output via
  QEMU debugcon or `-serial`).
- OVMF for QEMU (`qemu-system-x86_64 -bios OVMF.fd` — may need
  `sudo apt install ovmf`; flag for user).
- Port the Phase 1 surface: banner/panic parity, manifest table
  (`BOARD_MANIFEST` for `qemu,pc`), virtio-**pci**-blk → snapshot
  persistence working on day one (same codec, new transport), PL031→
  HPET/RTC equivalent for `Clock`, log timestamps.
- Kernel stays single-address-space; this milestone proves the boot
  path and storage before any isolation work.

**Exit:** QEMU x86-64 boots from OVMF, registers manifest resources,
saves/restores a snapshot across reboot — same observable behavior as
the aarch64 target.

### Milestone P2-2 — Paging, ring 3, first process ✅ DONE

Landed (all in `crates/trellis-x86` + `crates/user-demo`):

- `memmap.rs`/`pmm.rs` — UEFI memory map → free-page regions; bitmap
  page allocator over CONVENTIONAL memory.
- `paging.rs` — 4-level identity map built from scratch post-
  `ExitBootServices`; `map_range` for apertures the firmware map
  doesn't cover (ECAM **and PCI BARs** — QEMU parks 64-bit
  prefetchable BARs ~768 GiB up, outside the memory map); `set_user`
  flips `U/S` at *every* level of the chain.
- `gdt.rs`/`idt.rs` — GDT+TSS (DPL3 code/data), IDT gates for
  #UD/#DF/#GP/#PF + `int 0x80` (DPL3); unified `GateFrame` saved by
  `gate_common`; kernel faults halt, user faults kill the process.
- `syscall.rs` — ABI v0: `exit`, `write` (user-pointer validated),
  `reg-count`.
- `user.rs` — ELF64 PT_LOAD loader (fixed vaddr, `ET_EXEC` at
  `0x2000000`), user stack, naked `enter_user` iret frame +
  `kernel_resume` longjmp back into `run()`.
- `crates/user-demo` — `no_std` `x86_64-unknown-none` binary built by
  `build.rs` into `OUT_DIR` (env_remove `CARGO_ENCODED_RUSTFLAGS` —
  cargo leaks outer rustflags into nested builds).

**Exit:** ✅ a user process runs in ring 3 (`[ring3] hello from user
space`), makes `int 0x80` syscalls, gets the registry count, exits
`code=42`; kernel survives and continues to idle. Verified live on
QEMU/OVMF; snapshot persistence unaffected.

### Milestone P2-3 — IPC, scheduler, capability flow

- Syscall surface for the resource model: register/enumerate,
  `authorize`-check, `observe_misbehavior`, snapshot save — all
  mediated kernel-side per the P2-0 residency decision.
- Grant records record the *process* as actor — reputation axis finally
  has real non-kernel actors.
- Second process + cooperative scheduler; audit trail shows
  per-process operations.
- **Drivers-as-services evaluation:** can a driver run as a process
  serving resources over IPC without breaking trust accounting? Output
  is a decision note, not necessarily code.

**Exit:** two processes share the kernel-mediated registry; grants,
reputation, and audit all attribute operations to process actors.

### Milestone P2-4 — PCI, virtio-pci, real presence transitions

- PCI enumeration (ECAM), virtio-pci transport driver, migrate blk/net
  from mmio to PCI on x86-64.
- pciehp hotplug → `device_add`/`device_del` drives real
  `PresenceState` transitions — **closes the P1-4 deferral**.
- QEMU demo: hot-remove virtio-blk → resource goes `Absent`, grants
  suspended; hot-add → rediscovered, `Present`, trust history intact.

**Exit:** presence transitions are hardware-driven on QEMU; the
`set_presence`-only limitation is gone on x86-64.

### Milestone P2-5 — Flex 5 USB bring-up

- Flash/build a UEFI-bootable Trellis USB image; boot on the real
  Lenovo Flex 5.
- Console story decision (from spike): USB-serial adapter, framebuffer
  text via GOP, or both. Display/input drivers are Phase 3 GUI
  groundwork — Phase 2 only needs *an output*.
- Real-hardware driver entries: PS/2 or USB HID keyboard (input as an
  `Untrusted`-ish `Device` resource), PCI devices enumerated from the
  actual machine, virtio-blk persistence on real USB/NVMe media.
- Whatever works gets a manifest row; whatever doesn't gets documented
  honestly in `Deferred.md`.

**Exit:** Trellis boots on the Flex 5 from USB, registers real
hardware, persists state, and has one working output path.

### Milestone P2-6 — Naming/discovery + Phase 2 review

- Resource naming and discovery scheme — the last open spec question.
  Candidates: flat names in manifest (Phase 1 status quo), hierarchical
  paths (`/dev/uart0`-style), content/compatible-based discovery.
  Decide minimally; full discovery protocol is federation-era.
- Trust-propagation mechanism — direction confirmed in Phase 1
  (taint flows to dependents); Phase 2 has the process graph to make it
  real. Scope it or defer explicitly.
- Progress docs sync, verification checklist, Deferred.md triage.

**Exit:** docs and code agree; all builds/tests green on all targets.

## Files to Create (execution)

- `docs/planning/phase-2.md` (this file), `decisions/0005-*.md`
- `crates/trellis-x86/` — UEFI app target, PCI + virtio-pci drivers,
  paging/ring3/syscall, scheduler, user-process loader
- `crates/user-demo/` (name TBD) — first ring-3 program
- `resource-core`: possible syscall-facing API surface additions;
  naming scheme if P2-6 resolves it
- QEMU runner: `run-x86.sh` + OVMF firmware handling

## Verification

- [x] `cargo test` — host tests stay green; new pure-logic units
      (paging math, syscall decode, scheduler) host-tested
- [x] QEMU x86-64: UEFI boot → manifest → snapshot restore across reboot
- [x] Ring-3 process: syscall round-trip, clean exit (`code=42`),
      kernel survives and continues (process *crash* kill path also
      verified during bring-up — `user fault … process killed`)
- [ ] Hotplug: `device_add`/`device_del` → presence transitions logged
- [ ] Flex 5: USB boot, banner on chosen console, snapshot persists
- [ ] `cargo build`/`clippy`/`fmt` clean for `x86_64-unknown-uefi`,
      `thumbv6m-none-eabi`, `aarch64-unknown-none`

## Risks / Considerations

- **UEFI `no_std` friction** — `x86_64-unknown-uefi` is stable but the
  ecosystem assumes std; `uefi-rs` raw protocol bindings may be needed.
  Spike de-risks this first (it's P2-0's top question for a reason).
- **Process isolation is the big lift** — paging + ring3 + context
  switch + IPC is more new machinery than Phases 0–1 combined. Milestones
  are ordered so each lands something runnable; P2-2 alone could split
  if it grows.
- **Flex 5 unknowns** — no serial port; console path and storage media
  are the real risks. USB-boot + UEFI is standard, but display/keyboard
  are Phase 3 scope — keep Phase 2 output minimal.
- **Scope discipline** — drivers-as-services, trust propagation, naming,
  and asymmetric crypto all *could* expand Phase 2. The plan explicitly
  bounds them: evaluation notes and minimal schemes only; full
  implementations stay in their own phases.
