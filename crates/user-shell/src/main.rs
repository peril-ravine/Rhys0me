//! OS0 ring-3 shell — the first display-server composite
//! (P3-2, ADR 0006). Owns the fb0 scanout through capability-checked
//! syscalls: background, title, live resource list, and an input
//! line with keyboard echo + block cursor. Reads kbd0/mouse0 event
//! rings via syscalls 11/12. Runs forever — kernel services (PCIe
//! hotplug poll, input drain, snapshot saves) tick on every
//! scheduler pass, so a never-exiting shell doesn't starve them.
//!
//! All state lives on the stack — no pointer-bearing statics. The
//! loader rebases link-time pointers per slot (user::load), but
//! pointer-free data is simply safer under every addressing model.

#![no_std]
#![no_main]

use core::panic::PanicInfo;
use user_rt::*;

/// Font cell — 11x22 Terminus glyph + padding, matching the kernel
/// console's geometry (non-square cells).
const CELL_W: usize = 12;
const CELL_H: usize = 24;
const MAX_LINE: usize = 96;
const MAX_LIST: usize = 34;

// 0xRRGGBB
const BG: u32 = 0x0A_0A_14;
const FG: u32 = 0xD8_D8_E0;
const DIM: u32 = 0x60_60_78;
const ACCENT: u32 = 0x4A_6C_F7;
const TITLE: u32 = 0x7C_9C_FF;
const CURSOR: u32 = 0xE8_E8_F0;
const MOUSE: u32 = 0xF0_70_40;

/// OS0 logo mark — RGB565 row-major from
/// docs/brand/trellis-os0-logo.png, alpha flattened on BG.
const LOGO_W: usize = 343;
const LOGO_H: usize = 364;
/// Displayed size — nearest-neighbor scaled at draw time.
const ICON_H: usize = 64;
const ICON_W: usize = LOGO_W * ICON_H / LOGO_H; // ~60
static LOGO: &[u8] = include_bytes!("os0_logo.bin");

// evdev event types/codes (linux input-event-codes.h subset)
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const KEY_ESC: u16 = 1;
const KEY_BACKSPACE: u16 = 14;
const KEY_ENTER: u16 = 28;
const KEY_LSHIFT: u16 = 42;
const KEY_RSHIFT: u16 = 54;
const KEY_SPACE: u16 = 57;

/// PackedEvent — must match the kernel's 16-byte layout. `tsc` is
/// carried for future timestamp display; unread for now.
#[repr(C)]
#[derive(Clone, Copy, Default)]
#[allow(dead_code)]
struct PackedEvent {
    tsc: u64,
    event_type: u16,
    code: u16,
    value: u32,
}

struct Shell {
    fb: u64,
    kbd: u64,
    mouse: u64,
    w: usize,
    h: usize,
    cols: usize,
    rows: usize,
    input: [u8; MAX_LINE],
    input_len: usize,
    shift: bool,
    mx: i32,
    my: i32,
    drawn_mouse: bool,
}

#[no_mangle]
pub unsafe extern "C" fn _start() -> ! {
    main();
}

unsafe fn main() -> ! {
    let (fb, kbd, mouse) = find_devices();
    if fb == u64::MAX {
        // No scanout — nothing to composite onto. Still consume
        // input so the demo path stays exercised, then idle.
        loop {
            syscall3(SYS_YIELD, 0, 0, 0);
        }
    }

    let mut info = [0u32; 4];
    syscall3(SYS_FB_INFO, fb, info.as_mut_ptr() as u64, 0);
    let (w, h) = (info[0] as usize, info[1] as usize);

    let mut sh = Shell {
        fb,
        kbd,
        mouse,
        w,
        h,
        cols: w / CELL_W,
        rows: h / CELL_H,
        input: [0u8; MAX_LINE],
        input_len: 0,
        shift: false,
        mx: (w / 2) as i32,
        my: (h / 2) as i32,
        drawn_mouse: false,
    };

    draw_desktop(&mut sh);
    draw_input(&mut sh);

    let mut evs = [PackedEvent::default(); 16];
    loop {
        drain(&mut sh, &mut evs);
        syscall3(SYS_YIELD, 0, 0, 0);
    }
}

/// Find fb0/kbd0/mouse0 by catalog name — same discovery path the
/// demo uses (reg_enum + reg_name through the gate).
unsafe fn find_devices() -> (u64, u64, u64) {
    let mut fb = u64::MAX;
    let mut kbd = u64::MAX;
    let mut mouse = u64::MAX;
    for i in 0..96u64 {
        let e = syscall3(SYS_REG_ENUM, i, 0, 0);
        if e == u64::MAX {
            break;
        }
        let id = e & 0xFFFF_FFFF;
        let mut nb = [0u8; 16];
        let nl = syscall3(SYS_REG_NAME, id, nb.as_mut_ptr() as u64, 16);
        if nl == u64::MAX || nl == 0 || nl > 16 {
            continue;
        }
        let name = &nb[..nl as usize];
        // name_is over `match b"fb0"` — keeps name matching on the
        // obviously-correct byte path; see user_rt::name_is docs.
        if name_is(name, b"fb0") {
            fb = id;
        } else if name_is(name, b"kbd0") {
            kbd = id;
        } else if name_is(name, b"mouse0") {
            mouse = id;
        }
    }
    (fb, kbd, mouse)
}

// ---- drawing -------------------------------------------------------

#[inline]
unsafe fn fb_fill(sh: &Shell, x: usize, y: usize, w: usize, h: usize, rgb: u32) {
    syscall6(SYS_FB_FILL, sh.fb, x as u64, y as u64, w as u64, h as u64, rgb as u64);
}

#[inline]
unsafe fn fb_glyph(sh: &Shell, col: usize, row: usize, ch: u8, color: u32) {
    syscall6(
        SYS_FB_GLYPH,
        sh.fb,
        (col * CELL_W) as u64,
        (row * CELL_H) as u64,
        1,
        ch as u64,
        color as u64,
    );
}

/// Draw a byte string at cell (col,row), clipped to the screen.
unsafe fn text(sh: &Shell, col: usize, row: usize, s: &[u8], color: u32) {
    if row >= sh.rows {
        return;
    }
    for (i, &c) in s.iter().enumerate() {
        let cc = col + i;
        if cc >= sh.cols {
            break;
        }
        fb_glyph(sh, cc, row, c, color);
    }
}

/// Fill a cell row's background across the full width.
unsafe fn clear_row(sh: &Shell, row: usize) {
    fb_fill(sh, 0, row * CELL_H, sh.w, CELL_H, BG);
}

/// Scale LOGO (343x364 RGB565) down to ICON_W x ICON_H by
/// nearest-neighbor into a stack buffer, then blit at (16,8).
unsafe fn draw_logo(sh: &Shell) {
    let mut buf = [0u8; ICON_W * ICON_H * 2];
    for dy in 0..ICON_H {
        let sy = dy * LOGO_H / ICON_H;
        for dx in 0..ICON_W {
            let sx = dx * LOGO_W / ICON_W;
            let sk = (sy * LOGO_W + sx) * 2;
            let dk = (dy * ICON_W + dx) * 2;
            buf[dk] = LOGO[sk];
            buf[dk + 1] = LOGO[sk + 1];
        }
    }
    syscall6(
        SYS_FB_BLIT,
        sh.fb,
        buf.as_ptr() as u64,
        16,
        8,
        ICON_W as u64,
        ICON_H as u64,
    );
}

/// First composite: dark background, title bar, separator, live
/// resource list, status line. Everything after is event-driven.
unsafe fn draw_desktop(sh: &mut Shell) {
    fb_fill(sh, 0, 0, sh.w, sh.h, BG);

    draw_logo(sh);
    text(sh, 8, 1, b"O S 0", TITLE);
    text(sh, 8, 2, b"operating system zero - ring-3 shell", DIM);
    fb_fill(sh, 0, 4 * CELL_H + CELL_H / 2, sh.w, 2, DIM);

    // Resource list — names via reg_name, hex id fallback.
    let n = syscall3(SYS_REG_COUNT, 0, 0, 0);
    let n = n.min(MAX_LIST as u64) as usize;
    let mut row = 6usize;
    for i in 0..n {
        let e = syscall3(SYS_REG_ENUM, i as u64, 0, 0);
        if e == u64::MAX {
            break;
        }
        let id = e & 0xFFFF_FFFF;
        let mut nb = [0u8; 16];
        let nl = syscall3(SYS_REG_NAME, id, nb.as_mut_ptr() as u64, 16);
        if nl != u64::MAX && nl > 0 && nl <= 16 {
            text(sh, 3, row, &nb[..nl as usize], FG);
        } else {
            // No name — print the raw id as hex.
            let mut buf = [0u8; 10];
            buf[0] = b'0';
            buf[1] = b'x';
            let mut v = id;
            for k in (2..10).rev() {
                let d = (v & 0xF) as u8;
                buf[k] = if d < 10 { b'0' + d } else { b'a' + d - 10 };
                v >>= 4;
            }
            text(sh, 3, row, &buf, DIM);
        }
        row += 1;
        if row >= sh.rows.saturating_sub(4) {
            break;
        }
    }

    // Status line: device ids + hint.
    let status_row = sh.rows.saturating_sub(1);
    clear_row(sh, status_row);
    let mut st = [0u8; 64];
    let mut p = 0usize;
    for (tag, id) in [(b"fb=" as &[u8], sh.fb), (b" kbd=" as &[u8], sh.kbd), (b" mouse=" as &[u8], sh.mouse)] {
        for &b in tag {
            st[p] = b;
            p += 1;
        }
        // short hex id (low 8 digits is enough to tell devices apart)
        let mut v = id & 0xFFFF_FFFF;
        for k in (0..8).rev() {
            let d = (v & 0xF) as u8;
            st[p + k] = if d < 10 { b'0' + d } else { b'a' + d - 10 };
            v >>= 4;
        }
        p += 8;
    }
    text(sh, 1, status_row, &st[..p], DIM);
}

/// Input line at rows-2: "> " prompt + buffer + block cursor.
unsafe fn draw_input(sh: &mut Shell) {
    let row = sh.rows.saturating_sub(2);
    clear_row(sh, row);
    text(sh, 1, row, b"> ", ACCENT);
    let n = sh.input_len.min(sh.cols.saturating_sub(4));
    text(sh, 3, row, &sh.input[..n], FG);
    // Block cursor: filled cell with the char (or space) in BG.
    let cx = 3 + n;
    let cur_char = if n < sh.input_len {
        sh.input[n]
    } else {
        b' '
    };
    fb_fill(sh, cx * CELL_W, row * CELL_H, CELL_W, CELL_H, CURSOR);
    syscall6(
        SYS_FB_GLYPH,
        sh.fb,
        (cx * CELL_W) as u64,
        (row * CELL_H) as u64,
        1,
        cur_char as u64,
        BG as u64,
    );
}

// ---- input ---------------------------------------------------------

/// evdev code → ASCII, honoring shift for letters. Returns None for
/// keys we don't map (function keys, modifiers-as-text, etc.).
fn key_char(code: u16, shift: bool) -> Option<u8> {
    let c = match code {
        2..=11 => b'1' + (code - 2) as u8, // 1..0 row → wrap below
        12 => b'-',
        13 => b'=',
        16..=25 => {
            // q w e r t y u i o p
            let base = b"qwertyuiop";
            base[(code - 16) as usize]
        }
        26 => b'[',
        27 => b']',
        30..=38 => {
            let base = b"asdfghjkl";
            base[(code - 30) as usize]
        }
        39 => b';',
        40 => b'\'',
        41 => b'`',
        43 => b'\\',
        44..=50 => {
            let base = b"zxcvbnm";
            base[(code - 44) as usize]
        }
        51 => b',',
        52 => b'.',
        53 => b'/',
        KEY_SPACE => b' ',
        _ => return None,
    };
    // digits row: code 2..=11 gives '1'..'9','0' — fix the 0 case.
    let c = if (2..=11).contains(&code) && code == 11 {
        b'0'
    } else {
        c
    };
    if shift && c.is_ascii_lowercase() {
        Some(c - 32)
    } else {
        Some(c)
    }
}

/// Drain both input devices once; process every pending event.
unsafe fn drain(sh: &mut Shell, evs: &mut [PackedEvent; 16]) {
    for (id, is_kbd) in [(sh.kbd, true), (sh.mouse, false)] {
        if id == u64::MAX {
            continue;
        }
        let p = syscall3(SYS_INPUT_POLL, id, 0, 0);
        if p == u64::MAX || p == 0 {
            continue;
        }
        let n = syscall3(
            SYS_INPUT_READ,
            id,
            evs.as_mut_ptr() as u64,
            (evs.len() * 16) as u64,
        );
        if n == u64::MAX {
            continue;
        }
        for e in &evs[..n as usize] {
            if is_kbd {
                on_key(sh, e);
            } else {
                on_mouse(sh, e);
            }
        }
    }
}

unsafe fn on_key(sh: &mut Shell, e: &PackedEvent) {
    if e.event_type != EV_KEY {
        return;
    }
    match e.code {
        KEY_LSHIFT | KEY_RSHIFT => {
            sh.shift = e.value != 0;
            return;
        }
        _ => {}
    }
    if e.value != 1 {
        return; // press only — releases/repeats ignored for now
    }
    match e.code {
        KEY_ESC => unsafe { exit(0) }, // dev convenience: ESC leaves shell
        KEY_BACKSPACE => {
            if sh.input_len > 0 {
                sh.input_len -= 1;
                sh.input[sh.input_len] = 0;
                draw_input(sh);
            }
        }
        KEY_ENTER => {
            // Commit line: clear for the next command (history is a
            // later milestone — the echo itself is the proof).
            sh.input_len = 0;
            draw_input(sh);
        }
        c => {
            if let Some(ch) = key_char(c, sh.shift) {
                if sh.input_len < MAX_LINE {
                    sh.input[sh.input_len] = ch;
                    sh.input_len += 1;
                    draw_input(sh);
                }
            }
        }
    }
}

/// Mouse: EV_ABS carries absolute axes (tablet), EV_REL deltas.
/// virtio-tablet abs range is device-defined; we clamp to screen —
/// exact normalization is a P3-4/hardware question.
unsafe fn on_mouse(sh: &mut Shell, e: &PackedEvent) {
    match e.event_type {
        EV_ABS => {
            // Assume 0..=32767 device range → screen pixels.
            let v = e.value as i32;
            let (nx, ny) = match e.code {
                0 => (v * sh.w as i32 / 32768, sh.my),
                1 => (sh.mx, v * sh.h as i32 / 32768),
                _ => return,
            };
            move_mouse(sh, nx.clamp(0, sh.w as i32 - 1), ny.clamp(0, sh.h as i32 - 1));
        }
        EV_REL => {
            if e.code == 0 || e.code == 1 {
                let d = e.value as i32;
                let (nx, ny) = if e.code == 0 {
                    (sh.mx + d, sh.my)
                } else {
                    (sh.mx, sh.my + d)
                };
                move_mouse(sh, nx.clamp(0, sh.w as i32 - 1), ny.clamp(0, sh.h as i32 - 1));
            }
        }
        _ => {}
    }
}

/// Erase the old cursor cell, draw the new one — a small filled
/// square, no sprite machinery needed at this scale.
unsafe fn move_mouse(sh: &mut Shell, nx: i32, ny: i32) {
    const S: usize = 10;
    if sh.drawn_mouse {
        fb_fill(sh, sh.mx as usize, sh.my as usize, S, S, BG);
    }
    fb_fill(sh, nx as usize, ny as usize, S, S, MOUSE);
    sh.mx = nx;
    sh.my = ny;
    sh.drawn_mouse = true;
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    unsafe { syscall3(SYS_EXIT, 0xEE, 0, 0) };
    loop {
        core::hint::spin_loop();
    }
}
