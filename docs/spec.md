# OS0 — Specification

**Status:** Living document — expect this to change
**Language:** Rust

See [vision.md](vision.md) for the principles this spec implements.

## Purpose

OS0 is a new operating system that runs on anything we can create a
hardware controller for. It starts bare-metal and grows toward a GUI OS. The
core architectural idea: **everything is a resource**, resources can be shared,
and every resource carries a trust level.

## Architecture Overview

### The Resource Model

The central abstraction is the **Resource**. Everything the OS manages — CPU
time, memory regions, files, network links, sensors, config files, applications —
is a resource with:

- **Identity** — a unique, stable name/handle.
- **Type** — what kind of resource it is (memory, storage, compute, etc.).
- **Capabilities** — what can be done with it (read, write, execute, share).
- **Trust level** — the resource's *character*: how reliable/verified it is
  when present (see below).
- **Presence state** — the resource's *location/availability*: present,
  absent, stale, unreachable. Absence is a state, not a judgment — a USB
  drive being unplugged is not a trust violation.
- **Sharing state** — who currently holds references to it.

The kernel's primary job is resource management: allocation, sharing,
revocation, and trust accounting.

### Resource Graph Architecture

OS0 does not use layered architecture. **Everything is a resource** —
drivers, services, filesystems, the UI, user processes, even the kernel's own
services — so there are no privileged "layers," only a **graph of resources**
connected by capabilities and trust.

- **The kernel is the registry, not a hierarchy.** Its job is resource
  lifecycle: enumerate, register, share, revoke, track trust. It is tiny —
  boot, probe hardware, instantiate catalog drivers as resources, run the
  registry.
- **All resources are peers.** A GPIO driver, a filesystem, a window manager,
  a config file, and a user process are entries in the same registry,
  distinguished by capabilities and trust — not by which "layer" they occupy.
- **Composition over layering.** Higher-level things are *composite
  resources* assembled from other resources. A "desktop" is a composite of
  display + input + window manager + theme. A "flow view" for a plumber is a
  different composite over the same underlying resources — which is what
  makes user-selectable metaphors (vision principle 5) natural.
- **Trust propagates through the graph.** If a resource depends on an
  `Untrusted` or `Degraded` resource, that taint flows to its dependents — a
  filesystem on a flaky SD card is itself `Degraded`. No mainstream OS does
  trust propagation this way; it is a core research problem for Trellis.
- **Graceful degradation by construction.** Removing a resource means
  everything depending on it sees the absence — because absence is just
  another state a resource can be in.

Pragmatic survivals from conventional architecture, applied *per resource*
rather than as global layers:

- **Ports & adapters** — each driver adapts hardware registers into resource
  capabilities; the catalog abstraction hides the difference.
- **`unsafe` quarantine** — `unsafe` lives in driver code where registers
  are poked; the resource core and composites are safe Rust. This is a code
  discipline, not an architectural layer.
- **Bounded contexts** — design discipline only: the resource vocabulary
  (Resource, TrustLevel, ShareGrant) stays consistent everywhere; there is
  no physical layering to enforce it.

### Trust Levels & Presence

Trust and presence are **orthogonal axes**:

- **Trust level** describes the resource's *character* — how reliable and
  verified it is *when present*. Initial tiers (subject to evolution):

| Level | Meaning | Example |
|-------|---------|---------|
| `Trusted` | Verified, stable, controlled | On-chip ROM, signed kernel resources |
| `Nominal` | Expected to work, not verified | RAM, local storage |
| `Degraded` | Works but with known issues | Failing disk, noisy sensor |
| `Untrusted` | May return bad data or act hostile | Network peers, removable media |

- **Presence state** describes *location/availability* — `Present`,
  `Absent`, `Stale`, `Unreachable`. Every operation must handle absence
  explicitly, regardless of trust level: a `Trusted` resource can be absent,
  an `Untrusted` resource can be present. Intermittently-available resources
  (flaky network mounts, dying disks) are handled at the operation layer —
  retries, timeouts, staleness checks — not by demoting their trust level.

Trust only changes through *observed misbehavior while present* (corrupt
data, false capability claims, grant violations) — never through absence or
departure. This implements vision principles 3 and 4: untrustworthy resources
are modeled honestly, and absence is not punished.

**Actor reputation is a separate axis.** Actors (users, processes, drivers,
peers) may carry a reputation score — borrowed from the Trellis platform's
model — but reputation describes the *actor's history*, not the resource's
reliability. The two are stored and evolved independently; see
[decisions/0001-resource-model.md](planning/decisions/0001-resource-model.md).

### Sharing

Resources can be shared between users, processes, and devices. Sharing is
explicit — a resource holder grants capabilities to another holder, and the
grant is recorded (supporting accountability, vision principle 4).

### Users as Resources

A user is a resource like any other — specifically a **composite resource**
assembling identity, preferences, chosen metaphor (vision principle 5),
grant history, and reputation. The person is off-system; the profile is what
the system knows and trusts. Consequences:

- **One grant mechanism.** Users hold capabilities over resources and can
  delegate them — "let my partner control the thermostat" is a share grant
  from one user-resource to another, using the same machinery as
  device-to-device sharing.
- **Accountability by construction.** Every operation records which resource
  initiated it; since users are resources, "who did this?" is answered by the
  same audit trail as everything else (vision principle 4).
- **Profiles, not accounts.** Multiple profiles per person, lendable
  profiles (a parent managing a child's), mergeable profiles — all natural
  when profiles are resources. Swapping profiles swaps composites.
- **Mutual aid made literal.** Users can publish resources they're willing
  to share — bandwidth, storage, compute — into pools other users draw
  from via grants.
- **Restorative justice has a subject.** When harm occurs, the responsible
  party is a resource with a history; repair, mediation, and restitution are
  operations on the resource graph, not a separate judicial subsystem.

The profile *is* the session — portable across devices in the federation
model, accepted or rejected by remote resources based on trust.

Precedent to study: capability-based systems (seL4, Cap'n Proto, E) treat
users/processes as holders of unforgeable tokens; Trellis extends the token
model to people.

### Driver / Resource Catalog

Hardware support is organized as a **catalog**: a registry of drivers that
know how to identify, expose, configure, and degrade specific hardware as
resources. Inspired by Fuchsia's driver model — drivers are services that own
hardware and serve resources to clients. In Trellis, a driver is itself a
resource: it owns hardware, exposes child resources, and can be discovered,
shared, and revoked like anything else.

Each catalog entry provides:

- **Identification** — how to detect/probe/enumerate the hardware.
- **Resource exposure** — what capabilities the resource offers, its type,
  its default trust level.
- **Configuration** — parameters, calibration, board-specific quirks.
- **Honest degradation** — how the driver reports `Degraded`/`Untrusted`
  states (vision principle 3 made manifest).
- **Revival metadata** — which old hardware the entry unlocks. A driver for
  an i8042 keyboard controller is a feature, not legacy debt.

Structure: generic resource-type drivers + per-board manifests declaring
which instances are present, at what addresses/IRQs, with what quirks. The
catalog maps *resource type* → *driver* → *board instances*.

Phase 0's first real entries (in code, not yet a formal manifest format):
QEMU `aarch64-virt` PL011 UART (`crates/trellis-qemu`) and RP2040 Pico
UART0 + LED (`crates/hal-rp2040` board manifest in the firmware) — both
registered as `Device` resources, `Nominal` trust, `Present` presence.

Precedents to study: Linux driver model (probe/remove lifecycle, device
tree), Zephyr devicetree (hardware description separate from driver code),
Fuchsia drivers (driver-as-process serving resources over IPC).

## Roadmap & Target Hardware

"Anything we can create a hardware controller for." Development happens in
QEMU first; real hardware follows. The resource model is hardware-agnostic by
design — a new board means new resource drivers, not a new kernel.

### Available Targets

| Device | Architecture | Class | Role |
|--------|-------------|-------|------|
| QEMU (emulated) | x86-64 / ARM / RISC-V | VM | Primary dev loop from Phase 0 |
| Raspberry Pi Pico / RP2040 (to acquire) | ARM Cortex-M0+ | MCU | Phase 0/1 bare-metal reference board |
| C20 Pro smartwatch (CUBOT) | Realtek RTL8763EWE (CM33-like + DSP, proprietary RTOS) | MCU + display | **Rescoped 2026-12-02:** host path effectively closed (partner-gated SDK, signed BLE DFU, no public flash path) — keep as a **BLE sensor resource** (HR/SpO2/steps via reverse-engineered DaFit-class GATT protocol). See [planning/c20-pro-investigation.md](planning/c20-pro-investigation.md). BLE protocol is reverse-engineered (Moyoung/Da Fit family, via Gadgetbridge/OpenWrist-class work). |
| Lenovo Flex 5 (no HDD, USB boot) | x86-64 | Laptop | **Primary Phase 2/3 target** — standard PC hardware, well-documented, easy bring-up |
| 2013 MacBook Pro | x86-64 + Apple proprietary | Laptop | Later target — keyboard/trackpad/WiFi need reverse-engineered drivers (`applespi`-class work); driver challenge, not a bring-up challenge |
| Old Android phone | ARM (Cortex-A) | Phone | Summit target — realistically needs a Pixel-class device (unlockable bootloader, mainline Linux docs). Phase 4+ |

### C20 Pro Investigation Checklist

> **Status 2026-12-02:** software half complete — see
> [planning/c20-pro-investigation.md](planning/c20-pro-investigation.md).
> Headline: it's a Realtek RTL8763EWE, not Jieli; host path closed,
> BLE-resource path strong. Remaining items are physical-only.

Goal: determine whether the watch can become a Trellis *host*, not just a BLE
resource. One afternoon of work, mostly software.

- [ ] **Open the case** — photo the PCB, identify the SoC marking. Expect a
      Jieli JL7012F6 or similar (JL7012 ≈ AC7012-family AudioSoC, dual-core
      32-bit ~160 MHz, 640 KB RAM, 16 MB SPI flash).
- [ ] **Look for test pads** — unpopulated pads near the SoC for UART (3–4
      pads) and possibly SWD/JTAG. Manufacturers need these for production.
- [ ] **Search for SDK/docs** — Jieli publishes an official SDK (Chinese,
      doc.zh-jieli.com); JL7012A watch SDK guide exists. Jieli-Tech has a
      GitHub org with bootloaders/OTA tools. Community: XDA thread "HK89/HK26
      smartwatch JL7012 cpu", jl-misctools firmware unpacker.
- [ ] **Extract stock firmware** — vendor OTA packages are downloadable
      (Da Fit / Moyoung firmware URLs circulate; iot-solution.net API).
      Unpack with jl-misctools; disassemble in Ghidra.
- [ ] **Assess flash protection** — hobbyists have dumped the 16 MB SPI flash
      with a clip + programmer (CH341A ~$10). If the dump succeeds, read
      protection is not a blocker.
- [ ] **Find the flash path** — UART bootloader? SWD pads? OTA update accepts
      unsigned images? (Jieli OTA often does — check the format.)
- [ ] **Decision gate** — if a flashing path exists: C20 Pro becomes a Phase 1
      moonshot target. If not: it stays a BLE *resource* (heart-rate/fitness
      sensor via the reverse-engineered Moyoung protocol), which is still a
      valuable Trellis integration.

### Phasing (revised)

- **Phase 0** — QEMU + RP2040: bare-metal Rust skeleton, UART, resource registry.
- **Phase 1** — Real MCU hardware (Pico first; C20 Pro dropped as host — see investigation): resource drivers, trust levels, persistence.
- **Phase 2** — Lenovo Flex 5 via USB: x86-64 bring-up, userspace, processes.
- **Phase 3** — 2013 MBP: hostile-hardware driver work; GUI groundwork.
- **Phase 3.5** — P2P gossip federation (two OS0 machines) + federated
  updates v0 + multi-surface GUI + OS0→host debug telemetry bridge;
  OS0-only scope, federation bridge apps deferred.
- **Phase 4** — Android phone: mobile-class OS; requires device selection research.

## Non-Goals (for now)

- POSIX compatibility
- Linux kernel compatibility
- General-purpose desktop feature parity

## Open Questions

- ~~Resource naming and discovery scheme~~ **Resolved** — flat catalog
  names on `Resource` (≤16 B, manifest-supplied or synthesized like
  `pci:BB:DD.F`), `find_by_name` lookup, `reg_name` syscall; names are
  discovery metadata, never a security boundary — `ResourceId` remains
  the only capability token. Hierarchical paths deferred to federation.
- ~~How trust levels propagate through shared resources.~~ (mechanism
  deferred to Phase 2; direction confirmed — taint flows to dependents)
- ~~Persistence format for the resource registry.~~ **Resolved** —
  versioned fixed-layout snapshot + generation/CRC slot ring over a
  `Storage` resource; see
  [decisions/0002-persistence-and-manifest.md](planning/decisions/0002-persistence-and-manifest.md).
- ~~Which board to target first for Phase 0~~ **Resolved** — RP2040 Pico;
  firmware builds for `thumbv6m-none-eabi` (`crates/hal-rp2040`).
  Hardware flash verification still pending.
- ~~Whether the resource model is object-oriented, capability-based, or actor-based.~~
  **Resolved** — capability-flavored registry; see
  [decisions/0001-resource-model.md](planning/decisions/0001-resource-model.md).
- ~~Driver hosting model: Fuchsia-style drivers-as-services may be too heavy
  for microcontrollers~~ **Resolved for MCU** — in-process drivers behind
  the catalog abstraction; drivers-as-services remains the Phase 2+ option
  on capable targets. See the same ADR.
