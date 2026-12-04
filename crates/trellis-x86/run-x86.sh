#!/bin/sh
# QEMU x86-64 runner for trellis-x86 (UEFI app via OVMF).
#
# Ensures the snapshot backing store exists (8 MiB raw image in
# target/, gitignored — persists across runs so registry snapshots
# survive "reboots"), attaches it as virtio-blk-pci, stages the EFI
# binary as \EFI\BOOT\BOOTX64.EFI on a QEMU vvfat drive (the same
# layout a real USB stick needs — P2-5 reuses it), and boots under
# OVMF.
#
# Output paths (can't both use stdio — debugcon is primary since the
# panic path writes only there; COM1 mirrors to a log file):
#   -debugcon stdio        → port 0x402, primary kernel log
#   -serial file:...       → 16550 COM1 (uart0 catalog device)
#   isa-debug-exit         → QEMU exits when the kernel writes 0xf4
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
cd "$ROOT"

IMG=target/trellis-store-x86.img
# AHCI disk — exercises ahci.rs (preferred over virtio-blk when
# present). Separate image so snapshot generations on the two
# transports don't fight. TRELLIS_AHCI=0 skips the controller for
# virtio-blk-only regression runs.
AHCI_IMG=target/trellis-store-ahci.img
mkdir -p target
if [ ! -f "$IMG" ]; then
    dd if=/dev/zero of="$IMG" bs=1M count=8 status=none
fi
if [ ! -f "$AHCI_IMG" ]; then
    dd if=/dev/zero of="$AHCI_IMG" bs=1M count=8 status=none
fi

# OVMF firmware — Debian/Ubuntu package `ovmf` ships these paths.
OVMF_CODE="${OVMF_CODE:-/usr/share/OVMF/OVMF_CODE_4M.fd}"
OVMF_VARS="${OVMF_VARS:-/usr/share/OVMF/OVMF_VARS_4M.fd}"
if [ ! -f "$OVMF_CODE" ]; then
    OVMF_CODE=/usr/share/OVMF/OVMF_CODE.fd
fi
if [ ! -f "$OVMF_VARS" ]; then
    OVMF_VARS=/usr/share/OVMF/OVMF_VARS.fd
fi
VARS_IMG=target/OVMF_VARS.fd
if [ ! -f "$VARS_IMG" ]; then
    cp "$OVMF_VARS" "$VARS_IMG"
fi

# Last arg is the EFI binary (appended by cargo's runner mechanism).
for KERNEL in "$@"; do :; done

# Stage the EFI app as a UEFI-removable boot path on a vvfat drive.
STAGE=target/efi-stage
rm -rf "$STAGE"
mkdir -p "$STAGE/EFI/BOOT"
cp "$KERNEL" "$STAGE/EFI/BOOT/BOOTX64.EFI"

# P2-4 hotplug demo: a pcie-root-port (rp1) carrying a second NIC
# (hotnic0). The monitor socket lets this script play "the physical
# world": device_del/device_add drive real PresenceState transitions
# that the guest's pciehp poll must observe. TRELLIS_HOTPLUG=0 skips
# the scripted sequence for quick dev boots.
MON=target/qemu-monitor.sock
QEMU_ARGS="
    -machine q35 -m 512M
    -global ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off
    -drive if=pflash,format=raw,readonly=on,file=$OVMF_CODE
    -drive if=pflash,format=raw,file=$VARS_IMG
    -netdev user,id=net0 -device virtio-net-pci,netdev=net0
    -netdev user,id=net1
    -device pcie-root-port,id=rp1,chassis=1,slot=0
    -device virtio-net-pci,bus=rp1,id=hotnic0,netdev=net1
    -device virtio-keyboard-pci,id=kbd0
    -device virtio-tablet-pci,id=mouse0
    $( [ "${TRELLIS_USB:-1}" = "0" ] || printf '%s' "-device qemu-xhci -device usb-kbd -device usb-mouse" )
    -drive if=none,id=trellis-store,file=$IMG,format=raw
    -device virtio-blk-pci,drive=trellis-store
    $( [ "${TRELLIS_AHCI:-1}" = "0" ] || printf '%s' "-device ich9-ahci,id=ahci -drive if=none,id=ahci-store,file=$AHCI_IMG,format=raw -device ide-hd,drive=ahci-store,bus=ahci.0" )
    -drive file=fat:rw:$STAGE,format=raw,if=virtio
    -debugcon stdio -global isa-debugcon.iobase=0x402
    -serial file:target/x86-serial.log
    -device isa-debug-exit,iobase=0xf4,iosize=0x04
    -monitor unix:$MON,server=on,wait=off
    -boot order=c
"

if [ "${TRELLIS_HOTPLUG:-1}" = "0" ]; then
    # shellcheck disable=SC2086
    exec qemu-system-x86_64 $QEMU_ARGS
fi

rm -f "$MON"
# shellcheck disable=SC2086
qemu-system-x86_64 $QEMU_ARGS &
QPID=$!

# Let the kernel boot (OVMF + snapshot restore ≈ 4-5s), then reach
# ring 3 where the user demo sits in a bounded input-poll loop.
# Inject keys via the monitor while it's listening (P3-1 end-to-end:
# QEMU kbd → INTx → IOAPIC → irq_dispatch → ring → input_read
# syscall → ring3 print). Too early = QEMU drops input pre-init.
sleep 6

hmp() {
    echo ">>> monitor: $1"
    printf '%s\n' "$1" | socat - "UNIX-CONNECT:$MON" | sed 's/\x1b\[[0-9;]*[A-Za-z]//g' | tail -3
    sleep 0.3
}

echo "--- input: sendkey a / ret ---"
hmp "sendkey a"
sleep 1
hmp "sendkey ret"
sleep 1
echo "--- input: mouse_move ---"
hmp "mouse_move 100 50"
sleep 1
hmp "mouse_move -40 -20"
sleep 1

# P3-2: capture the GOP scanout after the shell has drawn + input
# has echoed — pixel-level proof the display server composite works.
# TRELLIS_SHOT=path.ppm enables it (default off for headless CI).
if [ -n "${TRELLIS_SHOT:-}" ]; then
    echo "--- screendump: $TRELLIS_SHOT ---"
    hmp "screendump $TRELLIS_SHOT"
    sleep 1
fi

# Let the user processes finish their input wait and settle into the
# kernel idle loop where pciehp::poll + input::drain_all live.
sleep 7

echo "--- hotplug: device_del hotnic0 ---"
hmp "device_del hotnic0"
sleep 5
echo "--- hotplug: device_add virtio-net-pci ---"
hmp "device_add virtio-net-pci,bus=rp1,id=hotnic0,netdev=net1"
sleep 5

kill "$QPID" 2>/dev/null || true
wait "$QPID" 2>/dev/null || true
exit 0
