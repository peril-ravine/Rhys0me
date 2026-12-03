//! Trellis user-space demo — runs in ring 3 on x86-64 (ABI v1).
//!
//! Syscall ABI v1 (ADR 0005, `int 0x80` gate):
//!   rax = call number, rdi/rsi/rdx = args, return value in rax.
//!   0=exit(rdi=code) 1=write(rdi=buf,rsi=len) 2=reg_count
//!   3=yield 4=reg_enum(rdi=index)→packed 5=register(rdi=rtype,rsi=caps)
//!   6=authorize(rdi=id,rsi=caps)→0/err 7=misbehave(rdi=id)→0/err
//!   8=snapshot_request 9=get_pid→ResourceId raw 10=reg_name(rdi=id,
//!   rsi=buf,rdx=len)→name len
//!  11=input_poll(rdi=id)→pending count 12=input_read(rdi=id,rsi=buf,
//!   rdx=len)→event count. Event = {u64 tsc,u16 type,u16 code,
//!   u32 value} = 16 bytes, evdev-shaped.
//!
//! reg_enum packs rax = id[31:0] | rtype[39:32] | trust[47:40] |
//! presence[55:48]. caps_mask bits: 1=R 2=W 4=X 8=S. rtype: 4=Sensor.

#![no_std]
#![no_main]

use core::arch::asm;
use core::panic::PanicInfo;

const SYS_EXIT: u64 = 0;
const SYS_WRITE: u64 = 1;
const SYS_REG_COUNT: u64 = 2;
const SYS_YIELD: u64 = 3;
const SYS_REG_ENUM: u64 = 4;
const SYS_REGISTER: u64 = 5;
const SYS_AUTHORIZE: u64 = 6;
const SYS_MISBEHAVE: u64 = 7;
const SYS_SNAPSHOT_REQ: u64 = 8;
const SYS_GET_PID: u64 = 9;
const SYS_REG_NAME: u64 = 10;
const SYS_INPUT_POLL: u64 = 11;
const SYS_INPUT_READ: u64 = 12;

const RT_SENSOR: u64 = 4;
const CAP_READ: u64 = 1;
const CAP_WRITE: u64 = 2;

// Message buffers are [u8; N] arrays, NOT &[u8] statics: a slice
// static stores an absolute link-time pointer, which only resolves
// correctly in slot 0 (loaded at IMAGE_BASE). Slot 1's copy would
// dereference slot 0's memory — ptr_ok rejects it, silently eating
// every message. Array .as_ptr() is RIP-relative → correct per slot.
static MSG_HELLO: [u8; 30] = *b"[ring3] hello from user space\n";
static MSG_REGS: [u8; 29] = *b"[ring3] registry resources = ";
static MSG_PID: [u8; 16] = *b"[ring3] pid = 0x";
static MSG_MINE: [u8; 37] = *b"[ring3] registered own sensor id = 0x";
static MSG_AUTHZ: [u8; 33] = *b"[ring3] authorize uart0 write -> ";
static MSG_MIS: [u8; 34] = *b"[ring3] misbehave(self sensor) -> ";
static MSG_SNAP: [u8; 27] = *b"[ring3] snapshot requested\n";
static MSG_NAME: [u8; 22] = *b"[ring3] name(uart0) = ";
static MSG_INP: [u8; 20] = *b"[ring3] input kbd=0x";
static MSG_INP2: [u8; 9] = *b" mouse=0x";
static MSG_WAIT: [u8; 22] = *b" - waiting for events\n";
static MSG_EV: [u8; 16] = *b"[ring3] ev ty=0x";
static MSG_EVC: [u8; 5] = *b" c=0x";
static MSG_EVV: [u8; 5] = *b" v=0x";
static MSG_INPDONE: [u8; 24] = *b"[ring3] input wait done\n";
static MSG_TIMEOUT: [u8; 36] = *b"[ring3] input: no events before cap\n";
static MSG_DENY: [u8; 17] = *b"denied(expected)\n";
static MSG_OK: [u8; 3] = *b"ok\n";
static MSG_BAD: [u8; 6] = *b"error\n";
static NL: [u8; 1] = *b"\n";

#[no_mangle]
pub unsafe extern "C" fn _start() -> ! {
    syscall3(SYS_WRITE, MSG_HELLO.as_ptr() as u64, MSG_HELLO.len() as u64, 0);
    syscall3(SYS_YIELD, 0, 0, 0); // let the sibling process interleave

    let pid = syscall3(SYS_GET_PID, 0, 0, 0);
    syscall3(SYS_WRITE, MSG_PID.as_ptr() as u64, MSG_PID.len() as u64, 0);
    print_hex(pid);
    syscall3(SYS_WRITE, NL.as_ptr() as u64, 1, 0);

    // Register a resource the process owns, then look at the registry.
    let mine = syscall3(SYS_REGISTER, RT_SENSOR, CAP_READ, 0);
    syscall3(SYS_WRITE, MSG_MINE.as_ptr() as u64, MSG_MINE.len() as u64, 0);
    print_hex(mine);
    syscall3(SYS_WRITE, NL.as_ptr() as u64, 1, 0);

    let n = syscall3(SYS_REG_COUNT, 0, 0, 0);
    syscall3(SYS_WRITE, MSG_REGS.as_ptr() as u64, MSG_REGS.len() as u64, 0);
    print_dec(n);
    syscall3(SYS_WRITE, NL.as_ptr() as u64, 1, 0);

    // Capability check against uart0 (first registry entry) — this
    // process holds no grant, so the kernel must deny it. Fetch the
    // real ResourceId via reg_enum rather than guessing the handle.
    let uart = syscall3(SYS_REG_ENUM, 0, 0, 0) & 0xFFFF_FFFF;
    let authz = syscall3(SYS_AUTHORIZE, uart, CAP_WRITE, 0);
    syscall3(SYS_WRITE, MSG_AUTHZ.as_ptr() as u64, MSG_AUTHZ.len() as u64, 0);
    if authz == 0 {
        syscall3(SYS_WRITE, MSG_OK.as_ptr() as u64, MSG_OK.len() as u64, 0);
    } else {
        syscall3(SYS_WRITE, MSG_DENY.as_ptr() as u64, MSG_DENY.len() as u64, 0);
    }

    // Report our own sensor's misbehavior — demotes its trust and
    // feeds the reputation axis through the kernel path.
    let mis = syscall3(SYS_MISBEHAVE, mine, 0, 0);
    syscall3(SYS_WRITE, MSG_MIS.as_ptr() as u64, MSG_MIS.len() as u64, 0);
    if mis == 0 {
        syscall3(SYS_WRITE, MSG_OK.as_ptr() as u64, MSG_OK.len() as u64, 0);
    } else {
        syscall3(SYS_WRITE, MSG_BAD.as_ptr() as u64, MSG_BAD.len() as u64, 0);
    }

    // Discovery: fetch uart0's catalog name back through the gate.
    let mut namebuf = [0u8; 16];
    let nlen = syscall3(SYS_REG_NAME, uart, namebuf.as_mut_ptr() as u64, 16);
    syscall3(SYS_WRITE, MSG_NAME.as_ptr() as u64, MSG_NAME.len() as u64, 0);
    if nlen != u64::MAX && nlen > 0 {
        syscall3(SYS_WRITE, namebuf.as_ptr() as u64, nlen, 0);
    } else {
        syscall3(SYS_WRITE, MSG_BAD.as_ptr() as u64, MSG_BAD.len() as u64, 0);
    }
    syscall3(SYS_WRITE, NL.as_ptr() as u64, 1, 0);

    // P3-1: input devices — discover kbd0/mouse0 by catalog name,
    // then poll/read events. Only ONE process does this (even pid):
    // both share each device's ring, so a single consumer keeps the
    // console output readable and the semantics honest — first reader
    // wins. The bounded wait gives the QEMU monitor a window to
    // inject keys.
    if pid & 1 == 0 {
        let (kbd, mouse) = find_input();
        syscall3(SYS_WRITE, MSG_INP.as_ptr() as u64, MSG_INP.len() as u64, 0);
        print_hex(kbd);
        syscall3(SYS_WRITE, MSG_INP2.as_ptr() as u64, MSG_INP2.len() as u64, 0);
        print_hex(mouse);
        syscall3(SYS_WRITE, MSG_WAIT.as_ptr() as u64, MSG_WAIT.len() as u64, 0);

        let mut evbuf = [PackedEvent::default(); 8];
        let mut seen_kbd = kbd == u64::MAX;
        let mut seen_mouse = mouse == u64::MAX;
        let mut any = false;
        // Read BOTH devices every iteration — "seen" only gates loop
        // exit, never stops the drain (first read would otherwise
        // strand later events in the ring). Bounded wait gives the
        // QEMU monitor a window to inject keys; the mouse gets a
        // shorter leash since QEMU's HMP can't drive a tablet's
        // absolute axes.
        for spin in 0..300_000u64 {
            for (id, is_kbd) in [(kbd, true), (mouse, false)] {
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
                    evbuf.as_mut_ptr() as u64,
                    (evbuf.len() * 16) as u64,
                );
                if n == u64::MAX {
                    continue;
                }
                for e in &evbuf[..n as usize] {
                    print_event(e);
                }
                any = true;
                if is_kbd {
                    seen_kbd = true;
                } else {
                    seen_mouse = true;
                }
            }
            // Exit once both devices produced events, or at the hard
            // cap — the cap also bounds the no-input case so idle is
            // still reached promptly. Reads continue every iteration
            // until then, so late keys aren't stranded.
            if (seen_kbd && seen_mouse) || spin > 150_000 {
                break;
            }
            syscall3(SYS_YIELD, 0, 0, 0);
        }
        let done_msg: &[u8] = if any { &MSG_INPDONE } else { &MSG_TIMEOUT };
        syscall3(
            SYS_WRITE,
            done_msg.as_ptr() as u64,
            done_msg.len() as u64,
            0,
        );
    }

    // Ask the kernel to persist the registry after we finish. Both
    // processes set the same flag — idempotent, one save per boot.
    syscall3(SYS_SNAPSHOT_REQ, 0, 0, 0);
    syscall3(SYS_WRITE, MSG_SNAP.as_ptr() as u64, MSG_SNAP.len() as u64, 0);

    syscall3(SYS_YIELD, 0, 0, 0);
    // Exit code = low byte of pid — distinct per process slot.
    syscall3(SYS_EXIT, pid & 0xFF, 0, 0);
    loop {
        asm!("hlt", options(nomem, nostack));
    }
}

#[inline]
unsafe fn syscall3(n: u64, a: u64, b: u64, c: u64) -> u64 {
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

unsafe fn print_hex(v: u64) {
    let mut buf = [0u8; 16];
    for i in 0..16 {
        let d = (v >> ((15 - i) * 4)) as u8 & 0xF;
        buf[i] = if d < 10 { b'0' + d } else { b'a' + d - 10 };
    }
    syscall3(SYS_WRITE, buf.as_ptr() as u64, 16, 0);
}

unsafe fn print_dec(v: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    let mut v = v;
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    syscall3(SYS_WRITE, buf[i..].as_ptr() as u64, (buf.len() - i) as u64, 0);
}

/// evdev-shaped event as delivered by syscall 12 — must match the
/// kernel's PackedEvent layout (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PackedEvent {
    tsc: u64,
    event_type: u16,
    code: u16,
    value: u32,
}

/// Scan the registry for the input devices by catalog name.
unsafe fn find_input() -> (u64, u64) {
    let mut kbd = u64::MAX;
    let mut mouse = u64::MAX;
    for i in 0..64u64 {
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
        if name == b"kbd0" {
            kbd = id;
        } else if name == b"mouse0" {
            mouse = id;
        }
    }
    (kbd, mouse)
}

unsafe fn print_event(e: &PackedEvent) {
    syscall3(SYS_WRITE, MSG_EV.as_ptr() as u64, MSG_EV.len() as u64, 0);
    print_hex(e.event_type as u64);
    syscall3(SYS_WRITE, MSG_EVC.as_ptr() as u64, MSG_EVC.len() as u64, 0);
    print_hex(e.code as u64);
    syscall3(SYS_WRITE, MSG_EVV.as_ptr() as u64, MSG_EVV.len() as u64, 0);
    print_hex(e.value as u64);
    syscall3(SYS_WRITE, NL.as_ptr() as u64, 1, 0);
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    // Ring-3 panic: exit with a distinctive code so the kernel log
    // shows the fault path rather than a silent hang.
    unsafe { syscall3(SYS_EXIT, 0xEE, 0, 0) };
    loop {
        core::hint::spin_loop();
    }
}
