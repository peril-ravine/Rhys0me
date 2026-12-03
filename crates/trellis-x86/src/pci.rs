//! PCI enumeration + pciehp hotplug on x86-64 (P2-4).
//!
//! Every PCI function becomes a `Device` resource whose `hw_id`
//! packs BDF+VID+DID+class — re-enumeration after a snapshot restore
//! finds the *same* record via `find_by_hw_id`, so trust history and
//! presence survive reboots and hotplug cycles.
//!
//! Hotplug uses native PCIe slot events (no ACPI/AML): each
//! pcie-root-port's Slot Control gets PDCE|DLLSCE|HPIE enabled, and
//! `poll` — called from the kernel idle loop — watches Slot Status
//! for Presence-Detect / Data-Link-Layer changes, then re-scans the
//! port's secondary bus: new functions register (or dedupe) as
//! `Present`, vanished functions go `Absent`. QEMU's
//! `device_add`/`device_del` on a `pcie-root-port` drives exactly
//! these transitions.
//!
//! Config-space access goes through `MmioCam` directly — `PciRoot`'s
//! configuration_access field is crate-private, and we need raw
//! reads (cap walking, slot registers, bus numbers) it doesn't
//! expose.

use resource_core::{
    Capability, CapabilitySet, PresenceState, ResourceId, ResourceType, TrustLevel,
};
use trellis_kernel::Kernel;
use virtio_drivers::transport::pci::bus::{
    Cam, ConfigurationAccess, DeviceFunction, MmioCam, PciRoot,
};

/// PCI class codes we care about.
const CLASS_SYSTEM: u8 = 0x06;
const SUBCLASS_ROOT_PORT: u8 = 0x04;

/// PCI config-space offsets (ECAM, 4 KiB/function).
const PCI_VEN_DEV: u8 = 0x00; // vendor(16) | device(16)
const PCI_CLASS_REV: u8 = 0x08; // class|sub|progif|rev
const PCI_HEADER: u8 = 0x0C; // header_type | bist
const PCI_STATUS_CMD: u8 = 0x04; // command(16) | status(16) — 0x06 alone isn't dword-aligned
const PCI_BUS_NUMS: u8 = 0x18; // type-1 header: pri,sec,sub,latency
const PCI_CAP_PTR: u8 = 0x34;
const PCI_STATUS_CAP_LIST: u16 = 0x10;
const PCI_CAP_ID_EXP: u8 = 0x10;
/// Within the PCIe capability: Slot Control @ +0x18, Slot Status @
/// +0x1A — one aligned dword covers both.
const PCIE_SLTCTL_STA: u8 = 0x18;

// Slot Control fields (low half of the dword).
const SLTCTL_ABPE: u16 = 0x0001; // Attention Button Pressed Enable
const SLTCTL_PDCE: u16 = 0x0008; // Presence Detect Changed Enable
const SLTCTL_CCIE: u16 = 0x0010; // Command Completed Interrupt Enable
const SLTCTL_HPIE: u16 = 0x0020; // Hot-Plug Interrupt Enable
const SLTCTL_PIC_MASK: u16 = 0x0300; // Power Indicator Control
const SLTCTL_PIC_ON: u16 = 0x0100;
const SLTCTL_PIC_OFF: u16 = 0x0300;
const SLTCTL_PCC_MASK: u16 = 0x0400; // Power Controller Control
const SLTCTL_PWR_ON: u16 = 0x0000;
const SLTCTL_PWR_OFF: u16 = 0x0400;
// Slot Status bits (high half; RW1C — write 1 to clear).
const SLTSTA_ABP: u16 = 0x0001; // Attention Button Pressed
const SLTSTA_PDC: u16 = 0x0008; // Presence Detect Changed
const SLTSTA_CC: u16 = 0x0010; // Command Completed
const SLTSTA_PDS: u16 = 0x0040; // Presence Detect State

const MAX_PORTS: usize = 8;
const MAX_TRACKED: usize = 24;

/// A pcie-root-port we poll for hotplug events.
#[derive(Clone, Copy)]
struct Port {
    /// The port's own function (on bus 0).
    df: DeviceFunction,
    /// Offset of its PCIe capability in config space.
    pcie_cap: u8,
    /// Secondary bus number — where its children live.
    secondary_bus: u8,
}

/// An endpoint function under a hotplug port, bound to its resource.
#[derive(Clone, Copy)]
struct Tracked {
    port: usize,
    device: u8,
    func: u8,
    res: ResourceId,
}

static mut ECAM_BASE: u64 = 0;
/// MCFG segment bus range — scans MUST stay inside it: the ECAM
/// window is mapped only for these buses, and reads past the end
/// page-fault (real firmware exposes a smaller window than QEMU's
/// 0–255, which is what killed the first Flex 5 boot).
static mut BUS_MIN: u8 = 0;
static mut BUS_MAX: u8 = 255;
static mut PORTS: [Port; MAX_PORTS] = [Port {
    df: DeviceFunction {
        bus: 0,
        device: 0,
        function: 0,
    },
    pcie_cap: 0,
    secondary_bus: 0,
}; MAX_PORTS];
static mut NPORTS: usize = 0;
static mut TRACKED: [Tracked; MAX_TRACKED] = [Tracked {
    port: 0,
    device: 0,
    func: 0,
    res: ResourceId::INVALID,
}; MAX_TRACKED];
static mut NTRACKED: usize = 0;

/// Install the ECAM window — call once after ACPI/MCFG parsing.
/// `region` carries the firmware's bus range; scans are bounded by
/// it so we never touch ECAM space the page tables don't map.
pub fn init(region: crate::acpi::EcamRegion) {
    // SAFETY: single-threaded boot path.
    unsafe {
        ECAM_BASE = region.base;
        BUS_MIN = region.start_bus;
        BUS_MAX = region.end_bus;
    }
}

/// Buses covered by the MCFG segment — for drivers that scan PCI
/// themselves (pci_blk::probe).
pub(crate) fn bus_range() -> core::ops::RangeInclusive<u8> {
    // SAFETY: written once by init before any PCI access.
    unsafe { BUS_MIN..=BUS_MAX }
}

fn ecam() -> u64 {
    // SAFETY: written once by init before any PCI access.
    unsafe { ECAM_BASE }
}

/// Fresh config-space accessor — MmioCam is a thin pointer wrapper,
/// so rebuilding per call costs nothing and avoids self-referential
/// storage. `'static` is contained: the ECAM window is firmware-
/// assigned and stays mapped for the kernel's lifetime.
fn cam() -> MmioCam<'static> {
    // SAFETY: `ecam()` is the firmware-assigned ECAM window, mapped
    // uncached by kernel_main before PCI use; identity-mapped.
    unsafe { MmioCam::new(ecam() as *mut u8, Cam::Ecam) }
}

/// `PciRoot` view for the operations that need it (BAR walking,
/// transport construction in pci_blk).
pub(crate) fn root() -> PciRoot<MmioCam<'static>> {
    PciRoot::new(cam())
}

/// Read vendor+device+class triple for one function; None if absent.
fn probe_fn(cam: &MmioCam, bus: u8, dev: u8, func: u8) -> Option<(u16, u16, u8, u8)> {
    let df = DeviceFunction {
        bus,
        device: dev,
        function: func,
    };
    let vend_dev = cam.read_word(df, PCI_VEN_DEV);
    let vendor = vend_dev as u16;
    if vendor == 0xFFFF || vendor == 0 {
        return None;
    }
    let class_rev = cam.read_word(df, PCI_CLASS_REV);
    Some((
        vendor,
        (vend_dev >> 16) as u16,
        (class_rev >> 24) as u8,          // class
        ((class_rev >> 16) & 0xFF) as u8, // subclass
    ))
}

/// Scan one bus: yields (df, vendor, device, class, subclass) for
/// every present function. Multi-function devices are detected via
/// the header-type bit so we don't miss functions 1-7.
fn scan_bus<F: FnMut(DeviceFunction, u16, u16, u8, u8)>(cam: &MmioCam, bus: u8, mut f: F) {
    for dev in 0..32u8 {
        let Some((vendor, device, class, sub)) = probe_fn(cam, bus, dev, 0) else {
            continue;
        };
        let df0 = DeviceFunction {
            bus,
            device: dev,
            function: 0,
        };
        f(df0, vendor, device, class, sub);
        // Multi-function? header_type bit 7 at config 0x0C.
        let hdr = cam.read_word(df0, PCI_HEADER) as u8;
        if hdr & 0x80 != 0 {
            for func in 1..8u8 {
                if let Some((v, d, c, s)) = probe_fn(cam, bus, dev, func) {
                    f(
                        DeviceFunction {
                            bus,
                            device: dev,
                            function: func,
                        },
                        v,
                        d,
                        c,
                        s,
                    );
                }
            }
        }
    }
}

/// Hardware id for one function, or None if absent — used by
/// drivers (pci_blk) to tell `enumerate` which function they claimed.
pub(crate) fn hw_id_for(df: DeviceFunction) -> Option<u64> {
    let cam = cam();
    probe_fn(&cam, df.bus, df.device, df.function).map(|(v, d, c, _)| hw_id(df, v, d, c))
}

/// Pack the hardware identity: BDF(24) | vendor(16)<<24 |
/// device(16)<<40 | class(8)<<56.
fn hw_id(df: DeviceFunction, vendor: u16, device: u16, class: u8) -> u64 {
    let bdf = ((df.bus as u64) << 8) | ((df.device as u64) << 3) | df.function as u64;
    bdf | ((vendor as u64) << 24) | ((device as u64) << 40) | ((class as u64) << 56)
}

/// Map every memory BAR of `df` uncached — firmware-assigned BARs
/// aren't in the UEFI memory map, so our page tables don't cover
/// them (learned the hard way in P2-2).
pub(crate) fn map_bars(root: &mut PciRoot<MmioCam<'static>>, df: DeviceFunction) {
    if let Ok(bars) = root.bars(df) {
        for bar in bars.iter().flatten() {
            if let Some((addr, size)) = bar.memory_address_size() {
                if addr != 0 && size != 0 {
                    let len = size.next_multiple_of(4096);
                    crate::paging::map_range(addr & !0xFFF, len, false);
                }
            }
        }
    }
}

/// Catalog name for a PCI function — "pci:BB:DD.F" (bus:device.func,
/// hex). Stable across hotplug and snapshot restore since it derives
/// from BDF, which `hw_id` dedupe already keys on. Max 11 chars,
/// fits NAME_LEN=16.
fn pci_name(df: DeviceFunction) -> [u8; resource_core::registry::NAME_LEN] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut n = [0u8; resource_core::registry::NAME_LEN];
    n[0..4].copy_from_slice(b"pci:");
    n[4] = HEX[(df.bus >> 4) as usize];
    n[5] = HEX[(df.bus & 0xF) as usize];
    n[6] = b':';
    n[7] = HEX[(df.device >> 4) as usize];
    n[8] = HEX[(df.device & 0xF) as usize];
    n[9] = b'.';
    n[10] = HEX[(df.function & 0xF) as usize];
    n
}

/// Register `df` as a named Device resource and return its id.
fn register_device(
    kernel: &mut Kernel,
    df: DeviceFunction,
    hid: u64,
) -> Result<ResourceId, resource_core::KernelError> {
    let id = kernel.register_hw(
        ResourceType::Device,
        CapabilitySet::EMPTY
            .with(Capability::Read)
            .with(Capability::Write),
        TrustLevel::Nominal,
        PresenceState::Present,
        ResourceId::INVALID,
        hid,
    )?;
    let name = pci_name(df);
    // Names are ASCII by construction — from_utf8 cannot fail.
    let _ = kernel.set_name(id, core::str::from_utf8(&name[..11]).unwrap_or(""));
    Ok(id)
}

/// Enumerate the whole PCI tree once: register every function as a
/// `Device` resource (deduped by hw_id), record pcie-root-ports for
/// hotplug polling, and track their children. `claimed` lists the
/// hw_ids of functions drivers already bound (virtio-blk → blk0,
/// virtio-input → kbd0/mouse0) — one hardware function gets one
/// registry record.
pub fn enumerate(kernel: &mut Kernel, claimed: &[u64]) {
    let cam = cam();
    let mut root = root();
    for bus in bus_range() {
        scan_bus(&cam, bus, |df, vendor, device, class, sub| {
            let hid = hw_id(df, vendor, device, class);
            // Root ports are recorded for hotplug polling regardless
            // of dedupe — a restored registry already has their
            // resource, but the port table is runtime-only.
            if class == CLASS_SYSTEM && sub == SUBCLASS_ROOT_PORT {
                if let Some(cap) = pcie_cap(&cam, df) {
                    // SAFETY: NPORTS bounds-checked.
                    unsafe {
                        if NPORTS < MAX_PORTS {
                            let sec = cam.read_word(df, PCI_BUS_NUMS).to_le_bytes()[1];
                            PORTS[NPORTS] = Port {
                                df,
                                pcie_cap: cap,
                                secondary_bus: sec,
                            };
                            NPORTS += 1;
                        }
                    }
                    enable_slot_events(df, cap);
                }
            }
            if claimed.contains(&hid) {
                return; // driver owns this function's registry record
            }
            // Dedupe: restored records carry the same hw_id.
            if kernel.registry.find_by_hw_id(hid).is_some() {
                return;
            }
            map_bars(&mut root, df);
            let _ = register_device(kernel, df, hid);
        });
    }

    // Initial child scan for every discovered port.
    // SAFETY: PORTS/NPORTS written above, read here single-threaded.
    let nports = unsafe { NPORTS };
    for p in 0..nports {
        // SAFETY: index < NPORTS.
        let bus = unsafe { PORTS[p].secondary_bus };
        scan_port_children(kernel, p, bus);
    }
    kernel.log_fmt(
        trellis_kernel::log::Level::Info,
        format_args!(
            "pci: {} functions, {} hotplug ports",
            unsafe { NTRACKED },
            nports
        ),
    );
}

/// Find the PCIe capability offset (cap id 0x10) or None.
fn pcie_cap(cam: &MmioCam, df: DeviceFunction) -> Option<u8> {
    let status = (cam.read_word(df, PCI_STATUS_CMD) >> 16) as u16;
    if status & PCI_STATUS_CAP_LIST == 0 {
        return None;
    }
    let mut off = cam.read_word(df, PCI_CAP_PTR) as u8;
    let mut hops = 0;
    while off != 0 && hops < 48 {
        let hdr = cam.read_word(df, off);
        if hdr as u8 == PCI_CAP_ID_EXP {
            return Some(off);
        }
        off = (hdr >> 8) as u8;
        hops += 1;
    }
    None
}

/// Enable slot-event reporting on a root port (best-effort — polling
/// covers us even if the write is ignored). QEMU's writable mask
/// accepts ABPE|PDCE|CCIE|HPIE; we poll status regardless.
fn enable_slot_events(df: DeviceFunction, cap: u8) {
    // Fresh accessor — write_word needs &mut self; a second MmioCam
    // is just another pointer wrapper, no aliasing concerns.
    let mut cam = cam();
    let d = cam.read_word(df, cap + PCIE_SLTCTL_STA);
    let ctl = (d as u16) | SLTCTL_ABPE | SLTCTL_PDCE | SLTCTL_CCIE | SLTCTL_HPIE;
    // Write ctl in the low half; sta half = 0 → no RW1C clears.
    cam.write_word(df, cap + PCIE_SLTCTL_STA, ctl as u32);
}

/// (Re)scan one port's secondary bus: register new children, mark
/// vanished ones Absent. Presence transitions are the whole point —
/// the registry record (and its trust) survives via hw_id dedupe.
fn scan_port_children(kernel: &mut Kernel, port_idx: usize, bus: u8) {
    let cam = cam();
    let mut root = root();
    let mut seen = [0u8; 32]; // bitmask of function numbers per device

    scan_bus(&cam, bus, |df, vendor, device, class, _sub| {
        seen[df.device as usize] |= 1 << df.function;
        let hid = hw_id(df, vendor, device, class);
        match kernel.registry.find_by_hw_id(hid) {
            Some(id) => {
                let _ = kernel.set_presence(id, PresenceState::Present);
                track(port_idx, df, id);
            }
            None => {
                map_bars(&mut root, df);
                if let Ok(id) = register_device(kernel, df, hid) {
                    track(port_idx, df, id);
                }
            }
        }
    });

    // Anything tracked under this port that didn't show up is gone.
    // SAFETY: TRACKED/NTRACKED single-threaded; collect ids first so
    // kernel.set_presence can log each transition.
    unsafe {
        let mut gone = [ResourceId::INVALID; MAX_TRACKED];
        let mut n = 0usize;
        for i in 0..NTRACKED {
            let t = TRACKED[i];
            if t.port == port_idx && (seen[t.device as usize] >> t.func) & 1 == 0 {
                gone[n] = t.res;
                n += 1;
            }
        }
        for id in gone.iter().take(n) {
            let _ = kernel.set_presence(*id, PresenceState::Absent);
        }
    }
}

fn track(port: usize, df: DeviceFunction, res: ResourceId) {
    // SAFETY: single-threaded.
    unsafe {
        for i in 0..NTRACKED {
            let t = TRACKED[i];
            if t.port == port && t.device == df.device && t.func == df.function {
                TRACKED[i].res = res;
                return;
            }
        }
        if NTRACKED < MAX_TRACKED {
            TRACKED[NTRACKED] = Tracked {
                port,
                device: df.device,
                func: df.function,
                res,
            };
            NTRACKED += 1;
        }
    }
}

/// Idle-loop hook: drive each port's native PCIe slot state machine
/// and rescan on presence changes. QEMU's pciehp protocol (verified
/// against hw/pci/pcie.c):
///
/// - `device_del` doesn't detach — it pushes an Attention Button
///   (ABP) event and pends until the *guest* powers the slot off.
///   ABP with PDC clear and PDS set is therefore an eject request:
///   we write Slot Control powered-off (PCC=PWR_OFF, PIC=PWR_IND_OFF)
///   and QEMU completes the unplug synchronously, clearing PDS and
///   setting PDC.
/// - `device_add` sets PDS and fires PDC|ABP together — PDC present
///   means "presence changed, rescan", never an eject.
/// - An emptied slot stays powered off; we restore PCC=PWR_ON so
///   the next plug powers up cleanly (QEMU powers the secondary
///   bus from PCC).
/// - Status bits are RW1C; we clear ABP|PDC|CC whenever we write.
///   CC (command completed) fires after every control write, so it
///   is cleared opportunistically but never used as a trigger.
pub fn poll(kernel: &mut Kernel) {
    if ecam() == 0 {
        return; // no PCI on this boot
    }
    let cam = cam();
    // SAFETY: PORTS/NPORTS written during enumerate, stable here.
    let nports = unsafe { NPORTS };
    for p in 0..nports {
        // SAFETY: index < NPORTS.
        let (df, cap, bus) = unsafe {
            let port = &PORTS[p];
            (port.df, port.pcie_cap, port.secondary_bus)
        };
        let d = cam.read_word(df, cap + PCIE_SLTCTL_STA);
        let ctl = d as u16;
        let sta = (d >> 16) as u16;
        let abp = sta & SLTSTA_ABP != 0;
        let pdc = sta & SLTSTA_PDC != 0;
        let pds = sta & SLTSTA_PDS != 0;
        if !(abp || pdc) {
            continue;
        }

        // Attention without a presence change = unplug request.
        // Power the slot off; QEMU unplugs synchronously on this
        // write and raises PDC for us to consume next tick.
        let eject = abp && !pdc && pds;
        let mut new_ctl = ctl;
        if eject {
            new_ctl =
                (ctl & !(SLTCTL_PCC_MASK | SLTCTL_PIC_MASK)) | SLTCTL_PWR_OFF | SLTCTL_PIC_OFF;
            kernel.log(
                trellis_kernel::log::Level::Info,
                "pciehp: attention — powering slot off",
            );
        } else if pdc && !pds && ctl & SLTCTL_PCC_MASK == SLTCTL_PWR_OFF {
            // Emptied slot still powered off → power back on so the
            // next device_add comes up live.
            new_ctl = (ctl & !(SLTCTL_PCC_MASK | SLTCTL_PIC_MASK)) | SLTCTL_PWR_ON | SLTCTL_PIC_ON;
        }

        // One dword write: low half = control, high half = RW1C
        // clears for the event bits we just consumed.
        let clears = (sta & (SLTSTA_ABP | SLTSTA_PDC | SLTSTA_CC)) as u32;
        let mut camw = self::cam();
        camw.write_word(df, cap + PCIE_SLTCTL_STA, (new_ctl as u32) | (clears << 16));

        if pdc || eject {
            kernel.log(
                trellis_kernel::log::Level::Info,
                "pciehp: presence change — rescanning bus",
            );
            scan_port_children(kernel, p, bus);
        }
    }

    // Backstop: verify each tracked function still responds — covers
    // surprise-removal paths that skip slot status.
    // SAFETY: TRACKED stable during poll.
    unsafe {
        for i in 0..NTRACKED {
            let t = TRACKED[i];
            let bus = PORTS[t.port].secondary_bus;
            let df = DeviceFunction {
                bus,
                device: t.device,
                function: t.func,
            };
            let vendor = cam.read_word(df, PCI_VEN_DEV) as u16;
            let present = vendor != 0xFFFF && vendor != 0;
            let want = if present {
                PresenceState::Present
            } else {
                PresenceState::Absent
            };
            let differs = kernel
                .registry
                .get(t.res)
                .map(|r| r.presence != want)
                .unwrap_or(false);
            if differs {
                let _ = kernel.set_presence(t.res, want);
            }
        }
    }
}
