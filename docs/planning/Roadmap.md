# Trellis OS — Roadmap

Direction and workstreams. Detailed plans live in `phase-*.md`; actionable
items live in [Todo.md](Todo.md); finished work archives to
[Explored-Map.md](Explored-Map.md); postponed items go to
[Deferred.md](Deferred.md).

Source of truth for phases: [spec.md](../../spec.md) §Roadmap.

## Phases

| Phase | Goal | Status |
|-------|------|--------|
| 0 | QEMU + RP2040: bare-metal Rust skeleton, UART, resource registry | **Software complete** — M0–M6 done ([ADR 0001](decisions/0001-resource-model.md)); only outstanding item: flash Pico + verify banner/LED (needs hardware + picotool/probe-rs) — see [phase-0.md](phase-0.md) |
| 1 | Real MCU hardware (Pico first): resource drivers, trust levels, persistence | **In progress** — P1-0 ADR 0002 + P1-1 persistence codec/virtio-blk + P1-2 catalog manifest + P1-3 real time + P1-4 trust-in-anger + P1-5 reputation port done (UART error events + hostile input drive trust demotion, persisted; actor reputation scored/logged on a separate axis); C20 Pro dropped as host (BLE resource instead) — [phase-1.md](phase-1.md) |
| 2 | Lenovo Flex 5 via USB: x86-64 bring-up, userspace, processes | Not started |
| 3 | 2013 MBP: hostile-hardware driver work; GUI groundwork | Not started |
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
