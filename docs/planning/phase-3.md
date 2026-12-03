# Trellis OS — Phase 3 Development Plan

**Status:** Draft — pending approval
**Scope:** 2013 MacBook Pro hostile-hardware driver work + GUI
groundwork — the first phase with a real display, real input, and a
target whose drivers are genuinely hostile
**Source docs:** [vision.md](../vision.md) · [spec.md](../spec.md) ·
[guide.md](../guide.md) · [phase-0.md](phase-0.md) ·
[phase-1.md](phase-1.md) · [phase-2.md](phase-2.md)

## Context

Phase 2 delivered the OS skeleton end-to-end on x86-64: UEFI boot,
page tables, ring 3, cooperative processes over syscall ABI v1, PCI
enumeration + pciehp hotplug, resource naming, and — verified on real
hardware — a GOP text console with the trellis splash booting the
Lenovo Flex 5 from USB. The registry now has names, trust, presence,
reputation, grants, and persistence (QEMU virtio-blk only — the Flex 5
has no drive installed, so real-hw persistence waits for a
genuinely-equipped target).

Phase 3 per spec: **2013 MBP: hostile-hardware driver work; GUI
groundwork.** Two coupled threads:

- **GUI groundwork** — turn the GOP text console into the seed of a
  real display/input stack. Everything here is QEMU-verifiable first
  (standing convention: QEMU first, hardware second, MCU targets stay
  green).
- **MBP bring-up** — the 2013 MacBook Pro (MacBookPro10,x, Ivy Bridge)
  is the project's first *hostile-hardware* target: Apple SPI
  keyboard/trackpad, Broadcom WiFi, gmux backlight, and possibly a
  blade SSD are all reverse-engineered-driver territory. The
  Intel HD 4000 GPU and AHCI SATA bay are the friendly anchors.

The resource model is the point, not a constraint to route around: a
framebuffer, a keyboard controller, a window manager, and a theme are
all *resources* — composites where the vision doc says they belong.

## Prior Art

| Platform concept | OS analog | Phase 3 use |
|---|---|---|
| Linux `applespi` / `appletb` | Apple SPI input drivers | MBP keyboard/trackpad — hardest driver on the board |
| Linux `bcm43xx` / brcmfmac | Broadcom WiFi | MBP WiFi — likely stays `Degraded`/absent; document, don't force |
| Linux `gmux` / `apple-gmux` | Backlight + HDMI mux | MBP display brightness |
| UEFI GOP / `iomfb` | Linear framebuffer | Already have fb + font8x8; needs modesetting + damage tracking |
| QEMU `usb-tablet` / `virtio-keyboard` | HID input | QEMU-verifiable input path before any hostile driver |
| seL4 / Fuchsia compositor model | Display server as a resource | Window manager as composite resource over fb+input |
| Haiku/ReactOS shell UX | User-space shell process | First real "desktop" composite — ring-3 app, not kernel code |

## Milestones

### Milestone P3-0 — Design spike (ADR output)

Resolve what Phase 3 cannot start without:

- **GUI architecture.** Where does drawing live? Options: (a) kernel
  owns fb, userspace asks for blits via syscall (simple, kernel gets
  fat); (b) fb + input are *resources* with capabilities — a display
  server process composites windows and owns the scanout buffer, ring-3
  apps render into shared surfaces (honest to the resource model,
  more machinery). Recommend (b) staged: kernel keeps a dumb
  scanout/blit path for boot + panic, display server is the first
  real composite resource.
- **Input model.** Keyboard/mouse events as resource reads vs
  message-passing. Events need timestamps (P1-3 real time exists) and
  need to reach ring-3 processes — this is the first *interrupt*-driven
  data path into userspace; the `int 0x80` gate is synchronous, so
  input needs either a polling syscall, a shared ring buffer, or an
  IRQ→gate hybrid. Spike sizes this.
- **Window/compositor model.** Damage-tracked regions vs full redraw;
  single-surface vs per-window buffers. Keep it minimal — a tiling or
  single-window shell beats a fake-Windows clone.
- **MBP driver order.** Which hostile driver first? Recommend
  backlight + AHCI SATA (friendly anchors prove the port), then
  applespi input (needed for GUI anyway), WiFi last (likely
  unfixable — document as `Untrusted`/absent).
- **ADR numbering.** Next free is **0006** (0003/0004 stay reserved
  for RJ/federated-updates in Deferred.md).

Output: `decisions/0006-gui-and-input.md` + spec/Deferred updates.

### Milestone P3-1 — Input groundwork on QEMU

- USB HID or virtio-input keyboard+mouse on the QEMU x86 target;
  interrupt-driven input path (PIC/APIC or IOAPIC — whichever OVMF
  gives us cheaply) delivering events to the kernel.
- Input as resources: keyboard controller + pointing device register
  as `Device`/`Sensor` resources with names (`kbd0`, `mouse0`),
  readable via syscall. First IRQ-driven resource reads.
- user-demo grows an input consumer: read a key, echo it — proves
  the ring-3 input path end-to-end.

**Exit:** QEMU boot → press keys/move mouse → ring-3 process sees
events with timestamps. No GUI yet — just the pipe.

### Milestone P3-2 — GUI groundwork: framebuffer → shell

- GOP modesetting: pick a sane mode (1024×768+), damage tracking,
  a proper pixel-format abstraction (today's fb is whatever firmware
  gave us).
- Kernel-side primitives: rect fill, blit, glyph-at-position — the
  `font8x8` renderer generalized. Stays minimal; this is plumbing,
  not the desktop.
- First composite: a ring-3 **shell** process that owns a scanout
  surface, draws a background + text cursor, reads input events,
  and shows a boot log / resource list. Proves the display-server
  pattern before any window manager exists.
- Trellis mark + boot splash graduates from "top-left corner text"
  to a proper boot screen (still kernel-drawn — panic path needs it).

**Exit:** QEMU shows a shell with live input — type, see echo,
resources listed by name. Runs on Flex 5 too (GOP + USB input if
present; keyboard may need the PS/2 or USB path verified there).

### Milestone P3-3 — 2013 MBP investigation + port prep

- `docs/planning/mbp-2013-investigation.md` (modeled on
  c20-pro-investigation.md): board ID, firmware quirks, what Linux
  drivers exist for each subsystem, what's realistically reachable.
- Firmware: does it boot our UEFI app? (2013 MBPs are EFI32-era
  firmware with 64-bit support — needs verification; may need a
  hybrid boot path or iBoot tricks. This is the biggest unknown.)
- Storage: 2.5" SATA bay = AHCI — the friendly anchor that gives the
  MBP real snapshot persistence QEMU can't.
- Backlight/gmux + SPI input: scope the applespi driver — it's a
  known-hard reverse-engineered protocol; decide implement vs.
  document-as-absent early.

**Exit:** investigation doc + go/no-go on each MBP subsystem;
UEFI boot path proven or fallback chosen.

### Milestone P3-4 — MBP bring-up (hardware-gated)

- Boot the MBP from USB, same playbook as Flex 5: logo, log, PCI
  census, ring-3 processes.
- AHCI driver if the bay has a drive → real persistence on real
  hardware for the first time.
- Whatever input/display path survives gets wired into P3-2's
  shell.

**Exit:** MBP boots Trellis OS from USB; persistence + input status
documented honestly (some subsystems may land `Degraded`/absent —
that's the point of the resource model).

### Milestone P3-5 — Phase 3 review

- Docs sync, verification checklist, Deferred.md triage.
- GUI/input architecture decision recorded; trust-propagation
  revisit (does taint flow into the display/input graph?).

**Exit:** docs and code agree; all builds/tests green on all targets.

## Files to Create (execution)

- `docs/planning/phase-3.md` (this file), `decisions/0006-*.md`,
  `mbp-2013-investigation.md`
- `crates/trellis-x86/src/input*.rs` — keyboard/pointer drivers,
  IRQ plumbing, event ring
- `crates/trellis-x86/src/gop.rs` extensions or `display.rs` —
  modesetting, damage, blit primitives
- `crates/user-shell/` (name TBD) — first ring-3 composite resource
- `crates/trellis-x86/src/ahci.rs` — SATA for MBP persistence
- Possibly `crates/trellis-x86/src/applespi.rs` — MBP input

## Verification

- [ ] `cargo test` — host tests stay green; new pure-logic units
      (scancode decode, damage-rect math, event ring) host-tested
- [ ] QEMU x86-64: USB/virtio input → IRQ → ring-3 event delivery
- [ ] QEMU x86-64: shell composite renders + responds to input
- [ ] Flex 5: shell boots from USB (regression — must not break
      the verified P2-5 path)
- [ ] MBP: USB boot + subsystem status table (hardware-gated)
- [ ] `cargo build`/`clippy`/`fmt` clean for all targets

## Risks / Considerations

- **MBP firmware is the phase's biggest unknown** — 2013 Macs are
  EFI32-firmware era; 64-bit UEFI app boot may not work at all.
  P3-3 exists to answer this *before* driver work starts.
- **applespi is genuinely hostile** — the SPI protocol is
  reverse-engineered but fragile; budget for "document as absent"
  rather than promising input on day one.
- **GUI scope creep** — "GUI groundwork" could swallow the phase.
  The shell is deliberately minimal: one surface, text, live input.
  No windows, no theming, no metaphor system — those are later.
- **Interrupts are new machinery** — Phase 2 was polling-only.
  LAPIC/IOAPIC + IRQ routing is real work; P3-1 sizes it honestly.
- **RP2040/aarch64 stay green** — input/display work is x86-64-only;
  shared resource-core changes must not regress MCU targets.
