# C20 Pro Investigation — Findings

Software half of the spec.md §C20 Pro Investigation checklist, researched
2026-12-02. Hardware half (case, PCB photos, test pads) still requires the
physical watch.

**Important correction:** the watch is a **CUBOT C20 Pro** and its main
controller is a **Realtek RTL8763EWE**, not Jieli/Allwinner as spec.md
assumed. This changes the whole assessment — different ecosystem, different
odds.

## SoC: Realtek RTL8763EWE

Single-chip smartwatch platform (Realtek "smart watch solution"):

- MCU: CM33-like core @ ~100 MHz; HiFi-mini DSP; no MMU-class OS —
  runs Realtek's proprietary RTOS
- Memory: 532 KB SRAM shared; flash external to the package
- Radios: BR/EDR + BLE 5.x + LE Audio (single radio serves calls, audio,
  data)
- Display periph: I8080/QSPI; the C20 Pro panel is 1.81" 240×286
- Companion apps in the wild: Da Fit, RDFit-class apps (the RTL8763/8762
  family powers a huge range of budget watches — Fire-Boltt, Noise,
  Boat, DaFit, Colmi)

## Checklist results

| Item | Result |
|------|--------|
| SoC marking | RTL8763EWE (CUBOT official spec page); QFN package, tiny — expect under a shield can |
| SDK/docs | RealMCU portal hosts RTL8763E-series docs + SDK package (v3.13.0.95, Oct 2026). **SDK is partner-gated** — "register on Anchor and request SDK resources." A public mirror exists: `github.com/rtkconnectivity/RTL87x3E-Common-SDK` (C/CMake sources, appeared 2026-06 — provenance unclear, treat as reference not foundation) |
| Toolchain | Realtek ships GCC-based toolchain via RealMCU to licensed partners |
| Stock firmware | No public firmware files. Realtek DFU OTA goes over BLE inside the companion app (`FitCloudDFUKit` wraps `RTKOTASDK.xcframework`). Firmware request issue on `Realtek-OpenSource/android_hardware_realtek` unanswered |
| Flash protection | Unknown until teardown; watch flashes are usually readable via test pads or OTA-only. Realtek DFU images are signed — unsigned custom images will almost certainly be rejected |
| Flash path candidates | (1) UART/USB bootloader in ROM — unconfirmed, needs pads; (2) OTA DFU — requires signed image, effectively closed; (3) SPI flash clip — possible if flash is external and unprotected, but reflashing signed-bootloader parts is risky |
| Decision gate | **As host: unlikely.** No public SDK path for end users, signed DFU, proprietary RTOS with no Trellis-compatible syscall surface. **As BLE resource: strong.** |

## Prior art worth mining (Phase 2+)

- **OpenWrist** (`github.com/realranjan/OpenWrist`) — reverse-engineered
  GATT protocol for RTL8762-family watches (same protocol family as
  8763): characteristics `0xFEE2` etc., arm/disarm opcodes, HR/SpO2/step
  streams. Proof the sensor data is reachable without firmware mods.
- **RyzeWaveWatch / davidbuzz** — full protocol docs for RTL8763-based
  Ryze Wave (`PROTOCOL.md`), GATT services `0x55FF`/`0x56FF`.
- **ZeTime protocol notes** — different chip (Ambiq) but a good model of
  how far community RE gets on budget watches.
- Jieli ecosystem (HK89/HK26 watches, JL7012) is a *different* product
  family — its SDK (JL7012A WATCH_SDK on doc.zh-jieli.com) and
  `jl-misctools` unpacker apply only if a Jieli-chip watch is ever
  acquired; not relevant to the C20 Pro.

## Recommendation

- **Drop "C20 Pro as host" from the roadmap.** The honest assessment:
  proprietary signed-DFU RTOS platform, partner-gated SDK — not a
  Phase 1/2/3 host candidate.
- **Keep "C20 Pro as BLE resource" — upgrade it.** Treat the watch as an
  untrusted sensor node: HR, SpO2, steps, sleep over the reverse-
  engineered DaFit-class GATT protocol. `TrustLevel::Untrusted` or
  `Degraded` is the *correct* label per vision principle 3 — hostile or
  buggy input is the design case, not an edge case. This becomes a
  Phase 2+ federation story (phone bridges BLE → Trellis network).
- Remaining physical step (optional, low value now): open case to
  confirm RTL8763EWE marking and check for UART/test pads — only worth
  it if BLE-resource work stalls and a wired path is needed.

## Sources

- cubot.net C20 Pro specs (Realtek 8763EWE)
- realmcu.com RTL8763E Series SDK/docs portal
- github.com/rtkconnectivity/RTL87x3E-Common-SDK
- github.com/realranjan/OpenWrist (RTL8762 protocol RE)
- dev.to/david_buzz/ryze-wave-smart-watch-hacking (RTL8763 protocol docs)
- github.com/htangsmart/FitCloudPro-SDK-iOS (Realtek DFU OTA internals)
- xdaforums.com HK89/HK26 JL7012 thread (Jieli ecosystem — different family)
