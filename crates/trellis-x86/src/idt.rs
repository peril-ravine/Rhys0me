//! IDT + interrupt-gate dispatch for ring 3 (P2-2).
//!
//! Gates installed:
//!   #UD(6)  #DF(8)  #GP(13)  #PF(14)  → fault path (kill ring-3
//!   process / halt on kernel fault)
//!   0x80                     → syscall gate, DPL=3 (`int 0x80`)
//!
//! Every gate lands on `TSS.rsp0` (the syscall stack) with the CPU
//! having already pushed `SS,RSP,RFLAGS,CS,RIP`. Each stub normalizes
//! the stack to `[vector][error][iret-frame]`, `gate_common` saves
//! all GP regs into a `GateFrame`, and calls `gate_handler`. The
//! handler returns 0 → restore regs + `iretq`; 1 → `kernel_resume`
//! longjmps back into the kernel's `enter_user` call site.
//!
//! Known P2-2 limitation: `#DF` has no dedicated IST stack, so a
//! fault inside a gate handler triple-faults. Acceptable until IRQs
//! and real preemption arrive (P2-3).

use crate::gdt::KERNEL_CS;
use core::arch::{asm, global_asm};

/// Dedicated stack for every ring3→ring0 transition (TSS.rsp0).
/// Immutable `static`: gate entries write it via rsp (raw stack
/// pointer), never through a Rust reference. align(16) is load-bearing
/// — a byte-misaligned rsp0 makes every GateFrame misaligned and the
/// `&mut GateFrame` in gate_handler panics.
#[repr(align(16))]
struct AlignedStack([u8; 16 * 1024]);
static SYSCALL_STACK: AlignedStack = AlignedStack([0; 16 * 1024]);

/// Top of the syscall stack — `TSS.rsp0` must point here (16-aligned
/// minus 8 so the first push leaves rsp 16-aligned per ABI habit).
pub fn syscall_stack_top() -> u64 {
    SYSCALL_STACK.0.as_ptr() as u64 + SYSCALL_STACK.0.len() as u64 - 8
}

/// Dedicated IST stacks for the fault gates. Every gate entry resets
/// rsp to the same `TSS.rsp0`, so an exception nested inside a gate
/// handler would push its frame over the interrupted context's saved
/// frame on the shared stack. IST gives #DF/#GP/#PF private stacks so
/// a nested fault can't clobber the frame it's reporting on.
/// #DF→IST1, #GP→IST2, #PF→IST3.
#[repr(align(16))]
struct IstStack([u8; 4 * 1024]);
static IST_DF: IstStack = IstStack([0; 4 * 1024]);
static IST_GP: IstStack = IstStack([0; 4 * 1024]);
static IST_PF: IstStack = IstStack([0; 4 * 1024]);

fn ist_top(s: &IstStack) -> u64 {
    s.0.as_ptr() as u64 + s.0.len() as u64 - 8
}

/// Unified frame laid down by `gate_common`: 15 saved GP regs, then
/// the normalized `[vector][error]` pair, then the iret frame.
/// Field order must match the push order exactly (see global_asm).
#[repr(C)]
pub struct GateFrame {
    pub rax: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub vector: u64,
    pub error: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

extern "C" {
    fn gate_ud();
    fn gate_df();
    fn gate_gp();
    fn gate_pf();
    fn gate_syscall();
    fn gate_irq();
    fn gate_spurious();
}

// lgdt/lidt operand is 10 bytes: u16 limit + u64 base, NO padding —
// must be packed or the CPU reads the base from the wrong offset.
#[repr(C, packed)]
struct IdtPtr {
    limit: u16,
    base: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_mid: u16,
    offset_high: u32,
    _zero: u32,
}

const IDT_LEN: usize = 256;
static mut IDT: [IdtEntry; IDT_LEN] = [IdtEntry {
    offset_low: 0,
    selector: 0,
    ist: 0,
    type_attr: 0,
    offset_mid: 0,
    offset_high: 0,
    _zero: 0,
}; IDT_LEN];

fn gate(handler: unsafe extern "C" fn(), dpl: u8, ist: u8) -> IdtEntry {
    let off = handler as usize as u64;
    IdtEntry {
        offset_low: off as u16,
        selector: KERNEL_CS,
        ist,
        // P=1 | DPL | type=0xE (interrupt gate — clears IF in handler)
        type_attr: 0x80 | (dpl << 5) | 0x0E,
        offset_mid: (off >> 16) as u16,
        offset_high: (off >> 32) as u32,
        _zero: 0,
    }
}

/// Address of the Rust gate dispatcher, stored at init. gate_common
/// calls through this pointer rather than a direct symbol reference —
/// the Rust `#[no_mangle]` fn was landing in a non-executable section
/// when referenced only from global_asm, so `call gate_handler`
/// jumped into read-only data.
#[no_mangle]
static mut GATE_TARGET: usize = 0;

/// Install the gate set and load the IDTR. Boot-time, single-threaded.
pub fn init() {
    // SAFETY: single-threaded bring-up; IDT is ours and fully written
    // before lidt.
    unsafe {
        IDT[6] = gate(gate_ud, 0, 0);
        IDT[8] = gate(gate_df, 0, 1);
        IDT[13] = gate(gate_gp, 0, 2);
        IDT[14] = gate(gate_pf, 0, 3);
        IDT[0x80] = gate(gate_syscall, 3, 0);
        // P3-1: device IRQs (APIC-routed GSIs) and LAPIC spurious.
        IDT[0x30] = gate(gate_irq, 0, 0);
        IDT[0xFF] = gate(gate_spurious, 0, 0);
        // IST stacks live in the TSS — install before any gate can
        // take them (idt::init runs after gdt::init).
        crate::gdt::set_ist(0, ist_top(&IST_DF));
        crate::gdt::set_ist(1, ist_top(&IST_GP));
        crate::gdt::set_ist(2, ist_top(&IST_PF));

        // SAFETY: fn-pointer → usize is the supported way to take a
        // function's address; stored before lidt can deliver a gate.
        let handler: extern "C" fn(*mut GateFrame) -> u64 = gate_handler;
        GATE_TARGET = handler as usize;

        let ptr = IdtPtr {
            limit: (core::mem::size_of::<[IdtEntry; IDT_LEN]>() - 1) as u16,
            base: core::ptr::addr_of!(IDT).cast::<IdtEntry>() as u64,
        };
        asm!("lidt [{}]", in(reg) &ptr, options(nostack, preserves_flags));
    }
}

/// Rust side of every gate. Returns 0 → `gate_common` iretqs back to
/// the interrupted context; 1 → longjmp to the kernel's `enter_user`
/// resume point (the ring-3 process is dead/exited).
#[no_mangle]
pub extern "C" fn gate_handler(frame: *mut GateFrame) -> u64 {
    let mut f = unsafe { core::ptr::read_unaligned(frame) };
    let rc = if f.vector == 0x80 {
        crate::syscall::dispatch(&mut f)
    } else if f.vector == 0x30 {
        crate::input::irq_dispatch();
        0 // IRQs never kill the interrupted context
    } else if f.vector == 0xFF {
        0 // LAPIC spurious — not a real IRQ, no EOI
    } else {
        fault(&mut f)
    };
    unsafe { core::ptr::write_unaligned(frame, f) };
    rc
}

fn cr2() -> u64 {
    let v: u64;
    // SAFETY: cr2 read is always legal.
    unsafe { asm!("mov {}, cr2", out(reg) v) };
    v
}

fn hex_digit(v: u8) -> u8 {
    if v < 10 {
        b'0' + v
    } else {
        b'a' + v - 10
    }
}

pub(crate) fn write_hex(v: u64) {
    let mut buf = [0u8; 16];
    for i in 0..16 {
        buf[15 - i] = hex_digit((v >> (i * 4)) as u8 & 0xF);
    }
    // console::write_str fans out to debugcon + COM1 + GOP — the
    // per-byte path skipped GOP, which is the only console real
    // hardware has.
    if let Ok(s) = core::str::from_utf8(&buf) {
        crate::console::write_str(s);
    }
}

fn fault(f: &mut GateFrame) -> u64 {
    let from_user = f.cs & 3 == 3;
    crate::console::write_str(if from_user {
        "user fault: vec="
    } else {
        "KERNEL FAULT: vec="
    });
    write_hex(f.vector);
    crate::console::write_str(" err=0x");
    write_hex(f.error);
    crate::console::write_str(" rip=0x");
    write_hex(f.rip);
    crate::console::write_str(" cr2=0x");
    write_hex(cr2());
    crate::console::write_str(" gate=0x");
    write_hex(f.vector);
    crate::console::write_str(" cs=0x");
    write_hex(f.cs);
    crate::console::write_str(if from_user {
        " — process killed\n"
    } else {
        "\n"
    });
    if from_user {
        crate::user::note_fault();
        1 // exit to kernel resume — process is dead
    } else {
        loop {
            // SAFETY: hlt with interrupts off (gate cleared IF) spins
            // forever on a kernel fault — same policy as panic_exit.
            unsafe { asm!("hlt", options(nomem, nostack)) };
        }
    }
}

global_asm!(
    ".globl gate_ud",
    "gate_ud:",
    "  push 0",
    "  push 6",
    "  jmp gate_common",
    ".globl gate_df",
    "gate_df:",
    // #DF has no CPU error code — the dummy 0 keeps the
    // [vector][error] normalization identical to other gates.
    "  push 0",
    "  push 8",
    "  jmp gate_common",
    ".globl gate_gp",
    "gate_gp:",
    "  push 13",
    "  jmp gate_common",
    ".globl gate_pf",
    "gate_pf:",
    "  push 14",
    "  jmp gate_common",
    ".globl gate_syscall",
    "gate_syscall:",
    "  push 0",
    "  push 0x80",
    "  jmp gate_common",
    // P3-1 IRQ gates — IRQs push no error code, so a dummy 0 keeps
    // the [vector][error] normalization identical to exceptions.
    ".globl gate_irq",
    "gate_irq:",
    "  push 0",
    "  push 0x30",
    "  jmp gate_common",
    ".globl gate_spurious",
    "gate_spurious:",
    "  push 0",
    "  push 0xFF",
    "  jmp gate_common",
    ".globl gate_common",
    "gate_common:",
    // Save all GP regs — order must match GateFrame (low→high memory
    // ends up rax..r15 because pushes descend). NOTE: no debugcon
    // writes here — `mov al, 'X'` would clobber the saved rax.
    "  push r15",
    "  push r14",
    "  push r13",
    "  push r12",
    "  push r11",
    "  push r10",
    "  push r9",
    "  push r8",
    "  push rdi",
    "  push rsi",
    "  push rdx",
    "  push rcx",
    "  push rbx",
    "  push rbp",
    "  push rax",
    // r12 is callee-saved: borrow it to hold the frame pointer across
    // the Rust call (the user's r12 lives safely in the frame).
    "  mov r12, rsp",
    // x86_64-unknown-uefi uses the MS x64 ABI, not SysV: first arg
    // goes in rcx (not rdi), and the caller owes 32B of shadow space
    // with rsp 16-aligned at the call.
    "  mov rcx, r12", // gate_handler(frame) — MS ABI first arg
    "  and rsp, -16",
    "  sub rsp, 32",
    "  mov rax, [rip + GATE_TARGET]",
    "  call rax",
    "  test rax, rax",
    "  jnz gate_exit",
    "  mov rsp, r12",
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
    "  add rsp, 16", // drop vector + error
    "  iretq",
    "gate_exit:",
    "  call kernel_resume",
);
