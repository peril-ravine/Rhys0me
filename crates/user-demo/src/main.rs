//! Trellis user-space demo — runs in ring 3 on x86-64.
//!
//! Syscall ABI v0 (ADR 0005, `int 0x80` gate):
//!   rax = call number, rdi/rsi/rdx = args, return value in rax.
//!   0 = exit(code in rdi), 1 = write(buf=rdi, len=rsi) to kernel log,
//!   2 = registry resource count (kernel-mediated query).

#![no_std]
#![no_main]

use core::arch::asm;
use core::panic::PanicInfo;

const SYS_EXIT: u64 = 0;
const SYS_WRITE: u64 = 1;
const SYS_REG_COUNT: u64 = 2;

static MSG1: &[u8] = b"[ring3] hello from user space\n";
static MSG2: &[u8] = b"[ring3] asking kernel for registry size...\n";

#[no_mangle]
pub unsafe extern "C" fn _start() -> ! {
    syscall3(SYS_WRITE, MSG1.as_ptr() as u64, MSG1.len() as u64, 0);
    syscall3(SYS_WRITE, MSG2.as_ptr() as u64, MSG2.len() as u64, 0);
    let n = syscall3(SYS_REG_COUNT, 0, 0, 0);
    // Report the count back through the log.
    let mut buf = [0u8; 40];
    let s = b"[ring3] registry resources = ";
    buf[..s.len()].copy_from_slice(s);
    // Tiny u64->dec into the tail.
    let mut v = n;
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    buf[i - 1] = b'\n';
    syscall3(SYS_WRITE, buf[i - 1..].as_ptr() as u64, (buf.len() - i + 1) as u64, 0);
    syscall3(SYS_EXIT, 42, 0, 0);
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

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    // Ring-3 panic: exit with a distinctive code so the kernel log
    // shows the fault path rather than a silent hang.
    unsafe { syscall3(SYS_EXIT, 0xEE, 0, 0) };
    loop {
        core::hint::spin_loop();
    }
}
