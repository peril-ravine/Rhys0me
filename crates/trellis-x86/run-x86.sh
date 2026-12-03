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
mkdir -p target
if [ ! -f "$IMG" ]; then
    dd if=/dev/zero of="$IMG" bs=1M count=8 status=none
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

exec qemu-system-x86_64 \
    -machine q35 -m 512M \
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" \
    -drive if=pflash,format=raw,file="$VARS_IMG" \
    -netdev user,id=net0 -device virtio-net-pci,netdev=net0 \
    -drive if=none,id=trellis-store,file="$IMG",format=raw \
    -device virtio-blk-pci,drive=trellis-store \
    -drive file=fat:rw:"$STAGE",format=raw,if=virtio \
    -debugcon stdio -global isa-debugcon.iobase=0x402 \
    -serial file:target/x86-serial.log \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -boot order=c
