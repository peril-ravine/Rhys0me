# ADR 0005 — x86-64 Boot Strategy, Userspace & Process Model

**Status:** Accepted — 2026-12-03
**Context:** Phase 2 ([phase-2.md](../phase-2.md)) takes Trellis from
single-image bare metal to x86-64 with userspace and processes. Four
questions gate all implementation work: how x86-64 boots, where the
registry lives once multiple address spaces exist, how process memory is
organized, and how the CPU is shared.
**Related:** [ADR 0001](0001-resource-model.md) (capability-flavored
registry, in-process drivers), [ADR 0002](0002-persistence-and-manifest.md)
(snapshot persistence, manifest), [spec.md](../../spec.md) §Users as
Resources / §Roadmap.

## Spike findings (verified 2026-12-03)

- `x86_64-unknown-uefi` is a **built-in rustc target** (tier 2,
  `rust-std` component). A `#![no_std]` `efi_main` binary compiles on
  **stable** Rust — verified: 3 KiB EFI application, no nightly needed.
- `uefi` crate **0.35** is `#![no_std]` natively with optional `alloc`,
  a `qemu` feature (qemu-exit + panic handler + debugcon logging —
  exactly the Phase 2 dev loop), and `uefi-raw` protocol bindings.
- UEFI hands us: long mode already active, the physical memory map,
  ExitBootServices protocol, GOP (framebuffer), and runtime services.
  No custom bootloader required.

## Decision 1 — Boot strategy: UEFI application

Trellis x86-64 is a **UEFI application** (`x86_64-unknown-uefi`), not a
kernel image loaded by a bootloader.

- **One code path, two environments.** QEMU boots it via OVMF; the Flex 5
  boots it from USB via its native UEFI. Zero porting between dev and
  target — the Phase 2 convention ("QEMU first") becomes literal.
- UEFI's page tables and long mode carry us past the hardest part of
  x86-64 bring-up; we take over paging ourselves in P2-2 (Decision 3).
- After `ExitBootServices`, UEFI runtime services remain callable for
  RTC/time — the `Clock` resource's x86-64 implementation.

Rejected: custom bootloader/multiboot (reinvents what firmware gives
free, and real hardware still needs a UEFI path anyway); `x86_64-unknown-none`
(unstable target, nightly toolchain — violates the stable-toolchain rule).

## Decision 2 — Registry residency: kernel-resident, syscall-mediated

The registry stays **in kernel space**. Processes never see registry
internals; every operation goes through the syscall gate, which checks
grants and records audit against the calling process's actor id.

- **Uniform across targets.** MCU targets (RP2040, future Cortex-M) have
  no userspace — kernel-resident is the only model that works everywhere.
  `resource-core` stays byte-identical.
- **Capabilities stay unforgeable.** Userspace holds `ResourceId`s —
  opaque slot+generation handles — but cannot mint, enumerate beyond
  what grants allow, or bypass checks. The id is the token; the table is
  the law.
- **Single audit point.** "Who did this?" keeps one answer path —
  essential for the accountability and restorative-justice designs.
- Passing raw capability handles into ring 3 (seL4-style) is the
  long-term performance answer but multiplies the TCB; revisit only if
  syscall overhead proves real, at the drivers-as-services evaluation.

## Decision 3 — Process memory model: per-process address spaces

Each process gets its own user address space (4-level paging, 4 KiB
pages). The kernel is mapped into every address space — shared kernel
half, standard x86-64 practice — so syscall entry needs no CR3 switch.

- UEFI's page tables are our starting point: we inherit its map, then
  build a proper page allocator over the UEFI memory map and construct
  per-process user regions + kernel-half mappings.
- Physical memory management is new machinery (bitmap/buddy over the
  UEFI memory map); it lands in P2-2 and is host-testable as pure logic.
- Kernel heap stays physically contiguous where possible (DMA for
  virtio-pci needs physically-contiguous buffers — same constraint the
  aarch64 bump arena solved; the allocator must expose contiguous
  allocation).

Rejected: single shared address space with protection keys (weaker
isolation, nonstandard on x86-64, and it forecloses the drivers-as-
services path Phase 2 evaluates).

## Decision 4 — CPU sharing & syscall interface: cooperative first,
`int` gate first

- **Scheduler:** cooperative for P2-2/P2-3 — processes yield via syscall;
  preemption via the local APIC timer is deferred until a CPU-hungry
  second process exists. The scheduler is a `resource-core`-adjacent
  pure structure, host-testable.
- **Syscall gate:** `int $0x80`-style IDT gate with DPL=3 first —
  simplest correct mechanism, no MSR setup, deterministic. The
  `syscall`/`sysret` MSR path is a later optimization, not a Phase 2
  requirement.
- **User binaries:** statically-linked `no_std` Rust ELF images stored
  on the virtio-blk device in a simple table alongside the snapshot
  region — loaded by the kernel into a fresh address space. No
  filesystem yet; a real one is Phase 3+ scope.

## Consequences

- `crates/trellis-x86` joins the workspace alongside `trellis-qemu` and
  `hal-rp2040`; `resource-core`/`trellis-kernel` unchanged in Phase 2
  except additive syscall-facing APIs.
- PCI enumeration + virtio-pci drivers are required (x86-64 has no
  virtio-mmio slot convention) — this is what unlocks pciehp hotplug and
  closes the P1-4 presence-transition deferral.
- Spec Open Questions: naming/discovery is scheduled for P2-6 (not
  resolved here); trust-propagation mechanism gets scoped at P2-6 with
  the process graph available.
- Deferred.md: drivers-as-services moves from "deferred" to "evaluated
  at P2-3"; PCIe hotplug moves from "blocked" to "P2-4".
