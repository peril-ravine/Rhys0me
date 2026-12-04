//! virtio-input devices — keyboard + pointing devices (P3-1, ADR
//! 0006).
//!
//! QEMU's `virtio-keyboard-pci` / `virtio-tablet-pci` are probed over
//! the same `PciTransport` path as blk/net. Each becomes a named
//! `Device` resource (`kbd0`, `mouse0`, …) whose events land in a
//! kernel-side ring after the APIC IRQ acknowledges the device ISR.
//!
//! Interrupt discipline (the project's first IRQ path):
//!   - IRQ gate (vector 0x30) → `irq_dispatch` runs with IF=0 (interrupt
//!     gate). It calls `ack_interrupt` on every device — a single ISR
//!     status MMIO read that deasserts the level-triggered INTx line —
//!     sets NEEDS_DRAIN, and EOIs. It never touches virtqueue state.
//!   - `drain_all` runs in thread context (input syscalls + kernel
//!     idle loop) and does the `pop_pending_event` queue work, so no
//!     queue state is ever mutated re-entrantly.
//!   - Events are timestamped with the raw TSC (no Clock resource on
//!     x86-64 yet; HPET/RTC is a later milestone).
//!
//! Ring overflow drops the OLDEST event and sets `overflow` — honest
//! degradation per ADR 0006, never silent corruption.

use crate::x86_hal::X86Hal;
use resource_core::{
    Capability, CapabilitySet, PresenceState, ResourceId, ResourceType, TrustLevel,
};
use trellis_kernel::Kernel;
use virtio_drivers::device::input::{InputEvent, VirtIOInput};
use virtio_drivers::transport::pci::bus::{Cam, ConfigurationAccess, MmioCam, PciRoot};
use virtio_drivers::transport::pci::virtio_device_type;
use virtio_drivers::transport::pci::PciTransport;
use virtio_drivers::transport::DeviceType;

const MAX_DEVS: usize = 4;
/// Events per device ring — 64 × 16 B = 1 KiB each.
pub const RING_CAP: usize = 64;

// evdev event types used for capability classification.
const EV_KEY: u8 = 0x01;
const EV_REL: u8 = 0x02;
const EV_ABS: u8 = 0x03;

/// What kind of input device this is — drives the catalog name.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Kbd,
    Mouse,
    Other,
}

/// Packed event handed to ring 3: TSC timestamp + evdev triple.
/// Must stay layout-identical to user-demo's copy — 16 bytes.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PackedEvent {
    pub tsc: u64,
    pub event_type: u16,
    pub code: u16,
    pub value: u32,
}

pub struct InputDev {
    kind: Kind,
    /// Registry resource for this device (INVALID until registered).
    res: ResourceId,
    /// PCI interrupt LINE (ISA IRQ) — converted to a GSI via MADT.
    irq_line: u8,
    /// Packed hw_id for pci::enumerate dedupe / claimed list.
    hw_id: u64,
    dev: Option<VirtIOInput<X86Hal, PciTransport>>,
    ring: [PackedEvent; RING_CAP],
    head: usize,
    tail: usize,
    /// Set when the ring overflowed — reader can observe the loss.
    pub overflow: bool,
}

impl InputDev {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            res: ResourceId::INVALID,
            irq_line: 0,
            hw_id: 0,
            dev: None,
            ring: [PackedEvent {
                tsc: 0,
                event_type: 0,
                code: 0,
                value: 0,
            }; RING_CAP],
            head: 0,
            tail: 0,
            overflow: false,
        }
    }

    fn len(&self) -> usize {
        (self.head.wrapping_sub(self.tail)) % RING_CAP
    }

    fn push(&mut self, ev: InputEvent) {
        if self.len() == RING_CAP - 1 {
            // Full: drop oldest, flag the loss.
            self.tail = (self.tail + 1) % RING_CAP;
            self.overflow = true;
        }
        // SAFETY: rdtsc is always available on x86-64.
        let tsc = unsafe { core::arch::x86_64::_rdtsc() };
        self.ring[self.head] = PackedEvent {
            tsc,
            event_type: ev.event_type,
            code: ev.code,
            value: ev.value,
        };
        self.head = (self.head + 1) % RING_CAP;
    }

    fn push_packed(&mut self, ev: PackedEvent) {
        if self.len() == RING_CAP - 1 {
            self.tail = (self.tail + 1) % RING_CAP;
            self.overflow = true;
        }
        self.ring[self.head] = ev;
        self.head = (self.head + 1) % RING_CAP;
    }

    /// Pop up to `out.len()` events; returns count written.
    fn read(&mut self, out: &mut [PackedEvent]) -> usize {
        let n = self.len().min(out.len());
        for slot in out.iter_mut().take(n) {
            *slot = self.ring[self.tail];
            self.tail = (self.tail + 1) % RING_CAP;
        }
        n
    }
}

static mut DEVS: [Option<InputDev>; MAX_DEVS] = [None, None, None, None];
static mut NDEVS: usize = 0;
/// Set by irq_dispatch; cleared by drain_all. Atomic because the IRQ
/// gate and thread code genuinely race on it.
static NEEDS_DRAIN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn ndevs() -> usize {
    // SAFETY: written once during probe before interrupts enable.
    unsafe { NDEVS }
}

fn dev_at(i: usize) -> &'static mut InputDev {
    // SAFETY: i < ndevs() — slots below NDEVS were initialized during
    // probe; single-threaded access (IRQ path only reads `dev`'s ISR,
    // never the ring).
    unsafe { (*core::ptr::addr_of_mut!(DEVS[i])).as_mut().unwrap() }
}

/// Probe PCI for virtio-input functions. Devices land in `DEVS`;
/// their hw_ids must be passed to `pci::enumerate` as claimed so the
/// generic Device pass doesn't double-register them.
///
/// # Safety
/// `ecam_base` must point at a valid firmware-assigned ECAM region —
/// same contract as `pci_blk::probe`.
pub unsafe fn probe(ecam_base: u64) -> usize {
    // Two MmioCam handles — each is a thin pointer wrapper, so a
    // second one costs nothing and avoids the move into PciRoot
    // (same trick pci.rs uses for config writes).
    // SAFETY: caller guarantees a valid ECAM window; identity-mapped.
    let mut root = PciRoot::new(unsafe { MmioCam::new(ecam_base as *mut u8, Cam::Ecam) });
    // SAFETY: same ECAM window, second handle for raw config reads.
    let cam = unsafe { MmioCam::new(ecam_base as *mut u8, Cam::Ecam) };
    let mut found = 0usize;

    for bus in crate::pci::bus_range() {
        for (df, info) in root.enumerate_bus(bus) {
            if found >= MAX_DEVS {
                break;
            }
            // Classify from config space BEFORE building a transport:
            // PciTransport::drop RESETS the device, so touching the
            // already-initialized blk/net functions would kill them
            // mid-boot (learned the hard way — restore_snapshot spun
            // forever on a reset queue).
            if virtio_device_type(&info) != Some(DeviceType::Input) {
                continue;
            }
            crate::pci::map_bars(&mut root, df);
            let Ok(transport) = PciTransport::new::<X86Hal, _>(&mut root, df) else {
                continue;
            };
            let Ok(mut input) = VirtIOInput::new(transport) else {
                continue;
            };
            let kind = classify(&mut input);
            // Interrupt Line @ config 0x3C (low byte; pin is 0x3D).
            let irq_line = (cam.read_word(df, 0x3C) & 0xFF) as u8;
            // Clear PCI Interrupt Disable (command reg bit 10) so the
            // device can actually assert INTx — firmware leaves it
            // set on devices it doesn't own. Fresh handle: MmioCam
            // isn't Copy and write_word needs &mut.
            // SAFETY: same ECAM window.
            let mut wcam = unsafe { MmioCam::new(ecam_base as *mut u8, Cam::Ecam) };
            let cmd = wcam.read_word(df, 0x04);
            wcam.write_word(df, 0x04, cmd & !0x400);
            let hid = crate::pci::hw_id_for(df).unwrap_or(0);

            // SAFETY: single-threaded probe, before sti.
            unsafe {
                let idx = NDEVS;
                DEVS[idx] = Some({
                    let mut d = InputDev::new(kind);
                    d.hw_id = hid;
                    d.irq_line = irq_line;
                    d.dev = Some(input);
                    d
                });
                NDEVS += 1;
            }
            found += 1;
        }
    }
    ndevs()
}

/// Classify by evdev capability. Pointing axes FIRST — tablets have
/// EV_KEY too (their buttons), so checking keys first would mislabel
/// every tablet as a keyboard. Keyboard = EV_KEY only; mouse/tablet
/// = EV_REL or EV_ABS (+ optional EV_KEY).
fn classify(input: &mut VirtIOInput<X86Hal, PciTransport>) -> Kind {
    let mut has = |t: u8| -> bool {
        input
            .ev_bits(t)
            .map(|b| b.iter().any(|&x| x != 0))
            .unwrap_or(false)
    };
    if has(EV_REL) || has(EV_ABS) {
        Kind::Mouse
    } else if has(EV_KEY) {
        Kind::Kbd
    } else {
        Kind::Other
    }
}

/// hw_id of probed device `i` — for the pci::enumerate claimed list.
pub fn hid_at(i: usize) -> u64 {
    dev_at(i).hw_id
}

/// Unique GSIs the probed devices assert, via MADT IRQ→GSI mapping.
/// Fills `out`, returns the count.
pub fn needed_gsis(madt: &crate::acpi::MadtInfo, out: &mut [u32]) -> usize {
    let mut n = 0usize;
    for i in 0..ndevs() {
        let g = madt.gsi_for_irq(dev_at(i).irq_line);
        if n < out.len() && !out[..n].contains(&g) {
            out[n] = g;
            n += 1;
        }
    }
    n
}

/// IRQ gate entry (vector 0x30): ack every device's ISR so the INTx
/// line deasserts, flag the drain, EOI. NEVER touches queues —
/// thread context owns all VirtQueue state.
pub fn irq_dispatch() {
    for i in 0..ndevs() {
        let d = dev_at(i);
        if let Some(dev) = d.dev.as_mut() {
            let st = dev.ack_interrupt();
            if st.contains(virtio_drivers::transport::InterruptStatus::QUEUE_INTERRUPT) {
                NEEDS_DRAIN.store(true, core::sync::atomic::Ordering::SeqCst);
            }
        }
    }
    crate::apic::eoi();
}

/// Pop pending virtqueue events into each device's ring. Thread
/// context only — input syscalls and the kernel idle loop.
pub fn drain_all() {
    NEEDS_DRAIN.store(false, core::sync::atomic::Ordering::SeqCst);
    // USB HID devices (xhci) feed the same rings via hid::service.
    if crate::hid::present() && crate::xhci::present() {
        crate::hid::service(crate::xhci::xhci());
    }
    // Batch-pop: borrow `dev` and `ring` fields in separate scopes so
    // the borrow checker sees them as disjoint.
    let mut evs = [InputEvent::default(); 8];
    for i in 0..ndevs() {
        let d = dev_at(i);
        loop {
            let n = {
                let Some(dev) = d.dev.as_mut() else { break };
                let mut n = 0usize;
                while n < evs.len() {
                    match dev.pop_pending_event() {
                        Some(e) => {
                            evs[n] = e;
                            n += 1;
                        }
                        None => break,
                    }
                }
                n
            };
            if n == 0 {
                break;
            }
            for e in &evs[..n] {
                d.push(*e);
            }
        }
    }
}

/// Find a device slot by registry ResourceId.
fn find_by_res(id: ResourceId) -> Option<usize> {
    (0..ndevs()).find(|&i| dev_at(i).res == id)
}

/// input_poll(resource_id) → pending event count after a fresh
/// drain; u64::MAX on unknown id.
pub fn poll(id: ResourceId) -> u64 {
    let Some(i) = find_by_res(id) else {
        return u64::MAX;
    };
    drain_all();
    dev_at(i).len() as u64
}

/// input_read(resource_id, buf, len_bytes) → packed events copied
/// into the user buffer; count written, u64::MAX on bad id/buffer.
/// `len_bytes` is rounded down to whole PackedEvents.
pub fn read(id: ResourceId, buf: u64, len: u64) -> u64 {
    let Some(i) = find_by_res(id) else {
        return u64::MAX;
    };
    drain_all();
    let max = (len as usize) / core::mem::size_of::<PackedEvent>();
    if max == 0 {
        return 0;
    }
    let bytes = max * core::mem::size_of::<PackedEvent>();
    if !crate::user::ptr_ok(buf, bytes as u64) {
        return u64::MAX;
    }
    // SAFETY: ptr_ok verified [buf, buf+bytes) lies in U/S pages;
    // PackedEvent alignment (8) is satisfied — user buffers come from
    // aligned statics.
    let out = unsafe { core::slice::from_raw_parts_mut(buf as *mut PackedEvent, max) };
    dev_at(i).read(out) as u64
}

/// Register a USB HID device as an InputDev with no virtio backend —
/// its ring is fed by hid::service. Returns the DEVS index or
/// usize::MAX when full.
pub fn add_hid_device(kind: Kind, hw_id: u64) -> usize {
    // SAFETY: single-threaded probe phase.
    unsafe {
        let i = NDEVS;
        if i >= MAX_DEVS {
            return usize::MAX;
        }
        DEVS[i] = Some({
            let mut d = InputDev::new(kind);
            d.hw_id = hw_id;
            d
        });
        NDEVS += 1;
        i
    }
}

/// Push a packed event into a device's ring (HID path).
pub fn push_hid_event(idx: usize, ev: PackedEvent) {
    if idx < ndevs() {
        dev_at(idx).push_packed(ev);
    }
}

/// Register probed devices as named resources (kbd0/mouse0/inputN
/// by capability + order) and grant every process Read — input
/// events are capability-checked like everything else.
pub fn register_resources(kernel: &mut Kernel, pids: &[ResourceId]) {
    let (mut nk, mut nm, mut no) = (0usize, 0usize, 0usize);
    for i in 0..ndevs() {
        let d = dev_at(i);
        // hw_id dedupe: a restored record for this function already
        // exists — reuse its ResourceId so grants/trust survive.
        let res = match kernel.registry.find_by_hw_id(d.hw_id) {
            Some(id) => id,
            None => {
                match kernel.register_hw(
                    ResourceType::Device,
                    CapabilitySet::EMPTY.with(Capability::Read),
                    TrustLevel::Nominal,
                    PresenceState::Present,
                    ResourceId::INVALID,
                    d.hw_id,
                ) {
                    Ok(id) => id,
                    Err(_) => continue,
                }
            }
        };
        d.res = res;
        let (prefix, n) = match d.kind {
            Kind::Kbd => ("kbd", {
                let n = nk;
                nk += 1;
                n
            }),
            Kind::Mouse => ("mouse", {
                let n = nm;
                nm += 1;
                n
            }),
            Kind::Other => ("input", {
                let n = no;
                no += 1;
                n
            }),
        };
        // MAX_DEVS=4 → single-digit suffix always; build on stack, no alloc.
        let mut nb = [0u8; 16];
        nb[..prefix.len()].copy_from_slice(prefix.as_bytes());
        nb[prefix.len()] = b'0' + n as u8;
        if let Ok(s) = core::str::from_utf8(&nb[..prefix.len() + 1]) {
            let _ = kernel.set_name(res, s);
        }
        for &pid in pids {
            if pid.is_valid() {
                // Grant dedupe: on snapshot-restore boots the grant
                // already survived — re-granting would leak a slot
                // per boot (MAX_GRANTS=64).
                if kernel.authorize(pid, res, Capability::Read).is_ok() {
                    continue;
                }
                let _ = kernel.grant(
                    ResourceId::INVALID,
                    pid,
                    res,
                    CapabilitySet::EMPTY.with(Capability::Read),
                );
            }
        }
    }
    kernel.log_fmt(
        trellis_kernel::log::Level::Info,
        format_args!("input: {} devices registered", ndevs()),
    );
}
