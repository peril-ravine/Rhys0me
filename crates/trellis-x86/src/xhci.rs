//! xHCI (USB 3.0) host controller — the MBP's real USB path (P3-4).
//!
//! The 2013 MBP's internal keyboard/trackpad are USB HID devices on
//! Intel Panther Point xHCI. QEMU verifies the same driver with
//! `qemu-xhci` + `usb-kbd`/`usb-mouse`.
//!
//! Scope (deliberately minimal, poll-driven):
//!   - PCI probe for class 0x0C/0x03/0x30, BAR0 MMIO
//!   - BIOS handoff via USBLEGSUP, halt, HCRST, capability decode
//!   - DCBAA + scratchpad (if required) + command/event rings
//!   - Enable Slot / Address Device / Configure Endpoint commands
//!   - EP0 control transfers (setup/data/status TRB stages)
//!   - Interrupt-IN polling for HID reports — NO IRQs; the event
//!     ring is drained in thread context, same discipline as
//!     input::drain_all
//!   - USB 2.0 protocol ports only (HID kbd/mouse are USB2)
//!
//! All DMA structures are pmm pages — identity-mapped, physical ==
//! virtual, so TRB/context pointers are just the pmm addresses.

use virtio_drivers::transport::pci::bus::{Cam, MmioCam, PciRoot};

use crate::{paging, pmm};

// ---- PCI class -----------------------------------------------------
const CLASS_SERIAL: u8 = 0x0C;
const SUB_USB: u8 = 0x03;
const PROG_XHCI: u8 = 0x30;

// ---- Capability registers (BAR0 + 0) --------------------------------
const CAP_CAPLENGTH: usize = 0x00; // u8
const CAP_HCIVERSION: usize = 0x02; // u16
const CAP_HCSPARAMS1: usize = 0x04; // u32
const CAP_HCSPARAMS2: usize = 0x08; // u32
const CAP_HCCPARAMS1: usize = 0x10; // u32
const CAP_DBOFF: usize = 0x14; // u32
const CAP_RTSOFF: usize = 0x18; // u32

const fn hcs_max_slots(p: u32) -> usize {
    (p & 0xFF) as usize
}
const fn hcs_max_ports(p: u32) -> usize {
    ((p >> 24) & 0xFF) as usize
}

// HCSPARAMS2: Max Scratchpad Buffers = (bits25:21 << 5) | bits31:27
fn hcs2_scratchpads(p: u32) -> usize {
    ((((p >> 21) & 0x1F) as usize) << 5) | (((p >> 27) & 0x1F) as usize)
}

const HCC_CSZ: u32 = 1 << 2; // 0 = 32B contexts, 1 = 64B
const fn hcc_xecp(p: u32) -> usize {
    ((p >> 16) & 0xFFFF) as usize
}

// ---- Operational registers (BAR0 + CAPLENGTH) ------------------------
const OP_USBCMD: usize = 0x00;
const OP_USBSTS: usize = 0x04;
const OP_PAGESIZE: usize = 0x08;
const OP_CRCR: usize = 0x18; // u64
const OP_DCBAAP: usize = 0x30; // u64
const OP_CONFIG: usize = 0x38;
const OP_PORTSC: usize = 0x400; // + 0x10 * port_index (0-based)

const USBCMD_RS: u32 = 1 << 0;
const USBCMD_HCRST: u32 = 1 << 1;
const USBCMD_INTE: u32 = 1 << 2;
const USBSTS_HCH: u32 = 1 << 0;
const USBSTS_CNR: u32 = 1 << 11;

// PORTSC bits
const PORTSC_CCS: u32 = 1 << 0;
const PORTSC_PED: u32 = 1 << 1;
const PORTSC_PR: u32 = 1 << 4;
const PORTSC_PP: u32 = 1 << 9;
const fn portsc_speed(p: u32) -> u32 {
    (p >> 10) & 0xF
}
const PORTSC_CSC: u32 = 1 << 17;
const PORTSC_PEC: u32 = 1 << 18;
const PORTSC_WRC: u32 = 1 << 19;
const PORTSC_OCC: u32 = 1 << 20;
const PORTSC_PRC: u32 = 1 << 21;
const PORTSC_PLC: u32 = 1 << 22;
const PORTSC_CEC: u32 = 1 << 23;
const PORTSC_CHANGES: u32 = PORTSC_CSC
    | PORTSC_PEC
    | PORTSC_WRC
    | PORTSC_OCC
    | PORTSC_PRC
    | PORTSC_PLC
    | PORTSC_CEC;
// Bits that must never be written as 1 accidentally: PED (write-1
// disables), PR/WPR (write-1 resets), LWS (bit 16 — writing 1 while
// set turns PLS into a link-state write), RsvdZ bits 2 and 29:28.
const PORTSC_LWS: u32 = 1 << 16;
const PORTSC_WPR: u32 = 1 << 31;
const PORTSC_DANGEROUS: u32 = PORTSC_PED
    | PORTSC_PR
    | PORTSC_LWS
    | PORTSC_WPR
    | PORTSC_CHANGES
    | (3 << 28)
    | (1 << 2);

// Speed encoding (PORTSC / Slot Context): 1=FS, 2=LS, 3=HS.
const SPEED_FS: u32 = 1;
const SPEED_LS: u32 = 2;
const SPEED_HS: u32 = 3;

// ---- Runtime registers (BAR0 + RTSOFF) --------------------------------
const RT_IR0: usize = 0x20; // interrupter 0
const IR_IMAN: usize = 0x00;
const IR_ERSTSZ: usize = 0x08;
const IR_ERSTBA: usize = 0x10; // u64
const IR_ERDP: usize = 0x18; // u64

const IMAN_IE: u32 = 1 << 1;

// ---- TRB types ---------------------------------------------------------
const TRB_NORMAL: u32 = 1;
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_LINK: u32 = 6;
const TRB_CMD_ENABLE_SLOT: u32 = 9;
const TRB_CMD_ADDR_DEV: u32 = 11;
const TRB_CMD_CONFIG_EP: u32 = 12;
const TRB_CMD_EVAL_CTX: u32 = 13;
const TRB_CMD_NOOP: u32 = 23;
const TRB_EVT_TRANSFER: u32 = 32;
const TRB_EVT_CMD_COMPLETE: u32 = 33;
const TRB_EVT_PORTSC: u32 = 34;
const TRB_EVT_HC: u32 = 37;

// TRB control bits (DW3)
const TRB_CYCLE: u32 = 1 << 0;
const TRB_ISP: u32 = 1 << 2;
const TRB_CHAIN: u32 = 1 << 4;
const TRB_IOC: u32 = 1 << 5;
const TRB_IDT: u32 = 1 << 6;
const TRB_TYPE_SHIFT: u32 = 10;
const TRB_TYPE_MASK: u32 = 0x3F << TRB_TYPE_SHIFT;
const TRB_SLOT_ID_SHIFT: u32 = 24;
const TRB_DCI_SHIFT: u32 = 16;

// Setup TRB TRT field (DW3 bits 17:16)
const SETUP_TRT_NO_DATA: u32 = 0;
const SETUP_TRT_OUT: u32 = 2;
const SETUP_TRT_IN: u32 = 3;

// Endpoint types (Endpoint Context DW1 bits 5:3)
const EP_TYPE_CTRL: u32 = 4;
const EP_TYPE_BULK_IN: u32 = 6;
pub const EP_TYPE_INT_IN: u32 = 7;

// Completion codes
const CC_SUCCESS: u32 = 1;

const PAGE: usize = 0x1000;
const MAX_SLOTS: usize = 8;
/// Command ring data slots (+1 link TRB).
const CMD_TRBS: usize = 32;
/// Event ring TRBs in the single segment.
const EVT_TRBS: usize = 256;
/// EP0 transfer ring data slots per slot (+1 link).
const EP0_TRBS: usize = 16;
/// Interrupt transfer ring data slots per endpoint (+1 link).
/// Report buffers per interrupt endpoint.
const INT_BUFS: usize = 4;
const REPORT_BUF_SIZE: usize = 16;
/// Pending transfer events stash (drained by service_events callers).
const PENDING_XFER: usize = 16;

const TIMEOUT: u32 = 50_000_000;

#[inline]
unsafe fn rd8(a: usize) -> u8 {
    unsafe { (a as *const u8).read_volatile() }
}
#[inline]
unsafe fn rd16(a: usize) -> u16 {
    unsafe { (a as *const u16).read_volatile() }
}
#[inline]
unsafe fn rd32(a: usize) -> u32 {
    unsafe { (a as *const u32).read_volatile() }
}
#[inline]
unsafe fn rd64(a: usize) -> u64 {
    unsafe { (a as *const u64).read_volatile() }
}
#[inline]
unsafe fn wr8(a: usize, v: u8) {
    unsafe { (a as *mut u8).write_volatile(v) }
}
#[inline]
unsafe fn wr16(a: usize, v: u16) {
    unsafe { (a as *mut u16).write_volatile(v) }
}
#[inline]
unsafe fn wr32(a: usize, v: u32) {
    unsafe { (a as *mut u32).write_volatile(v) }
}
#[inline]
unsafe fn wr64(a: usize, v: u64) {
    unsafe { (a as *mut u64).write_volatile(v) }
}

#[inline]
fn delay(spins: u32) {
    for _ in 0..spins {
        core::hint::spin_loop();
    }
}

/// A 16-byte TRB.
#[derive(Clone, Copy)]
#[repr(C)]
struct Trb {
    d: [u32; 4],
}

impl Trb {
    #[inline]
    fn trb_type(&self) -> u32 {
        (self.d[3] & TRB_TYPE_MASK) >> TRB_TYPE_SHIFT
    }
    #[inline]
    fn ptr(&self) -> u64 {
        (self.d[1] as u64) << 32 | self.d[0] as u64
    }
    #[inline]
    fn slot_id(&self) -> u8 {
        (self.d[3] >> TRB_SLOT_ID_SHIFT) as u8
    }
    #[inline]
    fn dci(&self) -> u8 {
        ((self.d[3] >> TRB_DCI_SHIFT) & 0x1F) as u8
    }
    #[inline]
    fn completion_code(&self) -> u32 {
        self.d[2] >> 24
    }
    #[inline]
    fn residual(&self) -> u32 {
        self.d[2] & 0x00FF_FFFF
    }

    /// Normal TRB (interrupt/bulk data).
    fn normal(buf: u64, len: u32, ioc: bool, isp: bool, cycle: bool) -> Self {
        Self {
            d: [
                buf as u32,
                (buf >> 32) as u32,
                len,
                trb_type(TRB_NORMAL)
                    | if ioc { TRB_IOC } else { 0 }
                    | if isp { TRB_ISP } else { 0 }
                    | if cycle { TRB_CYCLE } else { 0 },
            ],
        }
    }

    /// Setup Stage TRB — 8-byte setup packet as immediate data (DW0/1).
    /// `trt`: 0 = no data stage, 2 = OUT data, 3 = IN data.
    fn setup(
        bm_request_type: u8,
        b_request: u8,
        w_value: u16,
        w_index: u16,
        w_length: u16,
        trt: u32,
        cycle: bool,
    ) -> Self {
        Self {
            d: [
                bm_request_type as u32
                    | (b_request as u32) << 8
                    | (w_value as u32) << 16,
                w_index as u32 | (w_length as u32) << 16,
                8,
                trb_type(TRB_SETUP)
                    | TRB_IDT
                    | (trt << 16)
                    | if cycle { TRB_CYCLE } else { 0 },
            ],
        }
    }

    /// Data Stage TRB — DIR bit (DW3 bit 16): 1 = IN.
    fn data(buf: u64, len: u32, dir_in: bool, cycle: bool) -> Self {
        Self {
            d: [
                buf as u32,
                (buf >> 32) as u32,
                len,
                trb_type(TRB_DATA)
                    | if dir_in { 1 << 16 } else { 0 }
                    | if cycle { TRB_CYCLE } else { 0 },
            ],
        }
    }

    /// Status Stage TRB — DIR = opposite of data stage (IN if no data).
    /// IOC: this is where a control transfer completes.
    fn status(dir_in: bool, cycle: bool) -> Self {
        Self {
            d: [
                0,
                0,
                0,
                trb_type(TRB_STATUS)
                    | if dir_in { 1 << 16 } else { 0 }
                    | TRB_IOC
                    | if cycle { TRB_CYCLE } else { 0 },
            ],
        }
    }

    /// Link TRB — wraps the ring. `tc` = Toggle Cycle for the xHC.
    fn link(next: u64, tc: bool, cycle: bool) -> Self {
        Self {
            d: [
                next as u32,
                (next >> 32) as u32,
                0,
                trb_type(TRB_LINK)
                    | if tc { 1 << 1 } else { 0 }
                    | if cycle { TRB_CYCLE } else { 0 },
            ],
        }
    }
}

#[inline]
const fn trb_type(t: u32) -> u32 {
    (t & 0x3F) << TRB_TYPE_SHIFT
}

#[inline]
fn trb_type_bits(v: u32) -> u32 {
    (v & TRB_TYPE_MASK) >> TRB_TYPE_SHIFT
}

/// Producer ring: `len` data TRB slots at [0,len), Link TRB at `len`.
pub struct Ring {
    pub base: u64,
    pub len: usize,
    pub enq: usize,
    pub pcs: bool,
}

impl Ring {
    pub fn new(base: u64, len: usize) -> Self {
        Self { base, len, enq: 0, pcs: true }
    }
}

impl Ring {
    /// Write TRB at producer position, advance (wrapping + toggling
    /// cycle at the Link boundary). Returns slot index.
    unsafe fn push(&mut self, trb: Trb) -> usize {
        let idx = self.enq;
        unsafe {
            ((self.base + idx as u64 * 16) as *mut Trb).write_volatile(trb);
        }
        self.enq += 1;
        if self.enq == self.len {
            self.enq = 0;
            self.pcs = !self.pcs;
        }
        idx
    }

    fn trb_addr(&self, idx: usize) -> u64 {
        self.base + idx as u64 * 16
    }
}

/// Interrupt-IN endpoint state.
pub struct IntEp {
    /// DCI (2 for first non-EP0 endpoint).
    pub dci: u8,
    /// wMaxPacketSize from endpoint descriptor.
    pub max_packet: u16,
    /// bInterval from endpoint descriptor (ms for FS interrupt).
    pub interval: u8,
    pub ring: Ring,
    /// Report buffers carved from one page.
    pub bufs: u64,
    /// Cycle bit each buffer slot was armed with.
    pub armed_c: [bool; INT_BUFS],
    /// Set when a report landed in buffer i (index = value).
    pub ready: [u8; INT_BUFS],
    /// Next buffer to harvest.
    pub harvest: usize,
}

/// One configured device slot.
pub struct Slot {
    pub id: u8,
    port: u8,
    speed: u32,
    dev_ctx: u64,
    in_ctx: u64,
    ep0: Ring,
    pub int_ep: Option<IntEp>,
}

/// Transfer event captured for later dispatch.
pub struct XferEv {
    pub trb_ptr: u64,
    pub slot_id: u8,
    pub dci: u8,
    pub cc: u32,
    pub residual: u32,
}

pub struct Xhci {
    abar: usize,
    op: usize,
    rt: usize,
    db: usize,
    max_slots: usize,
    max_ports: usize,
    ctx_size: usize,
    cmd: Ring,
    dcbaa: u64,
    evt_base: u64,
    evt_deq: u64,
    evt_ccs: bool,
    _scratch: Option<u64>,
    slots: [Option<Slot>; MAX_SLOTS],
    port_slot: [u8; 16],
    ports_dirty: bool,
    /// Transfer events collected during command waits / event drains.
    pending_xfer: [Option<XferEv>; PENDING_XFER],
    pending_n: usize,
}

static mut XHCI: Option<Xhci> = None;

/// Global controller handle — set by `install` after probe.
pub fn install(x: Xhci) {
    // SAFETY: single-threaded install before sti.
    unsafe { XHCI = Some(x) };
}

/// Access the global controller. Panics if absent — callers check
/// `present()` first.
pub fn xhci() -> &'static mut Xhci {
    // SAFETY: only called when present(); all callers are thread
    // context (probe, drain_all, syscalls) — never IRQ.
    unsafe { XHCI.as_mut().expect("xhci not installed") }
}

pub fn present() -> bool {
    // SAFETY: read-only check.
    unsafe { XHCI.is_some() }
}

impl Xhci {
    /// Probe PCI for an xHCI function and initialize it.
    ///
    /// # Safety
    /// `ecam_base` must be a valid firmware-assigned ECAM window.
    pub unsafe fn probe(ecam_base: u64) -> Option<(Self, u64)> {
        let mut root = unsafe { PciRoot::new(MmioCam::new(ecam_base as *mut u8, Cam::Ecam)) };
        for bus in crate::pci::bus_range() {
            for (df, info) in root.enumerate_bus(bus) {
                if info.class == CLASS_SERIAL && info.subclass == SUB_USB {
                    crate::console::write_str("\n");
                }
                if info.class != CLASS_SERIAL
                    || info.subclass != SUB_USB
                    || info.prog_if != PROG_XHCI
                {
                    continue;
                }
                crate::pci::map_bars(&mut root, df);
                let Ok(bars) = root.bars(df) else {
                    continue;
                };
                let Some((abar, _)) = bars[0]
                    .as_ref()
                    .and_then(|b| b.memory_address_size())
                else {
                    continue;
                };
                if abar == 0 {
                    continue;
                }
                // xHCI register blocks (op/rt/db) can sit well past
                // BAR0's first page — map 64 KiB.
                unsafe { paging::map_range(abar & !0xFFF, 0x10000, false) };
                let hid = crate::pci::hw_id_for(df).unwrap_or(0);
                match unsafe { Self::init(abar as usize) } {
                    Some(x) => return Some((x, hid)),
                    None => {
                        return None;
                    }
                }
            }
        }
        None
    }

    /// Controller init: sanity → BIOS handoff → halt → reset →
    /// structures → power ports → run.
    ///
    /// # Safety
    /// `abar` must be a mapped xHCI BAR0.
    unsafe fn init(abar: usize) -> Option<Self> {
        let caplen = unsafe { rd8(abar + CAP_CAPLENGTH) } as usize;
        let _hciver = unsafe { rd16(abar + CAP_HCIVERSION) };
        crate::console::write_str(" hciver=");
        crate::console::write_str("\n");
        if caplen == 0 || caplen > 0x80 {
            return None;
        }
        let op = abar + caplen;
        let rt = abar + unsafe { rd32(abar + CAP_RTSOFF) } as usize;
        let db = abar + unsafe { rd32(abar + CAP_DBOFF) } as usize;

        unsafe { Self::legacysup_handoff(abar) };

        // Halt.
        unsafe {
            wr32(op + OP_USBCMD, rd32(op + OP_USBCMD) & !USBCMD_RS);
            let mut s = 0u32;
            while rd32(op + OP_USBSTS) & USBSTS_HCH == 0 && s < TIMEOUT {
                s += 1;
            }
        }

        // Reset.
        unsafe {
            wr32(op + OP_USBCMD, (rd32(op + OP_USBCMD) | USBCMD_HCRST) & !USBCMD_RS);
            let mut s = 0u32;
            while rd32(op + OP_USBCMD) & USBCMD_HCRST != 0 && s < TIMEOUT {
                s += 1;
            }
            delay(10_000_000);
        }
        if unsafe { rd32(op + OP_USBSTS) } & USBSTS_CNR != 0 {
            return None;
        }

        let hs1 = unsafe { rd32(abar + CAP_HCSPARAMS1) };
        let hs2 = unsafe { rd32(abar + CAP_HCSPARAMS2) };
        let hc1 = unsafe { rd32(abar + CAP_HCCPARAMS1) };
        let max_slots = hcs_max_slots(hs1).min(MAX_SLOTS).max(1);
        let max_ports = hcs_max_ports(hs1).min(16);
        let ctx_size = if hc1 & HCC_CSZ != 0 { 64 } else { 32 };

        // 4 KiB pages required.
        if unsafe { rd32(op + OP_PAGESIZE) } & 1 == 0 {
            return None;
        }

        // Scratchpad buffers if the controller demands them.
        let sp_max = hcs2_scratchpads(hs2);
        let scratch = if sp_max > 0 && sp_max <= 64 {
            let arr = pmm::alloc_contiguous((sp_max * 8).div_ceil(PAGE))?;
            for i in 0..sp_max {
                let pg = pmm::alloc_zeroed()?;
                unsafe { ((arr + (i * 8) as u64) as *mut u64).write_volatile(pg) };
            }
            Some(arr)
        } else {
            None
        };

        let dcbaa = pmm::alloc_zeroed()?;
        if let Some(arr) = scratch {
            unsafe { (dcbaa as *mut u64).write_volatile(arr) };
        }

        // Command ring: CMD_TRBS data slots + link TRB.
        let cmd_base = pmm::alloc_zeroed()?;
        unsafe {
            ((cmd_base + CMD_TRBS as u64 * 16) as *mut Trb)
                .write_volatile(Trb::link(cmd_base, true, true));
        }

        // Event ring segment + one-entry ERST.
        let evt_base = pmm::alloc_zeroed()?;
        let erst = pmm::alloc_zeroed()?;
        unsafe {
            (erst as *mut u64).write_volatile(evt_base);
            ((erst + 8) as *mut u32).write_volatile(EVT_TRBS as u32);
        }

        let mut x = Self {
            abar,
            op,
            rt,
            db,
            max_slots,
            max_ports,
            ctx_size,
            cmd: Ring {
                base: cmd_base,
                len: CMD_TRBS,
                enq: 0,
                pcs: true,
            },
            dcbaa,
            evt_base,
            evt_deq: evt_base,
            evt_ccs: true,
            _scratch: scratch,
            slots: [const { None }; MAX_SLOTS],
            port_slot: [0; 16],
            ports_dirty: false,
            pending_xfer: [const { None }; PENDING_XFER],
            pending_n: 0,
        };

        unsafe {
            // DCBAAP (64-bit; low 6 bits RsvdZ → mask).
            wr32(op + OP_DCBAAP, (dcbaa & !0x3F) as u32);
            wr32(op + OP_DCBAAP + 4, (dcbaa >> 32) as u32);

            // CRCR = ring base | RCS(1); preserve RsvdP bits 5:4.
            let crcr = rd64(op + OP_CRCR);
            wr64(op + OP_CRCR, (crcr & 0x30) | cmd_base | 1);

            // Event ring: ERSTSZ → ERDP → ERSTBA (order matters).
            let ir = rt + RT_IR0;
            wr32(ir + IR_ERSTSZ, (rd32(ir + IR_ERSTSZ) & 0xFFFF_0000) | 1);
            wr64(ir + IR_ERDP, evt_base);
            wr64(ir + IR_ERSTBA, (rd64(ir + IR_ERSTBA) & 0x3F) | erst as u64);

            // MaxSlotsEn — RMW preserving RsvdP bits 31:8.
            wr32(op + OP_CONFIG, (rd32(op + OP_CONFIG) & !0xFF) | max_slots as u32);

            // Interrupts stay masked — we poll the event ring.
            wr32(ir + IR_IMAN, rd32(ir + IR_IMAN) & !IMAN_IE);
            wr32(op + OP_USBCMD, rd32(op + OP_USBCMD) & !USBCMD_INTE);

            // Power all ports, settle, run.
            for port in 0..max_ports.min(16) {
                x.port_write(port, PORTSC_PP, true);
            }
            delay(20_000_000);
            wr32(op + OP_USBCMD, rd32(op + OP_USBCMD) | USBCMD_RS);
            let mut s = 0u32;
            while rd32(op + OP_USBSTS) & USBSTS_HCH != 0 && s < TIMEOUT {
                s += 1;
            }
        }

        unsafe { x.service_events() };
        Some(x)
    }

    /// USBLEGSUP extended-capability walk + OS ownership semaphore.
    ///
    /// # Safety
    /// `abar` is a mapped xHCI BAR0.
    unsafe fn legacysup_handoff(abar: usize) {
        let mut off = hcc_xecp(unsafe { rd32(abar + CAP_HCCPARAMS1) }) * 4;
        for _ in 0..32 {
            if off == 0 || off > 0x800 {
                return;
            }
            let hdr = unsafe { rd32(abar + off) };
            let id = hdr & 0xFF;
            let next = ((hdr >> 8) & 0xFF) as usize * 4;
            if id == 1 {
                unsafe {
                    wr32(abar + off, rd32(abar + off) | (1 << 24)); // OS sem
                    let mut s = 0u32;
                    while rd32(abar + off) & (1 << 16) != 0 && s < 2_000_000 {
                        s += 1;
                    }
                    // DW1: clear SMI enables, ack RW1C status bits.
                    let dw1 = rd32(abar + off + 4);
                    wr32(abar + off + 4, (dw1 & !0xF) | (dw1 & 0xE0_0000));
                }
                return;
            }
            if next == 0 {
                return;
            }
            off += next;
        }
    }

    fn portsc_addr(&self, port: usize) -> usize {
        self.op + OP_PORTSC + port * 0x10
    }

    unsafe fn port_read(&self, port: usize) -> u32 {
        unsafe { rd32(self.portsc_addr(port)) }
    }

    /// Safe PORTSC write: strip every write-1-to-do-something bit,
    /// then set/clear only `bits`.
    unsafe fn port_write(&mut self, port: usize, bits: u32, set: bool) {
        let cur = unsafe { self.port_read(port) };
        let mut v = cur & !PORTSC_DANGEROUS;
        v = if set { v | bits } else { v & !bits };
        unsafe { wr32(self.portsc_addr(port), v) };
    }

    unsafe fn port_ack_changes(&mut self, port: usize) {
        unsafe { wr32(self.portsc_addr(port), self.port_read(port) | PORTSC_CHANGES) };
    }

    pub fn port_count(&self) -> usize {
        self.max_ports
    }

    pub fn port_connected(&self, port: usize) -> bool {
        (unsafe { self.port_read(port) }) & PORTSC_CCS != 0
    }

    /// Reset a connected port; returns PORTSC speed (1=FS,2=LS,3=HS).
    pub fn reset_port(&mut self, port: usize) -> Option<u32> {
        if port >= self.max_ports || port >= 16 {
            return None;
        }
        unsafe { self.port_write(port, PORTSC_PP, true) };
        delay(1_000_000);
        let mut ps = unsafe { self.port_read(port) };
        crate::console::write_str(" portsc=");
        crate::console::write_str("\n");
        if ps & PORTSC_CCS == 0 {
            return None;
        }
        unsafe {
            wr32(self.portsc_addr(port), (ps & !PORTSC_DANGEROUS) | PORTSC_PR);
        }
        let mut s = 0u32;
        loop {
            ps = unsafe { self.port_read(port) };
            if ps & PORTSC_PRC != 0 || s > TIMEOUT {
                break;
            }
            s += 1;
        }
        unsafe {
            wr32(self.portsc_addr(port), (ps & !PORTSC_DANGEROUS) & !PORTSC_PR);
        }
        delay(10_000_000);
        ps = unsafe { self.port_read(port) };
        if ps & PORTSC_PED == 0 {
            return None;
        }
        let speed = portsc_speed(ps);
        unsafe { self.port_ack_changes(port) };
        Some(speed)
    }

    // ---------------- event ring ----------------

    /// Read the TRB at the software dequeue pointer. Returns Some(trb)
    /// if the cycle bit matches the consumer cycle state (event
    /// present), advancing the dequeue pointer; None if empty.
    unsafe fn next_event(&mut self) -> Option<Trb> {
        let trb = unsafe { (self.evt_deq as *const Trb).read_volatile() };
        if (trb.d[3] & TRB_CYCLE != 0) != self.evt_ccs {
            return None;
        }
        // Advance: wrap at end of the single segment, toggling CCS.
        self.evt_deq += 16;
        if self.evt_deq >= self.evt_base + EVT_TRBS as u64 * 16 {
            self.evt_deq = self.evt_base;
            self.evt_ccs = !self.evt_ccs;
        }
        // Periodically publish dequeue progress to ERDP (EHB semantics
        // are IRQ-side; for polling we just keep the pointer fresh).
        unsafe { wr64(self.rt + RT_IR0 + IR_ERDP, self.evt_deq) };
        Some(trb)
    }

    /// Drain all pending events. Transfer events are stashed into
    /// `pending_xfer` for `take_xfer`; command completions and port
    /// status changes are consumed here (PSC sets ports_dirty).
    pub fn service_events(&mut self) {
        let mut spins = 0u32;
        loop {
            let Some(ev) = (unsafe { self.next_event() }) else {
                break;
            };
            spins += 1;
            if spins > (EVT_TRBS * 2) as u32 {
                break; // defensive: never spin forever on a bad ring
            }
            match trb_type_bits(ev.d[3]) {
                TRB_EVT_TRANSFER => {
                    let cc = ev.completion_code();
                    if cc != CC_SUCCESS {
                        // Stall/error — drop silently for now; HID
                        // polling just retries next drain.
                        continue;
                    }
                    if self.pending_n < PENDING_XFER {
                        self.pending_xfer[self.pending_n] = Some(XferEv {
                            trb_ptr: ev.ptr(),
                            slot_id: ev.slot_id(),
                            dci: ev.dci(),
                            cc,
                            residual: ev.residual(),
                        });
                        self.pending_n += 1;
                    }
                }
                TRB_EVT_PORTSC => {
                    self.ports_dirty = true;
                }
                TRB_EVT_HC => {
                    // Host controller event — log-worthy but no log
                    // channel here; ignore.
                }
                _ => {}
            }
        }
    }

    /// Pop one stashed transfer event.
    pub fn take_xfer(&mut self) -> Option<XferEv> {
        if self.pending_n == 0 {
            return None;
        }
        self.pending_n -= 1;
        self.pending_xfer[self.pending_n].take()
    }

    /// Are there stashed transfer events?
    pub fn xfer_pending(&self) -> bool {
        self.pending_n > 0
    }

    /// Port rescan needed (PSC event arrived)?
    pub fn ports_dirty(&self) -> bool {
        self.ports_dirty
    }
    pub fn clear_ports_dirty(&mut self) {
        self.ports_dirty = false;
    }

    /// Slot for a given slot id.
    pub fn slot(&self, id: u8) -> Option<&Slot> {
        self.slots.iter().flatten().find(|s| s.id == id)
    }
    pub fn slot_mut(&mut self, id: u8) -> Option<&mut Slot> {
        self.slots.iter_mut().flatten().find(|s| s.id == id)
    }

    /// Iterate live slot ids.
    pub fn slot_ids(&self) -> impl Iterator<Item = u8> + '_ {
        self.slots.iter().flatten().map(|s| s.id)
    }

    /// Port a slot is on (0-based) and its speed.
    pub fn slot_info(&self, id: u8) -> Option<(usize, u32)> {
        self.slot(id).map(|s| (s.port as usize, s.speed))
    }

    /// Scan all root ports: reset each connected port and enable a
    /// slot for whatever answered. Returns slots created.
    /// `slot_type` 0 = USB2 protocol slot.
    pub fn scan_ports(&mut self, slot_type: u32) -> usize {
        let mut n = 0usize;
        for port in 0..self.max_ports.min(16) {
            let Some(speed) = self.reset_port(port) else {
                continue;
            };
            if let Some(sid) = self.enable_slot(port, speed, slot_type) {
                crate::console::write_str("DBG slot port=");
                crate::console::write_hex(port as u64);
                crate::console::write_str(" speed=");
                crate::console::write_hex(speed as u64);
                crate::console::write_str(" id=");
                crate::console::write_hex(sid as u64);
                crate::console::write_str("\n");
                n += 1;
            }
        }
        n
    }

    // ---------------- commands ----------------

    /// Issue a command TRB and wait for its completion event.
    /// Returns (parameter, event slot id) — Enable Slot reports the
    /// new slot in the event's Slot ID field, not the parameter.
    fn command(&mut self, trb: Trb) -> Option<(u32, u8)> {
        let idx = unsafe { self.cmd.push(trb) };
        let trb_addr = self.cmd.trb_addr(idx);
        unsafe { wr32(self.db, 0) };
        let mut spins = 0u32;
        loop {
            if let Some(ev) = unsafe { self.next_event() } {
                if ev.trb_type() == TRB_EVT_CMD_COMPLETE && ev.ptr() == trb_addr {
                    let cc = ev.completion_code();
                    if cc == CC_SUCCESS {
                        return Some((ev.d[2] & 0x00FF_FFFF, ev.slot_id()));
                    }
                    crate::console::write_str("DBG cmd cc=");
                    crate::console::write_hex(cc as u64);
                    crate::console::write_str("\n");
                    return None;
                }
                if ev.trb_type() == TRB_EVT_TRANSFER {
                    self.stash_xfer(&ev);
                }
            }
            spins += 1;
            if spins > TIMEOUT {
                crate::console::write_str("DBG cmd timeout\n");
                return None;
            }
        }
    }

    fn stash_xfer(&mut self, ev: &Trb) {
        if self.pending_n < PENDING_XFER {
            self.pending_xfer[self.pending_n] = Some(XferEv {
                trb_ptr: ev.ptr(),
                slot_id: ev.slot_id(),
                dci: ev.dci(),
                cc: ev.completion_code(),
                residual: ev.residual(),
            });
            self.pending_n += 1;
        }
    }

    /// Enable Slot for a device — `speed`/`port` recorded on the slot.
    /// `slot_type` comes from the Supported Protocol capability (0 =
    /// USB2 for QEMU and most xHCI parts).
    pub fn enable_slot(&mut self, port: usize, speed: u32, slot_type: u32) -> Option<u8> {
        if self.slots.iter().flatten().count() >= self.max_slots {
            return None;
        }
        let cycle = self.cmd.pcs;
        let trb = Trb {
            d: [
                0,
                0,
                0,
                trb_type(TRB_CMD_ENABLE_SLOT)
                    | (slot_type << 16)
                    | (cycle as u32) * TRB_CYCLE,
            ],
        };
        let (_param, slot_id) = self.command(trb)?;
        crate::console::write_str("\n");
        if slot_id == 0 || slot_id as usize > self.max_slots {
            return None;
        }
        let dev_ctx = pmm::alloc_zeroed()?;
        let in_ctx = pmm::alloc_zeroed()?;
        let ep0_base = pmm::alloc_zeroed()?;
        unsafe {
            ((ep0_base + EP0_TRBS as u64 * 16) as *mut Trb)
                .write_volatile(Trb::link(ep0_base, true, true));
            ((self.dcbaa + slot_id as u64 * 8) as *mut u64).write_volatile(dev_ctx);
        }
        let idx = (slot_id - 1) as usize;
        self.slots[idx] = Some(Slot {
            id: slot_id,
            port: port as u8,
            speed,
            dev_ctx,
            in_ctx,
            ep0: Ring {
                base: ep0_base,
                len: EP0_TRBS,
                enq: 0,
                pcs: true,
            },
            int_ep: None,
        });
        if port < 16 {
            self.port_slot[port] = slot_id;
        }
        Some(slot_id)
    }

    /// Build the Address Device input context for `slot_id`.
    /// EP0 MPS is `mps0` (64 assumed for FS until descriptor read).
    fn build_addr_ctx(&self, slot_id: u8, mps0: u16) -> Option<u64> {
        let slot = self.slot(slot_id)?;
        let cs = self.ctx_size as u64;
        let base = slot.in_ctx;
        let ep0_base = slot.ep0.base;
        unsafe {
            // Input Control Context (index 0): A0 (slot) + A1 (EP0).
            ((base + 4) as *mut u32).write_volatile(0b11);

            // Slot Context (index 1).
            let sc = base + cs;
            let speed = match slot.speed {
                SPEED_HS => SPEED_HS,
                SPEED_LS => SPEED_LS,
                _ => SPEED_FS,
            };
            crate::console::write_str("DBG addrctx slot=");
            crate::console::write_hex(slot_id as u64);
            crate::console::write_str(" speed=");
            crate::console::write_hex(speed as u64);
            crate::console::write_str(" port=");
            crate::console::write_hex(slot.port as u64);
            crate::console::write_str(" mps0=");
            crate::console::write_hex(mps0 as u64);
            crate::console::write_str(" in_ctx=");
            crate::console::write_hex(base);
            crate::console::write_str(" ep0=");
            crate::console::write_hex(ep0_base);
            crate::console::write_str("\n");
            (sc as *mut u32).write_volatile(speed << 20 | (1 << 27));
            ((sc + 4) as *mut u32)
                .write_volatile((((slot.port as u32) + 1) & 0xFF) << 16);

            // EP0 Context (index 2 = DCI 1).
            let ep = base + 2 * cs;
            (ep as *mut u32).write_volatile(0); // ep_info: input writes state=0
            ((ep + 4) as *mut u32)
                .write_volatile((3 << 1) | (EP_TYPE_CTRL << 3) | ((mps0 as u32) << 16));
            ((ep + 8) as *mut u64).write_volatile(ep0_base | 1); // deq | DCS=1
            ((ep + 16) as *mut u32).write_volatile(8); // avg trb len
        }
        Some(base)
    }

    /// Address Device — assigns the USB address and starts EP0.
    /// Retries briefly: a device can still be settling after port
    /// reset when enumeration reaches it.
    pub fn address_device(&mut self, slot_id: u8, mps0: u16) -> bool {
        for attempt in 0..4 {
            if attempt > 0 {
                delay(20_000_000);
            }
            if self.address_device_once(slot_id, mps0) {
                return true;
            }
        }
        false
    }

    fn address_device_once(&mut self, slot_id: u8, mps0: u16) -> bool {
        let Some(ctx) = self.build_addr_ctx(slot_id, mps0) else {
            return false;
        };
        let cycle = self.cmd.pcs;
        let trb = Trb {
            d: [
                ctx as u32,
                (ctx >> 32) as u32,
                0,
                trb_type(TRB_CMD_ADDR_DEV) | ((slot_id as u32) << TRB_SLOT_ID_SHIFT) | (cycle as u32) * TRB_CYCLE,
            ],
        };
        self.command(trb).is_some()
    }

    /// Configure Endpoint — add `dci` endpoint context to the slot.
    /// `ep_ctx_fields` writes into the input ctx's endpoint slot;
    /// caller fills ring/dequeue info via `build_ep_ctx`.
    fn build_ep_ctx(
        &self,
        slot_id: u8,
        dci: u8,
        ep_type: u32,
        mps: u16,
        interval: u8,
        ring_base: u64,
        avg_len: u32,
    ) -> Option<u64> {
        let slot = self.slot(slot_id)?;
        let cs = self.ctx_size as u64;
        let base = slot.in_ctx;
        unsafe {
            // Control ctx: A0 (slot, required) + A{dci} (this endpoint).
            ((base + 4) as *mut u32).write_volatile((1 << 0) | (1 << dci));

            // Slot ctx (index 1): context entries must cover dci.
            let sc = base + cs;
            let entries = dci as u32; // LAST_CTX = highest DCI
            let speed = match slot.speed {
                SPEED_HS => SPEED_HS,
                SPEED_LS => SPEED_LS,
                _ => SPEED_FS,
            };
            (sc as *mut u32).write_volatile(speed << 20 | (entries << 27));
            ((sc + 4) as *mut u32)
                .write_volatile((((slot.port as u32) + 1) & 0xFF) << 16);

            // Endpoint ctx at index 1+dci.
            let ep = base + (1 + dci as u64) * cs;
            // DW0 ep_info: interval at bits 23:16. FS interrupt:
            // period = 2^Interval * 125us → Interval = log2(bInterval*8).
            let iv = if ep_type == EP_TYPE_INT_IN {
                interval_to_xhci(interval)
            } else {
                0
            };
            ((ep) as *mut u32).write_volatile(iv << 16);
            // DW1 ep_info2: CErr=3, EP type, MPS.
            ((ep + 4) as *mut u32)
                .write_volatile((3 << 1) | (ep_type << 3) | ((mps as u32) << 16));
            // DW2/3 deq: ring base | DCS=1.
            ((ep + 8) as *mut u64).write_volatile(ring_base | 1);
            // DW4 tx_info: avg trb len.
            ((ep + 16) as *mut u32).write_volatile(avg_len);
        }
        Some(base)
    }

    /// Configure Endpoint command — adds endpoint `dci` to `slot_id`.
    pub fn configure_endpoint(
        &mut self,
        slot_id: u8,
        dci: u8,
        ep_type: u32,
        mps: u16,
        interval: u8,
        ring_base: u64,
        avg_len: u32,
    ) -> bool {
        let Some(ctx) = self.build_ep_ctx(slot_id, dci, ep_type, mps, interval, ring_base, avg_len)
        else {
            return false;
        };
        let cycle = self.cmd.pcs;
        let trb = Trb {
            d: [
                ctx as u32,
                (ctx >> 32) as u32,
                0,
                trb_type(TRB_CMD_CONFIG_EP)
                    | ((slot_id as u32) << TRB_SLOT_ID_SHIFT)
                    | (cycle as u32) * TRB_CYCLE,
            ],
        };
        self.command(trb).is_some()
    }

    /// Ring a slot's endpoint doorbell: DB[slot] = DCI.
    pub fn ring_doorbell(&mut self, slot_id: u8, dci: u8) {
        unsafe { wr32(self.db + slot_id as usize * 4, dci as u32) };
    }

    // ---------------- EP0 control transfers ----------------

    /// Issue a control transfer on `slot_id`'s EP0.
    /// `setup` = 8-byte setup packet; `data` = data stage buffer
    /// (IN: filled by device, OUT: copied to bounce first). `in_dir`
    /// selects IN vs OUT. Returns bytes transferred (IN) or true (OUT).
    ///
    /// Uses the slot's EP0 ring — synchronous: waits for the Status
    /// Stage transfer event.
    pub fn control_transfer(
        &mut self,
        slot_id: u8,
        setup: &[u8; 8],
        data: Option<(&mut [u8], bool)>, // (buf, is_in)
    ) -> Option<usize> {
        let bm = setup[0];
        let br = setup[1];
        let wv = u16::from_le_bytes([setup[2], setup[3]]);
        let wi = u16::from_le_bytes([setup[4], setup[5]]);
        let wl = u16::from_le_bytes([setup[6], setup[7]]);
        let dir_in = bm & 0x80 != 0;
        let has_data = wl != 0 && data.is_some();

        // Get slot + bounce buffer for OUT data (data stage needs a
        // DMA buffer; user buffers aren't necessarily DMA-safe, but
        // everything is identity-mapped so any pmm/page works — the
        // caller passes a kernel buffer already).
        let slot = self.slot_mut(slot_id)?;
        let ring_base = slot.ep0.base;
        let enq = slot.ep0.enq;
        let pcs = slot.ep0.pcs;
        let _ = (ring_base, enq, pcs);

        // Allocate a bounce page for OUT data if needed — actually the
        // caller's buffer is already kernel memory (identity-mapped),
        // so we can point the TRB straight at it. For IN the device
        // writes into it directly.
        let cycle = slot.ep0.pcs;

        // Setup stage.
        let trt = if !has_data {
            SETUP_TRT_NO_DATA
        } else if dir_in {
            SETUP_TRT_IN
        } else {
            SETUP_TRT_OUT
        };
        unsafe { slot.ep0.push(Trb::setup(bm, br, wv, wi, wl, trt, cycle)) };

        // Data stage (single TRB — our transfers are ≤ 4 KiB and
        // buffers are page-aligned so never span a 64 KiB boundary).
        if has_data {
            let (buf, is_in) = data.unwrap();
            let addr = buf.as_mut_ptr() as u64;
            unsafe { slot.ep0.push(Trb::data(addr, wl as u32, is_in, cycle)) };
        }

        // Status stage — DIR opposite data (IN when no data stage).
        let status_dir_in = if has_data { !dir_in } else { true };
        unsafe { slot.ep0.push(Trb::status(status_dir_in, cycle)) };

        // Ring EP0 doorbell (DCI 1).
        self.ring_doorbell(slot_id, 1);

        // Wait for the transfer event naming the Status TRB.
        let mut spins = 0u32;
        loop {
            if let Some(ev) = unsafe { self.next_event() } {
                if ev.trb_type() == TRB_EVT_TRANSFER && ev.slot_id() == slot_id && ev.dci() == 1 {
                    // Event names the completing TRB — the Status TRB.
                    let cc = ev.completion_code();
                    if cc == CC_SUCCESS {
                        return Some(0);
                    }
                    return None;
                }
                if ev.trb_type() == TRB_EVT_CMD_COMPLETE {
                    // Unexpected but harmless — ignore.
                }
                if ev.trb_type() == TRB_EVT_TRANSFER {
                    // Could be an interrupt-endpoint event — stash it.
                    self.stash_xfer(&ev);
                }
            }
            spins += 1;
            if spins > TIMEOUT {
                return None;
            }
        }
    }

    // ---------------- interrupt endpoints ----------------

    /// Arm all INT_BUFS report slots on the endpoint's ring and ring
    /// the doorbell. Called once after Configure Endpoint.
    pub fn arm_interrupt(&mut self, slot_id: u8, dci: u8) -> bool {
        let Some(slot) = self.slot_mut(slot_id) else {
            return false;
        };
        let Some(iep) = slot.int_ep.as_mut() else {
            return false;
        };
        // Link TRB at index len wraps the segment.
        unsafe {
            ((iep.ring.base + iep.ring.len as u64 * 16) as *mut Trb)
                .write_volatile(Trb::link(iep.ring.base, true, true));
        }
        // Arm each buffer slot with a Normal TRB (IOC+ISP).
        for i in 0..INT_BUFS {
            let buf = iep.bufs + (i * REPORT_BUF_SIZE) as u64;
            let trb = Trb::normal(
                buf,
                REPORT_BUF_SIZE as u32,
                true,  // IOC
                true,  // ISP — short packets still complete
                iep.armed_c[i],
            );
            // Write at ring position i (producer starts at 0).
            unsafe {
                ((iep.ring.base + i as u64 * 16) as *mut Trb).write_volatile(trb);
            }
            iep.ready[i] = u8::MAX;
        }
        iep.ring.enq = INT_BUFS % iep.ring.len;
        iep.ring.pcs = true;
        self.ring_doorbell(slot_id, dci);
        true
    }

    /// Harvest a completed interrupt report. Returns (buf_idx, len)
    /// if a new report is ready, copying nothing — caller reads the
    /// buffer via `report_buf`.
    pub fn poll_interrupt(&mut self, slot_id: u8) -> Option<(usize, usize)> {
        let slot = self.slot_mut(slot_id)?;
        let iep = slot.int_ep.as_mut()?;
        // Check each buffer's ready flag — set by event dispatch.
        for _ in 0..INT_BUFS {
            let i = iep.harvest;
            iep.harvest = (iep.harvest + 1) % INT_BUFS;
            if iep.ready[i] != u8::MAX {
                let len = iep.ready[i] as usize;
                iep.ready[i] = u8::MAX;
                return Some((i, len));
            }
        }
        None
    }

    /// Read a report buffer's contents.
    pub fn report_buf(&self, slot_id: u8, idx: usize) -> Option<&'static [u8]> {
        let slot = self.slot(slot_id)?;
        let iep = slot.int_ep.as_ref()?;
        let addr = iep.bufs + idx as u64 * REPORT_BUF_SIZE as u64;
        // SAFETY: pmm page, identity-mapped, REPORT_BUF_SIZE bytes.
        Some(unsafe { core::slice::from_raw_parts(addr as *const u8, REPORT_BUF_SIZE) })
    }

    /// Re-arm a consumed interrupt TRB slot after its event was
    /// harvested — flips that slot's armed cycle.
    pub fn rearm_interrupt(&mut self, slot_id: u8, trb_slot: usize) {
        let Some(slot) = self.slot_mut(slot_id) else { return };
        let Some(iep) = slot.int_ep.as_mut() else { return };
        if trb_slot >= INT_BUFS {
            return;
        }
        iep.armed_c[trb_slot] = !iep.armed_c[trb_slot];
        let buf = iep.bufs + (trb_slot * REPORT_BUF_SIZE) as u64;
        let trb = Trb::normal(
            buf,
            REPORT_BUF_SIZE as u32,
            true,
            true,
            iep.armed_c[trb_slot],
        );
        unsafe {
            ((iep.ring.base + trb_slot as u64 * 16) as *mut Trb).write_volatile(trb);
        }
        let dci = iep.dci;
        self.ring_doorbell(slot_id, dci);
    }

    /// Dispatch a stashed transfer event to the right interrupt EP —
    /// marks the matching buffer ready and records the TRB slot for
    /// re-arming. Returns (slot_id, trb_slot) if it was an interrupt
    /// event, None otherwise.
    pub fn dispatch_xfer(&mut self, ev: &XferEv) -> Option<(u8, usize)> {
        let slot = self.slot_mut(ev.slot_id)?;
        let iep = slot.int_ep.as_mut()?;
        if ev.dci != iep.dci {
            return None;
        }
        // TRB pointer → ring slot index.
        let off = ev.trb_ptr.wrapping_sub(iep.ring.base);
        let idx = (off / 16) as usize;
        if idx >= INT_BUFS {
            return None;
        }
        // Actual bytes = requested - residual (single-TRB TD).
        let actual = (REPORT_BUF_SIZE as u32).saturating_sub(ev.residual) as u8;
        iep.ready[idx] = actual;
        Some((ev.slot_id, idx))
    }
}

/// USB bInterval (ms, FS interrupt) → xHCI endpoint Interval field:
/// period = 2^Interval * 125us; bInterval ms = bInterval*8 units of
/// 125us → Interval = log2(bInterval*8), rounded down, clamped 3..10.
fn interval_to_xhci(b_interval: u8) -> u32 {
    let units = (b_interval.max(1) as u32) * 8;
    let mut iv = 0u32;
    let mut v = units;
    while v > 1 {
        v >>= 1;
        iv += 1;
    }
    iv.clamp(3, 10)
}
