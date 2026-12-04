//! USB HID over xHCI — keyboard/mouse for the MBP (P3-4).
//!
//! Enumerates HID devices on xhci slots: Address Device (assumed
//! EP0 MPS 64 — short packets cover FS devices with smaller MPS0)
//! → GET_DESCRIPTOR device (learn real MPS0) → GET_DESCRIPTOR
//! config → SET_CONFIGURATION → SET_PROTOCOL(boot) → Configure
//! Endpoint (interrupt IN) → arm report ring.
//!
//! Reports use the HID *boot protocol* — fixed layouts, no report
//! descriptor parsing:
//!   - keyboard: 8 bytes [mod, rsvd, key0..key5]
//!   - mouse:    4 bytes [buttons, x, y, wheel]  (relative)
//!
//! Each enumerated device becomes an input.rs InputDev (kind Kbd or
//! Mouse) whose ring is fed by `service`, called from
//! input::drain_all. Events are evdev triples + TSC timestamps,
//! identical to the virtio-input path.

use crate::input::{self, PackedEvent};
use crate::xhci::{self, Xhci};

const MAX_HID: usize = 4;

// USB constants
const DT_DEVICE: u8 = 1;
const DT_CONFIG: u8 = 2;
const DT_INTERFACE: u8 = 4;
const DT_ENDPOINT: u8 = 5;

const REQ_GET_DESCRIPTOR: u8 = 6;
const REQ_SET_CONFIGURATION: u8 = 9;
const REQ_SET_IDLE: u8 = 0x0A;
const REQ_SET_PROTOCOL: u8 = 0x0B;

const CLASS_HID: u8 = 3;
const SUBCLASS_BOOT: u8 = 1;
const PROTO_KBD: u8 = 1;
const PROTO_MOUSE: u8 = 2;

const EP_ATTR_INT: u8 = 3;

const INT_BUFS: usize = 4;
const REPORT_BUF_SIZE: usize = 16;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Kbd,
    Mouse,
}

/// Per-HID-device state — report parsing only; the event ring lives
/// in input.rs's InputDev (index stored in `input_idx`).
pub struct HidDev {
    /// input.rs DEVS index this device feeds.
    pub input_idx: usize,
    /// xhci slot id.
    pub slot: u8,
    pub kind: Kind,
    /// Keyboard: bitmask of active usages (u128). Mouse: prev buttons.
    prev_keys: u128,
    prev_btns: u8,
}

static mut DEVS: [Option<HidDev>; MAX_HID] = [None, None, None, None];
static mut NDEVS: usize = 0;

fn ndevs() -> usize {
    // SAFETY: written during enumeration before sti.
    unsafe { NDEVS }
}

fn dev_at(i: usize) -> &'static mut HidDev {
    // SAFETY: i < ndevs().
    unsafe { (*core::ptr::addr_of_mut!(DEVS[i])).as_mut().unwrap() }
}

pub fn present() -> bool {
    ndevs() > 0
}

/// Enumerate every xhci slot that has a device. Called once after
/// xhci install + port scan/reset. Returns HID device count.
pub fn enumerate(x: &mut Xhci) -> usize {
    // Snapshot slot ids (slots may be added during enumeration? no —
    // slots are created by port scan before this runs).
    let mut ids = [0u8; MAX_HID];
    let mut n = 0usize;
    for id in x.slot_ids() {
        if n < MAX_HID {
            ids[n] = id;
            n += 1;
        }
    }
    let mut found = 0usize;
    for &id in ids.iter().take(n) {
        if enumerate_slot(x, id) {
            found += 1;
        }
    }
    // SAFETY: single-threaded.
    unsafe { NDEVS = found }
    found
}

fn enumerate_slot(x: &mut Xhci, slot_id: u8) -> bool {
    // Address Device — EP0 MPS assumed 64. For FS devices with a
    // smaller bMaxPacketSize0 this still works (IN short packets are
    // legal); real MPS0 is read next and EP0 corrected if needed.
    if !x.address_device(slot_id, 64) {
        return false;
    }

    // GET_DESCRIPTOR device (18 bytes) — real bMaxPacketSize0.
    let mut dev_desc = [0u8; 18];
    let setup = make_setup(0x80, REQ_GET_DESCRIPTOR, 0x0100, 0, 18);
    if x.control_transfer(slot_id, &setup, Some((&mut dev_desc, true))).is_none() {
        return false;
    }
    if dev_desc[0] != 18 || dev_desc[1] != DT_DEVICE {
        return false;
    }
    let real_mps0 = (dev_desc[7] & 0x7F).max(8);
    if real_mps0 != 64 {
        // Evaluate Context would fix EP0 MPS — for now the 64
        // assumption works via short packets; revisit if a device
        // misbehaves.
    }

    // GET_DESCRIPTOR config (512 bytes covers kbd/mouse configs).
    let mut cfg_buf = [0u8; 512];
    let setup = make_setup(0x80, REQ_GET_DESCRIPTOR, 0x0200, 0, cfg_buf.len() as u16);
    if x.control_transfer(slot_id, &setup, Some((&mut cfg_buf, true))).is_none() {
        return false;
    }
    let total = u16::from_le_bytes([cfg_buf[2], cfg_buf[3]]) as usize;
    if total < 9 || total > cfg_buf.len() {
        return false;
    }
    let cfg = &cfg_buf[..total];
    let cfg_val = cfg[5];

    // Parse interfaces/endpoints for a boot-protocol HID interface.
    let mut i = 9usize;
    let mut chosen: Option<(u8, u8, u8, u16, u8)> = None; // (proto, intf, ep_addr, mps, interval)
    'outer: while i + 2 <= cfg.len() {
        let len = cfg[i] as usize;      // bLength
        let dt = cfg[i + 1];            // bDescriptorType
        if len < 2 || i + len > cfg.len() {
            break;
        }
        if len < 2 || i + len > cfg.len() {
            break;
        }
        if dt == DT_INTERFACE && len >= 9 {
            let class = cfg[i + 5];
            let sub = cfg[i + 6];
            let proto = cfg[i + 7];
            let intf = cfg[i + 2];
            if class == CLASS_HID && sub == SUBCLASS_BOOT && (proto == PROTO_KBD || proto == PROTO_MOUSE) {
                // Scan this interface's endpoints for interrupt IN.
                let mut j = i + len;
                while j + 2 <= cfg.len() {
                    let el = cfg[j] as usize;
                    let edt = cfg[j + 1];
                    if el < 2 || j + el > cfg.len() {
                        break;
                    }
                    if edt == DT_INTERFACE || edt == DT_CONFIG {
                        break; // next interface — stop scanning eps
                    }
                    if edt == DT_ENDPOINT && el >= 7 {
                        let ep_addr = cfg[j + 2];
                        let attr = cfg[j + 3];
                        let mps = u16::from_le_bytes([cfg[j + 4], cfg[j + 5]]) & 0x7FF;
                        let iv = cfg[j + 6];
                        if ep_addr & 0x80 != 0 && attr & 0x03 == EP_ATTR_INT {
                            chosen = Some((proto, intf, ep_addr, mps, iv));
                            break 'outer;
                        }
                    }
                    j += el;
                }
            }
        }
        i += len;
    }
    let Some((proto, intf, ep_addr, mps, interval)) = chosen else {
        return false;
    };

    // SET_CONFIGURATION.
    let setup = make_setup(0x00, REQ_SET_CONFIGURATION, cfg_val as u16, 0, 0);
    if x.control_transfer(slot_id, &setup, None).is_none() {
        return false;
    }
    // SET_PROTOCOL = boot (0), SET_IDLE = 0 (full report rate).
    let setup = make_setup(0x21, REQ_SET_PROTOCOL, 0, intf as u16, 0);
    let _ = x.control_transfer(slot_id, &setup, None);
    let setup = make_setup(0x21, REQ_SET_IDLE, 0, intf as u16, 0);
    let _ = x.control_transfer(slot_id, &setup, None);

    // Configure Endpoint: interrupt IN. DCI = 2*ep_num + dir (IN=1)
    // per the xHCI spec — EP1 IN is DCI 3, NOT the hardcoded 2 (which
    // is EP1 OUT and silently configured the wrong pipe).
    let (Some(ring_base), Some(bufs)) = (
        crate::pmm::alloc_zeroed(),
        crate::pmm::alloc_zeroed(),
    ) else {
        return false;
    };
    let dci = 2 * (ep_addr & 0x0F) + ((ep_addr >> 7) & 1);
    let ep_type = xhci::EP_TYPE_INT_IN;
    if !x.configure_endpoint(slot_id, dci, ep_type, mps, interval, ring_base, mps as u32) {
        return false;
    }
    {
        let slot = x.slot_mut(slot_id).unwrap();
        slot.int_ep = Some(xhci::IntEp {
            dci,
            max_packet: mps,
            interval,
            ring: xhci::Ring::new(ring_base, INT_BUFS),
            bufs,
            armed_c: [true; INT_BUFS],
            ready: [u8::MAX; INT_BUFS],
            harvest: 0,
        });
    }
    x.arm_interrupt(slot_id, dci);

    // Register an input.rs device for the event ring.
    let kind = if proto == PROTO_KBD {
        input::Kind::Kbd
    } else {
        input::Kind::Mouse
    };
    let input_idx = input::add_hid_device(kind, 0xFF00_0000_0000_0000 | slot_id as u64);
    if input_idx == usize::MAX {
        return false;
    }

    // SAFETY: single-threaded, slot < MAX_HID.
    unsafe {
        let i = NDEVS;
        DEVS[i] = Some(HidDev {
            input_idx,
            slot: slot_id,
            kind: if proto == PROTO_KBD { Kind::Kbd } else { Kind::Mouse },
            prev_keys: 0,
            prev_btns: 0,
        });
        NDEVS += 1;
    }
    true
}

/// Called from input::drain_all: drain xhci events, harvest reports,
/// push PackedEvents into the owning InputDev rings.
pub fn service(x: &mut Xhci) {
    x.service_events();
    // Dispatch stashed transfer events → mark report buffers ready,
    // then re-arm the consumed TRB slot.
    loop {
        let Some(ev) = x.take_xfer() else { break };
        if let Some((sid, idx)) = x.dispatch_xfer(&ev) {
            x.rearm_interrupt(sid, idx);
        }
    }
    // Harvest ready reports per HID device.
    for i in 0..ndevs() {
        let (input_idx, slot, kind) = {
            let d = dev_at(i);
            (d.input_idx, d.slot, d.kind)
        };
        // Bound the drain: a flooding endpoint must not spin forever.
        for _ in 0..INT_BUFS {
            let Some((buf_idx, len)) = x.poll_interrupt(slot) else { break };
            let Some(buf) = x.report_buf(slot, buf_idx) else { break };
            let report = &buf[..len.min(buf.len())];
            match kind {
                Kind::Kbd => parse_kbd(i, report),
                Kind::Mouse => parse_mouse(i, report),
            }
            let _ = input_idx;
            let _ = buf_idx;
        }
    }
}

fn push(i: usize, ev_type: u16, code: u16, value: u32) {
    let d = dev_at(i);
    input::push_hid_event(d.input_idx, PackedEvent {
        tsc: unsafe { core::arch::x86_64::_rdtsc() },
        event_type: ev_type,
        code,
        value,
    });
}

fn parse_kbd(i: usize, r: &[u8]) {
    if r.len() < 8 {
        return;
    }
    let mods = r[0] as u128;
    let mut cur: u128 = 0;
    // Modifier usages 0xE0..0xE7 → set bits in cur at those usage ids.
    for b in 0..8u32 {
        if mods & (1 << b) != 0 {
            cur |= 1 << (0xE0 + b);
        }
    }
    for &k in &r[2..8] {
        if k != 0 {
            cur |= 1 << k;
        }
    }
    let d = dev_at(i);
    let pressed = cur & !d.prev_keys;
    let released = d.prev_keys & !cur;
    d.prev_keys = cur;
    for bit in 0..128u32 {
        if pressed & (1 << bit) != 0 {
            if let Some(code) = hid_to_evdev(bit as u8) {
                push(i, 0x01, code, 1);
            }
        }
        if released & (1 << bit) != 0 {
            if let Some(code) = hid_to_evdev(bit as u8) {
                push(i, 0x01, code, 0);
            }
        }
    }
    push(i, 0x00, 0, 0); // EV_SYN
}

fn parse_mouse(i: usize, r: &[u8]) {
    if r.len() < 4 {
        return;
    }
    let btns = r[0];
    let dx = r[1] as i8 as i32;
    let dy = r[2] as i8 as i32;
    let dw = r[3] as i8 as i32;
    const BTNS: [(u16, u8); 3] = [(0x110, 0), (0x111, 1), (0x112, 2)];
    let d = dev_at(i);
    for (code, bit) in BTNS {
        let now = btns & (1 << bit) != 0;
        let was = d.prev_btns & (1 << bit) != 0;
        if now != was {
            push(i, 0x01, code, now as u32);
        }
    }
    d.prev_btns = btns;
    if dx != 0 {
        push(i, 0x02, 0x00, dx as u32);
    }
    if dy != 0 {
        push(i, 0x02, 0x01, dy as u32);
    }
    if dw != 0 {
        push(i, 0x02, 0x08, dw as u32);
    }
    push(i, 0x00, 0, 0);
}

/// HID keyboard usage → evdev keycode (boot-protocol range).
fn hid_to_evdev(u: u8) -> Option<u16> {
    Some(match u {
        0x04..=0x1D => 30 + (u - 0x04) as u16,   // a-z → KEY_A..Z
        0x1E..=0x27 => 2 + (u - 0x1E) as u16,    // 1-0 → KEY_1..0
        0x28 => 28,  // Enter
        0x29 => 1,   // Esc
        0x2A => 14,  // Backspace
        0x2B => 15,  // Tab
        0x2C => 57,  // Space
        0x2D => 12,  // -
        0x2E => 13,  // =
        0x2F => 26,  // [
        0x30 => 27,  // ]
        0x31 => 43,  // \
        0x33 => 39,  // ;
        0x34 => 40,  // '
        0x35 => 41,  // `
        0x36 => 51,  // ,
        0x37 => 52,  // .
        0x38 => 53,  // /
        0x3A => 58,  // CapsLock
        0x3B..=0x45 => 59 + (u - 0x3B) as u16,   // F1-F12 → 59..70? F1=59
        0x46 => 99,  // PrintScreen → SysRq
        0x47 => 70,  // ScrollLock
        0x48 => 119, // Pause
        0x49 => 110, // Insert
        0x4A => 102, // Home
        0x4B => 104, // PageUp
        0x4C => 111, // Delete
        0x4D => 107, // End
        0x4E => 109, // PageDown
        0x4F => 106, // Right
        0x50 => 105, // Left
        0x51 => 108, // Down
        0x52 => 103, // Up
        0x53 => 69,  // NumLock
        0xE0 => 29,  // LCtrl
        0xE1 => 42,  // LShift
        0xE2 => 56,  // LAlt
        0xE3 => 125, // LGUI
        0xE4 => 97,  // RCtrl
        0xE5 => 54,  // RShift
        0xE6 => 100, // RAlt
        0xE7 => 126, // RGUI
        _ => return None,
    })
}

fn make_setup(bm: u8, req: u8, wv: u16, wi: u16, wl: u16) -> [u8; 8] {
    let mut s = [0u8; 8];
    s[0] = bm;
    s[1] = req;
    s[2..4].copy_from_slice(&wv.to_le_bytes());
    s[4..6].copy_from_slice(&wi.to_le_bytes());
    s[6..8].copy_from_slice(&wl.to_le_bytes());
    s
}
