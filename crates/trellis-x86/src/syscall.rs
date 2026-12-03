//! Syscall ABI v1 dispatch — reached via the `int 0x80` gate
//! (ADR 0005: cooperative + `int`-gate first; `syscall` MSRs later).
//!
//! Convention (matches `user-demo`):
//!   rax = call number, rdi/rsi/rdx = args, return value in rax.
//!   0 = exit(code in rdi)
//!   1 = write(buf=rdi, len=rsi) to the kernel console
//!   2 = registry resource count
//!   3 = yield — reschedule to the next ready process
//!   4 = reg_enum(index=rdi) → packed resource info in rax
//!   5 = register(rtype=rdi, caps_mask=rsi) → ResourceId raw in rax
//!   6 = authorize(resource_id=rdi, caps_mask=rsi) → 0 / error code
//!   7 = misbehave(resource_id=rdi) → observe_misbehavior, → 0 / err
//!   8 = snapshot_request() → kernel saves a snapshot after run_all
//!   9 = get_pid() → current process's ResourceId raw in rax
//!  10 = reg_name(id=rdi, buf=rsi, len=rdx) → name bytes copied, → len
//!       (0 for unnamed, u64::MAX on bad id/buf)
//!  11 = input_poll(id=rdi) → pending event count (drains first)
//!  12 = input_read(id=rdi, buf=rsi, len=rdx) → PackedEvents copied,
//!       → count written. Event = {u64 tsc, u16 type, u16 code,
//!       u32 value} = 16 bytes, evdev-shaped.
//!
//! The kernel registry stays kernel-resident (ADR 0005): ring 3 can
//! only reach it through these mediated calls. `ResourceId`s ARE now
//! handed out — they're generation-checked handles, and every use is
//! re-authorized kernel-side, so a forged id just fails lookup.
//!
//! Actor attribution: the running process's registry id (its
//! `Application` resource, registered by `kernel_main` before
//! `run_all`) is the holder/granter on every mediated operation —
//! grants, denials, and reputation all attribute to the *process*,
//! not to a shared kernel identity.

use crate::idt::GateFrame;
use crate::{console, uart16550, user};
use core::slice;
use resource_core::{Capability, CapabilitySet, KernelError, ResourceId, ResourceType};
use trellis_kernel::Kernel;

/// Raw pointer to the live `Kernel`, installed by `kernel_main`
/// before `user::run_all`. Every syscall runs while the kernel's own
/// frame is suspended inside `enter_user` — single-threaded, no
/// mutation can race. `'static` is a deliberate lie contained to
/// this pointer: the real borrow lives in `kernel_main`'s frame and
/// is valid for exactly the window in which gates can fire.
static mut KERNEL_PTR: *mut Kernel<'static> = core::ptr::null_mut();

/// Set by SYS_SNAPSHOT_REQ; `kernel_main` drains it after `run_all`.
static mut SNAPSHOT_REQUESTED: bool = false;

/// Install the kernel pointer for syscall mediation.
pub fn set_kernel(kernel: &mut Kernel) {
    // SAFETY: stored once before any gate can run; referent
    // (kernel_main's `kernel`) outlives every user process.
    unsafe { KERNEL_PTR = kernel as *mut Kernel<'_> as *mut Kernel<'static> };
}

/// Drain the snapshot-request flag (kernel_main, post-run_all).
pub fn take_snapshot_request() -> bool {
    // SAFETY: only the gate path sets it; read after all processes
    // are dead — no concurrency.
    unsafe {
        let v = SNAPSHOT_REQUESTED;
        SNAPSHOT_REQUESTED = false;
        v
    }
}

fn kernel() -> Option<&'static mut Kernel<'static>> {
    // SAFETY: see KERNEL_PTR docs — non-null after set_kernel, and
    // the referent is alive for the whole user phase.
    unsafe {
        let p = KERNEL_PTR;
        if p.is_null() {
            None
        } else {
            Some(&mut *p)
        }
    }
}

/// Current process id as a registry handle; INVALID in kernel
/// context (shouldn't happen on the gate path).
fn pid() -> ResourceId {
    ResourceId(user::current_pid() as u32)
}

/// Kernel entry point for every `int 0x80`. Returns 0 to iret back to
/// ring 3, 1 to abandon the current context (exit / yield / fault).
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
        3 => {
            // Yield: snapshot the user context for later resume,
            // return success to it, then abandon to the scheduler.
            f.rax = 0;
            user::note_yield(f);
            1
        }
        4 => {
            f.rax = sys_reg_enum(f.rdi);
            0
        }
        5 => {
            f.rax = sys_register(f.rdi, f.rsi);
            0
        }
        6 => {
            f.rax = sys_authorize(f.rdi, f.rsi);
            0
        }
        7 => {
            f.rax = sys_misbehave(f.rdi);
            0
        }
        8 => {
            // SAFETY: flag write races nothing — kernel suspended.
            unsafe { SNAPSHOT_REQUESTED = true };
            f.rax = 0;
            0
        }
        9 => {
            f.rax = user::current_pid();
            0
        }
        10 => {
            f.rax = sys_reg_name(f.rdi, f.rsi, f.rdx);
            0
        }
        11 => {
            f.rax = sys_input_poll(f.rdi);
            0
        }
        12 => {
            f.rax = sys_input_read(f.rdi, f.rsi, f.rdx);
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
    match kernel() {
        Some(k) => k.registry.iter().count() as u64,
        None => u64::MAX,
    }
}

/// Pack one registry entry for ring 3: rax =
///   bits[31:0]  ResourceId raw (generation-checked handle)
///   bits[39:32] ResourceType as u8
///   bits[47:40] TrustLevel as u8
///   bits[55:48] PresenceState as u8
/// Returns u64::MAX for an out-of-range index.
fn sys_reg_enum(index: u64) -> u64 {
    let Some(k) = kernel() else { return u64::MAX };
    let Some(r) = k.registry.iter().nth(index as usize) else {
        return u64::MAX;
    };
    r.id.0 as u64
        | ((r.rtype as u64) << 32)
        | ((r.trust as u64) << 40)
        | ((r.presence as u64) << 48)
}

/// Process-initiated registration. Policy: a process may register
/// resources it will OWN, but cannot claim trust above `Nominal` or
/// presence other than `Present` — trust is earned via behavior, not
/// asserted by the requester. caps_mask bits: 1=Read 2=Write 4=Exec
/// 8=Share.
fn sys_register(rtype: u64, caps_mask: u64) -> u64 {
    let Some(k) = kernel() else { return u64::MAX };
    let Ok(rt) = rtype_u8(rtype) else {
        return u64::MAX;
    };
    let caps = caps_set(caps_mask);
    match k.register(
        rt,
        caps,
        resource_core::TrustLevel::Nominal,
        resource_core::PresenceState::Present,
        pid(),
    ) {
        Ok(id) => id.0 as u64,
        Err(_) => u64::MAX,
    }
}

fn rtype_u8(v: u64) -> Result<ResourceType, ()> {
    // SAFETY-FREE enum decode: only the listed discriminants exist;
    // anything else is rejected before the cast.
    Ok(match v {
        0 => ResourceType::Compute,
        1 => ResourceType::Memory,
        2 => ResourceType::Storage,
        3 => ResourceType::Network,
        4 => ResourceType::Sensor,
        5 => ResourceType::Device,
        6 => ResourceType::Application,
        7 => ResourceType::User,
        8 => ResourceType::Driver,
        9 => ResourceType::Clock,
        _ => return Err(()),
    })
}

/// caps_mask → CapabilitySet. Unknown bits ignored.
fn caps_set(mask: u64) -> CapabilitySet {
    let mut s = CapabilitySet::EMPTY;
    if mask & 1 != 0 {
        s = s.with(Capability::Read);
    }
    if mask & 2 != 0 {
        s = s.with(Capability::Write);
    }
    if mask & 4 != 0 {
        s = s.with(Capability::Execute);
    }
    if mask & 8 != 0 {
        s = s.with(Capability::Share);
    }
    s
}

/// Authorize the *current process* for every capability bit set in
/// caps_mask on `resource_id`. All must pass → 0; first failure
/// returns its KernelError code.
fn sys_authorize(resource_id: u64, caps_mask: u64) -> u64 {
    let Some(k) = kernel() else { return u64::MAX };
    let id = ResourceId(resource_id as u32);
    if !id.is_valid() || caps_mask == 0 {
        return err_code(KernelError::UnknownResource);
    }
    let mut mask = caps_mask;
    while mask != 0 {
        let bit = mask & mask.wrapping_neg();
        mask &= mask - 1;
        let cap = match bit {
            1 => Capability::Read,
            2 => Capability::Write,
            4 => Capability::Execute,
            8 => Capability::Share,
            _ => continue, // unknown bits skipped
        };
        if let Err(e) = k.authorize(pid(), id, cap) {
            return err_code(e);
        }
    }
    0
}

/// Report misbehavior of `resource_id` — demotes its trust AND feeds
/// the reputation penalty, attributed through the kernel path.
fn sys_misbehave(resource_id: u64) -> u64 {
    let Some(k) = kernel() else { return u64::MAX };
    match k.observe_misbehavior(ResourceId(resource_id as u32)) {
        Ok(()) => 0,
        Err(e) => err_code(e),
    }
}

/// Fetch a resource's catalog name into a user buffer. Returns the
/// name length (≤ NAME_LEN, 0 when unnamed); u64::MAX on bad id or
/// buffer. Buffer may be NULL with len 0 → just query the length.
fn sys_reg_name(id: u64, buf: u64, len: u64) -> u64 {
    let Some(k) = kernel() else { return u64::MAX };
    let Some(r) = k.registry.get(ResourceId(id as u32)) else {
        return u64::MAX;
    };
    let n = r.name_len() as u64;
    if len == 0 {
        return if buf == 0 { n } else { u64::MAX };
    }
    if !user::ptr_ok(buf, len) {
        return u64::MAX;
    }
    let copy = (len as usize).min(n as usize);
    // SAFETY: ptr_ok verified [buf, buf+len) lies in U/S pages;
    // supervisor writes are unrestricted by the U/S bit.
    let dst = unsafe { slice::from_raw_parts_mut(buf as *mut u8, copy) };
    dst.copy_from_slice(&r.name[..copy]);
    n
}

/// input_poll(resource_id) → pending event count. Requires a Read
/// grant on the input device — same capability path as everything
/// else. Drains the virtqueue first so the count is fresh.
fn sys_input_poll(id_raw: u64) -> u64 {
    let Some(k) = kernel() else { return u64::MAX };
    let id = ResourceId(id_raw as u32);
    if k.authorize(pid(), id, Capability::Read).is_err() {
        return u64::MAX;
    }
    crate::input::poll(id)
}

/// input_read(resource_id, buf, len) → PackedEvents into the user
/// buffer. `len` is bytes; rounded down to whole 16-byte events.
fn sys_input_read(id_raw: u64, buf: u64, len: u64) -> u64 {
    let Some(k) = kernel() else { return u64::MAX };
    let id = ResourceId(id_raw as u32);
    if k.authorize(pid(), id, Capability::Read).is_err() {
        return u64::MAX;
    }
    crate::input::read(id, buf, len)
}

/// Stable small codes for user space — KernelError has no repr, so
/// map the variants we can actually see here.
fn err_code(e: KernelError) -> u64 {
    match e {
        KernelError::UnknownResource => 1,
        KernelError::RegistryFull => 2,
        KernelError::PermissionDenied => 3,
        KernelError::BadPresence => 4,
        KernelError::UnknownGrantParty => 5,
        KernelError::GrantMissing => 6,
    }
}
