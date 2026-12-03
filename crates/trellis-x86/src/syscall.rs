//! Syscall ABI v0 dispatch — reached via the `int 0x80` gate
//! (ADR 0005: cooperative + `int`-gate first; `syscall` MSRs later).
//!
//! Convention (matches `user-demo`):
//!   rax = call number, rdi/rsi/rdx = args, return value in rax.
//!   0 = exit(code in rdi)     → kills the process, kernel resumes
//!   1 = write(buf=rdi, len=rsi) to the kernel console
//!   2 = registry resource count (kernel-mediated query)
//!
//! The kernel registry stays kernel-resident — ring 3 can only ask
//! questions through these mediated calls; `ResourceId`s are never
//! handed out.

use crate::idt::GateFrame;
use crate::{console, uart16550, user};
use core::slice;

/// Raw pointer to the kernel `Registry`, installed by `kernel_main`
/// after `Kernel::new`. The registry is only *read* here (resource
/// count), and the kernel is suspended inside `enter_user` for the
/// whole syscall — no mutation can race the read.
static mut REGISTRY_PTR: *const resource_core::Registry = core::ptr::null();

/// Install the registry pointer for syscall queries.
pub fn set_registry(reg: &resource_core::Registry) {
    // SAFETY: pointer is stored once at boot before any gate can run;
    // the referent (kernel.registry) outlives the kernel.
    unsafe { REGISTRY_PTR = reg };
}

/// Kernel entry point for every `int 0x80`. Returns 0 to iret back to
/// ring 3, 1 to abandon the process (SYS_EXIT).
pub fn dispatch(f: &mut GateFrame) -> u64 {
    match f.rax {
        0 => {
            user::note_exit(f.rdi);
            1
        }
        1 => {
            f.rax = sys_write(f.rdi, f.rsi);
            0
        }
        2 => {
            f.rax = sys_reg_count();
            0
        }
        _ => {
            f.rax = u64::MAX; // ENOSYS
            0
        }
    }
}

/// Validate the user buffer, then fan it out to debugcon + COM1 —
/// the same dual sink the kernel log uses.
fn sys_write(ptr: u64, len: u64) -> u64 {
    const MAX_WRITE: u64 = 4096;
    if len == 0 || len > MAX_WRITE || !user::ptr_ok(ptr, len) {
        return u64::MAX;
    }
    // SAFETY: ptr_ok verified [ptr, ptr+len) lies inside pages the
    // loader marked U/S — identity-mapped, so the raw pointer is
    // valid for both supervisor read and the length checked.
    let bytes = unsafe { slice::from_raw_parts(ptr as *const u8, len as usize) };
    for &b in bytes {
        console::write_byte(b);
        uart16550::write_byte(b);
    }
    0
}

fn sys_reg_count() -> u64 {
    // SAFETY: set_registry ran before user mode was entered; the
    // pointer is non-null and the registry is immutable during the
    // syscall (kernel suspended in enter_user).
    unsafe {
        let p = REGISTRY_PTR;
        if p.is_null() {
            return u64::MAX;
        }
        (*p).iter().count() as u64
    }
}
