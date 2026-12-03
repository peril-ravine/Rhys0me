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

### Milestone P2-3 — IPC, scheduler, capability flow ✅ DONE

Landed:

- **Syscall ABI v1** (`syscall.rs`) — kernel-resident registry stays
  the only interface, now mutable through a raw `Kernel` pointer
  (safe: the kernel frame is suspended inside `enter_user` for the
  whole gate). Calls: exit, write, reg_count, **yield**, reg_enum
  (packed id/rtype/trust/presence), register, authorize, misbehave,
  snapshot_request, get_pid.
- **Process = Application resource.** `kernel_main` registers one
  `Application` per slot before `run_all`; its `ResourceId` is the
  actor id — authorize/grant/misbehavior all attribute to the
  *process*, and reputation penalties land on it.
- **Two processes, cooperative scheduler** (`user.rs`) — disjoint
  1 MiB image slots (0x2000000/0x4000000), per-process stacks,
  round-robin on yield/exit/fault. **Real context switch:** SYS_YIELD
  snapshots the full ring-3 context (GateFrame → `UserCtx`) and
  `enter_user_ctx` resumes mid-instruction — outputs genuinely
  interleave.
- **Capability enforcement proven live:** a process with no grant
  gets `grant_missing` on uart0 write (kernel-side ERROR log names
  the resource + trust); process-registered resources are capped at
  `Nominal`/`Present` — trust is earned, not asserted.
- **Audit:** every mediated op flows through `Kernel`'s logging path
  (authorize failures, grant decisions with grantee rep tier,
  misbehavior demotions) — per-process attribution via the pid.
- **Snapshot on request:** SYS_SNAPSHOT_REQ defers to post-`run_all`
  so `kernel_main` can reach the blk device — verified gen=2/3 saves.

**Drivers-as-services evaluation (decision note):** keep drivers
in-process for now. The manifest/`DriverInit` binding already gives
each driver a registry identity and ops surface; moving a driver to a
ring-3 service would need (a) a stable IPC ABI for resource ops,
(b) DMA-safe buffer passing, and (c) a story for trust attribution
(driver-as-actor already works via its resource id). None of these
block Phase 2 goals — revisit when a driver needs isolation (e.g. a
crash-prone third-party driver) or when federation needs drivers on
peer devices. In-process stays the default per ADR 0001.

**Known limitations (documented, not hidden):**

- Shared CR3 — U/S pages are visible to *all* processes; isolation
  is disjoint-range convention. Per-process page tables land with
  scheduler hardening.
- Process resources accumulate in snapshots across reboots (no
  teardown/GC yet) — registration failure degrades gracefully to
  fewer slots, but a registry `remove`/reap path is owed.
- `KERNEL_PTR`'s `'static` lifetime is a contained lie — valid
  exactly while gates can fire.

**Exit:** ✅ two processes share the kernel-mediated registry;
grants, reputation, and audit attribute operations to process actors.

### Milestone P2-4 — PCI, virtio-pci, real presence transitions ✅

- PCI enumeration (ECAM), virtio-pci transport driver, migrate blk/net
  from mmio to PCI on x86-64.
- pciehp hotplug → `device_add`/`device_del` drives real
  `PresenceState` transitions — **closes the P1-4 deferral**.
- QEMU demo: hot-remove a pcie-root-port child → resource goes
  `Absent`; hot-add → rediscovered, `Present`, trust history intact.

**Landed:**

- `trellis-x86/src/pci.rs` — full ECAM enumeration (all 256 buses,
  multi-function aware). Every function becomes a `Device` resource
  tagged with a packed `hw_id` (BDF+VID+DID+class); re-enumeration
  and snapshot restores dedupe via `Registry::find_by_hw_id`, so
  trust history and presence survive reboots and hotplug cycles.
- Driver-claimed functions yield their record: `pci_blk::probe`
  returns the blk function's `hw_id` and `enumerate` skips it —
  one hardware function, one registry record (blk0).
- pciehp via **native PCIe slot registers** — QEMU's q35 machine has
  no ACPI PCIHP I/O window (verified via `info mtree`); the protocol
  is entirely in the root port's Slot Control/Status:
  - `device_del` pushes an Attention-Button (ABP) event and pends —
    the guest must write Slot Control powered-off
    (`PCC=PWR_OFF`, `PIC=PWR_IND_OFF`); QEMU then unplugs
    synchronously, clears PDS, sets PDC.
  - `device_add` sets PDS and fires PDC|ABP together.
  - The emptied slot is powered back on (`PCC=PWR_ON`) so the next
    plug comes up live — QEMU powers the secondary bus from PCC.
- `pci::poll` runs in the idle loop: ABP-without-PDC → eject
  handshake; PDC → secondary-bus rescan → `set_presence`
  Present/Absent; a config-space backstop catches surprise removal.
- `Kernel::set_presence` now logs actual transitions
  (`presence: resource=0x… present -> absent`) — the audit trail
  the P1-4 deferral was waiting for.
- Snapshot codec **v3**: resource records carry `hw_id`
  (SLOT_STRIDE 6→7 blocks); v2 images rejected → fresh boot.

**Verified live:** fresh boot → `device_del hotnic0` →
`attention — powering slot off` → `presence: … present -> absent`;
`device_add` → `presence: … absent -> present` — same `ResourceId`,
trust intact. Restore boot re-tracks the hotplugged function from
its restored `hw_id`.

**Exit:** ✅ presence transitions are hardware-driven on QEMU; the
`set_presence`-only limitation is gone on x86-64.

### Milestone P2-5 — Flex 5 USB bring-up ✅ (hardware-verified)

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

**Landed (verified in QEMU):**

- `gop.rs` + `font8x8.rs` — GOP text console: protocol grabbed before
  `ExitBootServices`, framebuffer mapped uncached into our page
  tables (it lives in the PCI MMIO hole, outside the UEFI memory
  map — the bug that page-faulted the first attempt), pmm-reserved,
  8x8 font at 2x → 16x16 cells, white-on-black, scrolls. Fans into
  the kernel `Output` alongside debugcon + COM1; panic path mirrors
  to it too. Verified via QEMU monitor `screendump` (white text
  pixels at expected rows).
- `make-usb.sh` — builds `target/trellis-os-usb.img`: GPT disk,
  FAT32 ESP with `\EFI\BOOT\BOOTX64.EFI`, assembled without loop
  devices (mtools fallback to a local `/tmp` extract included).
  **Verified:** the image boots under QEMU via `usb-storage` —
  full kernel boot, ring-3 processes, clean idle. Persistence is
  offline there by design (no virtio-blk on real hw yet).

**Hardware-verified on the Lenovo Flex 5:** boots from USB, trellis
logo splash + full kernel log to `INFO kernel idle`, ring-3
processes run, real PCI hardware enumerated. First boot exposed
three bugs, all fixed (`f506b66`):

- **Transposed font** — `font8x8.rs` is row-major but `draw_glyph`
  read it column-major; every glyph was mirrored-rotated ("sideways
  text", letter tops left). Never a panel-rotation issue.
- **MCFG-bounded scan** — PCI scans covered all 256 buses while ECAM
  is mapped only for the firmware's bus range; reads past it
  page-faulted on the Flex 5's smaller window. `pci::init` now takes
  the `EcamRegion` and all scans use `bus_range()`.
- **GOP-invisible diagnostics** — `write_hex` bypassed the GOP
  console; fault registers now reach the screen.

Plus `4e7c0c0`: RGB565 boot splash (trellis mark, ImageMagick
pre-convert, `include_bytes!`) + `docs/brand/` source PNGs, and
memmap `MAX_REGIONS` 256→512 for real firmware maps. A compile-time
`TRELLIS_GOP_ROT` hook remains for genuine panel quirks (unused).

**Still open:** persistence on real hardware — no AHCI/NVMe driver
yet, so the registry boots fresh each boot (same as the QEMU
usb-storage run). **Update:** the Flex 5 has no drive installed at
all — AHCI/NVMe persistence is moot for this machine; it stays a
QEMU-only capability until a storage-equipped target arrives.
Keyboard/input groundwork moves to Phase 3.

**Exit:** ✅ boots on the Flex 5 from USB with a working output
path (GOP) and real hardware registered; persistence deferred —
no block driver exists for the laptop's storage yet.

### Milestone P2-6 — Naming/discovery + Phase 2 review ✅ DONE

- **Naming/discovery resolved** (last spec open question): flat
  catalog names on `Resource` — `NAME_LEN = 16`, `set_name`,
  `find_by_name`. Names come from the manifest (`entry.name` applied
  at registration), synthesized PCI names (`pci:BB:DD.F` for every
  enumerated function — stable across hotplug and snapshot restore
  since they derive from BDF), and kernel-assigned process names
  (`proc0`/`proc1`). Discovery to ring 3 via new syscall 10
  `reg_name(id, buf, len)`; user-demo fetches `uart0`'s name back.
  Names are metadata, never a security boundary — `ResourceId`
  remains the only capability token. Snapshot format bumped to v4
  (name field in records; old images rejected → fresh boot).
  Hierarchical paths (`/dev/…`) deferred to federation era.
- **Trust propagation: deferred to Phase 3** — the mechanism (which
  dependents inherit taint when a resource misbehaves) is policy over
  the grant graph, not plumbing; P2-3's per-process attribution +
  P1-5 reputation give it somewhere to land. Recorded in Deferred.md.
- Progress docs sync, verification checklist, Deferred.md triage.

**Exit:** ✅ docs and code agree; all builds/tests green on all
targets; naming verified end-to-end in QEMU (`name(uart0) = uart0`
through the syscall gate, names survive snapshot v4 restore).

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
- [x] Hotplug: `device_add`/`device_del` → presence transitions logged
- [x] Flex 5: USB boot, banner on chosen console, snapshot persists
      *(GOP console + logo verified on hardware; persistence deferred —
      no AHCI/NVMe driver yet)*
- [x] `cargo build`/`clippy`/`fmt` clean for `x86_64-unknown-uefi`,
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
