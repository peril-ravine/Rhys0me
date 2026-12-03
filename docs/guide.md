# Trellis OS — Coding Guide

Rules to keep the code tight, consistent, and reviewable. This is a living
document — refine it as the project grows.

## Working Agreements

How work is expected to proceed. Standing rules, not suggestions — adapted
from the Trellis platform's code guide.

1. **Finish the task before moving on.** Complete everything that can be
   completed in the current milestone before advancing. No skipping ahead,
   no half-shipped surfaces left for later. If a task looks like it will
   dead-end, say so and stop *that task* — everything else on the current
   stage still gets finished.
2. **Exactly to spec.** Deliverables must match `spec.md` precisely. The
   spec may change on the fly; when it does, re-verify affected work
   against the new spec rather than assuming the old interpretation holds.
3. **"Done" means verified.** A feature is done when it is exercised
   end-to-end (tests, live smoke, or a real run on target), not when the
   code compiles. Claims of completion without verification are treated as
   not done.

## Progress Tracking

- `docs/planning/Roadmap.md` — direction and workstreams
- `docs/planning/Todo.md` — actionable queue
- `docs/planning/Explored-Map.md` — completed-work archive
- `docs/planning/Deferred.md` — postponed items
- `docs/planning/decisions/` — architecture decision records
- `docs/planning/phase-*.md` — per-phase development plans

Convention: historical work → `Explored-Map.md`, postponed → `Deferred.md`,
current → `Roadmap.md`/`Todo.md`.

## Build & Run

- Host checks: `cargo test`, `cargo clippy --workspace --all-targets`,
  `cargo fmt --all -- --check`.
- QEMU: `cargo run -p trellis-qemu --target aarch64-unknown-none` —
  banner + panic path over serial (runner configured in
  `.cargo/config.toml`).
- RP2040: `cargo build -p hal-rp2040 --example trellis-pico --target
  thumbv6m-none-eabi`; flash with `picotool load -v
  target/thumbv6m-none-eabi/debug/examples/trellis-pico` (or probe-rs).
  Console is UART0 on GP0/GP1 @ 115200 8N1; LED on GP25.
- x86-64 (UEFI): `cargo run -p trellis-x86 --target
  x86_64-unknown-uefi` — boots the `.efi` under OVMF via
  `crates/trellis-x86/run-x86.sh` (needs `qemu-system-x86` + `ovmf`;
  the script stages `EFI/BOOT/BOOTX64.EFI` on a vvfat drive — the same
  layout a real USB stick uses). Log goes to port 0x402 debugcon and
  COM1 (`-serial stdio`). After the kernel demo, two instances of the
  embedded `crates/user-demo` binary run in ring 3 under the
  cooperative scheduler — syscall ABI v1 over `int 0x80` (exit,
  write, reg_count, yield, reg_enum, register, authorize, misbehave,
  snapshot_request, get_pid, reg_name, input_poll, input_read,
  fb_info, fb_fill, fb_glyph, fb_blit). Each
  process is an
  `Application` resource; grants/reputation/audit attribute to its
  registry id. Resources carry flat catalog names (≤16 B — manifest
  names like `uart0`, synthesized `pci:BB:DD.F`, `proc0`/`proc1`);
  `reg_name` fetches them and `find_by_name` is the kernel-side
  discovery primitive — names are metadata, `ResourceId` stays the
  only capability token.
  virtio-keyboard + virtio-tablet are probed as `VirtIOInput`
  devices: MADT gives the IOAPIC base + IRQ→GSI overrides, the
  IOAPIC routes input GSIs to LAPIC vector `0x30`, and each device
  feeds a 64-entry timestamped event ring (Linux-evdev-shaped
  `{type,code,value}` records). `input_poll(id)` returns the pending
  count; `input_read(id, buf, len)` drains `PackedEvent`s — both
  gated by `Read` grants the kernel issues per process. The IRQ
  handler only acks + flags; the idle loop drains queues in thread
  context to avoid virtqueue races. `kbd0`/`mouse0` appear in
  `reg_enum`; run-x86.sh injects `sendkey a`/`sendkey ret` via the
  QEMU monitor and ring 3 prints the full press→SYN→release→SYN
  streams.
  P3-2 adds the display path: GOP modesetting (first ≥1024×768
  non-BltOnly mode), kernel `fb_fill`/`fb_glyph`/`fb_blit` primitives
  over logical coords, and `fb0` as a capability-checked resource
  (grant to proc0 only). Slot 0 runs `crates/user-shell` — the first
  ring-3 display-server composite (background, title, resource
  list, input echo+cursor, mouse blit) built on the shared
  `crates/user-rt` syscall crate; slot 1 runs `user-demo`. Calls
  13–16 take six args (rcx/r8/r9) via `syscall6`; the first mutating
  fb call mutes the kernel text console (`write_str_force` keeps
  panics visible). User stacks are zeroed at load, and `user::load`
  rebases link-time pointers (GOT/data) per slot — pic codegen
  leaves them absolute and there is no `.rela.dyn` to fix them.
  `TRELLIS_SHOT=<path>` makes run-x86.sh `screendump` the framebuffer
  to a PPM for verification.
  PCI is enumerated over ECAM — every function becomes a `Device`
  resource deduped by `hw_id`, and pcie-root-ports are polled for
  hotplug: `device_del`/`device_add` on the QEMU monitor drive real
  `Present`/`Absent` transitions (the run script does this
  automatically ~12 s after boot; `TRELLIS_HOTPLUG=0` skips it).
  The kernel log also mirrors to a GOP text console (font8x8 @2x,
  row-major — see `font8x8.rs`) with a trellis-mark boot splash —
  `crates/trellis-x86/make-usb.sh` builds a bootable USB image
  (`target/trellis-os-usb.img`), verified booting on the Lenovo
  Flex 5. PCI scans are bounded by the firmware's MCFG bus range —
  required on real hardware, whose ECAM window is smaller than
  QEMU's.

## Language & Environment

- **Rust**, `no_std` for kernel and bare-metal targets.
- Edition 2021 (or latest stable). Pin toolchain via `rust-toolchain.toml`.
- Targets: `thumbv6m-none-eabi` (RP2040/Pico, Cortex-M0+) is the Phase 0/1
  reference; `aarch64-unknown-none` or `riscv32imac-unknown-none-none` for
  QEMU bring-up; `thumbv7em-none-eabihf` for future Cortex-M targets.

## Safety

- `unsafe` is allowed but must be **minimal and justified**. Every `unsafe`
  block gets a `// SAFETY:` comment explaining the invariant that makes it
  sound.
- Prefer safe abstractions at crate boundaries; concentrate `unsafe` in
  HAL/driver layers.
- No `unwrap()`/`expect()` in kernel code paths that can fail at runtime —
  return `Result` or panic with a clear message.

## Style

- `cargo fmt` clean, always. `cargo clippy` clean for kernel crates.
- Small modules. One resource type per module where practical.
- Naming: `Resource`, `ResourceId`, `TrustLevel`, `ShareGrant` — nouns for
  types, verbs for functions. Match the vocabulary in `spec.md`.
- Keep functions short; prefer composition over deep nesting.

## Errors

- Kernel error type: a single `KernelError` enum (or `Result<T, KernelError>`)
  with variants per failure domain. No string errors in the core.
- Drivers return typed errors; the resource layer maps them to trust-level
  degradation where appropriate.

## Logging & Debug

- Structured logging via a kernel `log` facade; no `println!` outside debug
  builds.
- Every resource operation that fails logs *what* failed and the resource's
  trust level at the time — this is the accountability principle in code.

## Comments

- Comments explain **why**, not what. The code says what.
- Doc comments (`///`) on all public items.
- No commented-out code committed.

## Commits

- Conventional-ish prefixes: `feat:`, `fix:`, `docs:`, `refactor:`.
- Commit message focuses on why, not what.
- Small commits; one logical change each.

## Testing

- Host-side unit tests for resource-model logic (it should be
  platform-independent where possible).
- QEMU for bare-metal smoke tests once Phase 0 lands.
- `cargo test` must pass before any commit that touches non-docs code.

## Documentation

- Code changes that alter the spec update `docs/spec.md` in the same commit.
- New principles or design decisions go in `docs/vision.md` — but only with
  discussion; vision changes are deliberate, not incidental.
