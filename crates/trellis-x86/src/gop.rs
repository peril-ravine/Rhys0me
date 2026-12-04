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
//! Rendering is a fixed 11x22 sans-serif font (Terminus, converted
//! from the Uni3-Terminus22x11 console PSF) at 1x scale → 12x24
//! cells. Monochrome white-on-black; the kernel log already carries
//! level tokens so color adds little for bring-up.

use crate::font::{FONT, FONT_H, FONT_W};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use trellis_kernel::Output;
use uefi::proto::console::gop::{GraphicsOutput, PixelFormat};

/// Console cell — glyph + padding, top-left aligned.
const CELL_W: usize = FONT_W + 1; // 12
const CELL_H: usize = FONT_H + 2; // 24

/// Boot splash — OS0 banner pre-converted to RGB565 (row-major,
/// little-endian u16) from docs/brand/trellis-os0-splash.png; alpha
/// flattened on the brand navy #07151a. 778x368 ≈ 559 KiB embedded.
const LOGO_W: usize = 778;
const LOGO_H: usize = 368;
static LOGO: &[u8] = include_bytes!("splash_logo.bin");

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
/// Kernel text console on the GOP screen. Cleared permanently by the
/// first user-space fb_* draw — the display server owns scanout from
/// then on (ADR 0006). The panic path bypasses via write_str_force.
static TEXT_ACTIVE: AtomicUsize = AtomicUsize::new(1);
/// Display rotation fix-up for firmware that scans the framebuffer
/// sideways. ROT selects the pre-rotation applied to logical coords:
///   0 = none, 1 = 90° CW, 2 = 180°, 3 = 90° CCW.
/// QEMU/OVMF std-VGA is 0. (The Flex 5's sideways text was a
/// transposed font bug, not panel rotation — kept for real quirks.)
static ROT: AtomicUsize = AtomicUsize::new(0);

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

/// Decimal u64 → debugcon (no alloc in this crate).
fn dbg_dec(mut v: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    dbg(core::str::from_utf8(&buf[i..]).unwrap_or("?"));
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

/// Grab the GOP protocol, pick a sane mode, and remember it — MUST
/// run before ExitBootServices. Safe to call when no GOP exists.
pub fn init() {
    let Ok(handle) = uefi::boot::get_handle_for_protocol::<GraphicsOutput>() else {
        dbg("gop: no handle\r\n");
        return;
    };
    let Ok(mut gop) = uefi::boot::open_protocol_exclusive::<GraphicsOutput>(handle) else {
        dbg("gop: open failed\r\n");
        return;
    };

    // P3-2 modesetting: keep the firmware's mode when it's already
    // sane (>=1024x768, directly drivable); otherwise switch to the
    // smallest qualifying mode. ModeInfo is Copy — collect the Mode
    // (it carries its own index) then set_mode on the &mut handle.
    let cur = gop.current_mode_info();
    let (cw, ch) = cur.resolution();
    let cur_ok = mode_ok(&cur);
    if !(cw >= 1024 && ch >= 768 && cur_ok) {
        let mut pick: Option<uefi::proto::console::gop::Mode> = None;
        for m in gop.modes() {
            let (w, h) = m.info().resolution();
            if w >= 1024 && h >= 768 && mode_ok(m.info()) {
                let better = match &pick {
                    None => true,
                    Some(p) => {
                        let (pw, ph) = p.info().resolution();
                        (w * h) < (pw * ph)
                    }
                };
                if better {
                    pick = Some(m);
                }
            }
        }
        if let Some(m) = pick {
            if gop.set_mode(&m).is_ok() {
                dbg("gop: modeset ok\r\n");
            } else {
                dbg("gop: set_mode failed — keeping current\r\n");
            }
        } else {
            dbg("gop: no sane mode — keeping current\r\n");
        }
    }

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
    // Bring-up breadcrumb: which pixel path we're driving — a wrong
    // guess shows up as R/B-swapped colors, so log it always.
    dbg("gop: mode ");
    dbg_dec(w as u64);
    dbg("x");
    dbg_dec(h as u64);
    dbg(" bpp=");
    dbg_dec(bpp as u64);
    dbg(" stride=");
    dbg_dec(stride as u64);
    dbg(" fmt=");
    dbg(match fmt() {
        Fmt::Rgb => "rgb",
        Fmt::Bgr => "bgr",
        Fmt::Bitmask => "bitmask",
    });
    dbg("\r\n");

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

    // Panel-orientation fix-up, selected at build time
    // (TRELLIS_GOP_ROT in make-usb.sh). 0 = identity (QEMU).
    #[cfg(gop_rot90)]
    ROT.store(1, Ordering::Relaxed);
    #[cfg(gop_rot180)]
    ROT.store(2, Ordering::Relaxed);
    #[cfg(gop_rot270)]
    ROT.store(3, Ordering::Relaxed);

    clear_screen();
    splash();
}

/// Is this mode's pixel format directly drivable (not BltOnly)?
fn mode_ok(info: &uefi::proto::console::gop::ModeInfo) -> bool {
    !matches!(info.pixel_format(), PixelFormat::BltOnly)
}

/// Draw the boot logo centered horizontally near the top, then park
/// the text cursor on the first cell row below it. Runs while boot
/// services are still up — the framebuffer pointer is identity-mapped
/// at this stage, same as clear_screen.
fn splash() {
    if FB.load(Ordering::Relaxed) == 0 {
        return;
    }
    let (lw, lh) = dims();
    if lw < LOGO_W || lh < LOGO_H {
        return; // tiny mode — skip rather than clip
    }
    let x0 = (lw - LOGO_W) / 2; // centered
    // Upper third — leaves the lower half for boot text.
    let y0 = (lh - LOGO_H) / 3;
    for j in 0..LOGO_H {
        for i in 0..LOGO_W {
            let k = (j * LOGO_W + i) * 2;
            let v = u16::from_le_bytes([LOGO[k], LOGO[k + 1]]) as u32;
            let r = ((v >> 11) & 0x1F) * 255 / 31;
            let g = ((v >> 5) & 0x3F) * 255 / 63;
            let b = (v & 0x1F) * 255 / 31;
            put_px(x0 + i, y0 + j, (r << 16) | (g << 8) | b);
        }
    }
    // Text starts on the first cell row below the logo.
    ROW.store((y0 + LOGO_H) / CELL_H + 1, Ordering::Relaxed);
}

/// Boot-progress beacon column — one char slot per stamp.
static BEACON_COL: AtomicUsize = AtomicUsize::new(0);

/// Draw one FONT glyph's set bits at logical (x, y), 1x scale, fg
/// only — no cell background. Used by the boot beacon.
fn blit_glyph(x: usize, y: usize, ch: u8, rgb: u32) {
    let glyph = &FONT[ch as usize];
    for (ry, &bits) in glyph.iter().enumerate() {
        for cx in 0..FONT_W {
            if bits & (1 << cx) != 0 {
                put_px(x + cx, y + ry, rgb);
            }
        }
    }
}

fn beacon_stamp(c: u8, rgb: u32) {
    if FB.load(Ordering::Relaxed) == 0 {
        return;
    }
    let n = BEACON_COL.fetch_add(1, Ordering::Relaxed);
    // Top-left corner — clear of the centered splash logo and of
    // the kernel console (which starts below the logo).
    blit_glyph(8 + n * (FONT_W + 2), 8, c, rgb);
}

/// Paint "OS0" at the top-left of the framebuffer — the first
/// on-screen proof that the PE loaded, GOP located, and modesetting
/// succeeded. On the MBP (no serial) this is the earliest visible
/// sign of life; a frozen beacon later reads as the crash site.
pub fn beacon_banner() {
    BEACON_COL.store(0, Ordering::Relaxed);
    beacon_stamp(b'O', 0xE8E8F0);
    beacon_stamp(b'S', 0xE8E8F0);
    beacon_stamp(b'0', 0xE8E8F0);
}

/// Append one green stage marker — call at each pre-ExitBootServices
/// milestone. Last visible marker = last completed stage.
pub fn beacon(stage: u8) {
    beacon_stamp(stage, 0x40E070);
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

/// Logical (text-space) dimensions — swapped for quarter turns.
fn dims() -> (usize, usize) {
    let (w, h) = (
        WIDTH.load(Ordering::Relaxed),
        HEIGHT.load(Ordering::Relaxed),
    );
    match ROT.load(Ordering::Relaxed) {
        1 | 3 => (h, w),
        _ => (w, h),
    }
}

/// Map a logical pixel to physical framebuffer coords.
/// Returns None when the logical point falls outside the logical
/// screen (which is exactly the physical screen, rotated).
fn to_phys(lx: usize, ly: usize) -> Option<(usize, usize)> {
    let (w, h) = (
        WIDTH.load(Ordering::Relaxed),
        HEIGHT.load(Ordering::Relaxed),
    );
    let rot = ROT.load(Ordering::Relaxed);
    let (lw, lh) = dims();
    if lx >= lw || ly >= lh {
        return None;
    }
    Some(match rot {
        1 => (w - 1 - ly, lx),
        2 => (w - 1 - lx, h - 1 - ly),
        3 => (ly, h - 1 - lx),
        _ => (lx, ly),
    })
}

#[inline]
fn put_px(lx: usize, ly: usize, rgb: u32) {
    let base = FB.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    let Some((x, y)) = to_phys(lx, ly) else {
        return;
    };
    let stride = STRIDE.load(Ordering::Relaxed);
    let bpp = BPP.load(Ordering::Relaxed);
    // SAFETY: bounds checked above; framebuffer is identity-mapped RAM.
    let p = unsafe { (base as *mut u8).add(y * stride * bpp + x * bpp) };
    let r = (rgb >> 16) & 0xFF;
    let g = (rgb >> 8) & 0xFF;
    let b = rgb & 0xFF;
    match fmt() {
        Fmt::Rgb | Fmt::Bgr => {
            // UEFI 32-bit pixels are defined by BYTE order, not value:
            // Rgb = byte0 R, byte1 G, byte2 B (LE u32 = 0xXXBBGGRR);
            // Bgr = byte0 B, byte1 G, byte2 R (LE u32 = 0xXXRRGGBB).
            // (This was inverted until P3-2 — every target showed
            // R/B-swapped colors; caught by the shell's colored UI.)
            let px = match fmt() {
                Fmt::Rgb => (r) | (g << 8) | (b << 16),
                _ => (b) | (g << 8) | (r << 16),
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

/// Copy one pixel between logical coords — raw bpp bytes, used by
/// scroll so it works under every rotation.
fn copy_px(sx: usize, sy: usize, dx: usize, dy: usize) {
    let base = FB.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    let (Some((sx, sy)), Some((dx, dy))) = (to_phys(sx, sy), to_phys(dx, dy)) else {
        return;
    };
    let stride = STRIDE.load(Ordering::Relaxed);
    let bpp = BPP.load(Ordering::Relaxed);
    // SAFETY: to_phys bounds-checks; src/dst are distinct pixels.
    unsafe {
        let s = (base as *const u8).add(sy * stride * bpp + sx * bpp);
        let d = (base as *mut u8).add(dy * stride * bpp + dx * bpp);
        core::ptr::copy_nonoverlapping(s, d, bpp);
    }
}

fn clear_screen() {
    let (w, h) = dims();
    fill_rect(0, 0, w, h, 0x000000);
    COL.store(0, Ordering::Relaxed);
    ROW.store(0, Ordering::Relaxed);
}

fn scroll() {
    let (lw, lh) = dims();
    if FB.load(Ordering::Relaxed) == 0 {
        return;
    }
    let rows = lh / CELL_H;
    if rows < 2 {
        return;
    }
    // Logical-space scroll: every pixel moves up one cell row. The
    // src row is always CELL_H ahead of dst and we iterate top-down,
    // so nothing is clobbered before it's read — rotation-agnostic.
    for y in 0..(rows - 1) * CELL_H {
        for x in 0..lw {
            copy_px(x, y + CELL_H, x, y);
        }
    }
    fill_rect(0, (rows - 1) * CELL_H, lw, CELL_H, 0x000000);
    ROW.store(rows - 1, Ordering::Relaxed);
}

fn draw_glyph(c: u8) {
    let glyph = &FONT[c as usize];
    let col = COL.load(Ordering::Relaxed);
    let row = ROW.load(Ordering::Relaxed);
    let (lw, lh) = dims();
    let cols = lw / CELL_W;
    let rows = lh / CELL_H;
    if col >= cols || row >= rows {
        return;
    }
    let ox = col * CELL_W;
    let oy = row * CELL_H;
    // Black cell background first (glyph is sparse).
    fill_rect(ox, oy, CELL_W, CELL_H, 0x000000);
    // Row-major font: glyph[row] bit col → 1 framebuffer pixel.
    for (ry, &bits) in glyph.iter().enumerate() {
        for cx in 0..FONT_W {
            if bits & (1 << cx) != 0 {
                put_px(ox + cx, oy + ry, 0xFFFFFF);
            }
        }
    }
}

fn newline() {
    let (_lw, lh) = dims();
    let rows = lh / CELL_H;
    let r = ROW.load(Ordering::Relaxed) + 1;
    if r >= rows {
        scroll();
    } else {
        ROW.store(r, Ordering::Relaxed);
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

// ---- P3-2: user-space scanout primitives (fb0 resource ops) -------
//
// Everything below works in LOGICAL coordinates (rotation-adjusted)
// and is callable from syscall context. The first mutating op mutes
// the kernel text console — the display server owns scanout from
// then on; the panic path uses write_str_force and still shows.

/// (width, height, bytes-per-pixel, stride-pixels) of the logical
/// display — for the fb_info syscall. None when GOP is absent.
pub fn info() -> Option<(u32, u32, u32, u32)> {
    if FB.load(Ordering::Relaxed) == 0 {
        return None;
    }
    let (w, h) = dims();
    Some((
        w as u32,
        h as u32,
        BPP.load(Ordering::Relaxed) as u32,
        STRIDE.load(Ordering::Relaxed) as u32,
    ))
}

/// Retire the kernel text console — called by the first successful
/// user fb_* mutation. Idempotent.
pub fn mute_text_console() {
    TEXT_ACTIVE.store(0, Ordering::Relaxed);
}

/// Fill a logical-coord rect with an 0xRRGGBB color. Returns false
/// when GOP is absent (caller maps to u64::MAX).
pub fn fb_fill(x: usize, y: usize, w: usize, h: usize, rgb: u32) -> bool {
    if FB.load(Ordering::Relaxed) == 0 {
        return false;
    }
    fill_rect(x, y, w, h, rgb);
    mute_text_console();
    true
}

/// Draw one FONT_W×FONT_H glyph's set bits at logical pixel (x, y),
/// each font pixel scaled `scale`× — fg only, no background (the
/// caller fills the cell). Returns false when GOP is absent.
pub fn fb_glyph(x: usize, y: usize, scale: usize, ch: u8, fg: u32) -> bool {
    if FB.load(Ordering::Relaxed) == 0 || scale == 0 {
        return false;
    }
    let glyph = &FONT[ch as usize];
    for (ry, &bits) in glyph.iter().enumerate() {
        for cx in 0..FONT_W {
            if bits & (1 << cx) != 0 {
                fill_rect(x + cx * scale, y + ry * scale, scale, scale, fg);
            }
        }
    }
    mute_text_console();
    true
}

/// Blit a tightly-packed RGB565 bitmap (w*h*2 bytes, row-major) to
/// logical (x, y). Returns false on bad geometry/GOP.
pub fn fb_blit(src: &[u8], x: usize, y: usize, w: usize, h: usize) -> bool {
    if FB.load(Ordering::Relaxed) == 0 || src.len() < w * h * 2 || w == 0 || h == 0 {
        return false;
    }
    for j in 0..h {
        for i in 0..w {
            let k = (j * w + i) * 2;
            let v = u16::from_le_bytes([src[k], src[k + 1]]) as u32;
            let r = ((v >> 11) & 0x1F) * 255 / 31;
            let g = ((v >> 5) & 0x3F) * 255 / 63;
            let b = (v & 0x1F) * 255 / 31;
            put_px(x + i, y + j, ((r as u32) << 16) | ((g as u32) << 8) | b as u32);
        }
    }
    mute_text_console();
    true
}

/// Panic-path write that ignores the mute flag — a kernel fault must
/// reach the screen even after the display server owns scanout.
pub fn write_str_force(s: &str) {
    write_str_inner(s);
}

/// Render a string onto the screen — the `Output` sink for the
/// kernel logger. No-ops when GOP was unavailable at boot or the
/// display server has taken scanout (write_str_force bypasses).
pub fn write_str(s: &str) {
    if TEXT_ACTIVE.load(Ordering::Relaxed) == 0 {
        return;
    }
    write_str_inner(s);
}

fn write_str_inner(s: &str) {
    if FB.load(Ordering::Relaxed) == 0 {
        return;
    }
    for &b in s.as_bytes() {
        match b {
            b'\n' => newline(),
            b'\r' => COL.store(0, Ordering::Relaxed),
            0x20..=0x7E => {
                draw_glyph(b);
                let (lw, _lh) = dims();
                let cols = lw / CELL_W;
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
