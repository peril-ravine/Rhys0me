#!/bin/sh
# Build a UEFI-bootable Trellis OS USB disk image (P2-5).
#
# Produces a raw GPT disk image with one EFI System Partition
# (FAT32) containing \EFI\BOOT\BOOTX64.EFI — the removable-media
# path every UEFI firmware scans. Write it to a stick with:
#
#   sudo dd if=target/trellis-os-usb.img of=/dev/sdX bs=4M status=progress
#   sync
#
# The image is deliberately minimal: kernel + user binaries only.
# Snapshot persistence needs a block driver for real hardware
# (AHCI/NVMe — not virtio); until then the registry boots fresh
# each time, which is fine for bring-up.
#
# Usage: crates/trellis-x86/make-usb.sh [path-to-.efi]
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
cd "$ROOT"

# Some panels scan the GOP framebuffer rotated; the fix-up is
# compile-time (TRELLIS_GOP_ROT=90/180/270). The Flex 5's "sideways"
# text turned out to be a transposed font bug, not panel rotation —
# so the default stays 0. Override only if real hardware proves
# otherwise, or pass a prebuilt .efi path as $1.
if [ $# -eq 0 ]; then
    cargo build -p trellis-x86 --target x86_64-unknown-uefi
fi

KERNEL=${1:-target/x86_64-unknown-uefi/debug/trellis-x86.efi}
DISK=${TRELLIS_USB_IMG:-target/trellis-os-usb.img}
ESP_SIZE_MB=${TRELLIS_USB_ESP_MB:-48}
DISK_SIZE_MB=$((ESP_SIZE_MB + 16))

# mtools may not be installed system-wide; fall back to a local
# extract (apt-get download mtools && dpkg -x ... /tmp/mtools-root).
MTOOLS=${MTOOLS:-mtools}
if ! command -v "$MTOOLS" >/dev/null 2>&1 && [ -x /tmp/mtools-root/usr/bin/mcopy ]; then
    MTOOLS=/tmp/mtools-root/usr/bin/mcopy
    export MTOOLS_SKIP_CHECK=1
fi
MCOPY_DIR=$(dirname "$MTOOLS")

mkdir -p target
rm -f "$DISK" target/esp-fat.img

# --- partition table: GPT, one ESP starting at 1 MiB ---
dd if=/dev/zero of="$DISK" bs=1M count="$DISK_SIZE_MB" status=none
sfdisk "$DISK" <<EOF
label: gpt
start=2048, type=U, name="TRELLIS ESP"
EOF

# --- FAT32 filesystem image for the ESP contents ---
truncate -s "${ESP_SIZE_MB}M" target/esp-fat.img
mkfs.vfat -F 32 -n TRELLIS target/esp-fat.img >/dev/null

# EFI removable-media path: \\EFI\\BOOT\\BOOTX64.EFI
"$MCOPY_DIR/mmd" -i target/esp-fat.img ::EFI ::EFI/BOOT
"$MCOPY_DIR/mcopy" -i target/esp-fat.img "$KERNEL" ::EFI/BOOT/BOOTX64.EFI
"$MCOPY_DIR/mdir" -i target/esp-fat.img -/ ::EFI/BOOT || true

# --- assemble: FAT image lands at the partition offset (1 MiB) ---
dd if=target/esp-fat.img of="$DISK" bs=1M seek=1 conv=notrunc status=none
rm -f target/esp-fat.img

echo "usb image: $DISK ($DISK_SIZE_MB MiB, ESP ${ESP_SIZE_MB} MiB)"
echo "flash with: sudo dd if=$DISK of=/dev/sdX bs=4M status=progress"
