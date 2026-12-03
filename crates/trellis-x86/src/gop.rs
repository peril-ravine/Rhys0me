//! GOP (UEFI Graphics Output Protocol) text console — the
//! real-hardware output path for P2-5.
//!
//! The framebuffer is located while boot services run (the protocol
//! handle dies at ExitBootServices); the pixels themselves are plain
//! memory we keep writing after the handoff. UEFI does not *guarantee*
//! the framebuffer survives ExitBootServices, but every firmware we
//! target (OVMF, vendor UEFI) keeps it — and `pmm::reserve` keeps our
//! allocator from ever handing those pages out.
//!
//! Rendering is a fixed 8x8 font (font8x8, public domain) at 2x scale
//! → 16x16 cells. Monochrome white-on-black; the kernel log already
//! carries level tokens so color adds little for bring-up.

use crate::font8x8::FONT;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use trellis_kernel::Output;
use uefi::proto::console::gop::{GraphicsOutput, PixelFormat};

/// Font scale — each font pixel becomes SCALE×SCALE framebuffer pixels.
const SCALE: usize = 2;
const CELL_W: usize = 8 * SCALE; // 16
const CELL_H: usize = 8 * SCALE; // 16

/// Pixel formats we can drive directly. BltOnly is rejected at init.
#[derive(Clone, Copy, PartialEq)]
#[repr(u8)]
enum Fmt {
    Rgb,
    Bgr,
    Bitmask,
}

static FB: AtomicU64 = AtomicU64::new(0);
static STRIDE: AtomicUsize = AtomicUsize::new(0); // pixels per scanline
static WIDTH: AtomicUsize = AtomicUsize::new(0);
static HEIGHT: AtomicUsize = AtomicUsize::new(0);
static BPP: AtomicUsize = AtomicUsize::new(0); // bytes per pixel
static FORMAT: AtomicUsize = AtomicUsize::new(0); // Fmt as usize
                                                  // Bitmask channel params: (shift, bits) for r/g/b.
static CH_R: AtomicU64 = AtomicU64::new(0);
static CH_G: AtomicU64 = AtomicU64::new(0);
static CH_B: AtomicU64 = AtomicU64::new(0);
static COL: AtomicUsize = AtomicUsize::new(0);
static ROW: AtomicUsize = AtomicUsize::new(0);

fn fmt() -> Fmt {
    match FORMAT.load(Ordering::Relaxed) {
        0 => Fmt::Rgb,
        1 => Fmt::Bgr,
        _ => Fmt::Bitmask,
    }
}

fn dbg(s: &str) {
    for &b in s.as_bytes() {
        crate::console::write_byte(b);
    }
}

/// `gop: fb=0x…` — bring-up breadcrumb on debugcon.
fn dbg_hex(v: u64) {
    let mut s = [0u8; 32];
    let txt = b"gop: fb=0x";
    s[..txt.len()].copy_from_slice(txt);
    let mut i = txt.len();
    for shift in (0..16).rev() {
        let d = ((v >> (shift * 4)) & 0xF) as u8;
        s[i] = if d < 10 { b'0' + d } else { b'a' + d - 10 };
        i += 1;
    }
    s[i] = b'\r';
    s[i + 1] = b'\n';
    dbg(core::str::from_utf8(&s[..i + 2]).unwrap_or("gop:?\r\n"));
}

/// Grab the GOP protocol and remember the mode — MUST run before
/// ExitBootServices. Safe to call when no GOP exists (no-op).
pub fn init() {
    let Ok(handle) = uefi::boot::get_handle_for_protocol::<GraphicsOutput>() else {
        dbg("gop: no handle\r\n");
        return;
    };
    let Ok(mut gop) = uefi::boot::open_protocol_exclusive::<GraphicsOutput>(handle) else {
        dbg("gop: open failed\r\n");
        return;
    };
    let info = gop.current_mode_info();
    let (w, h) = info.resolution();
    let format = match info.pixel_format() {
        PixelFormat::Rgb => Fmt::Rgb,
        PixelFormat::Bgr => Fmt::Bgr,
        PixelFormat::Bitmask => Fmt::Bitmask,
        PixelFormat::BltOnly => {
            dbg("gop: blt-only mode\r\n");
            return;
        } // can't drive pixels directly
    };
    if w == 0 || h == 0 {
        dbg("gop: zero mode\r\n");
        return;
    }
    let stride = info.stride();
    if stride < w {
        dbg("gop: bad stride\r\n");
        return;
    }
    let mut fb = gop.frame_buffer();
    let base = fb.as_mut_ptr() as u64;
    let size = fb.size();
    // bytes-per-pixel from geometry: fb covers stride*height pixels.
    let denom = stride.saturating_mul(h);
    if denom == 0 || size < denom {
        dbg("gop: fb too small\r\n");
        return;
    }
    let bpp = size / denom;
    if !(bpp == 2 || bpp == 4) {
        dbg("gop: odd bpp\r\n");
        return; // unexpected layout — stay on serial consoles
    }
    dbg("gop: fb online\r\n");

    dbg_hex(base);

    // Bitmask channel layout: each field is a contiguous bit mask;
    // derive (shift, bit-count) from it.
    if format == Fmt::Bitmask {
        let Some(bm) = info.pixel_bitmask() else {
            return;
        };
        CH_R.store(pack_mask(bm.red), Ordering::Relaxed);
        CH_G.store(pack_mask(bm.green), Ordering::Relaxed);
        CH_B.store(pack_mask(bm.blue), Ordering::Relaxed);
    }

    FB.store(base, Ordering::Relaxed);
    STRIDE.store(stride, Ordering::Relaxed);
    WIDTH.store(w, Ordering::Relaxed);
    HEIGHT.store(h, Ordering::Relaxed);
    BPP.store(bpp, Ordering::Relaxed);
    FORMAT.store(format as usize, Ordering::Relaxed);

    clear_screen();
}

/// Pack a channel mask into (shift << 8) | bit-count. GOP masks are
/// contiguous fields, so trailing_zeros + popcount are exact.
fn pack_mask(mask: u32) -> u64 {
    if mask == 0 {
        return 0;
    }
    (((mask.trailing_zeros()) as u64) << 8) | mask.count_ones() as u64
}

fn unpack(v: u64) -> (u32, u32) {
    ((v >> 8) as u32, (v & 0xFF) as u32)
}

/// Map the framebuffer into our page tables — call AFTER
/// `paging::init_and_switch`. GOP framebuffers live in the PCI MMIO
/// hole (OVMF puts this one at 0x8000_0000), which the UEFI memory
/// map doesn't describe, so the identity map built from it misses
/// them. Uncached: it's device memory.
pub fn map_framebuffer() {
    let base = FB.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    let stride = STRIDE.load(Ordering::Relaxed);
    let h = HEIGHT.load(Ordering::Relaxed);
    let bpp = BPP.load(Ordering::Relaxed);
    let len = (stride * h * bpp) as u64;
    crate::paging::map_range(base & !0xFFF, len + 0xFFF, false);
}

/// Reserve the framebuffer's physical pages so pmm never recycles
/// them — call after `pmm::init`. The pointer is a physical address
/// (UEFI identity-maps at this stage).
pub fn reserve_framebuffer() {
    let base = FB.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    let stride = STRIDE.load(Ordering::Relaxed);
    let h = HEIGHT.load(Ordering::Relaxed);
    let bpp = BPP.load(Ordering::Relaxed);
    let bytes = stride * h * bpp;
    let pages = bytes.div_ceil(4096);
    crate::pmm::reserve(base & !0xFFF, pages);
}

#[inline]
fn put_px(x: usize, y: usize, rgb: u32) {
    let base = FB.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    let (w, h) = (
        WIDTH.load(Ordering::Relaxed),
        HEIGHT.load(Ordering::Relaxed),
    );
    if x >= w || y >= h {
        return;
    }
    let stride = STRIDE.load(Ordering::Relaxed);
    let bpp = BPP.load(Ordering::Relaxed);
    // SAFETY: bounds checked above; framebuffer is identity-mapped RAM.
    let p = unsafe { (base as *mut u8).add(y * stride * bpp + x * bpp) };
    let r = (rgb >> 16) & 0xFF;
    let g = (rgb >> 8) & 0xFF;
    let b = rgb & 0xFF;
    match fmt() {
        Fmt::Rgb | Fmt::Bgr => {
            // UEFI 32-bit pixels: Rgb = 0x00RRGGBB, Bgr = 0x00BBGGRR,
            // stored little-endian — a u32 write lands correctly.
            let px = match fmt() {
                Fmt::Rgb => (r << 16) | (g << 8) | b,
                _ => (b << 16) | (g << 8) | r,
            };
            if bpp == 4 {
                // SAFETY: 4 bytes fit — bpp derived from fb geometry.
                unsafe { p.cast::<u32>().write_volatile(px) };
            } else {
                // 16bpp RGB/Bgr shouldn't occur; write low bytes.
                unsafe {
                    p.write_volatile((px & 0xFF) as u8);
                    p.add(1).write_volatile(((px >> 8) & 0xFF) as u8);
                }
            }
        }
        Fmt::Bitmask => {
            let mut v: u32 = 0;
            for (ch, comp) in [
                (CH_R.load(Ordering::Relaxed), r),
                (CH_G.load(Ordering::Relaxed), g),
                (CH_B.load(Ordering::Relaxed), b),
            ] {
                let (shift, bits) = unpack(ch);
                if bits > 0 {
                    // scale 8-bit component down to `bits` width
                    let max = (1u32 << bits) - 1;
                    let scaled = (comp * max + 127) / 255;
                    v |= (scaled & max) << shift;
                }
            }
            if bpp == 4 {
                unsafe { p.cast::<u32>().write_volatile(v) };
            } else {
                unsafe { p.cast::<u16>().write_volatile(v as u16) };
            }
        }
    }
}

fn fill_rect(x: usize, y: usize, w: usize, h: usize, rgb: u32) {
    for dy in 0..h {
        for dx in 0..w {
            put_px(x + dx, y + dy, rgb);
        }
    }
}

fn clear_screen() {
    let (w, h) = (
        WIDTH.load(Ordering::Relaxed),
        HEIGHT.load(Ordering::Relaxed),
    );
    fill_rect(0, 0, w, h, 0x000000);
    COL.store(0, Ordering::Relaxed);
    ROW.store(0, Ordering::Relaxed);
}

fn scroll() {
    let (w, h) = (
        WIDTH.load(Ordering::Relaxed),
        HEIGHT.load(Ordering::Relaxed),
    );
    let rows = h / CELL_H;
    let cols = w / CELL_W;
    let stride = STRIDE.load(Ordering::Relaxed);
    let bpp = BPP.load(Ordering::Relaxed);
    let base = FB.load(Ordering::Relaxed);
    if base == 0 || rows == 0 {
        return;
    }
    let _ = cols;
    // Move every row up by one cell row, then black out the bottom.
    let row_bytes = CELL_H * stride * bpp;
    let total = (rows - 1) * row_bytes;
    // SAFETY: ranges are inside the framebuffer by construction.
    unsafe {
        core::ptr::copy((base as *const u8).add(row_bytes), base as *mut u8, total);
        core::ptr::write_bytes((base as *mut u8).add(total), 0, row_bytes);
    }
    ROW.store(rows - 1, Ordering::Relaxed);
}

fn draw_glyph(c: u8) {
    let glyph = &FONT[c as usize & 0x7F];
    let col = COL.load(Ordering::Relaxed);
    let row = ROW.load(Ordering::Relaxed);
    let (w, h) = (
        WIDTH.load(Ordering::Relaxed),
        HEIGHT.load(Ordering::Relaxed),
    );
    let cols = w / CELL_W;
    let rows = h / CELL_H;
    if col >= cols || row >= rows {
        return;
    }
    let ox = col * CELL_W;
    let oy = row * CELL_H;
    // Black cell background first (glyph is sparse).
    fill_rect(ox, oy, CELL_W, CELL_H, 0x000000);
    // Column-major font: glyph[col] bit row → SCALE×SCALE block.
    for (cx, &bits) in glyph.iter().enumerate() {
        for ry in 0..8 {
            if bits & (1 << ry) != 0 {
                fill_rect(ox + cx * SCALE, oy + ry * SCALE, SCALE, SCALE, 0xFFFFFF);
            }
        }
    }
}

fn newline() {
    let (w, h) = (
        WIDTH.load(Ordering::Relaxed),
        HEIGHT.load(Ordering::Relaxed),
    );
    let rows = h / CELL_H;
    let r = ROW.load(Ordering::Relaxed) + 1;
    if r >= rows {
        scroll();
    } else {
        ROW.store(r, Ordering::Relaxed);
    }
    let _ = w;
}

/// Render a string onto the screen — the `Output` sink for the
/// kernel logger. No-ops when GOP was unavailable at boot.
pub fn write_str(s: &str) {
    if FB.load(Ordering::Relaxed) == 0 {
        return;
    }
    for &b in s.as_bytes() {
        match b {
            b'\n' => newline(),
            b'\r' => COL.store(0, Ordering::Relaxed),
            0x20..=0x7E => {
                draw_glyph(b);
                let (w, _h) = (
                    WIDTH.load(Ordering::Relaxed),
                    HEIGHT.load(Ordering::Relaxed),
                );
                let cols = w / CELL_W;
                let c = COL.load(Ordering::Relaxed) + 1;
                if c >= cols {
                    COL.store(0, Ordering::Relaxed);
                    newline();
                } else {
                    COL.store(c, Ordering::Relaxed);
                }
            }
            _ => {} // control/other bytes: skip
        }
    }
}

/// `Output` impl — fans into the kernel logger alongside debugcon
/// and COM1.
pub struct Gop;

impl Output for Gop {
    fn write_str(&mut self, s: &str) {
        write_str(s);
    }
}
