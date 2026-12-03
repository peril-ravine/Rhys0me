# MacBook Pro 2013 (MacBookPro10,1) Investigation — Findings

Software half of the phase-3.md §P3-3 checklist, researched 2026-12-XX.
Hardware half (does it actually boot, what does GOP hand us, does the
AHCI bay have a drive) is verified in P3-4 on the physical machine.

**Machine:** 15" Retina MacBook Pro, model **MacBookPro10,1** (A1398,
logic board 820-3332, Mid-2012/Early-2013). Ivy Bridge (3rd-gen Core),
HM77/Panther Point PCH. User confirms: boots, everything works except
a dead battery — AC-powered only, which is fine.

**Headline correction to phase-3.md:** the doc originally assumed
"2013 MBPs are EFI32-era firmware" — wrong on both counts. MBP10,x is
**x86_64 firmware**, but it's **EFI 1.10, not UEFI 2.x**. Apple's
"Santa Rosa-era" trick: 64-bit firmware predating the UEFI 2.0 spec,
with *some* UEFI 2.x features mixed in depending on model and graphics
mode. This is the phase's real firmware risk — not bitness.

## Firmware: EFI 1.10 x86_64 — the big unknown

What we know:

- x86_64 EFI binaries boot fine — every Linux install on this machine
  goes through `\EFI\BOOT\BOOTX64.EFI` on a FAT32 stick, Option-key
  boot shows "EFI Boot". Our existing `make-usb.sh` output shape is
  the right one.
- Apple EFI 1.10 is *mostly* EFI 1.1 with select UEFI 2.x additions.
  rEFIt/rEFInd documentation and the EFI community consensus: it is
  **not** spec-complete UEFI 2.x. Known deltas that matter to us:
  - `EFI_SYSTEM_TABLE.ConfigurationTable` — present in EFI 1.10
    (config tables predate UEFI 2.0), but *which* tables Apple fills
    is nonstandard. **ACPI is the open question** — IOKit gets ACPI
    from Apple's own paths; whether a standard `ACPI` config table
    (or findable `RSDP`) exists needs hardware verification. Fallback:
    physical-memory scan for `"RSD PTR"` — works regardless.
  - GOP — likely present (x64 Macs expose GOP in graphics mode; some
    models expose *both* GOP and the legacy UgaDraw protocol).
    Verify on hardware; UgaDraw fallback is a known quantity.
  - `ExitBootServices(MapKey)` — exists in EFI 1.10, semantics same.
  - Boot services (AllocatePages/AllocatePool/LocateProtocol/
    HandleProtocol) — standard, our whole uefi-rs path rides on these.
  - **No runtime services we care about** post-ExitBootServices.
  - No secure boot, no capsule, no measured boot — irrelevant.
- uefi-rs `uefi::helpers::init` assumes a UEFI 2.x-shaped world
  (revision checks, config-table iteration for ACPI/SMBIOS). Whether
  it survives Apple's table set is unknown until tried — **this is
  the first P3-4 experiment**, ahead of any driver work.
- Fallback ladder if uefi-rs init fails:
  1. Raw PE32+ entry that skips uefi-rs init — call BootServices
     directly for AllocatePages + LocateProtocol(GOP). Small shim,
     well-trodden (this is what hobby OSes did on these Macs).
  2. rEFInd chainload — rEFInd itself is EFI 1.x-compatible and can
     hand off to our app, but it can't fix missing protocols; only
     useful as a boot-menu/debug bridge.
  3. coreboot — a community port for MBP10,1 exists (jegly's
     coreboot-mbp work covers 9,1/10,x). Nuclear option, out of
     scope, but proves the board is well-trodden.

**Go/no-go: probably-go, unproven.** Cheap to test — the USB stick
exists. If the app prints anything on serial... wait, no serial port
on the MBP — first sign of life is the GOP splash or a hang. Plan a
"does the firmware even start our PE" test as step zero of P3-4
(possibly a minimal write-to-framebuffer EFI app before the full
kernel, to isolate uefi-rs init from the rest).

## Subsystem table

| Subsystem | Hardware | Linux driver | Our path | Verdict |
|---|---|---|---|---|
| **Display** | Panel → **gmux mux** → Intel HD4000 iGPU (8086:0166) *or* NVIDIA GT 650M dGPU (10de:0fd5). Mux defaults to dGPU at boot. gmux is the **indexed** variant on 10,x (port 0x7c2/0x7d4 indexed writes, documented) | i915/nouveau + vga_switcheroo | **Dumb scanout only** — we never drive a GPU. Whatever GOP the firmware hands us is a linear fb we blit into. Risk: if GOP fb lives in NVIDIA VRAM it may not be CPU-mapped — but Linux `efifb` worked on this machine, which strongly suggests the linear fb *is* CPU-visible on the default (dGPU) path | **Probably works** — verify GOP presence + CPU-writability first thing |
| **Backlight** | gmux PWM | apple_gmux / gmux_backlight | Indexed gmux writes (same protocol family as display mux) | Small driver, doable after display works; document-absent acceptable (AC-powered, brightness less critical) |
| **Keyboard** | **Internal USB HID** — NOT SPI. applespi does *not* apply (that's MacBook8+/MBP13,1+, 2015+) | usbhid/xhci | Needs a **USB HID stack**: xHCI (8086:1e31) or EHCI (8086:1e2d) enumeration + HID boot-protocol reports. Bigger than virtio-input but standard, well-documented | **Hard but tractable** — the phase's second-biggest work item after firmware |
| **Trackpad** | Internal USB HID (multitouch report descriptor) | usbhid + bcm5974-class parsing | Same USB stack; full multitouch gesture parsing is a stretch goal — basic pointer (X/Y + click) is realistic | Basic pointer yes, gestures later |
| **Storage** | 2.5" SATA bay → Intel 7-series AHCI (8086:1e03, PCI class 0106) | ahci | Standard AHCI — our PCI census already finds it; needs `ahci.rs` (port reset, command lists, PRDT DMA — same shape as virtio-blk work) | **The friendly anchor** — first real-hw persistence. Needs a physical SATA drive installed (user to confirm) |
| **WiFi** | Broadcom 14e4:4331 (BCM943224-class) | brcmfmac (needs firmware blob) | No driver, no blob path — **document as absent** | Absent by design |
| **Bluetooth** | Broadcom, same package | btusb | Same | Absent |
| **Audio** | Intel HDA (8086:1e20) + Cirrus CS4208 codec | snd_hda_intel | — | Absent |
| **Camera** | FaceTime HD (Broadcom) | facetimehd | — | Absent |
| **SD reader** | Broadcom PCI SD host | sdhci/broadcom | — | Absent **plus known quirk**: this model has a documented hardware fault where the SD reader slows boot with USB errors — may add noise to early boot logs |
| **SMC/battery/power** | Apple SMC | applesmc | — | Absent. AC-only operation (dead battery) is fine — no runtime dependency on SMC for boot |
| **Suspend/lid** | S3 via SMC/GMUX | — | — | Absent; lid-close behavior irrelevant for bring-up |

## Bring-up order (proposed for P3-4)

1. **Firmware probe** — does our PE run at all? Minimal test if
   needed. This gates everything.
2. **PCI census + AHCI probe** — if a SATA drive is installed,
   `ahci.rs` gives snapshot persistence on real hardware.
3. **GOP check** — is a GOP/UgaDraw protocol present? Is the fb
   CPU-writable? (efifb precedent says yes.) If GOP is absent or
   fb isn't CPU-visible: try gmux-switch-to-iGPU via indexed writes
   *before* GOP use — last resort is VBIOS/OpROM territory, which
   would be a real problem.
4. **USB HID keyboard** — xHCI first (native, no companions needed
   for HID), EHCI fallback. Boot-protocol HID only.
5. **Trackpad** — same stack, basic pointer.
6. **Backlight** — gmux indexed writes, cosmetic.
7. **Absent-by-design table** — WiFi/BT/audio/camera/SD documented
   `Degraded`/absent in the registry; that's the resource model
   working, not failure.

## Open questions for the hardware session

- Does `uefi::helpers::init` survive Apple's config-table set?
- Is there a standard ACPI config table / findable RSDP?
- Does GOP exist, and is its fb CPU-writable on the default dGPU
  path?
- Which GPU does the firmware leave active — and does it matter for
  dumb scanout?
- Is a SATA drive installed in the bay? (Persistence is the prize.)
- Do the internal keyboard/trackpad enumerate as plain USB HID?
- Does the SD-reader fault fire during our boot (log noise)?
- Battery is AC-only — confirm no boot-time SMC stalls.

## Prior art worth mining

- **coreboot mbp10,x port** (jegly/coreboot-mbp* series) — documents
  board 820-3332, gmux indexed-vs-classic gotcha, memory training,
  GPU bring-up. The single best board-level reference.
- **apple-gmux Linux driver** — indexed gmux protocol (`0x7c2`/`0x7d4`
  index/data port pairs), backlight control.
- **Linux applespi.c** — *not applicable* to this board (SPI is
  2015+), but its ACPI-method discovery notes (UIEN/UIST/SIEN/SIST)
  document how Apple multiplexes USB/SPI — useful if a sibling board
  ever needs it.
- **rEFInd** — EFI 1.x-compatible boot manager; useful as a boot-menu
  bridge if our app needs chainloading.
