//! Trellis user-space demo — runs in ring 3 on x86-64 (ABI v1).
//!
//! Syscall ABI v1 (ADR 0005, `int 0x80` gate):
//!   rax = call number, rdi/rsi/rdx = args, return value in rax.
//!   0=exit(rdi=code) 1=write(rdi=buf,rsi=len) 2=reg_count
//!   3=yield 4=reg_enum(rdi=index)→packed 5=register(rdi=rtype,rsi=caps)
//!   6=authorize(rdi=id,rsi=caps)→0/err 7=misbehave(rdi=id)→0/err
//!   8=snapshot_request 9=get_pid→ResourceId raw 10=reg_name(rdi=id,
//!   rsi=buf,rdx=len)→name len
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

const RT_SENSOR: u64 = 4;
const CAP_READ: u64 = 1;
const CAP_WRITE: u64 = 2;

static MSG_HELLO: &[u8] = b"[ring3] hello from user space\n";
static MSG_REGS: &[u8] = b"[ring3] registry resources = ";
static MSG_PID: &[u8] = b"[ring3] pid = 0x";
static MSG_MINE: &[u8] = b"[ring3] registered own sensor id = 0x";
static MSG_AUTHZ: &[u8] = b"[ring3] authorize uart0 write -> ";
static MSG_MIS: &[u8] = b"[ring3] misbehave(self sensor) -> ";
static MSG_SNAP: &[u8] = b"[ring3] snapshot requested\n";
static MSG_NAME: &[u8] = b"[ring3] name(uart0) = ";
static MSG_DENY: &[u8] = b"denied(expected)\n";
static MSG_OK: &[u8] = b"ok\n";
static MSG_BAD: &[u8] = b"error\n";
static NL: &[u8] = b"\n";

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

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    // Ring-3 panic: exit with a distinctive code so the kernel log
    // shows the fault path rather than a silent hang.
    unsafe { syscall3(SYS_EXIT, 0xEE, 0, 0) };
    loop {
        core::hint::spin_loop();
    }
}
