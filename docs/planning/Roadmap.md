# OS0 — Roadmap

Direction and workstreams. Detailed plans live in `phase-*.md`; actionable
items live in [Todo.md](Todo.md); finished work archives to
[Explored-Map.md](Explored-Map.md); postponed items go to
[Deferred.md](Deferred.md).

Source of truth for phases: [spec.md](../../spec.md) §Roadmap.

## Phases

| Phase | Goal | Status |
|-------|------|--------|
| 0 | QEMU + RP2040: bare-metal Rust skeleton, UART, resource registry | **Software complete** — M0–M6 done ([ADR 0001](decisions/0001-resource-model.md)); only outstanding item: flash Pico + verify banner/LED (needs hardware + picotool/probe-rs) — see [phase-0.md](phase-0.md) |
| 1 | Real MCU hardware (Pico first): resource drivers, trust levels, persistence | **Software complete** — P1-0 through P1-6 done ([ADR 0002](decisions/0002-persistence-and-manifest.md)): snapshot persistence over virtio-blk, manifest-driven catalogs, PL031 real time, trust demotion on real UART events, actor reputation port; C20 Pro dropped as host (BLE resource instead); outstanding: RP2040 flash verification needs hardware — [phase-1.md](phase-1.md) |
| 2 | Lenovo Flex 5 via USB: x86-64 bring-up, userspace, processes | **Software complete, hardware-verified** — P2-0 through P2-6 done ([phase-2.md](phase-2.md)): boots on the Flex 5 from USB (GOP console + logo), ring-3 processes over syscall ABI v1, PCI enumeration + pciehp hotplug, resource naming/discovery (snapshot v4); outstanding: keyboard/input groundwork; persistence stays QEMU-only — the Flex 5 has no drive installed (AHCI/NVMe moot for it) |
| 3 | 2013 MBP: hostile-hardware driver work; GUI groundwork | In progress — [phase-3.md](phase-3.md); P3-0 spike done ([ADR 0006](decisions/0006-gui-and-input.md): display-server composite, IRQ event rings, MBP driver order, x64 UEFI confirmed likely); **P3-1 done** — IRQ plumbing (MADT→LAPIC/IOAPIC), virtio-input kbd+tablet → `kbd0`/`mouse0` event rings, syscalls 11/12 verified end-to-end in QEMU; **P3-2 done** — GOP modesetting + fb primitives + `fb0` resource + first ring-3 display-server composite (`user-shell`), syscalls 13–16, GOT link-time-address rebase fix; **P3-3 done** — [mbp-2013-investigation.md](mbp-2013-investigation.md): MBP10,1 is x86_64 **EFI 1.10** (not UEFI 2.x — top unknown), kbd/trackpad are USB HID not SPI, AHCI storage path confirmed; next P3-4 MBP bring-up (hardware) |
| 3.5 | P2P gossip federation between two OS0 machines + federated updates v0 + multi-surface GUI + OS0→host debug telemetry bridge | Not started — [phase-3.5.md](phase-3.5.md); OS0-only scope (federation bridge *app* deferred; debug telemetry bridge P35-1.5 in scope), custom L2 wire protocol, wired NICs first + MBP WiFi attempt, windows/focus/z-order composite |
| 4 | Android phone: mobile-class OS; requires device selection research | Not started |

## Standing workstreams

- **Design spike (M0):** resource-model paradigm + MCU driver hosting →
  `decisions/0001-resource-model.md`
- **Prior art mining:** Trellis platform `trellis-core` concepts (reputation,
  tokens, trust proofs, gossip, grant policy) — see borrow map in
  [phase-0.md](phase-0.md)
- **C20 Pro investigation:** software half done — RTL8763EWE, host path
  closed, rescoped to BLE sensor resource (Phase 2+); see
  [c20-pro-investigation.md](c20-pro-investigation.md)
