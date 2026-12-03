# Trellis OS — Explored Map

Completed work archive. Newest first. Each entry: what was done, where it
lives, and anything a future reader needs to know.

---

## 2026-12-02 — P1-0 design spike (ADR 0002)

- Wrote [decisions/0002-persistence-and-manifest.md](decisions/0002-persistence-and-manifest.md)
  (Accepted):
  - **Persistence:** versioned fixed-layout binary snapshot (32 B header
    + 64 resource + 64 grant records, CRC32 per section), 4-slot circular
    ring with generation counter — torn-write safe, all-or-nothing
    restore, no serde. Hand-rolled codec in `resource-core/snapshot.rs`.
  - **Storage substrate:** `BlockDevice` trait behind a `Storage`
    resource; QEMU = virtio-blk via `virtio-drivers` 0.13 mmio (RAM-device
    fallback); RP2040 = external QSPI NOR via `embedded-storage`,
    deferred to hardware.
  - **Manifest:** flat `&'static` entry tables per board + function-
    pointer driver bindings; kernel untouched when adding hardware.
- Verified `rp2040-hal` ships no flash driver (QSPI path needed later);
  `virtio-drivers` 0.13 exists and supports mmio/no_std.
- spec.md Open Question "persistence format" resolved.

## 2026-12-02 — C20 Pro investigation (software half) + Phase 1 plan

- Wrote [c20-pro-investigation.md](c20-pro-investigation.md): the watch is
  a CUBOT C20 Pro on **Realtek RTL8763EWE** (CM33-like + DSP, proprietary
  RTOS) — spec.md's Jieli assumption was wrong. Host path effectively
  closed (partner-gated SDK on RealMCU, signed BLE DFU, no public flash
  path); rescoped to **BLE sensor resource** for Phase 2+. Prior art
  mined: OpenWrist (RTL8762 GATT RE), RyzeWaveWatch protocol docs.
- Updated `spec.md` target table + checklist status + Phase 1 line;
  `Deferred.md` closed the C20-Pro-as-host item.
- Drafted [phase-1.md](phase-1.md): milestones P1-0 spike (persistence
  format, storage substrate, manifest format → ADR 0002) through P1-6
  docs sync. Explicitly bounds QEMU storage realism and keeps RP2040
  flash work isolated pending hardware.

## 2026-12-02 — M6 docs sync / Phase 0 review

- `spec.md`: Phase 0 catalog entries noted under Driver/Resource Catalog
  (QEMU PL011 + Pico UART0/LED as `Device`/`Nominal`/`Present`);
  board-target open question resolved (RP2040 Pico).
- `guide.md`: added Build & Run section (host checks, QEMU runner,
  RP2040 build/flash commands).
- `phase-0.md`: verification checklist annotated — everything green
  except Pico-on-hardware (blocked: no Pico, no picotool/probe-rs).
- Phase 0 software scope is **complete**: registry vocabulary identical
  on QEMU and RP2040 targets; the only outstanding item is flashing the
  Pico and eyeballing the banner/LED.

## 2026-12-02 — M5 RP2040 bring-up (software verified; hardware pending)

- `crates/hal-rp2040`: real firmware at
  `examples/trellis-pico.rs` (`#[rp2040_hal::entry]`, clocks+PLL+watchdog
  init, UART0 on GP0/GP1 at 115200 8N1, LED on GP25 heartbeat). Registers
  UART0 + LED as `Device` resources and a client `Application`, runs the
  same grant/authorize demo as QEMU — same registry vocabulary on both
  targets (M5 exit criterion, software half).
- `memory.x`: BOOT2 @ `0x10000000`/0x100 (`W25Q080` boot2, `.boot2`
  section via `INSERT BEFORE .text`), FLASH @ `0x10000100`/2 MiB−0x100,
  RAM @ `0x20000000`/256K + SRAM4/5. Verified in ELF: `.boot2` lands at
  `0x10000000`, vector table at `0x10000100`, entry `0x100001c1`.
- Deps (target-gated `cfg(all(target_arch="arm", target_os="none"))` so
  host/other builds stay clean): `rp2040-hal 0.12` (`rt` +
  `critical-section-impl` features — the latter supplies the
  `_critical_section_1_0_*` symbols), `rp2040-boot2 0.3`,
  `panic-halt`, `embedded-hal 1`, `cortex-m(-rt) 0.7`.
- `resource-core`/`trellis-kernel` moved to target-gated
  `dev-dependencies` (only the firmware example consumes them).
- Build/link gotchas recorded: `cortex-m-rt`'s `link.x` is generated in
  its OUT_DIR — `-Tlink.x` bare resolves via its `rustc-link-search`;
  its `INCLUDE memory.x` resolves via this crate's `rustc-link-search`
  on the manifest dir. `#[hal::entry]` requires `cortex-m-rt` as a
  direct dep.
- **Not yet verified on hardware:** no Pico attached and no
  `picotool`/`probe-rs` installed. Flash + UART banner + LED check
  pending — see Todo "Acquire Raspberry Pi Pico".

## 2026-12-02 — M4 kernel integration

- `trellis-kernel`: `Kernel` (owns `Registry` + `Logger`), `Output`
  trait (byte sink), `log.rs` with `Level`, fixed-buffer `LineBuf`
  (`core::fmt::Write`, no alloc), stable log tokens via
  `error_str`/`trust_str`/`cap_op` — log vocabulary won't churn with
  enum layout.
- Every fallible kernel op (`set_presence`, `observe_misbehavior`,
  `grant`, `revoke`, `authorize`, `register`) logs failures as
  `ERROR resource=0x… trust=… op=… err=…` — accountability in code.
- `trellis-qemu`: PL011 implements `Output`; UART registered as first
  catalog resource (`ResourceType::Device` — new variant added to
  resource-core for memory-mapped hardware); demo flow registers a
  client app, shows `grant_missing` then kernel grant → authorized.
- Verified live in QEMU. Build note: `trellis-qemu` is aarch64-only —
  thumbv6m workspace builds use `-p resource-core -p trellis-kernel -
  p hal-rp2040`; host `cargo build/test --workspace` stays green via
  the stub `main`.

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

## 2026-12-02 — P1-1 persistence codec + virtio-blk

- `resource-core/src/snapshot.rs`: versioned fixed-layout snapshot codec
  per ADR 0002 — 32 B header, 64 resource + 64 grant fixed records,
  CRC32 (IEEE, table-driven) per section, 4-slot circular ring with
  generation counter, torn-write recovery via per-section CRC +
  newest-valid-generation selection. No serde; hand-rolled LE codec.
- `Registry::restore_records` bulk-restore path (skips collisions,
  drops grants on missing resources).
- `trellis-kernel`: `save_snapshot`/`restore_snapshot` API logging
  gen/dropped counts; `Logger::log_fmt` for formatted lines.
- `trellis-qemu`: `virtio_hal.rs` (QemuHal: bump-alloc page-aligned DMA
  arena in `.bss`, identity phys map) + `virtio_blk.rs` (probe iterates
  all 32 `virtio-mmio` transports `0xa000000+i*0x200` — QEMU places blk
  on the highest free slot; `BlkDevice: BlockDevice`).
- Debugging notes: virtio `virtio-drivers` 0.13 API; `.cargo/config.toml`
  runner + `run-qemu.sh` attach a qcow2/raw `trellis-store.img` in
  `target/`; **EL1 must enable CPACR_EL1.FPEN** or NEON copies
  (large-buffer `copy_from_slice`) trap as undefined instructions —
  fixed in `_start`.
- Verified: boot 1 saves gen=1, boot 2 restores `res=3 grants=1`, grant
  still authorizes; 24 host tests; all targets build; clippy/fmt clean.

## 2026-12-02 — P1-2 catalog manifest

- `trellis-kernel/src/manifest.rs`: `ManifestEntry` (name,
  compatible, rtype, caps, trust, presence, `param`, `driver`) +
  `DriverInit` fn-pointer type + `Kernel::register_manifest` — per-entry
  failures logged, don't abort the manifest. `register_only` driver for
  devices needing nothing beyond the declared record.
- QEMU: `src/manifest.rs` — `BOARD_MANIFEST` (uart0/pl011) always,
  `STORAGE_MANIFEST` (blk0/virtio) only when probe succeeds. Fresh-boot
  log now shows `manifest: uart0 (qemu,pl011) -> resource 0`.
- RP2040: `examples/trellis-pico/manifest.rs` (loaded via `#[path]` —
  cargo treats any `.rs` directly in `examples/` as an example target,
  so manifest lives in a subdirectory). uart0 driver publishes its id
  through `AtomicU32` since the registry stores no names; `led` uses
  `register_only`.
- Host tests: `trellis-kernel/tests/manifest.rs` — all-entries
  registration, failing-driver isolation, driver-sees-entry check.
- Verified: QEMU fresh boot registers via manifest, snapshot restore
  unchanged; 28 host tests; all targets build; clippy/fmt clean.

## 2026-12-02 — P1-3 real time

- `trellis-kernel`: `Clock` trait (epoch seconds) beside `Output`;
  `Kernel::set_clock` attaches it to the `Logger`, which prefixes every
  line/event with `[YYYY-MM-DD HH:MM:SSZ]` when fitted. `time.rs`:
  `unix_to_utc` (Howard Hinnant civil_from_days, no libc/alloc).
- `ShareGrant.issued_at: u64` — kernel injects `now()` into
  `Registry::grant` (new last param); registry stays clock-free, `id`/
  `seq` remains the ordering authority (wall clock can jump).
- Snapshot codec **v2**: grant record 20→28 B (u64 issued_at at offset
  20), slot stride 5→6 blocks (image outgrew 5), `ResourceType::Clock`
  tag 10. v1 images → `UnsupportedVersion` → fresh boot.
- `trellis-qemu/src/rtc.rs`: PL031 @ `0x0901_0000`, RTCDR only —
  free-running counter, QEMU seeds from host realtime → true Unix
  epoch. `rtc0` manifest row (`arm,pl031`, Clock type, Trusted, Read).
- RP2040: no clock fitted — untimestamped logs, `issued_at=0` (RP2040
  timer-based uptime is a later option).
- Verified: QEMU logs show real UTC (`[2026-12-02 23:33:07Z]`), v2
  snapshot restores `res=4 grants=1`, grant `issued_at` round-trips
  (host test uses 1_700_000_000); 32 host tests; all targets build;
  clippy/fmt clean.

## 2026-12-03 — P1-4 trust in anger

- `uart.rs`: `Pl011::new_at(base)`, `read_dr()` (RXFE-gated UARTDR
  read; error flags in DR bits [11:8] = FE/PE/BE/OE, `DR_ERROR_MASK
  = 0xF00`), `inject_break()` — loopback (`CR_LBE`) + `LCR_BRK`
  deposits a real `DR_BE` entry via QEMU's actual PL011 model path
  (same entry `CHR_EVENT_BREAK` produces). UART1 @ `0x0904_0000`
  (VIRT_UART1) via second `-serial unix:` chardev.
- `main.rs`: idle loop busy-polls uart1 RX (no interrupt controller
  yet — `wfe` could sleep through events); flagged entries →
  `observe_misbehavior(uart1)` + WARN log with post-demotion trust.
  Self-test injects 2 breaks at boot → Nominal→Degraded→Untrusted,
  then `save_snapshot` persists the demoted trust (verified: next
  boot restores uart1 at untrusted, gen=3).
- `hostile0` (Sensor, fresh-boot demo): feeds an all-0xA5 buffer
  through `snapshot::decode_image` → rejected → `observe_misbehavior`
  → "corrupt data — rejected, trust demoted".
- uart0/uart1 disambiguation: registry stores no names — uart0 =
  Device *without* Read cap, uart1 = Device *with* Read cap.
- **Presence transitions NOT done:** QEMU virt's PL011/virtio-mmio
  devices are sysbus — `device_del` unsupported; PCIe hotplug
  (`virtio-blk-pci` + pciehp) is the real path, Phase 2 scope.
  Documented in Deferred.md.
- Verified: fresh boot demotes uart1 through the full ladder and
  persists it; restore keeps untrusted floor; 32 host tests; all
  targets build; clippy/fmt clean.

## 2026-12-03 — P1-5 actor reputation port

- `resource-core/src/reputation.rs`: port of trellis-core's PHP
  `ReputationCalculator` — **fixed-point centi-scores (u32 ×100)**, no
  FPU (thumbv6m-safe, bit-exact across hosts). Formula: 10.00 base +
  activity≤20 + reliability≤15 + contribution≤25 − penalties, clamped
  0–100 (true max is 70 — contribution cap). `decay` (0.5/day ×
  score/100, floor 5.00), `resolve_conflict` (reputation-weighted
  average, u128 accumulation), `tier` (6 bands: restricted→elite),
  `can_participate` (≥10.00).
- `ReputationTable`: 32-slot fixed table keyed by `ResourceId`;
  unknown actors score baseline 10.00 (platform new-user parity).
- Kernel wiring (minimal per milestone): `Kernel.reputation` field;
  `observe_misbehavior` → `record_failure` + `PENALTY_MISBEHAVIOR`
  (1.00); successful `grant` logs `grant <id> grantee_rep=<tier>` —
  consulted, thresholds NOT enforced. Axes stay separate (ADR 0001):
  TrustLevel = resource character, reputation = actor conduct.
- Tests: `resource-core/tests/reputation.rs` — 18 cases porting the
  PHP unit tests verbatim (formula, decay floor, tiers, weighted
  conflict) + table/capacity/registry-keying. `trellis-kernel/
  tests/reputation.rs` — grant logs tier, misbehavior lowers score.
- Not persisted: reputation is heuristic state rebuilt from events;
  snapshot v3 integration deferred (noted for P1-6 review).
- Verified live: `grant 1 grantee_rep=standard` on fresh QEMU boot;
  52 host tests; all targets build; clippy/fmt clean.

## 2026-12-03 — P1-6 Phase 1 review & docs sync

- spec.md Open Questions: persistence already resolved (ADR 0002);
  trust-propagation mechanism marked Phase 2 (direction confirmed —
  taint flows to dependents); naming/discovery marked Phase 2 — the
  only open question left.
- Deferred.md triage: persistence + reputation struck through as done;
  RJ policy entry updated — P1-3/P1-5 dependencies landed, ready for
  `decisions/0003` when prioritized; federated-updates entry updated —
  reputation axis exists (enforcement pending); trust-propagation and
  PCIe-hotplug presence items stay deferred to Phase 2.
- phase-1.md verification checklist fully annotated; Todo/Roadmap
  current. Phase 1 software scope complete.
- Outstanding (unchanged): RP2040 flash verification needs hardware +
  picotool/probe-rs; reputation snapshot persistence and threshold
  enforcement deferred; naming/discovery, trust-propagation mechanism,
  PCIe hotplug all Phase 2.

## 2026-12-03 — P2-0 design spike → ADR 0005

- Verified on stable Rust: `x86_64-unknown-uefi` target exists; minimal
  `no_std` `efi_main` compiles (3 KiB EFI app). `uefi` crate 0.35 is
  `#![no_std]` with optional alloc, `qemu` feature (qemu-exit + panic
  handler + debugcon), `uefi-raw` bindings.
- ADR 0005 decisions: UEFI application boot (one path for QEMU/OVMF +
  Flex 5 USB); registry kernel-resident, syscall-mediated (uniform
  across MCU/x86 targets, unforgeable ResourceId tokens); per-process
  address spaces with shared kernel half; cooperative scheduler +
  `int`-gate syscall ABI first; user binaries as static no_std ELFs on
  virtio-blk.
- Deferred.md updated: drivers-as-services → P2-3 evaluation; PCIe
  hotplug → P2-4; naming/discovery → P2-6.

## 2026-12-03 — P2-6 naming/discovery + Phase 2 review (Phase 2 complete)

- Naming scheme (last spec open question): flat catalog names on
  `Resource` — `NAME_LEN = 16`, `set_name`/`find_by_name` in
  resource-core; `Kernel::set_name` wrapper. Sources: manifest
  `entry.name` applied post-registration, synthesized `pci:BB:DD.F`
  for every PCI function (stable across hotplug/restore via BDF),
  kernel-assigned `proc0`/`proc1`. Names are discovery metadata —
  `ResourceId` remains the only capability token; hierarchical paths
  deferred to federation.
- Discovery to ring 3: syscall 10 `reg_name(id, buf, len)` — copies
  name bytes into a validated user buffer, returns length. ABI v1
  now 0–10. user-demo fetches `uart0`'s name back through the gate.
- Snapshot v4: resource records carry the 16-byte name (REC_SIZE
  28→36, SLOT_STRIDE_BLOCKS 8→9); v3 images rejected → fresh boot.
  Verified: restore boot re-reads names, `name(uart0) = uart0`.
- Trust propagation: explicitly deferred to Phase 3 — it's policy
  over the grant graph, not plumbing; P2-3 attribution + P1-5
  reputation are the landing zone. Recorded in Deferred.md.
- Phase 2 status: P2-0 through P2-6 all done; Flex 5 hardware-
  verified (GOP console, logo, PCI census, kernel idle). Outstanding:
  AHCI/NVMe driver for real-hw persistence, keyboard/input → Phase 3.

## 2026-12-04 — P3-1 input groundwork (first IRQ path)

- Interrupt plumbing: MADT parse in `acpi.rs` (IOAPIC base, LAPIC
  base, IRQ→GSI ISO overrides, `find_madt` via XSDT "APIC" walk —
  `with_acpi2` refactored to return the closure value, must run
  pre-ExitBootServices). New `apic.rs`: LAPIC + IOAPIC init routing
  only listed GSIs to vector `0x30` (IRQ_VECTOR), spurious `0xFF`;
  `mask_all` for teardown. IDT gains `gate_irq`/`gate_spurious`
  stubs pushing a dummy error code into `gate_common`.
- `input.rs`: probes virtio functions via `PciRoot::enumerate_bus`,
  classifies by `virtio_device_type()` + `ev_bits` capability —
  EV_ABS/EV_REL checked BEFORE EV_KEY so tablets → `mouse0`,
  keyboards → `kbd0`. Per-device 64-entry event rings with TSC
  timestamps; IRQ handler is ack-only + NEEDS_DRAIN flag, drain runs
  in thread context (idle loop) to avoid virtqueue races.
- **`PciTransport::drop` resets the device** — probing transports
  for non-input virtio functions killed the already-initialized
  virtio-blk mid-boot. Fix: classify from config space BEFORE
  constructing any transport.
- Syscalls 11 `input_poll` / 12 `input_read` — `input_read` does a
  real `authorize(Read)` grant check; kernel grants each process
  Read on input devices at startup. `PackedEvent` = 16 B
  {type,code,value,tsc} evdev-shaped records.
- `alloc.rs`: page-granular `GlobalAlloc` over pmm (leak-on-dealloc)
  because `VirtIOInput` needs alloc (Box/String); virtio-drivers
  gained `features = ["alloc"]`.
- Verified in QEMU: `apic: 1 input gsis routed` (kbd+tablet share
  one IRQ line — expected), monitor `sendkey a`/`sendkey ret` produce
  full press→SYN→release→SYN streams reaching ring 3 via syscalls;
  snapshot gen carries input grants; hotplug cycle intact. Tablet
  absolute events untested — HMP `mouse_move` is relative (Deferred).
- Deferred.md: blocking input wait (IRQ→thread wakeup), absolute
  pointing verification, MSI/MSI-X for input.

### P3-1 follow-up: latent P2-3 slot-addressing bug found + fixed

- Symptom: proc1 (slot 1) printed only `print_hex` digits — every
  `SYS_WRITE` of a rodata `MSG_*` static was silently rejected by
  `ptr_ok`. proc0 unaffected.
- Root cause: user-demo linked `relocation-model=static` + non-PIE
  at `IMAGE_BASE=0x2000000` — ALL absolute addresses baked to
  `0x2000xxx`. Slot 1 loads the same bytes at `0x4000000` but every
  static/`&[u8]` pointer still said `0x2000xxx` → proc1's syscall
  buffers pointed into **proc0's image** → `ptr_ok` correctly
  rejected them (capability model working as designed). proc1 was
  effectively executing proc0's code copy; only its own stack
  (runtime rsp-relative) worked.
- Fix (two parts, both required):
  1. build.rs: `relocation-model=pic` — all data access becomes
     RIP-relative, resolving per-slot correctly.
  2. user-demo: `&[u8]` statics → `[u8; N]` arrays — slice statics
     store an absolute pointer even under pic (no dynamic relocs in
     our loader); array `.as_ptr()` is RIP-relative.
- Verified: both processes now emit full text output; proc1's
  input section shows `kbd=0x1000d mouse=0x1000e` and complete
  evdev streams. Lesson recorded: any future pointer-bearing
  static (incl. `&str`, fmt::Arguments pieces) must be avoided or
  made runtime-constructed in ring-3 code.

### P3-1 correction + P3-2: the real root cause — GOT link-time addresses

- The P3-1 fix above treated symptoms, not the disease. P3-2 (slot 0
  = shell elf, slot 1 = demo elf — *different* binaries) produced
  intermittent ring-3 crashes: wild jumps into slot 0's image,
  phantom `rcx=0`/`rdi=0` derefs, and "failed" name comparisons.
- Root cause: `relocation-model=pic` keeps *code* RIP-relative but
  still emits **link-time absolute addresses in `.got`/`.data.rel.ro`**
  — indirect-call targets (`call *%rax` through GOT) and pointer
  data. A static ET_EXEC has no `.rela.dyn`, so nothing fixes them
  at load. Slot 0 loads at `IMAGE_BASE` → GOT values coincidentally
  correct; slot 1's `call *%rax` landed in **slot 0's image** —
  executing the *other* ELF's code mid-function. This also explains
  P3-1's proc1 weirdness (same elf in both slots → GOT addrs hit
  the identical slot-0 copy → accidentally correct) and why
  `name == b"kbd0"` returned false (the slice-eq helper itself is a
  GOT indirect call).
- Fix: `user::load` rebases every qword in the loaded image whose
  value points inside `[IMAGE_BASE, link_hi)` by `slot_base -
  IMAGE_BASE`. Covers GOT, fn-ptr statics, and `&str`/fmt pieces
  uniformly. Slot stacks are also zeroed at load (pmm hands out
  dirty pages).
- Verified: demo completes fully at slot 1 (registry/authz/name/
  input/snapshot), shell composite renders palette-exact, evdev
  streams intact, hotplug + snapshot gen=6, zero faults.
- Lesson for ring-3 code: prefer `[u8; N]` + `.as_ptr()` (RIP-
  relative, no pointer data) over `&[u8]`/`b"lit"` statics; the
  loader rebase is the safety net, not a license to embed pointers.

## 2026-12-04 — P3-3: MacBookPro10,1 investigation

- Deliverable: `docs/planning/mbp-2013-investigation.md` — board ID
  (A1398 / 820-3332), per-subsystem driver survey, go/no-go table,
  bring-up order, open hardware questions.
- **Key correction:** MBP10,x is x86_64 **EFI 1.10**, not UEFI 2.x
  (phase-3.md + ADR 0006 spike claims amended). Apple "Santa Rosa"
  pattern: 64-bit firmware predating UEFI 2.0 with select 2.x
  features. `uefi::helpers::init` survival = top unknown; fallback
  ladder: raw PE + BootServices shim → rEFInd → coreboot (community
  port exists for this board).
- **Input surprise:** applespi does NOT apply — MBP10,x kbd/trackpad
  are internal USB HID (SPI is MacBook8+/MBP13,1+, 2015+). Requires
  a USB HID stack (xHCI/EHCI + HID boot protocol) — new driver
  class, second-biggest work item after firmware.
- Display: panel → gmux (indexed variant) → iGPU HD4000 or dGPU
  GT650M. Dumb-scanout design survives: whatever GOP firmware
  exposes is a linear fb; Linux efifb precedent says CPU-visible.
- Storage: standard Intel AHCI (8086:1e03) — first real-hw
  persistence path. WiFi/BT/audio/camera/SD documented absent.
- Known quirk noted: SD-reader hardware fault can slow boot with
  USB errors on this model.

## 2026-12-04 — P3-4 prep: AHCI driver (QEMU-verified)

- `crates/trellis-x86/src/ahci.rs` — raw HBA MMIO: PCI class
  01.06.01 scan, HBA reset + BOHC ownership claim, per-port
  COMRESET, PxSIG check, IDENTIFY DEVICE, `BlockDevice` via
  command slot 0 + 64 KiB bounce. DMA buffers = pmm pages
  (identity-mapped). No IRQs — polled PxCI, same model as
  virtio-blk.
- `blk` is now a concrete `Storage` enum (Ahci preferred,
  Virtio fallback) — avoids trait-object borrow issues in the
  scheduler tick closure.
- QEMU: `ich9-ahci` + `ide-hd` on its own raw image, gated by
  `TRELLIS_AHCI=0`. Verified save gen=1/2 → cold boot → restore
  → gen=3 on the AHCI disk alone.
- **Hardware gotcha 1:** PxSIG reads 0xFFFFFFFF until the port is
  started (PxCMD FRE|ST) — interface detection runs at port
  start, not at COMRESET. Check SIG after, not before.
- **Hardware gotcha 2:** ATA DMA sector count lives in CFIS
  bytes 12-13 (sector-count taskfile), NOT bytes 3/11
  (features). Misplaced count → device writes 0 sectors and the
  command "succeeds" — silent data loss that only a disk-image
  hexdump caught.
- Probe order note: AHCI probe runs BEFORE virtio-blk, so in QEMU
  (which has both) the AHCI disk wins; virtio-blk still gets a
  generic pci Device registry record, not blk0.
