# Rhys0me / OS0

**An operating system built on the world we want to see.**

OS0 is a Rust workspace exploring an alternative OS architecture: *everything
is a resource* — processors, files, memory, sensors, applications, user
attention — with explicit sharing and trust models, designed to run on
anything from bare-metal microcontrollers to full GUI systems, and to revive
hardware current software has abandoned.

## Workspace

| Crate | Target | Purpose |
|---|---|---|
| `resource-core` | host / `no_std` | Platform-independent resource model: registry, trust, presence, grants |
| `trellis-kernel` | `no_std` | Kernel: boot, panic, UART, resource registry |
| `trellis-qemu` | `aarch64-unknown-none` | QEMU virt bring-up — banner + panic path over serial |
| `trellis-x86` | `x86_64-unknown-uefi` | x86-64 UEFI bring-up: GOP, PCI + virtio storage, snapshot persistence, input |
| `trellis-probe` | x86-64 | EFI probe for bisecting firmware/GOP/boot-services failures on real hardware |
| `hal-rp2040` | `thumbv6m-none-eabi` | RP2040 (Pico) board support: UART, GPIO/LED, board manifest |
| `user-rt` | x86-64 ring-3 | Shared syscall runtime (int 0x80 gate, ABI v1) |
| `user-shell` | x86-64 ring-3 | First display-server composite — owns fb0 scanout, draws UI |
| `user-demo` | x86-64 ring-3 | First user program — syscall demo binary |

`user-*` crates are standalone packages (own workspace) built only for
`x86_64-unknown-none` by `trellis-x86`'s build script.

## Build & run

Host checks:

```bash
cargo test
cargo clippy --workspace --all-targets
cargo fmt --all -- --check
```

Targets (see [`docs/guide.md`](docs/guide.md) for full details):

```bash
# QEMU virt (aarch64)
cargo run -p trellis-qemu --target aarch64-unknown-none

# x86-64 UEFI under OVMF (needs qemu-system-x86 + ovmf)
cargo run -p trellis-x86 --target x86_64-unknown-uefi

# RP2040 Pico
cargo build -p hal-rp2040 --example trellis-pico --target thumbv6m-none-eabi
picotool load -v target/thumbv6m-none-eabi/debug/examples/trellis-pico
```

## Documentation

- [`docs/vision.md`](docs/vision.md) — design principles and mission
- [`docs/spec.md`](docs/spec.md) — system specification
- [`docs/guide.md`](docs/guide.md) — coding guide and build/run reference
- [`docs/planning/`](docs/planning/) — roadmap, phases, decisions, deferred work

## License

MIT OR Apache-2.0 — see `Cargo.toml` workspace metadata.
