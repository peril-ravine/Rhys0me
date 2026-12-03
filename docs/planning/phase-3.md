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

### Milestone P3-0 — Design spike (ADR output) ✅ DONE

Resolved in [decisions/0006-gui-and-input.md](decisions/0006-gui-and-input.md):

- **GUI architecture** — kernel keeps a dumb scanout/blit path for
  boot/panic; a ring-3 **display-server composite resource** owns the
  desktop. Framebuffer + input are ordinary resources with grants.
- **Input model** — IRQ-driven (first interrupt plumbing in the
  project: IOAPIC/LAPIC) event ring buffers per device, read by ring 3
  via polled syscall; timestamps from the P1-3 clock; overflow drops
  oldest + flags.
- **First composite** — single-surface text shell (background, cursor,
  live resource list). No windows/theming/metaphors yet.
- **MBP driver order** — AHCI → backlight/gmux → applespi → WiFi last
  (likely documented-absent).
- **Firmware finding** — 2013 MBP is x64 UEFI; `\EFI\BOOT\BOOTX64.EFI`
  removable-media boot is the documented path. Risk lower than
  feared; P3-3 confirms on hardware.
- **ADR numbering** — took **0006** as planned (0003/0004 stay
  reserved).

**Exit:** ✅ ADR 0006 accepted; no spec Open Questions were gated on
this spike; Deferred.md already carries the trust-propagation and
WiFi-absent expectations.

### Milestone P3-1 — Input groundwork on QEMU ✅ done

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

**Landed:** MADT parse (IOAPIC base, IRQ→GSI overrides) → LAPIC+IOAPIC
routing the input GSIs to vector `0x30` (first IRQ plumbing in the
project); `virtio-input` kbd+tablet probe via PCI class-code prefilter
(`PciTransport::drop` resets devices — probing must not touch transports
for non-input functions); per-device 64-entry event rings with TSC
timestamps, IRQ = ack-only + thread-context drain; syscalls 11/12
`input_poll`/`input_read` with real `Read` grant checks; `kbd0`/`mouse0`
resources named + granted to each process. Verified in QEMU: full
evdev streams (press→SYN→release→SYN) for `sendkey a`/`sendkey ret`
reach ring 3 via monitor injection; snapshot v4 carries input grants.

**Bonus fix:** surfaced a latent P2-3 bug — slot-1 processes had
silently broken rodata pointers since userspace landed (non-PIE
`relocation-model=static` baked `0x2000xxx` addresses; proc1's
syscall buffers pointed into proc0's image and `ptr_ok` rightly
rejected them). Fixed via `relocation-model=pic` + `[u8; N]` message
arrays — both processes now emit full output.

### Milestone P3-2 — GUI groundwork: framebuffer → shell ✅ done

- GOP modesetting: `modes()`/`set_mode` pick the first ≥1024×768
  non-BltOnly mode; `info()` reports logical (rotation-adjusted)
  dims + bpp + stride for `fb_info`.
- Kernel-side primitives: `fb_fill`/`fb_glyph`/`fb_blit` over logical
  coords — first mutating call mutes the kernel text console
  (`write_str_force` keeps the panic path visible).
- `fb0` is a real resource: `hw_id 0xFF…003` (can't collide with PCI
  class space), `Read+Write` caps, grant to proc0 only — every
  `fb_*` syscall re-checks `id == fb0` + the caller's grant.
- Syscalls 13–16 use a 6-arg convention (rcx/r8/r9 via `syscall6`).
- First composite: `user-shell` (new `crates/user-shell` + shared
  `crates/user-rt`) owns scanout — bg fill, centered title, live
  resource list, input line with echo + block cursor, mouse blit.
  `user-demo` refactored onto user-rt; both ELFs staged by build.rs;
  `run_all` takes per-slot images + a kernel `tick` closure so
  hotplug/input-drain/snapshot-save keep running while the shell
  yields forever.
- **The bug that ate the session:** slot-1 user ELFs crashed
  intermittently — wild jumps into slot 0's image, phantom stack
  corruption, "failed" name comparisons. Root cause: `relocation-
  model=pic` keeps code RIP-relative but leaves **GOT entries and
  other pointer data at link-time addresses** (static ET_EXEC has no
  `.rela.dyn`). `user::load` now rebases every qword pointing inside
  the link image by the slot bias. Explained P3-1's "proc1 rodata
  rejected" too — same class, different symptom.
- Verified: full demo output at slot 1 (registry/authz/name/input/
  snapshot), shell UI on screen (screendump palette-exact), evdev
  streams through IRQ→ring→syscall→ring3, hotplug + snapshot gen=6.

**Exit:** met — QEMU shows the shell composite with live input;
demo regression clean. Flex-5 screen path unchanged (same GOP code);
USB-input presence there remains a P3-4 hardware question.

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
