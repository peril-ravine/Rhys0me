# ADR 0002 — Persistence Format, Storage Substrate, Catalog Manifest

**Status:** Accepted — 2026-12-02
**Context:** Phase 1 ([phase-1.md](../phase-1.md)) needs registry
persistence, real storage hardware, and data-driven board manifests.
Three coupled questions resolved together because the codec's byte layout
and the storage driver's block size constrain each other.
**Related:** [ADR 0001](0001-resource-model.md) (capability-flavored
registry, in-process drivers), [spec.md](../../spec.md) §Open Questions.

## Decision 1 — Persistence format: versioned fixed-layout binary snapshot

The registry persists as a **single snapshot image**: one header + two
fixed-size record sections (resources, grants).

```
Header (32 B):
  magic       u32   "TROS"
  version     u16   format version (1)
  flags       u16   reserved
  gen         u32   generation counter — increments each save
  payload_len u32   bytes of valid payload that follow
  header_crc  u32   CRC32 over bytes [0..28)

Resource section: MAX_RESOURCES (64) × fixed-size record
Grant section:    MAX_GRANTS (64) × fixed-size record
Each section ends with a CRC32 over its records.
```

Rules:

- **No serde/postcard.** Hand-rolled codec in `resource-core`
  (`snapshot.rs`), host-testable, zero dependencies. The registry is 64+64
  fixed records — serde machinery buys nothing and `no_std` serde adds
  real complexity.
- **Torn-write safety via generation + CRC, not journaling.** Each save
  writes a complete image at the next free slot in a small circular slot
  ring (e.g. 4 slots × image size); `gen` orders candidates. Restore picks
  the highest-`gen` image whose header and both section CRCs validate.
  Worst case: lose the newest save, never corrupt state. Wear-leveling is
  inherent (slots rotate).
- **All-or-nothing restore.** A section failing CRC invalidates that
  image entirely — never partial-apply. Resource records carry their
  `ResourceId` slot+generation so stale ids can't resurrect.
- **Schema evolution** via `version`; unknown newer versions are
  rejected cleanly (registry boots empty + logs), never mis-parsed.

Rejected alternatives: log-structured append (more moving parts than
Phase 1 needs; revisit if write frequency grows), TLV/extensible records
(fights the fixed-capacity model), serde/postcard (dependency weight).

## Decision 2 — Storage substrate: `Storage` resource over a block-device trait

Persistence is just another resource consumer: the kernel snapshot API
reads/writes blocks through a **block-device trait** owned by a `Storage`
catalog resource. The codec never sees QEMU or RP2040 specifics.

```rust
// resource-core or kernel boundary — exact signature set at P1-1
trait BlockDevice {
    fn read_block(&mut self, lba: u32, buf: &mut [u8]) -> Result<(), KernelError>;
    fn write_block(&mut self, lba: u32, buf: &[u8]) -> Result<(), KernelError>;
    fn block_count(&self) -> u32;
}
```

Per-target substrates:

- **QEMU `aarch64-virt`: virtio-blk via `virtio-drivers` 0.13 (mmio
  transport).** Real block device, state survives QEMU restarts with a
  `-device virtio-blk-device,drive=...` backend file — the honest end-to-
  end persistence demo. Fallback if integration fights: RAM-backed block
  device + warm-reset demo (documented in P1-1).
- **RP2040: external QSPI NOR flash (W25Q080 on Pico).** `rp2040-hal`
  ships no flash driver; driver lands via `embedded-storage`-compatible
  QSPI code when hardware arrives. XIP memory-mapped reads are easy;
  writes need the QSPI command path. **Unverified until a Pico exists** —
  kept behind the manifest/driver boundary per phase-1.md risk notes.
- **C20 Pro:** irrelevant — BLE resource, not a host.

The slot ring from Decision 1 sits *inside* the block device's address
space; block size 512 B (virtio standard) — image size must fit: header +
64×~40 B resources + 64×~24 B grants ≈ ~5 KB ≈ 10 blocks. Trivially small.

## Decision 3 — Catalog manifest: flat static tables + driver binding

Board manifests become **declarative data**, replacing Phase 0's
imperative registration:

```rust
struct ManifestEntry {
    name: &'static str,          // "uart0", "led", "rtc"
    compatible: &'static str,    // "qemu,pl011" / "raspberrypi,pico-uart0"
    rtype: ResourceType,
    caps: CapabilitySet,
    trust: TrustLevel,
    presence: PresenceState,
    driver: DriverBinding,       // enum/fn-table → init fn
    // address/irq/quirk fields per driver kind
}
```

- `&'static` arrays per board (`manifest_qemu.rs`, `manifest_rp2040.rs`),
  `const`-constructible, zero parsing, zero alloc — fits `no_std` and the
  fixed-capacity philosophy.
- **Driver binding is a function pointer** into an in-process driver
  table (ADR 0001: in-process on MCU). Driver init receives the manifest
  entry's parameters and returns a resource id + any state the kernel
  needs for ops.
- Adding hardware = manifest row + driver impl; kernel untouched.
- Rejected: devicetree/ACPI-style parsing (massive overkill at this
  scale), runtime string config (no alloc anyway), Fuchsia-style driver
  processes (ADR 0001 already deferred this to Phase 2+).

## Consequences

- `resource-core` gains `snapshot.rs` (codec + CRC) — stays pure,
  host-testable, no kernel deps.
- `trellis-kernel` gains: snapshot save/restore API, `BlockDevice`
  boundary, manifest-driven registration, clock resource (P1-3).
- `trellis-qemu` gains: virtio-blk device + PL031 RTC + manifest table.
- `hal-rp2040` gains: manifest table now; QSPI flash driver later,
  unverifiable until hardware.
- spec.md Open Question "persistence format" → resolved here.
- Trust propagation algorithm remains open — P1-4 exercises demotion
  paths without committing to propagation design.
