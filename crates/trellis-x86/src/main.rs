//! OS0 — x86-64 bring-up (x86_64-unknown-uefi, QEMU + OVMF).
//!
//! P2-1 scope per ADR 0005: UEFI application boot, ExitBootServices,
//! debugcon console, 16550 uart0, PCI/virtio-blk snapshot persistence.
//! Userspace/paging/ring3 land in P2-2+ — this milestone proves the
//! boot path and storage on the new architecture.
//!
//! Like trellis-qemu, the crate compiles to a stub `main` off-target
//! so workspace host builds stay green. The real entry is gated on
//! `target_os = "uefi"` (host x86_64 Linux builds must not see it).

#![cfg_attr(all(target_arch = "x86_64", target_os = "uefi"), no_std)]
#![cfg_attr(all(target_arch = "x86_64", target_os = "uefi"), no_main)]
#![cfg_attr(
    not(all(target_arch = "x86_64", target_os = "uefi")),
    allow(unused_crate_dependencies)
)]

#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod acpi;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod ahci;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod alloc;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod apic;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod console;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod font;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod gdt;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod gop;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod hid;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod idt;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod input;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod manifest;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod memmap;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod paging;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod pci;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod pci_blk;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod pmm;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod syscall;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod uart16550;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod user;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod xhci;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod x86_hal;

#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod x86 {
    use crate::{
        acpi, ahci, apic, console, gdt, gop, idt, input, manifest, memmap, paging, pci, pci_blk,
        pmm, syscall, uart16550, user,
    };
    use core::arch::asm;
    use core::panic::PanicInfo;
    use resource_core::snapshot::BlockDevice;
    use resource_core::{
        Capability, CapabilitySet, KernelError, PresenceState, ResourceId, ResourceType,
        TrustLevel,
    };
    use trellis_kernel::log::Level;
    use trellis_kernel::Kernel;
    use uefi::Status;

    /// Snapshot block device — AHCI preferred (the MBP's real SATA
    /// path), virtio-blk as the QEMU fallback. Concrete enum keeps
    /// `blk` a plain `Option<Storage>` — no trait-object borrow
    /// puzzles in the scheduler tick closure.
    enum Storage {
        Ahci(ahci::AhciBlk),
        Virtio(pci_blk::PciBlk),
    }

    impl BlockDevice for Storage {
        fn block_count(&self) -> u32 {
            match self {
                Self::Ahci(d) => d.block_count(),
                Self::Virtio(d) => d.block_count(),
            }
        }
        fn read_blocks(&mut self, lba: u32, buf: &mut [u8]) -> Result<(), KernelError> {
            match self {
                Self::Ahci(d) => d.read_blocks(lba, buf),
                Self::Virtio(d) => d.read_blocks(lba, buf),
            }
        }
        fn write_blocks(&mut self, lba: u32, buf: &[u8]) -> Result<(), KernelError> {
            match self {
                Self::Ahci(d) => d.write_blocks(lba, buf),
                Self::Virtio(d) => d.write_blocks(lba, buf),
            }
        }
    }

    /// UEFI entry point — runs in boot-services context.
    #[uefi::entry]
    #[allow(unreachable_code)] // kernel_main diverges; Status return is for the ABI
    pub fn uefi_main() -> Status {
        if uefi::helpers::init().is_err() {
            return Status::ABORTED;
        }

        // GOP first: the beacon needs a framebuffer, and on firmware
        // with no serial (MBP EFI 1.10) the on-screen markers are the
        // only progress signal — last visible stage = crash site.
        gop::init();
        gop::beacon_banner();

        // Everything we need from boot services must be grabbed BEFORE
        // ExitBootServices: the ACPI config table (→ MCFG → ECAM base)
        // is only valid while boot services run. Same for the GOP
        // protocol — the framebuffer pointer we extract stays valid
        // afterwards on all firmware we target.
        let ecam = acpi::find_ecam();
        // MADT must also be grabbed pre-ExitBootServices — the ACPI
        // config table dies with boot services (P3-1 interrupt path).
        let madt = acpi::find_madt();
        // '1' = at least one ACPI table found, '!' = neither (the
        // kernel logs which); 'X' = about to leave boot services.
        gop::beacon(if ecam.is_some() || madt.is_some() {
            b'1'
        } else {
            b'!'
        });
        gop::beacon(b'X');

        // Take over the machine. UEFI's page tables (identity map) and
        // long mode carry over until we build our own in kernel_main.
        // SAFETY: standard ExitBootServices contract; we hold no boot-
        // services pointers after this call. The returned memory map is
        // the input to the P2-2 page allocator.
        let memory_map = unsafe { uefi::boot::exit_boot_services(None) };

        kernel_main(ecam, madt, &memory_map);
        Status::SUCCESS
    }

    /// Kernel proper — post-boot-services. P2-2 order: snapshot the
    /// firmware memory map → pmm → reserve the user image range → own
    /// page tables + CR3 switch → GDT/TSS → IDT → then the usual
    /// kernel demo, and finally the first ring-3 process.
    fn kernel_main(
        ecam: Option<acpi::EcamRegion>,
        madt: Option<acpi::MadtInfo>,
        memory_map: &uefi::mem::memory_map::MemoryMapOwned,
    ) -> ! {
        // Mask interrupts until the IDT exists — UEFI may have left
        // the PIC/APIC armed and an IRQ with no gate = triple fault.
        // SAFETY: cli has no memory effects.
        unsafe { asm!("cli", options(nomem, nostack)) };
        memmap::init(memory_map);
        pmm::init();
        // The GOP framebuffer is firmware-owned RAM the UEFI memory
        // map may mark allocatable — keep pmm from recycling it.
        gop::reserve_framebuffer();

        // The user image needs its fixed vaddr ranges reserved before
        // page-table pages (allocated from the same pmm) can claim them.
        let user_ok = user::image_ranges_ok();
        if user_ok {
            user::reserve_images();
        }

        paging::init_and_switch();

        // The ECAM window isn't guaranteed to appear in the firmware
        // memory map — map it explicitly (uncached) before PCI probe.
        // 1 MiB per bus in the segment. Same story for the GOP
        // framebuffer: it lives in the PCI MMIO hole, outside the
        // memory map our page tables were built from.
        gop::map_framebuffer();
        if let Some(e) = ecam {
            let buses = e.end_bus as u64 - e.start_bus as u64 + 1;
            paging::map_range(e.base, buses * 0x10_0000, false);
        }

        // SAFETY: boot-time, single-threaded GDT/TSS setup.
        unsafe { gdt::init() };
        idt::init();

        uart16550::init();
        // Mirror the log to debugcon, COM1, and the GOP screen —
        // debugcon is the QEMU dev path; uart0/COM1 and GOP are the
        // real-hardware paths (P2-5). GOP no-ops when unavailable.
        let mut out = console::Dual {
            a: console::Dual {
                a: console::Debugcon,
                b: uart16550::Uart16550,
            },
            b: gop::Gop,
        };
        let mut kernel = Kernel::new(&mut out);
        kernel.log(Level::Info, "OS0 — Operating System Zero");
        kernel.log(Level::Info, "Phase 2 x86-64 bring-up (UEFI/QEMU)");
        kernel.log(Level::Info, "resource registry online");
        let ecam_base = ecam.map(|r| r.base);
        pci::init(ecam.unwrap_or(acpi::EcamRegion {
            base: 0,
            start_bus: 0,
            end_bus: 0,
        }));
        kernel.log_fmt(
            Level::Info,
            format_args!("ecam base = 0x{:x}", ecam_base.unwrap_or(0)),
        );
        // No Clock resource yet on x86-64 — HPET/MC146818 RTC driver is
        // a later milestone; log lines stay unstamped until then.

        // PCI storage: ECAM → probe order is AHCI first (the MBP's
        // real 2.5" SATA path), virtio-blk as the QEMU fallback.
        // Absent ECAM or absent device both degrade to "persistence
        // offline". The probed hw_id tells pci::enumerate this
        // function's registry record belongs to the blk0 driver,
        // not a generic Device.
        let (mut blk, blk_hid) = match ecam_base {
            Some(base) => {
                // SAFETY: `base` came from the firmware's own MCFG
                // table; UEFI identity-maps the ECAM window.
                if let Some((d, hid)) = unsafe { ahci::AhciBlk::probe(base) } {
                    kernel.log_fmt(
                        Level::Info,
                        format_args!("ahci-sata online: {} sectors", d.capacity_sectors()),
                    );
                    (Some(Storage::Ahci(d)), Some(hid))
                } else {
                    // SAFETY: same contract as ahci::probe.
                    match unsafe { pci_blk::PciBlk::probe(base) } {
                        Some((b, hid)) => {
                            kernel.log_fmt(
                                Level::Info,
                                format_args!(
                                    "virtio-blk-pci online: {} sectors",
                                    b.capacity_sectors()
                                ),
                            );
                            (Some(Storage::Virtio(b)), Some(hid))
                        }
                        None => {
                            kernel.log(Level::Warn, "no ahci/virtio-blk — persistence offline");
                            (None, None)
                        }
                    }
                }
            }
            None => {
                kernel.log(Level::Warn, "no ACPI MCFG — PCI storage offline");
                (None, None)
            }
        };

        // P3-1: probe virtio-input devices (kbd/mouse) BEFORE
        // pci::enumerate so their hw_ids join the claimed list — one
        // hardware function, one registry record. Probe is
        // interrupt-free; GSIs get routed once MADT is available.
        let ninput = match ecam_base {
            Some(base) => {
                // SAFETY: `base` came from the firmware's MCFG table;
                // same contract as pci_blk::probe.
                unsafe { input::probe(base) }
            }
            None => 0,
        };

        // P3-4 prep: xHCI USB host — probe, init rings, reset ports,
        // and enumerate USB HID devices (QEMU: qemu-xhci + usb-kbd/
        // usb-mouse; MBP: internal keyboard/trackpad route through
        // Panther Point xHCI). Poll-driven — no IRQs.
        let mut xhci_hid = 0u64;
        if let Some(base) = ecam_base {
            // SAFETY: same ECAM contract as input::probe.
            if let Some((x, xhci_dev_hid)) = unsafe { crate::xhci::Xhci::probe(base) } {
                crate::xhci::install(x);
                xhci_hid = xhci_dev_hid;
                let nslots = crate::xhci::xhci().scan_ports(0);
                console::write_str("INFO xhci slots=");
                console::write_hex(nslots as u64);
                console::write_str("\n");
                let n_hid = crate::hid::enumerate(crate::xhci::xhci());
                console::write_str("INFO xhci usb host online\n");
                if n_hid > 0 {
                    console::write_str("INFO usb hid devices online\n");
                }
            }
        }

        // Route only the GSIs input devices assert — every other
        // line stays masked in the IOAPIC so undrained devices
        // (virtio-blk polls, virtio-net) can't storm us.
        if ninput > 0 {
            if let Some(m) = &madt {
                let mut gsis = [0u32; 8];
                let n = input::needed_gsis(m, &mut gsis);
                if n > 0 {
                    apic::init(m, &gsis[..n]);
                    kernel.log_fmt(Level::Info, format_args!("apic: {} input gsis routed", n));
                }
            } else {
                kernel.log(Level::Warn, "no MADT — input interrupts offline");
            }
        }

        let restored = match blk.as_mut() {
            Some(b) => kernel.restore_snapshot(b).is_ok(),
            None => false,
        };

        if restored {
            kernel.log(
                Level::Info,
                "registry restored — demo resources already present",
            );
            verify_restored(&mut kernel);
        } else {
            run_demo(&mut kernel, blk.as_mut());
        }

        // P2-4: enumerate PCI — every function becomes a Device
        // resource (hw_id-deduped against restored records), and
        // pcie-root-ports are armed for hotplug polling in the idle
        // loop. Runs after restore so dedupe sees restored hw_ids.
        // Claimed hids: blk0 + every probed input device.
        let mut claimed = [0u64; 10];
        let mut nclaimed = 0usize;
        if let Some(h) = blk_hid {
            claimed[nclaimed] = h;
            nclaimed += 1;
        }
        for i in 0..ninput {
            claimed[nclaimed] = input::hid_at(i);
            nclaimed += 1;
        }
        if xhci_hid != 0 {
            claimed[nclaimed] = xhci_hid;
            nclaimed += 1;
        }
        if ecam_base.is_some() {
            pci::enumerate(&mut kernel, &claimed[..nclaimed]);
        } else {
            kernel.log(Level::Warn, "no ECAM — PCI enumeration offline");
        }

        // P2-3: register each process as an Application resource —
        // its registry id IS the actor id for grants/reputation.
        // Registration failure (registry full after many restores)
        // just skips that slot rather than halting the boot.
        // Synthetic hw_ids give slot-stable identity: on restore
        // boots find_by_hw_id reuses the snapshotted record instead
        // of leaking a slot per boot (MAX_RESOURCES=64).
        let proc_names = ["proc0", "proc1"];
        let proc_hw = [0xFF00_0000_0000_0001u64, 0xFF00_0000_0000_0002];
        let mut pids = [ResourceId::INVALID; 2];
        for (i, pid_slot) in pids.iter_mut().enumerate() {
            let id = match kernel.registry.find_by_hw_id(proc_hw[i]) {
                Some(id) => id,
                None => match kernel.register_hw(
                    ResourceType::Application,
                    CapabilitySet::EMPTY,
                    TrustLevel::Nominal,
                    PresenceState::Present,
                    ResourceId::INVALID,
                    proc_hw[i],
                ) {
                    Ok(id) => id,
                    Err(_) => continue,
                },
            };
            let _ = kernel.set_name(id, proc_names[i]);
            *pid_slot = id;
        }

        // P3-1: input devices become named resources (kbd0/mouse0)
        // with a Read grant per process — events are capability-
        // checked through the normal grant path.
        input::register_resources(&mut kernel, &pids);

        // P3-2: fb0 scanout resource — the display server owns it.
        // Registered with Read+Write capabilities but only proc0
        // (the shell, slot 0) receives a grant; fb_* syscalls reject
        // every other resource id outright.
        if gop::info().is_some() {
            let fb_caps = CapabilitySet::EMPTY
                .with(Capability::Read)
                .with(Capability::Write);
            // Synthetic hw_id (top byte 0xFF can't be a PCI class)
            // → find_by_hw_id dedupes across snapshot restores.
            const FB0_HW_ID: u64 = 0xFF00_0000_0000_0003;
            let fb = match kernel.registry.find_by_hw_id(FB0_HW_ID) {
                Some(id) => id,
                None => match kernel.register_hw(
                    ResourceType::Device,
                    fb_caps,
                    TrustLevel::Nominal,
                    PresenceState::Present,
                    ResourceId::INVALID,
                    FB0_HW_ID,
                ) {
                    Ok(id) => id,
                    Err(_) => {
                        kernel.log(Level::Warn, "fb0 registration failed");
                        ResourceId::INVALID
                    }
                },
            };
            if fb.is_valid() {
                let _ = kernel.set_name(fb, "fb0");
                syscall::set_fb_res(fb);
                let has_fb = pids[0].is_valid()
                    && kernel.authorize(pids[0], fb, Capability::Read).is_ok()
                    && kernel.authorize(pids[0], fb, Capability::Write).is_ok();
                if pids[0].is_valid() && !has_fb {
                    let _ = kernel.grant(ResourceId::INVALID, pids[0], fb, fb_caps);
                    kernel.log(Level::Info, "fb0 granted to proc0 (shell)");
                }
            }
        } else {
            kernel.log(Level::Warn, "no GOP — fb0 offline, shell has no scanout");
        }

        // Hand the kernel to the syscall layer, then run the process
        // set under the cooperative scheduler. Control returns here
        // via kernel_resume as each process yields/exits/faults.
        syscall::set_kernel(&mut kernel);
        // P3-1: unmask interrupts — IDT gates + APIC routing are
        // armed, input devices are probed and registered. IRQs now
        // reach vector 0x30 → irq_dispatch (ack-only) → NEEDS_DRAIN;
        // thread context drains via syscalls and the idle loop.
        // SAFETY: sti has no memory effects; all handlers installed.
        unsafe { asm!("sti", options(nomem, nostack)) };
        if user_ok {
            // Kernel services tick on every scheduler pass — the
            // shell yields forever, so pci::poll/input::drain_all/
            // snapshot-save must run inside run_all, not just in the
            // post-run idle loop (which a live shell never reaches).
            let mut tick = || {
                pci::poll(&mut kernel);
                input::drain_all();
                if syscall::take_snapshot_request() {
                    if let Some(b) = blk.as_mut() {
                        let _ = kernel.save_snapshot(b);
                    } else {
                        kernel.log(Level::Warn, "snapshot requested but no blk0");
                    }
                }
            };
            user::run_all(pids, &mut tick);
        } else {
            kernel.log(
                Level::Warn,
                "user image range not conventional — ring3 skipped",
            );
        }

        // A process may request a snapshot via SYS_SNAPSHOT_REQ —
        // saved here, after all user code has finished.
        if syscall::take_snapshot_request() {
            if let Some(b) = blk.as_mut() {
                let _ = kernel.save_snapshot(b);
            } else {
                kernel.log(Level::Warn, "snapshot requested but no blk0");
            }
        }

        kernel.log(Level::Info, "kernel idle");
        loop {
            // P2-4: pciehp poll — presence transitions from
            // device_add/device_del land here as Absent/Present.
            pci::poll(&mut kernel);
            // P3-1: drain input virtqueues into the event rings —
            // the IRQ handler only acks; this is where events move.
            input::drain_all();
            for _ in 0..500_000 {
                // SAFETY: nop has no memory effects.
                unsafe { asm!("nop", options(nomem, nostack)) };
            }
        }
    }

    /// Fresh-boot path: board manifest, client grant demo, hostile
    /// input, storage manifest + snapshot save — same shape as the
    /// aarch64 target so behavior is comparable across arches.
    fn run_demo(kernel: &mut Kernel, blk: Option<&mut Storage>) {
        kernel.register_manifest(manifest::BOARD_MANIFEST);

        let client = match kernel.register(
            ResourceType::Application,
            CapabilitySet::EMPTY,
            TrustLevel::Nominal,
            PresenceState::Present,
            ResourceId::INVALID,
        ) {
            Ok(id) => {
                let _ = kernel.set_name(id, "client");
                id
            }
            Err(_) => halt(kernel, "fatal: client resource registration failed"),
        };

        // uart0 is the only Device on this board for now — write-only.
        let uart_id = kernel
            .registry
            .iter()
            .find(|r| r.rtype == ResourceType::Device)
            .map(|r| r.id);
        let uart_id = match uart_id {
            Some(id) => id,
            None => halt(kernel, "fatal: manifest produced no uart0"),
        };
        let write_only = CapabilitySet::EMPTY.with(Capability::Write);

        // Unauthorized write attempt — must fail and log trust level.
        let _ = kernel.authorize(client, uart_id, Capability::Write);

        if kernel
            .grant(ResourceId::INVALID, client, uart_id, write_only)
            .is_err()
        {
            halt(kernel, "fatal: grant failed");
        }
        kernel.log(Level::Info, "grant recorded: uart-client -> uart0 write");

        match kernel.authorize(client, uart_id, Capability::Write) {
            Ok(()) => kernel.log(Level::Info, "uart-client authorized: write ok"),
            Err(_) => kernel.log(Level::Error, "unexpected: authorized write denied"),
        }

        // Hostile input path — corrupt snapshot data rejected by the
        // codec, feeder demoted (same exercise as aarch64).
        let hostile = match kernel.register(
            ResourceType::Sensor,
            CapabilitySet::EMPTY.with(Capability::Read),
            TrustLevel::Nominal,
            PresenceState::Present,
            ResourceId::INVALID,
        ) {
            Ok(id) => {
                let _ = kernel.set_name(id, "hostile0");
                id
            }
            Err(_) => halt(kernel, "fatal: hostile0 registration failed"),
        };
        let bad = [0xA5u8; resource_core::snapshot::SLOT_SIZE];
        match resource_core::snapshot::decode_image(&bad) {
            Err(_) => {
                let _ = kernel.observe_misbehavior(hostile);
                kernel.log(
                    Level::Warn,
                    "hostile0 fed corrupt data — rejected, trust demoted",
                );
            }
            Ok(_) => kernel.log(Level::Error, "unexpected: hostile data decoded"),
        }

        if blk.is_some() {
            kernel.register_manifest(manifest::STORAGE_MANIFEST);
            if let Some(b) = blk {
                let _ = kernel.save_snapshot(b);
            }
        }
    }

    /// Post-restore verification: grant survived the round-trip.
    fn verify_restored(kernel: &mut Kernel) {
        let mut uart_id = None;
        let mut client_id = None;
        for r in kernel.registry.iter() {
            match r.rtype {
                ResourceType::Device if uart_id.is_none() => uart_id = Some(r.id),
                ResourceType::Application if client_id.is_none() => client_id = Some(r.id),
                _ => {}
            }
        }
        match (uart_id, client_id) {
            (Some(u), Some(c)) => match kernel.authorize(c, u, Capability::Write) {
                Ok(()) => kernel.log(Level::Info, "restored grant verified: write authorized"),
                Err(_) => kernel.log(Level::Error, "restored grant failed authorize"),
            },
            _ => kernel.log(Level::Warn, "restored registry missing demo resources"),
        }
    }

    fn halt(kernel: &mut Kernel, msg: &str) -> ! {
        kernel.log(Level::Error, msg);
        loop {
            // SAFETY: hlt halts until interrupt; safe in a fatal path.
            unsafe { asm!("hlt", options(nomem, nostack)) };
        }
    }

    #[panic_handler]
    fn panic(info: &PanicInfo) -> ! {
        console::panic_exit(info)
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "uefi")))]
fn main() {
    println!("trellis-x86 is an x86_64-unknown-uefi target; nothing to run here.");
}
