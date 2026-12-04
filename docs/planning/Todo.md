# OS0 — Todo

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
- [x] P1-3: real time (PL031 RTC, timestamps on grants/logs)
      — **done 2026-12-02** (`rtc.rs` PL031 driver @ `0x0901_0000`,
      QEMU realtime base = Unix epoch; `Clock` trait +
      `Kernel::set_clock`; `Logger` prefixes `[YYYY-MM-DD HH:MM:SSZ]`
      via `time::unix_to_utc` (Hinnant civil_from_days, host-tested);
      `ResourceType::Clock` + `rtc0` manifest row; `ShareGrant.
      issued_at: u64` injected by kernel — registry stays clock-free,
      `id`/`seq` remains ordering authority; snapshot codec v2
      (GRC 20→28 B, slot stride 5→6 blocks, v1 images rejected →
      fresh boot). RP2040 has no clock — untimestamped logs,
      `issued_at=0`. Verified live: stamped logs + v2 restore)
- [x] P1-4: trust in anger (driver-reported degradation, hostile input)
      — **done 2026-12-02** (uart1 @ `0x0904_0000` monitored: RX error
      flags → `observe_misbehavior`; loopback+break self-test injects
      real `DR_BE` events → Nominal→Degraded→Untrusted, persisted via
      snapshot gen=2/3; `hostile0` feeds corrupt data → codec rejects →
      demoted. **Presence-via-hotplug deferred:** QEMU virt sysbus
      devices can't `device_del`; PCIe hotplug is the Phase 2 path —
      see Deferred.md)
- [x] P1-5: actor reputation port (`resource-core/reputation.rs`)
      — **done 2026-12-03** (platform `ReputationCalculator` ported to
      fixed-point centi-scores — no FPU needed for thumbv6m: formula
      10+activity≤20+reliability≤15+contribution≤25−penalties clamped
      0–100, decay floor 5.0, reputation-weighted conflict resolution,
      6 named tiers; `ReputationTable` 32-slot keyed by `ResourceId`.
      Kernel wiring: `observe_misbehavior` → record_failure + 1.00
      penalty; `grant` logs `grantee_rep=<tier>` — consulted, not
      enforced. Axes kept separate per ADR 0001. 18 new host tests
      porting the PHP scoring cases; reputation not yet persisted —
      rebuilt from events, snapshot integration deferred)
- [x] P2-1: x86-64 UEFI bring-up on QEMU — **done 2026-12-03,
      verified live** (`crates/trellis-x86`: `#[uefi::entry]` app, ACPI
      MCFG→ECAM parse pre-ExitBootServices — OVMF/q35 pads MCFG entries
      to a 44-byte header, handled by length-disambiguated offset;
      `PciBlk` via virtio-drivers PCI transport + `X86Hal` identity-map
      DMA arena; debugcon+COM1 dual console verified on both; 16550
      uart0; manifest + snapshot save/restore — gen=1 saved, second
      boot restored res=4 grants=1 dropped=0, grant re-verified.
      `run-x86.sh` stages BOOTX64.EFI on vvfat + virtio-blk-pci image)
- [x] P2-0: design spike — x86-64 boot strategy, registry residency,
      process memory model, scheduler policy → ADR 0005
      — **done 2026-12-03** (UEFI app path on stable
      `x86_64-unknown-uefi`; registry kernel-resident + syscall gate;
      per-process address spaces, kernel half shared; cooperative
      scheduler + `int`-gate syscall first; `uefi` crate 0.35 verified
      `no_std` with qemu feature)
- [x] P1-6: Phase 1 review & docs sync
      — **done 2026-12-03** (spec Open Questions synced — only naming/
      discovery remains, marked Phase 2; trust-propagation mechanism
      confirmed direction, deferred Phase 2; Deferred.md pruned —
      persistence + reputation marked done, RJ entry unblocked now P1-5
      landed, federated-updates gaps updated; phase-1.md verification
      checklist annotated; Progress docs current. **Phase 1 complete
      pending hardware flash verification**)

## Phase 3.5 — queued (plan: [phase-3.5.md](phase-3.5.md))

- [ ] P35-0 spike: wire protocol + envelope + signing scheme + update
      format + peer-trust policy → `decisions/0004-*.md`
- [ ] P35-1: virtio-net driver + `net0` resource + QEMU↔QEMU socket
      netdev testbed
- [ ] P35-1.5: debug telemetry bridge — kernel log/panic/dump
      records → `tools/os0-listen` on dev host; push-back rides
      P35-3 signed bundles (telemetry+dump only until then)
- [ ] P35-2: gossip v0 — HELLO/PEER/BYEs, `peerN` resources, catalog
      fragments, TTL fan-out
- [ ] P35-3: federated updates v0 — signed bundles, verify-then-forward,
      dual-slot apply, shell image first
- [ ] P35-4: Flex 5 wired join + MBP WiFi attempt + multi-surface GUI
      (windows/focus/z-order + federation status surface)
- [ ] P35-5: phase review + docs sync

## Parallel / unblocked

- [ ] ~~C20 Pro hardware investigation~~ — **software half done
      2026-12-02** ([c20-pro-investigation.md](c20-pro-investigation.md)):
      Realtek RTL8763EWE, host path closed, rescoped to BLE resource.
      Optional physical step: case/PCB photos only if BLE work stalls.
- [ ] Acquire Raspberry Pi Pico (Phase 0/1 reference board — unblocks
      M5 hardware verify + P1 RP2040 items)
