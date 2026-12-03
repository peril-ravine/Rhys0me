# ADR 0006 — GUI Architecture, Input Model & MBP Driver Order

**Status:** Accepted — 2026-12-03
**Context:** Phase 3 ([phase-3.md](../phase-3.md)) adds the first real
display/input stack and the first hostile-hardware target (2013 MBP).
Four questions gate implementation: where drawing lives, how input
reaches ring 3, what the first composite looks like, and which MBP
subsystem gets driver effort first.
**Related:** [ADR 0001](0001-resource-model.md) (resources as peers,
composites), [ADR 0005](0005-userspace-and-x86-64.md) (syscall gate,
cooperative scheduler, kernel-resident registry),
[spec.md](../../spec.md) §Vision.

## Spike findings (verified 2026-12-03)

- **2013 MBP firmware is x86_64 EFI 1.10** — *corrected by the P3-3
  investigation (mbp-2013-investigation.md)*: the spike originally
  read this as "x64 UEFI," but MacBookPro10,x ships Apple's
  EFI 1.1-era firmware with select UEFI 2.x features, not spec-
  complete UEFI 2.x. The IA32-EFI problem applies to pre-2008 Macs;
  bitness is fine. The standard removable-media path — FAT32 USB
  stick with `\EFI\BOOT\BOOTX64.EFI`, Option-key boot picker — is
  documented working for Linux installs on this exact model, but
  whether uefi-rs init survives Apple's config-table set is the
  phase's top hardware question (P3-4 step zero).
- **The friendly anchors exist.** 2.5" SATA bay → standard AHCI (the
  first real-hardware persistence path); Intel HD 4000 GPU → GOP or
  later native modesetting; both are well-trodden.
- **The hostile subsystems are known-quantity hostile.** Apple SPI
  keyboard/trackpad (`applespi`-class reverse engineering), Broadcom
  WiFi (`bcm43xx`/brcmfmac — notoriously closed), gmux backlight.
  Linux driver availability per subsystem is catalogued in
  `mbp-2013-investigation.md` (P3-3).
- **Input is the first interrupt-driven data path.** Phase 2 was
  polling-only; `int 0x80` is synchronous request/response. Events
  need somewhere to wait.

## Decision 1 — GUI architecture: display server as a composite
resource, kernel keeps a dumb scanout

- The kernel retains a **minimal scanout path**: the GOP framebuffer
  mapping, rectangle fill/blit, and glyph rendering it already has —
  extended with modesetting and damage tracking. This path serves
  boot, panic, and early debug; it never becomes a window system.
- **A display-server process** (first real composite resource,
  ring 3) owns the visible desktop: it reads input events, composites
  surfaces, and presents to the scanout. Applications render into
  shared surfaces and hand them to the display server — the resource
  model's "desktop = display + input + window manager + theme"
  composition, made literal.
- Framebuffer and input devices register as ordinary `Device`/
  `Sensor` resources with capabilities; the display server holds
  grants like any other consumer. No syscall path bypasses the
  registry for pixels or keys.

Rejected: kernel-owns-fb + syscall blits (kernel grows a fat UI
pipeline, violates "kernel is the registry, not a hierarchy"); full
compositor day one (damage tracking + multi-surface is Phase 3.5+
scope — P3-2 ships a single-surface shell).

## Decision 2 — Input model: IRQ-driven event ring + polled syscall

- Keyboard/pointer controllers are interrupt-driven `Device`
  resources. The kernel's IRQ handler (IOAPCI/LAPIC on x86-64 —
  first interrupt plumbing in the project) decodes scancodes and
  pushes timestamped events into a **per-device ring buffer** in
  kernel memory.
- Ring 3 reads events via syscall (`input_poll`/`input_read`) —
  synchronous pull, no callback mechanism, no shared user pages.
  Timestamps come from the P1-3 clock resource.
- Event loss is explicit: a full ring drops oldest and sets an
  `overflow` flag the reader can observe — honest degradation, not
  silent corruption.

Rejected: IRQ→gate direct injection (couples interrupt latency to
context-switch cost, complicates the gate frame); shared-memory rings
(mapped pages into user space — faster but premature; revisit when a
real compositor needs throughput).

## Decision 3 — First composite: single-surface text shell

P3-2's composite is deliberately minimal: one ring-3 **shell**
process owning a scanout surface, drawing a background and text
cursor, reading input events, and rendering a live resource list
(names from P2-6). No windows, no theming, no metaphor selection —
those are vision-principle-5 work for later phases. The shell proves
the *pattern* (display server + input consumer + composite
resource); everything after is elaboration.

## Decision 4 — MBP driver order: anchors first, applespi when input
needs it, WiFi last

1. **AHCI SATA** (P3-4) — friendly, unlocks real persistence.
2. **Backlight/gmux** — small, makes the display usable.
3. **applespi input** — required for GUI on the MBP; schedule when
   P3-2's input path is proven on QEMU so the driver has a consumer.
4. **WiFi** — last, and possibly never: Broadcom fullMAC parts are
   closed; the honest outcome is a documented `Absent`/`Degraded`
   resource with a revival note, which the catalog model is designed
   to carry.

UEFI boot itself is *probably-working* per the spike findings, but
the P3-3 investigation downgraded confidence: EFI 1.10 ≠ UEFI 2.x.
P3-4 confirms on hardware before driver work begins.

## Consequences

- New kernel machinery in Phase 3: IRQ/IOAPIC plumbing, input ring
  buffers, GOP modesetting + damage tracking, a display-server
  process model. Each is staged so QEMU verifies before the MBP.
- `resource-core` needs nothing structural — input/display are
  ordinary resources; possible additions are an event-timestamp
  field convention and overflow signaling, decided at P3-1.
- Syscall ABI grows (input poll/read, surface present/blit) — stays
  additive; ABI versioning discipline from Phase 2 continues.
- Deferred.md: trust-propagation revisit scheduled at P3-5 (does
  taint flow through the display/input graph?); WiFi expectation set
  to "documented absent" rather than "must work".
- MBP investigation (`mbp-2013-investigation.md`) gates P3-4 — no
  driver work before the firmware/boot path is confirmed on
  hardware.

## Alternatives considered

- **Kernel-resident compositor** — rejected: fattens the kernel,
  contradicts ADR 0001's composition-over-layering.
- **Preemptive scheduler now** — still deferred: the shell + input
  are I/O-bound; revisit when a CPU-hungry composite exists.
- **applespi before AHCI** — rejected: persistence is the more
  valuable first win and the lower-risk driver.
