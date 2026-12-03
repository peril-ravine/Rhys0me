//! First ring-3 process: ELF loader + enter/exit machinery (P2-2).
//!
//! The user image is a **non-PIE** `x86_64-unknown-none` ELF linked at
//! a fixed vaddr (`-Ttext=0x2000000`), so "loading" is memcpy of
//! `PT_LOAD` segments onto already-mapped identity pages. Those pages
//! are reserved out of the pmm *before* page tables are built, then
//! flipped `U/S` after the image is in place — everything else in the
//! address space stays supervisor-only.
//!
//! Entry uses an iret frame pushed on the kernel stack; exit (SYS_EXIT
//! or a ring-3 fault) longjmps through `kernel_resume`, which `ret`s
//! back into `run()` at the `enter_user` call site — the kernel never
//! left its own stack.

use crate::gdt;
use crate::{console, memmap, paging, pmm};
use core::arch::{asm, global_asm};

/// Fixed vaddr (= phys, identity map) the user image is linked at.
pub const IMAGE_BASE: u64 = 0x200_0000;
/// 1 MiB reserved for image + future user heap — kept inside one
/// conventional range on the QEMU target.
const RESERVE_PAGES: usize = 256;

#[no_mangle]
static mut KERNEL_SAVE_RSP: u64 = 0;
static mut IMAGE_SPAN: (u64, u64) = (0, 0);
static mut STACK_SPAN: (u64, u64) = (0, 0);
static mut EXIT_CODE: u64 = u64::MAX;

/// Record the user exit/fault code for `run()` to report.
pub fn note_exit(code: u64) {
    // SAFETY: single-threaded; only the gate path writes, only run()
    // reads after the process is dead.
    unsafe { EXIT_CODE = code };
}

fn exit_code() -> u64 {
    // SAFETY: read after kernel_resume — the process can no longer run.
    unsafe { EXIT_CODE }
}

/// Is `[IMAGE_BASE, IMAGE_BASE + 1 MiB)` backed by conventional RAM?
/// If firmware ever places something else there, user mode is skipped
/// rather than scribbling over it.
pub fn image_range_ok() -> bool {
    let end = IMAGE_BASE + RESERVE_PAGES as u64 * 4096;
    memmap::regions().iter().any(|r| {
        r.ty == memmap::TY_CONVENTIONAL && IMAGE_BASE >= r.phys && end <= r.phys + r.pages * 4096
    })
}

/// Reserve the image range in the pmm — must run after `pmm::init`
/// but before `paging::init_and_switch` (page-table pages must not
/// land inside the range we're about to hand to ring 3).
pub fn reserve_image() {
    pmm::reserve(IMAGE_BASE, RESERVE_PAGES);
}

/// Does `[ptr, ptr+len)` lie entirely inside user-owned pages?
/// Syscall arguments are validated against the two spans the loader
/// populated — image and stack.
pub fn ptr_ok(ptr: u64, len: u64) -> bool {
    if len == 0 {
        return false;
    }
    let Some(end) = ptr.checked_add(len) else {
        return false;
    };
    // SAFETY: spans are written once by load() before user mode runs.
    unsafe {
        let in_span = |s: (u64, u64)| ptr >= s.0 && end <= s.1;
        in_span(IMAGE_SPAN) || in_span(STACK_SPAN)
    }
}

/// Load the embedded ELF and enter ring 3. Returns the process exit
/// code (or `u64::MAX` on loader failure, with `Err` describing why).
#[allow(unreachable_code)] // enter_user diverges; kernel_resume rets back here
pub fn run() -> Result<u64, &'static str> {
    let elf = include_bytes!(concat!(env!("OUT_DIR"), "/user-demo.elf"));
    let (entry, rsp) = load(elf)?;
    // SAFETY: entry/rsp point at the loaded image and allocated user
    // stack; both were just marked U/S. enter_user never returns
    // normally — control comes back via kernel_resume → ret.
    unsafe {
        enter_user(
            entry,
            rsp,
            gdt::USER_CS_RPL3 as u64,
            gdt::USER_DS_RPL3 as u64,
        )
    };
    Ok(exit_code())
}

extern "C" {
    /// Naked ring-3 entry — see the global_asm below. MS ABI args:
    /// rcx=entry rip, rdx=user rsp, r8=user cs, r9=user ss.
    ///
    /// Declared as returning `()` on purpose: it never returns via
    /// `ret` (it `iretq`s), but `kernel_resume` rets into the
    /// instruction after this call. A `-> !` signature would let LLVM
    /// mark that continuation unreachable and emit `ud2` there.
    fn enter_user(entry: u64, user_rsp: u64, user_cs: u64, user_ss: u64);
}

// enter_user must be naked: it has to see the *call-site* rsp (with
// the return address on top) so kernel_resume can `ret` back into
// run(). A Rust prologue would shift rsp and corrupt the resume.
global_asm!(
    ".globl enter_user",
    "enter_user:",
    // Save the kernel rsp — points at the return address into run().
    "  mov [rip + KERNEL_SAVE_RSP], rsp",
    // iret frame, pushed so RIP ends on top: SS,RSP,RFLAGS,CS,RIP.
    "  push r9",  // user ss
    "  push rdx", // user rsp
    "  push 0x2", // rflags: IF=0 — no IRQ sources exist yet
    "  push r8",  // user cs
    "  push rcx", // entry rip
    "  iretq",
);

/// Gate-exit landing pad: restore the kernel rsp saved by
/// `enter_user` and `ret` into `run()`. Called from `gate_common`'s
/// exit path; never returns.
#[no_mangle]
pub extern "C" fn kernel_resume() -> ! {
    // SAFETY: KERNEL_SAVE_RSP was written by enter_user before the
    // process started; it points at the return address into run().
    let rsp = unsafe { KERNEL_SAVE_RSP };
    unsafe {
        asm!("mov rsp, {0}", "ret", in(reg) rsp, options(noreturn));
    }
}

// ---- ELF64 loading -------------------------------------------------

fn rd16(e: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([e[off], e[off + 1]])
}
fn rd32(e: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([e[off], e[off + 1], e[off + 2], e[off + 3]])
}
fn rd64(e: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(e[off..off + 8].try_into().unwrap())
}

/// Parse the ELF, copy PT_LOAD segments to their vaddrs, mark the
/// span + a fresh user stack U/S, and return (entry, stack_top).
fn load(elf: &[u8]) -> Result<(u64, u64), &'static str> {
    if elf.len() < 64 || &elf[0..4] != b"\x7fELF" {
        return Err("user: bad ELF magic");
    }
    if elf[4] != 2 || elf[5] != 1 {
        return Err("user: not ELF64 little-endian");
    }
    if rd16(elf, 16) != 2 {
        return Err("user: not ET_EXEC");
    }
    if rd16(elf, 18) != 0x3E {
        return Err("user: not x86-64");
    }
    let entry = rd64(elf, 24);
    let phoff = rd64(elf, 32) as usize;
    let phentsize = rd16(elf, 54) as usize;
    let phnum = rd16(elf, 56) as usize;

    let mut lo = u64::MAX;
    let mut hi = 0u64;
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        if ph + 56 > elf.len() {
            return Err("user: truncated phdrs");
        }
        if rd32(elf, ph) != 1 {
            continue; // PT_LOAD only
        }
        let offset = rd64(elf, ph + 8) as usize;
        let vaddr = rd64(elf, ph + 16);
        let filesz = rd64(elf, ph + 32) as usize;
        let memsz = rd64(elf, ph + 40) as usize;
        if offset + filesz > elf.len() || vaddr < IMAGE_BASE {
            return Err("user: segment out of image range");
        }
        let seg_lo = vaddr & !0xFFF;
        let seg_hi = (vaddr + memsz as u64).next_multiple_of(4096);
        if seg_hi > IMAGE_BASE + RESERVE_PAGES as u64 * 4096 {
            return Err("user: segment exceeds reserved range");
        }
        lo = lo.min(seg_lo);
        hi = hi.max(seg_hi);

        // SAFETY: vaddr is inside the reserved, conventional, mapped
        // range; the kernel (supervisor) may write before U/S flips.
        unsafe {
            core::ptr::copy_nonoverlapping(elf.as_ptr().add(offset), vaddr as *mut u8, filesz);
            if memsz > filesz {
                core::ptr::write_bytes((vaddr + filesz as u64) as *mut u8, 0, memsz - filesz);
            }
        }
    }
    if lo == u64::MAX {
        return Err("user: no PT_LOAD segments");
    }

    // Hand the image span to ring 3.
    let mut p = lo;
    while p < hi {
        paging::set_user(p);
        p += 4096;
    }
    // SAFETY: spans written before any gate can run.
    unsafe {
        IMAGE_SPAN = (lo, hi);
    }

    // User stack: 16 contiguous pages anywhere in conventional RAM.
    let stack = pmm::alloc_contiguous(16).ok_or("user: out of memory for stack")?;
    for k in 0..16u64 {
        paging::set_user(stack + k * 4096);
    }
    let stack_top = stack + 16 * 4096;
    // SAFETY: as above.
    unsafe {
        STACK_SPAN = (stack, stack_top);
    }

    console::write_str("user image loaded — entering ring 3\n");
    Ok((entry, stack_top - 16))
}
