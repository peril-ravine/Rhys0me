//! Shared ring-3 runtime for Trellis user binaries on x86-64.
//!
//! Syscall ABI v1 (ADR 0005, `int 0x80` gate): rax = call number,
//! rdi/rsi/rdx/rcx/r8/r9 = args (calls 0–12 use the first three,
//! 13–16 use all six), return value in rax.
//!
//!   0=exit(rdi=code) 1=write(rdi=buf,rsi=len) 2=reg_count
//!   3=yield 4=reg_enum(rdi=index)→packed 5=register(rdi=rtype,rsi=caps)
//!   6=authorize(rdi=id,rsi=caps)→0/err 7=misbehave(rdi=id)→0/err
//!   8=snapshot_request 9=get_pid→ResourceId raw
//!  10=reg_name(rdi=id,rsi=buf,rdx=len)→name len
//!  11=input_poll(rdi=id)→pending count
//!  12=input_read(rdi=id,rsi=buf,rdx=len)→event count
//!  13=fb_info(rdi=id,rsi=buf)→{w,h,bpp,stride} u32s
//!  14=fb_fill(rdi=id,rsi=x,rdx=y,rcx=w,r8=h,r9=rgb)
//!  15=fb_glyph(rdi=id,rsi=x,rdx=y,rcx=scale,r8=ch,r9=fg)
//!  16=fb_blit(rdi=id,rsi=src,rdx=x,rcx=y,r8=w,r9=h) — src RGB565
//!
//! reg_enum packs rax = id[31:0] | rtype[39:32] | trust[47:40] |
//! presence[55:48]. caps_mask bits: 1=R 2=W 4=X 8=S.

#![no_std]

use core::arch::asm;

pub const SYS_EXIT: u64 = 0;
pub const SYS_WRITE: u64 = 1;
pub const SYS_REG_COUNT: u64 = 2;
pub const SYS_YIELD: u64 = 3;
pub const SYS_REG_ENUM: u64 = 4;
pub const SYS_REGISTER: u64 = 5;
pub const SYS_AUTHORIZE: u64 = 6;
pub const SYS_MISBEHAVE: u64 = 7;
pub const SYS_SNAPSHOT_REQ: u64 = 8;
pub const SYS_GET_PID: u64 = 9;
pub const SYS_REG_NAME: u64 = 10;
pub const SYS_INPUT_POLL: u64 = 11;
pub const SYS_INPUT_READ: u64 = 12;
pub const SYS_FB_INFO: u64 = 13;
pub const SYS_FB_FILL: u64 = 14;
pub const SYS_FB_GLYPH: u64 = 15;
pub const SYS_FB_BLIT: u64 = 16;

/// Three-arg syscall — the ABI's original shape.
#[inline]
pub unsafe fn syscall3(n: u64, a: u64, b: u64, c: u64) -> u64 {
    let ret: u64;
    // int 0x80: rax=num, rdi/rsi/rdx=args; kernel returns rax.
    asm!(
        "int 0x80",
        inlateout("rax") n => ret,
        in("rdi") a,
        in("rsi") b,
        in("rdx") c,
        options(nostack)
    );
    ret
}

/// Six-arg syscall — calls 13–16 pass args in rcx/r8/r9 too. The
/// gate saves/restores every GP register, so all six survive.
#[inline]
pub unsafe fn syscall6(n: u64, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> u64 {
    let ret: u64;
    asm!(
        "int 0x80",
        inlateout("rax") n => ret,
        in("rdi") a,
        in("rsi") b,
        in("rdx") c,
        in("rcx") d,
        in("r8") e,
        in("r9") f,
        options(nostack)
    );
    ret
}

/// SYS_WRITE wrapper — kernel console + serial fan-out.
#[inline]
pub unsafe fn write(bytes: &[u8]) {
    syscall3(SYS_WRITE, bytes.as_ptr() as u64, bytes.len() as u64, 0);
}

/// SYS_EXIT wrapper — never returns.
#[inline]
pub unsafe fn exit(code: u64) -> ! {
    syscall3(SYS_EXIT, code, 0, 0);
    loop {
        core::hint::spin_loop();
    }
}

/// Byte-wise name compare — prefer this over `name == b"lit"`.
///
/// **History (P3-2):** slice-vs-bytestring `==` and `b"lit"` in
/// argument position both route through the ELF's GOT for the
/// element-compare/length helpers. `relocation-model=pic` leaves
/// GOT entries at *link-time* addresses (no .rela.dyn in a static
/// ET_EXEC); the kernel loader now rebases them per slot
/// (`user::load`), which fixed the underlying bug — but `name_is`
/// stays as the cheap, obviously-correct primitive for the tiny
/// name set we match on.
pub fn name_is(name: &[u8], want: &[u8]) -> bool {
    if name.len() != want.len() {
        return false;
    }
    for i in 0..name.len() {
        if name[i] != want[i] {
            return false;
        }
    }
    true
}
