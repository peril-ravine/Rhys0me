# OS0 — Phase 3.5 Development Plan

**Status:** Draft — pending approval
**Scope:** P2P gossip federation between two OS0 machines + federated
updates v0 + multi-surface GUI — the first phase with a wire protocol,
real NIC drivers, and more than one computer on the same OS
**Source docs:** [vision.md](../vision.md) · [spec.md](../spec.md) ·
[guide.md](../guide.md) · [OS0.md](OS0.md) · [phase-0.md](phase-0.md) ·
[phase-1.md](phase-1.md) · [phase-2.md](phase-2.md) ·
[phase-3.md](phase-3.md)

Milestone prefix: **P35-N** (phase 3.5 sits between P3 and P4; Android
phone stays Phase 4).

## Context

Phase 3 gives OS0 a display, input, USB HID, AHCI persistence, and a
ring-3 shell — one computer, fully self-contained. The founding
vision ([OS0.md](OS0.md)) says more: *"Every device runs the same os
and as the user moves physically the devices around them become a
federated computer system all acting as one."* Updates *"are passed
via the federation; if they are found to be untrustworthy they are
not passed on, and an alert will be sent."* And *"there could be apps
for other os's that connect them to the federation"* — the bridge
idea is in the seed document, not just this plan.

This phase stands up the first two-machine federation **while we
still have two computers that can run OS0** (QEMU + Flex 5/MBP, or
two QEMU instances). It is deliberately narrow:

- **OS0 ↔ OS0 only.** No bridge *app*, no IP stack requirement, no
  internet. Two distinct "bridge" ideas exist and must not be
  conflated: the **debug telemetry bridge** (P35-1.5 — OS0 →
  dev-host diagnostics + signed fix push-back, in scope here) and
  the **federation bridge app** (apps on other OSes joining the
  gossip mesh — explicitly *out of scope*, its own phase once the
  wire protocol is proven between two honest peers).
- **Gossip, not consensus.** Flood/epidemic-style propagation of
  signed state deltas (peer presence, resource catalog fragments,
  update announcements). No leader election, no distributed state
  machine — the registry stays per-machine truth; gossip carries
  *claims*, never authority.
- **Updates over the wire.** Signed update bundles propagate hop by
  hop; receivers verify before applying *and* before forwarding
  (verify-then-forward — the Deferred.md sketch). Dual-slot apply
  reuses the snapshot slot-ring discipline (versioned images,
  generation counter, newest-valid-wins).
- **GUI goes multi-surface.** The display-server composite grows
  from one surface to many: windows, focus, z-order. This is the
  phase where the shell stops being a demo and starts being a
  desktop — and where federation UI (peer list, gossip log,
  update notifications) has somewhere to live.

The resource model stays the point: a NIC is a `Device` resource, a
network peer is a `Device`/`Sensor` resource with a name (`peer0`),
an update bundle is a `File`/`Package` resource, and a remote claim
is *data with provenance* — never a capability. `ResourceId` remains
the only token; nothing a peer says can mint a grant.

## Prior Art

| Platform concept | OS analog | Phase 3.5 use |
|---|---|---|
| `trellis-core` `GossipMessage` constants | Wire envelope vocabulary | Borrow message-type names/fields when defining the OS0 gossip envelope |
| `trellis-core` `TrustProof` / reputation | Signed claims + peer standing | Envelope signing + peer reputation weighting for alerts |
| Linux `virtio-net` / virtio spec 1.0+ | NIC driver | QEMU NIC — net0 already exists in `run-x86.sh`, needs the driver |
| Linux `r8169` | Realtek RTL8168/8111 | Flex 5 wired ethernet — the real-hardware NIC path |
| Linux `brcmfmac`/`b43` | Broadcom WiFi | MBP WiFi attempt — expected `Degraded`/absent, document honestly |
| QEMU `-netdev socket` / `-netdev bridge` | VM↔VM / VM↔host L2 | Two-OS0 QEMU federation without a physical switch |
| seL4/Fuchsia capability model (negative) | What gossip must NOT do | Remote claims carry no authority — capability stays local |
| TUF / Uptane (the update theory) | Signed update bundles | Metadata-vs-target split, verify-then-forward, rollback discipline |
| mDNS/Bonjour-style beaconing | Peer discovery | Hello/beacon frames → `peerN` resources (maybe L2-only, no mDNS) |

## Milestones

### Milestone P35-0 — Design spike → ADR 0004

The phase's one big decision, resolved before any driver code:

- **Wire protocol shape** — custom ethertype vs minimal IPv4/UDP.
  Recommendation: **raw L2 with a private ethertype** — OS0↔OS0
  needs no IP, no ARP, no DHCP; two bytes of ethertype + a versioned
  envelope is the whole "network stack". IP can arrive later (or via
  the bridge) without changing the envelope.
- **Envelope vocabulary** — gossip message types: `HELLO` (peer
  presence + capability bits), `PEER` (resource-catalog fragment),
  `UPDATE_ANNOUNCE`, `UPDATE_BUNDLE` (chunked payload), `ATTEST`
  (positive/negative trust claims), `BYE`. Plus the P35-1.5 debug
  types: `DBG_LOG`, `DBG_PANIC`, `DBG_DUMP_REQ`, `DBG_DUMP_RSP` —
  same envelope, different peer class (dev-host, not gossip peer).
  Field layout borrowed from `trellis-core` `GossipMessage` where
  it fits.
- **Signing scheme** — Deferred.md flags the gap honestly: HMAC
  `TrustProof` is symmetric — CRC catches corruption, not malice.
  Options: (a) ed25519 (`ed25519-dalek`/`curve25519-dalek` have
  `no_std` paths — real work but correct), (b) pre-shared device
  key + HMAC for v0 with asymmetric deferred. Spike picks; the
  verify-then-forward rule is scheme-agnostic.
- **Update bundle format** — TUF-lite: signed manifest (version,
  target hash, size, min-os-version) + payload sections. Dual-slot
  apply = snapshot slot-ring pattern generalized to images.
- **Peer identity** — device keypair generated on first boot,
  persisted in the snapshot; `peerN` resources keyed by pubkey
  fingerprint, not by claimed name.
- **Trust weighting** — P1-5 reputation exists but isn't persisted
  or enforced; gossip alerts inherit the Sybil problem Deferred.md
  already names. v0 rule proposal: attestations count only from
  paired/known peers; unknown peers' claims are logged, not acted on.

**Exit:** ADR 0004 accepted — envelope layout, signing scheme,
update format, and peer-trust policy all decided. Note: ADR slot
0003 stays reserved (RJ policy); **0004 was earmarked for exactly
this** — the federated-updates/federation-protocol decision deferred
entries have been waiting for.

### Milestone P35-1 — NIC drivers (QEMU first)

- `net.rs`: virtio-net-pci driver — PCI class 0x02 probe, virtqueue
  pair (RX/TX), MAC address read, link state. Same `virtio-drivers`
  transport pattern as `pci_blk.rs`/`input.rs`.
- NIC as a resource: `net0` Device resource, `Read`+`Write` caps,
  named, grant-checked like every other device.
- QEMU↔QEMU topology: `-netdev socket` (UDP multicast or TCP) so two
  QEMU processes share an L2 segment — the cheapest honest
  federation testbed. `run-x86.sh` grows a `TRELLIS_NET` mode.
- IRQ path reuse: virtio-net IRQ → vector `0x30` → `irq_dispatch` →
  `drain_all`, same machinery as input.

**Exit:** two QEMU VMs exchange raw frames both directions; RX/TX
counters visible; `net0` shows in the registry.

### Milestone P35-1.5 — Debug telemetry bridge (OS0 → dev-host)

The MBP bring-up (P3-4) exposed the real-hardware debugging
bottleneck: no serial, no console, bring-up feedback reduced to
probe EFI apps, reflashed sticks, and photographing flood colors.
A debug channel collapses that loop — panic → structured crash
record streams to the dev host → fix pushed back as a signed
bundle. This is the tool that makes the *next* bare-metal target
tractable.

- **Kernel side**: telemetry codec — kernel log records and
  panic/crash records (registers, last-init-stage marker, stack
  hint) emitted as a dedicated envelope type on the P35-0 wire
  format; on-demand state-dump request handling. Reuses the log
  fan-out in `kernel/log.rs` — telemetry is a sink, not a second
  logging path.
- **Host side**: `tools/os0-listen/` — listener that pretty-prints
  the telemetry stream, archives panic records, and can request a
  state dump. Plain userspace on the dev machine (Linux first);
  raw-socket or pcap dependency decided at implementation time.
- **Transport**: same private-ethertype/broadcast primitive as
  gossip — one L2 segment, no IP. Telemetry is mostly
  device→host; host→device carries *requests* (dump, log-level)
  and, once P35-3 lands, signed bundles. No unauthenticated
  command channel in v0.
- **Push-back path**: host-issued fixes ride the P35-3 signed-
  bundle machinery — verify → stage → apply next boot. Until
  P35-3 exists the bridge is telemetry + dump-request only;
  that's still the milestone's core value.
- **Relationship to gossip**: different peer type — OS0→dev-host
  diagnostics, not OS0↔OS0 claims. Shares envelope versioning and
  the broadcast primitive; gossip fan-out can reuse the same TX
  path. Peer-trust/reputation rules do not apply (the host is
  trusted by construction — it's the developer's machine).

**Honest constraint**: the MBP is WiFi-only — no ethernet port —
so this bridge cannot help P3-4's current bring-up; floods and
probe apps remain that path until P35-4's WiFi attempt. Flex 5
wired and QEMU are the bridge's first real targets.

**Exit:** a QEMU kernel panic streams a crash record to
`os0-listen` on the host within one boot; the host can request and
receive a state dump; doc states plainly whether push-back is live
(P35-3 done) or stubbed.

### Milestone P35-2 — Wire protocol + peer discovery (gossip v0)

- Frame codec: ethertype → envelope → typed messages (HELLO, PEER,
  BYE first; UPDATE_* and ATTEST stubs).
- Peer discovery: periodic HELLO beacon + passive listen; peers
  register as `peerN` resources (name = key fingerprint prefix),
  `Present`/`Absent` driven by hello timeouts — the P2-4 presence
  machinery applied to software peers.
- Gossip fan-out: received envelopes re-broadcast to *other* peers
  (not the sender) with a TTL/hop cap — the epidemic primitive.
- Resource-catalog fragments: each peer gossips a digest-signed
  summary of its registry; receivers can `reg_enum`-style query
  detail on demand (pull, not push, for anything bigger than a
  summary).
- QEMU proof: VM-A and VM-B see each other as `peer0`, exchange
  catalog fragments, and a `peer_left`/`peer_joined` line appears
  in both kernels' logs.

**Exit:** two QEMU OS0 instances sustain a live peer relationship
with catalog gossip flowing. No updates yet — presence + claims only.

### Milestone P35-3 — Federated updates v0

- Update bundle producer: a host-side tool (or second OS0 instance
  acting as "builder") packs a new user-image/kernel-image set into
  a signed bundle per the P35-0 format.
- Receiver path: `UPDATE_ANNOUNCE` → fetch bundle via chunked
  `UPDATE_BUNDLE` messages → verify signature + manifest → stage to
  a spare slot → apply on next boot (never hot-swap a running
  kernel) → negative ATTEST on verify failure, positive on success.
- Verify-then-forward: a peer forwards an UPDATE_ANNOUNCE only after
  its own signature check passes — unverified packages die at the
  first hop, per the vision.
- First payload: the **user-shell image** — small, ring-3, safe to
  get wrong (worst case: shell fails, kernel unaffected). Kernel
  image updates come after the discipline is proven.
- Rollback: failed-post-apply health check → revert to previous
  slot, emit ATTEST-negative. (Scope honestly: "health check" v0 =
  image loads + shell reaches its input loop; no self-test
  framework yet.)

**Exit:** OS0-A publishes a new shell build; OS0-B verifies,
applies, runs it, and both peers' gossip logs agree on the outcome.
A tampered bundle is rejected *and* not forwarded.

### Milestone P35-4 — Real hardware join + GUI multi-surface

These two threads land together — the federation UI is what the
multi-surface work exists to show:

- **Flex 5 wired**: `r8169`-class RTL8168/8111 driver (QEMU can't
  test it — hardware-gated like P3-4). Flex 5 joins the QEMU
  federation over a real switch, or two real machines peer directly.
- **MBP WiFi attempt**: Broadcom brcmfmac/b43-class driver attempt
  per the P3-3 investigation's "WiFi last" ordering — expected
  `Degraded`/absent; the honest outcome is a documented resource
  state, not a forced driver. Wired fallback on MBP is
  Thunderbolt-ethernet (unlikely present) — document, don't assume.
- **Multi-surface composite**: the display-server grows window
  records — position, z-order, focus, per-surface damage. Kernel
  `fb_*` primitives stay dumb; compositing moves ring-3.
  `user-shell` becomes the window manager + shell surface;
  a second surface (federation status: peers, gossip log tail,
  pending updates) proves the model.
- **GUI honesty check**: input grab/focus rules, surface
  raise/lower, and damage-clipped redraws — the unglamorous parts
  that decide whether "windows" is real or a blit trick.

**Exit:** at least one real-hardware OS0 machine peers with a QEMU
instance over wired ethernet; the shell shows two composited
surfaces with working focus; MBP WiFi status documented.

### Milestone P35-5 — Phase 3.5 review

- Docs sync, verification checklist, Deferred.md triage — the
  gossip-envelope and federated-updates entries get marked
  landed/descoped honestly.
- Wire-protocol versioning decision (v0 → v1 compatibility rules).
- Trust-propagation revisit continues from P3-5: does taint now
  flow across the *peer* boundary? (A misbehaving peer's claims
  should carry its reputation, not inherit yours.)

**Exit:** docs and code agree; all builds/tests green on all targets.

## Files to Create (execution)

- `docs/planning/phase-3.5.md` (this file), `decisions/0004-*.md`
- `crates/trellis-x86/src/net.rs` (+ `net_virtio.rs`, `net_rtl81xx.rs`) — NIC drivers, frame RX/TX
- `crates/trellis-x86/src/gossip.rs` (+ maybe `wire.rs`) — envelope codec, peer table, fan-out
- `crates/trellis-x86/src/debug_net.rs` — telemetry codec: log/panic/dump records
- `tools/os0-listen/` — host-side telemetry listener + dump requester
- `crates/trellis-x86/src/update.rs` — bundle verify/stage/apply
- `crates/user-shell/` → window-manager surface set (multi-surface)
- Possibly `crates/user-federation/` — the peers/updates status app
- `tools/os0-bridge/` or host-side update-pack tool — **later phase**,
  noted here only so the envelope design leaves room for it
- `run-x86.sh` `TRELLIS_NET` modes (socket netdev pairs)

## Verification

- [ ] `cargo test` — host tests stay green; envelope codec, gossip
      fan-out TTL math, bundle manifest verify are pure-logic units
      and host-testable
- [ ] QEMU↔QEMU: HELLO → peer registered → catalog gossip → BYE on
      shutdown, all in kernel logs
- [ ] QEMU→host: kernel panic streams a crash record to `os0-listen`;
      dump request/response round-trips
- [ ] QEMU↔QEMU: signed shell update propagates, verifies, applies;
      tampered copy rejected at first hop
- [ ] Flex 5: wired join over real ethernet (hardware-gated)
- [ ] MBP: WiFi attempt outcome documented honestly
- [ ] GUI: two surfaces, focus switching, damage-clipped redraw —
      screendump-verified like P3-2
- [ ] `cargo build`/`clippy`/`fmt` clean for all targets

## Risks / Considerations

- **Scope is three phases wearing one coat.** Networking + crypto +
  updates + a window manager is a lot. The milestone order is the
  mitigation: each exits independently useful (NIC → peers →
  updates → hw+GUI). If P35-3 slips, federation presence + catalog
  gossip is still a real deliverable.
- **Crypto is the honest hard part.** ed25519 in `no_std` is real
  work; the P35-0 spike must size it or choose the HMAC+TOFU v0
  explicitly *with the upgrade path named*. Shipping "signed" that
  is actually symmetric would be worse than shipping unsigned.
- **QEMU socket-netdev topology is dev-only.** It proves the
  protocol, not the deployment — real deployments need the Flex 5 /
  MBP wired path (P35-4) before "federation" means anything outside
  a test rig.
- **WiFi on the MBP is probably a documented absence.** brcmfmac-
  class work is measured in weeks, not days; budget the attempt as
  timeboxed reconnaissance feeding the resource model's `Degraded`
  vocabulary, not as a deliverable.
- **Multi-surface GUI is the sleeper risk.** Damage tracking,
  occlusion, and input routing across surfaces is where hobby
  compositors go to die. Keep v0 to rectangular opaque surfaces,
  no transparency, no animations.
- **RP2040/aarch64 stay green** — all wire/crypto/GUI work is
  x86-64-only; shared `resource-core` changes (peer resources,
  update records) must not regress MCU targets.
- **P3-4 (MBP bring-up) may still be open** — it is hardware-gated
  and independent; this phase does not block on it, but P35-4's WiFi
  attempt inherits whatever P3-4 learns about the MBP's firmware.
- **Debug bridge ≠ MBP lifeline.** The MBP has no ethernet — the
  telemetry bridge helps QEMU and the Flex 5 first. Do not let
  P35-1.5's existence delay P3-4; the flood/probe instrumentation
  stays the MBP debug path until WiFi exists.
