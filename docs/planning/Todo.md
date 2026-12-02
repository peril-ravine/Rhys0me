# Trellis OS — Todo

Actionable queue, ordered. Items move here from Roadmap workstreams;
completed items archive to [Explored-Map.md](Explored-Map.md).

## Phase 0 — in order

- [x] **M0 spike:** compare resource-model paradigms (OO / capability /
      actor) + MCU driver hosting; reconcile actor reputation vs resource
      `TrustLevel`; output `decisions/0001-resource-model.md` — **done
      2026-12-02**
- [x] **M1:** cargo workspace (`resource-core`, `trellis-kernel`,
      `hal-rp2040`, QEMU target), `rust-toolchain.toml`, `.cargo/config.toml`;
      add `thumbv6m-none-eabi` target; pick QEMU arch — **done 2026-12-02**
      (QEMU arch: `aarch64-unknown-none`; rustup + targets installed locally)
- [x] **M2:** QEMU `no_std` bring-up — boot, UART banner, panic handler,
      linker script, run script — **done 2026-12-02** (`crates/trellis-qemu`,
      aarch64 virt, PL011 UART; banner + panic path verified in QEMU)
- [x] **M3:** `resource-core` registry + types + host tests; `ShareGrant`
      capability vocabulary per ADR — **done 2026-12-02** (64-slot registry,
      index+generation `ResourceId`s, additive `ShareGrant`s, `authorize()`
      with presence enforcement, `observe_misbehavior` trust demotion;
      15 host tests)
- [x] **M4:** kernel UART-as-resource, log facade, `KernelError` —
      **done 2026-12-02** (`Kernel` wraps Registry + `Logger`; every
      fallible op logs `resource=… trust=… op=… err=…`; verified live in
      QEMU — grant_missing logged with trust=nominal, then grant →
      authorized)
- [x] **M5:** RP2040 bring-up — board manifest, flash, verify banner/LED
      — **software done 2026-12-02** (`hal-rp2040/examples/trellis-pico.rs`
      builds for `thumbv6m-none-eabi`, ELF layout verified: boot2 @
      `0x10000000`, vectors @ `0x10000100`). **Hardware verify pending:**
      needs a Pico + `picotool`/`probe-rs` — see "Acquire Raspberry Pi
      Pico" below.
- [x] **M6:** docs sync — spec Open Questions, catalog entries, progress
      docs — **done 2026-12-02** (spec catalog notes Phase 0 entries;
      board-target question resolved; guide.md gained Build & Run;
      phase-0.md verification checklist annotated)

## Phase 1 — queued (plan: [phase-1.md](phase-1.md))

- [x] **P1-0 spike:** persistence format + storage substrate + manifest
      format → `decisions/0002-*.md` — **done 2026-12-02**
      ([ADR 0002](decisions/0002-persistence-and-manifest.md): versioned
      fixed-layout snapshot, virtio-blk on QEMU / QSPI-NOR on RP2040,
      flat static manifest tables)
- [x] P1-1: snapshot codec + storage resource + QEMU persistence
      — **done 2026-12-02** (`snapshot.rs` codec: fixed-layout records,
      CRC32 per section, 4-slot generation ring, torn-write recovery;
      `BlockDevice` trait; kernel `save_snapshot`/`restore_snapshot`;
      QEMU virtio-blk via virtio-drivers 0.13 on `virtio-mmio` slots
      0–31, DMA arena in `.bss`; state verified surviving QEMU restart —
      `snapshot restored: res=3 grants=1`; 24 host tests)
- [x] P1-2: catalog manifest (data-driven registration, both targets)
      — **done 2026-12-02** (`trellis-kernel/manifest.rs`: `ManifestEntry`
      + `DriverInit` fn-pointer binding + `Kernel::register_manifest`;
      `register_only` driver for record-only devices. QEMU:
      `BOARD_MANIFEST` (uart0) + `STORAGE_MANIFEST` (blk0, applied only
      when probe succeeds). RP2040: `examples/trellis-pico/manifest.rs`
      (uart0 + led; uart driver publishes its id via atomic for the
      grant demo). Verified live in QEMU; 3 new host tests)
- [ ] P1-3: real time (PL031 RTC, timestamps on grants/logs)
- [ ] P1-4: trust in anger (driver-reported degradation, hostile input)
- [ ] P1-5: actor reputation port (`resource-core/reputation.rs`)
- [ ] P1-6: Phase 1 review & docs sync

## Parallel / unblocked

- [ ] ~~C20 Pro hardware investigation~~ — **software half done
      2026-12-02** ([c20-pro-investigation.md](c20-pro-investigation.md)):
      Realtek RTL8763EWE, host path closed, rescoped to BLE resource.
      Optional physical step: case/PCB photos only if BLE work stalls.
- [ ] Acquire Raspberry Pi Pico (Phase 0/1 reference board — unblocks
      M5 hardware verify + P1 RP2040 items)
