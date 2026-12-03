//! First ring-3 processes: ELF loader + cooperative scheduler (P2-2/P2-3).
//!
//! The user image is a **non-PIE** `x86_64-unknown-none` ELF linked at
//! a fixed vaddr (`--image-base=0x2000000`), so "loading" is memcpy of
//! `PT_LOAD` segments onto already-mapped identity pages. Each process
//! slot gets its own 1 MiB region (slot base + segment offset) reserved
//! out of the pmm *before* page tables are built, then flipped `U/S`
//! after the image is in place — everything else stays supervisor-only.
//!
//! **Memory-model honesty (P2-3 scope):** all slots share one CR3, so
//! U/S pages are visible to *every* process — isolation is by
//! disjoint-range convention, not enforcement. Per-process page tables
//! are the real fix and land with the scheduler hardening milestone.
//!
//! Scheduling is cooperative: `enter_user` iret-frames into ring 3;
//! `SYS_YIELD`, `SYS_EXIT`, or a ring-3 fault returns control through
//! `kernel_resume`, which `ret`s back into the scheduler loop. The
//! kernel never leaves its own stack.

use crate::gdt;
use crate::{console, memmap, paging, pmm};
use core::arch::{asm, global_asm};

/// Fixed vaddr the user image is *linked* at — slot bases are added
/// to `(p_vaddr - IMAGE_BASE)` when copying segments.
pub const IMAGE_BASE: u64 = 0x200_0000;
/// Per-slot image regions — 1 MiB reserved each, bases 2 MiB apart so
/// a stray write can't bleed into the next slot's reservation guard.
const SLOT_BASES: [u64; 2] = [0x200_0000, 0x400_0000];
const RESERVE_PAGES: usize = 256; // 1 MiB per slot

/// Process lifecycle for the cooperative scheduler.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// Loaded, never run or yielded back — eligible to run.
    Ready,
    /// Exited via SYS_EXIT or killed by a ring-3 fault.
    Dead,
}

#[derive(Clone, Copy)]
struct Proc {
    state: State,
    /// (entry rip, user stack top-16) from the ELF load.
    entry: u64,
    user_rsp: u64,
    /// Full user context saved by SYS_YIELD — when `has_ctx`, the
    /// scheduler resumes mid-execution via `enter_user_ctx` instead
    /// of re-entering at `entry`.
    ctx: UserCtx,
    has_ctx: bool,
    /// Spans a syscall buffer pointer may legally reference.
    image_span: (u64, u64),
    stack_span: (u64, u64),
    /// Exit code / fault marker for the kernel log.
    exit_code: u64,
}

/// Saved ring-3 context for cooperative yield. Layout MUST match the
/// offsets hardcoded in `enter_user_ctx`'s global_asm: iret fields
/// first (rip,cs,rflags,rsp,ss), then GP regs (rax,rbp,rbx,rcx,rdx,
/// rsi,rdi,r8..r15).
#[repr(C)]
#[derive(Clone, Copy)]
struct UserCtx {
    rip: u64,
    cs: u64,
    rflags: u64,
    rsp: u64,
    ss: u64,
    rax: u64,
    rbp: u64,
    rbx: u64,
    rcx: u64,
    rdx: u64,
    rsi: u64,
    rdi: u64,
    r8: u64,
    r9: u64,
    r10: u64,
    r11: u64,
    r12: u64,
    r13: u64,
    r14: u64,
    r15: u64,
}

static mut PROCS: [Proc; 2] = [Proc {
    state: State::Dead,
    entry: 0,
    user_rsp: 0,
    ctx: UserCtx {
        rip: 0,
        cs: 0,
        rflags: 0,
        rsp: 0,
        ss: 0,
        rax: 0,
        rbp: 0,
        rbx: 0,
        rcx: 0,
        rdx: 0,
        rsi: 0,
        rdi: 0,
        r8: 0,
        r9: 0,
        r10: 0,
        r11: 0,
        r12: 0,
        r13: 0,
        r14: 0,
        r15: 0,
    },
    has_ctx: false,
    image_span: (0, 0),
    stack_span: (0, 0),
    exit_code: u64::MAX,
}; 2];

/// Index of the process currently inside `enter_user` — set by the
/// scheduler, read by the gate path (kernel is suspended, so stable).
static mut CURRENT: usize = usize::MAX;

/// Is every slot's 1 MiB range inside conventional RAM?
pub fn image_ranges_ok() -> bool {
    SLOT_BASES.iter().all(|&base| {
        let end = base + RESERVE_PAGES as u64 * 4096;
        memmap::regions().iter().any(|r| {
            r.ty == memmap::TY_CONVENTIONAL && base >= r.phys && end <= r.phys + r.pages * 4096
        })
    })
}

/// Reserve all slot image ranges in the pmm — must run after
/// `pmm::init` but before `paging::init_and_switch`.
pub fn reserve_images() {
    for &base in &SLOT_BASES {
        pmm::reserve(base, RESERVE_PAGES);
    }
}

/// Does `[ptr, ptr+len)` lie inside the *current* process's pages?
/// Validated per-slot — a process can't point syscalls at another
/// slot's memory or at supervisor pages.
pub fn ptr_ok(ptr: u64, len: u64) -> bool {
    if len == 0 {
        return false;
    }
    let Some(end) = ptr.checked_add(len) else {
        return false;
    };
    // SAFETY: PROCS written only by the (suspended) scheduler/kernel;
    // CURRENT is set before enter_user and unchanged until resume.
    unsafe {
        let i = CURRENT;
        if i >= SLOT_BASES.len() {
            return false;
        }
        let p = &PROCS[i];
        let in_span = |s: (u64, u64)| ptr >= s.0 && end <= s.1;
        in_span(p.image_span) || in_span(p.stack_span)
    }
}

/// Registry id of the current process — `ResourceId::INVALID` when no
/// process is running (kernel context).
pub fn current_pid() -> u64 {
    // SAFETY: as above.
    unsafe {
        let i = CURRENT;
        if i >= SLOT_BASES.len() {
            return 0;
        }
        PIDS[i].0 as u64
    }
}

/// Process ids, filled by `run_all` — index-aligned with PROCS.
static mut PIDS: [resource_core::ResourceId; 2] = [resource_core::ResourceId::INVALID; 2];

/// Per-slot user images (P3-2): slot 0 = shell (display-server
/// composite), slot 1 = syscall demo. Staged by build.rs.
const SLOT_ELFS: [&[u8]; 2] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/user-shell.elf")),
    include_bytes!(concat!(env!("OUT_DIR"), "/user-demo.elf")),
];

/// Load each slot's ELF and register each process as an
/// `Application` resource (its registry id IS the process actor id —
/// grants/reputation attribute to it). Then round-robin the ready
/// set until all are dead. `pids` comes from `kernel.register` so the
/// kernel's logging path sees the registrations.
///
/// `tick` runs once per scheduler pass — a long-lived process (the
/// shell yields forever) would otherwise starve kernel services
/// like PCIe hotplug polling and input draining, which used to live
/// only in the post-`run_all` idle loop.
pub fn run_all(pids: [resource_core::ResourceId; 2], tick: &mut dyn FnMut()) {
    // SAFETY: pids written once here, read by gate path while kernel
    // is suspended inside enter_user.
    unsafe { PIDS = pids };

    let mut loaded = 0usize;
    for (i, &base) in SLOT_BASES.iter().enumerate() {
        // SAFETY: PIDS filled above; INVALID means registration
        // failed (registry full after many restores) — skip slot.
        if unsafe { PIDS[i] }.0 == 0 {
            continue;
        }
        match load(SLOT_ELFS[i], base, i) {
            Ok(()) => loaded += 1,
            Err(msg) => console::write_str(msg),
        }
    }
    console::write_str("user images loaded — entering ring 3\n");
    if loaded == 0 {
        return;
    }
    tick();

    // Cooperative round-robin: enter the next Ready process; control
    // returns here via kernel_resume on yield/exit/fault. Repeat until
    // nothing is Ready.
    loop {
        let mut ran = false;
        for i in 0..SLOT_BASES.len() {
            // SAFETY: PROCS only mutated here between enter_user calls.
            let ready = unsafe { PROCS[i].state == State::Ready };
            if !ready {
                continue;
            }
            ran = true;
            // SAFETY: CURRENT is stable for the duration of the gate.
            unsafe { CURRENT = i };
            // SAFETY: entry/rsp/ctx point at this slot's loaded image,
            // stack, and saved context — all marked U/S. Neither
            // entry ever returns normally; control resumes at the
            // statement after the call via kernel_resume.
            unsafe {
                if PROCS[i].has_ctx {
                    enter_user_ctx(&PROCS[i].ctx);
                } else {
                    enter_user(
                        PROCS[i].entry,
                        PROCS[i].user_rsp,
                        gdt::USER_CS_RPL3 as u64,
                        gdt::USER_DS_RPL3 as u64,
                    )
                }
            }
            // Control is back in kernel context — service IRQ-drained
            // queues and hotplug before the next process runs.
            tick();
        }
        if !ran {
            break;
        }
    }

    // Report outcomes.
    for i in 0..SLOT_BASES.len() {
        // SAFETY: PROCS quiescent — no process can run between here
        // and the scheduler's exit.
        let p = unsafe { PROCS[i] };
        if p.state == State::Dead && p.exit_code != u64::MAX {
            crate::idt::write_hex(i as u64);
            console::write_str(" exited: code=");
            crate::idt::write_hex(p.exit_code);
            console::write_str("\n");
        }
    }
}

/// Record a clean exit for the current process.
pub fn note_exit(code: u64) {
    // SAFETY: single-threaded; only the gate path writes, scheduler
    // reads after resume.
    unsafe {
        let i = CURRENT;
        if i < SLOT_BASES.len() {
            PROCS[i].state = State::Dead;
            PROCS[i].exit_code = code;
        }
    }
}

/// Record a ring-3 fault kill for the current process.
pub fn note_fault() {
    // SAFETY: as above.
    unsafe {
        let i = CURRENT;
        if i < SLOT_BASES.len() {
            PROCS[i].state = State::Dead;
            PROCS[i].exit_code = u64::MAX - 1; // fault marker
        }
    }
}

/// SYS_YIELD: snapshot the interrupted ring-3 context into the
/// current process's slot so the scheduler can resume it mid-run
/// later. `f.rax` is set to 0 by the caller so the resumed syscall
/// returns success.
pub fn note_yield(f: &crate::idt::GateFrame) {
    // SAFETY: single-threaded; only the gate path writes, scheduler
    // reads after resume.
    unsafe {
        let i = CURRENT;
        if i >= SLOT_BASES.len() {
            return;
        }
        PROCS[i].ctx = UserCtx {
            rip: f.rip,
            cs: f.cs,
            rflags: f.rflags,
            rsp: f.rsp,
            ss: f.ss,
            rax: f.rax,
            rbp: f.rbp,
            rbx: f.rbx,
            rcx: f.rcx,
            rdx: f.rdx,
            rsi: f.rsi,
            rdi: f.rdi,
            r8: f.r8,
            r9: f.r9,
            r10: f.r10,
            r11: f.r11,
            r12: f.r12,
            r13: f.r13,
            r14: f.r14,
            r15: f.r15,
        };
        PROCS[i].has_ctx = true;
    }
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
    /// Resume a yielded process from its saved `UserCtx` — MS ABI:
    /// rcx = ctx pointer. Same never-returns contract as enter_user.
    fn enter_user_ctx(ctx: *const UserCtx);
}

// enter_user must be naked: it has to see the *call-site* rsp (with
// the return address on top) so kernel_resume can `ret` back into
// the scheduler loop. A Rust prologue would shift rsp and corrupt
// the resume.
global_asm!(
    ".globl enter_user",
    "enter_user:",
    // Save the kernel rsp — points at the return address into run_all.
    "  mov [rip + KERNEL_SAVE_RSP], rsp",
    // iret frame, pushed so RIP ends on top: SS,RSP,RFLAGS,CS,RIP.
    "  push r9",  // user ss
    "  push rdx", // user rsp
    "  push 0x2", // rflags: IF=0 — no IRQ sources exist yet
    "  push r8",  // user cs
    "  push rcx", // entry rip
    "  iretq",
);

// enter_user_ctx: rcx = &UserCtx. Restore the full saved context —
// iret frame first (deepest), then all GP regs — and iretq back into
// ring 3 exactly where the process yielded. Field offsets mirror
// UserCtx's repr(C) layout; keep them in sync.
global_asm!(
    ".globl enter_user_ctx",
    "enter_user_ctx:",
    "  mov [rip + KERNEL_SAVE_RSP], rsp",
    // iret frame — push order ss,rsp,rflags,cs,rip (rip on top).
    "  push qword ptr [rcx + 32]", // ss
    "  push qword ptr [rcx + 24]", // rsp
    "  push qword ptr [rcx + 16]", // rflags
    "  push qword ptr [rcx + 8]",  // cs
    "  push qword ptr [rcx]",      // rip
    // GP regs, r15 first … rax last so pops restore rax first.
    "  push qword ptr [rcx + 152]", // r15
    "  push qword ptr [rcx + 144]", // r14
    "  push qword ptr [rcx + 136]", // r13
    "  push qword ptr [rcx + 128]", // r12
    "  push qword ptr [rcx + 120]", // r11
    "  push qword ptr [rcx + 112]", // r10
    "  push qword ptr [rcx + 104]", // r9
    "  push qword ptr [rcx + 96]",  // r8
    "  push qword ptr [rcx + 88]",  // rdi
    "  push qword ptr [rcx + 80]",  // rsi
    "  push qword ptr [rcx + 72]",  // rdx
    "  push qword ptr [rcx + 64]",  // rcx
    "  push qword ptr [rcx + 56]",  // rbx
    "  push qword ptr [rcx + 48]",  // rbp
    "  push qword ptr [rcx + 40]",  // rax
    "  pop rax",
    "  pop rbp",
    "  pop rbx",
    "  pop rcx",
    "  pop rdx",
    "  pop rsi",
    "  pop rdi",
    "  pop r8",
    "  pop r9",
    "  pop r10",
    "  pop r11",
    "  pop r12",
    "  pop r13",
    "  pop r14",
    "  pop r15",
    "  iretq",
);

/// Gate-exit landing pad: restore the kernel rsp saved by
/// `enter_user` and `ret` into the scheduler loop. Called from
/// `gate_common`'s exit path; never returns.
#[no_mangle]
pub extern "C" fn kernel_resume() -> ! {
    // SAFETY: KERNEL_SAVE_RSP was written by enter_user before the
    // process started; it points at the return address into run_all.
    let rsp = unsafe { KERNEL_SAVE_RSP };
    unsafe {
        asm!("mov rsp, {0}", "ret", in(reg) rsp, options(noreturn));
    }
}

#[no_mangle]
static mut KERNEL_SAVE_RSP: u64 = 0;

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

/// Parse the ELF, copy PT_LOAD segments into `slot_base + (vaddr -
/// IMAGE_BASE)`, mark the span + a fresh user stack U/S, and record
/// (entry, stack_top) in `PROCS[slot]`.
fn load(elf: &[u8], slot_base: u64, slot: usize) -> Result<(), &'static str> {
    if elf.len() < 64 || &elf[0..4] != b"\x7fELF" {
        return Err("user: bad ELF magic\n");
    }
    if elf[4] != 2 || elf[5] != 1 {
        return Err("user: not ELF64 little-endian\n");
    }
    if rd16(elf, 16) != 2 {
        return Err("user: not ET_EXEC\n");
    }
    if rd16(elf, 18) != 0x3E {
        return Err("user: not x86-64\n");
    }
    let entry_off = rd64(elf, 24) - IMAGE_BASE;
    let entry = slot_base + entry_off;
    let phoff = rd64(elf, 32) as usize;
    let phentsize = rd16(elf, 54) as usize;
    let phnum = rd16(elf, 56) as usize;

    let mut lo = u64::MAX;
    let mut hi = 0u64;
    let mut link_hi = 0u64;
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        if ph + 56 > elf.len() {
            return Err("user: truncated phdrs\n");
        }
        if rd32(elf, ph) != 1 {
            continue; // PT_LOAD only
        }
        let offset = rd64(elf, ph + 8) as usize;
        let vaddr = rd64(elf, ph + 16);
        let filesz = rd64(elf, ph + 32) as usize;
        let memsz = rd64(elf, ph + 40) as usize;
        if offset + filesz > elf.len() || vaddr < IMAGE_BASE {
            return Err("user: segment out of image range\n");
        }
        let dst = slot_base + (vaddr - IMAGE_BASE);
        let seg_lo = dst & !0xFFF;
        let seg_hi = (dst + memsz as u64).next_multiple_of(4096);
        if seg_hi > slot_base + RESERVE_PAGES as u64 * 4096 {
            return Err("user: segment exceeds slot range\n");
        }
        lo = lo.min(seg_lo);
        hi = hi.max(seg_hi);
        link_hi = link_hi.max(vaddr + memsz as u64);

        // SAFETY: dst is inside this slot's reserved, conventional,
        // mapped range; the kernel (supervisor) may write before U/S
        // flips.
        unsafe {
            core::ptr::copy_nonoverlapping(elf.as_ptr().add(offset), dst as *mut u8, filesz);
            if memsz > filesz {
                core::ptr::write_bytes((dst + filesz as u64) as *mut u8, 0, memsz - filesz);
            }
        }
    }
    if lo == u64::MAX {
        return Err("user: no PT_LOAD segments\n");
    }

    // Rebase absolute pointers for non-zero slots. `relocation-
    // model=pic` keeps code RIP-relative but still emits link-time
    // addresses in .got/.data.rel.ro (indirect-call targets, string
    // literal pointers) — the ELF has no .rela.dyn for a loader to
    // fix, so any qword pointing inside the link image gets the slot
    // bias added here. Slot 0 loads at IMAGE_BASE → bias 0 → skip.
    // Without this, slot 1's indirect calls jump into slot 0's image.
    let bias = slot_base.wrapping_sub(IMAGE_BASE);
    if bias != 0 {
        let mut a = lo;
        while a + 8 <= hi {
            // SAFETY: [lo,hi) is this slot's reserved, mapped range;
            // kernel may write before U/S flips.
            unsafe {
                let v = (a as *const u64).read_unaligned();
                if v >= IMAGE_BASE && v < link_hi {
                    (a as *mut u64).write_unaligned(v.wrapping_add(bias));
                }
            }
            a += 8;
        }
    }

    // Hand the image span to ring 3 — U/S at every level of the chain.
    let mut p = lo;
    while p < hi {
        paging::set_user(p);
        p += 4096;
    }

    // User stack: 16 contiguous pages anywhere in conventional RAM.
    // Zero them — pmm hands out dirty pages and an uninitialized
    // stack leaks stale kernel data into ring 3 (and back).
    let stack = pmm::alloc_contiguous(16).ok_or("user: out of memory for stack\n")?;
    // SAFETY: fresh pmm pages we own; identity-mapped, writable.
    unsafe { core::ptr::write_bytes(stack as *mut u8, 0, 16 * 4096) };
    for k in 0..16u64 {
        paging::set_user(stack + k * 4096);
    }
    let stack_top = stack + 16 * 4096;
    // SAFETY: PROCS[slot] is written only here, before the process
    // can run; read by ptr_ok/current_pid on the gate path.
    unsafe {
        PROCS[slot] = Proc {
            state: State::Ready,
            entry,
            user_rsp: stack_top - 16,
            ctx: UserCtx {
                rip: 0,
                cs: 0,
                rflags: 0,
                rsp: 0,
                ss: 0,
                rax: 0,
                rbp: 0,
                rbx: 0,
                rcx: 0,
                rdx: 0,
                rsi: 0,
                rdi: 0,
                r8: 0,
                r9: 0,
                r10: 0,
                r11: 0,
                r12: 0,
                r13: 0,
                r14: 0,
                r15: 0,
            },
            has_ctx: false,
            image_span: (lo, hi),
            stack_span: (stack, stack_top),
            exit_code: u64::MAX,
        };
    }
    Ok(())
}
