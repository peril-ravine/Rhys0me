#!/bin/sh
# QEMU virt runner for trellis-qemu.
#
# Ensures the snapshot backing store exists (8 MiB raw image in
# target/, gitignored — persists across runs so registry snapshots
# survive "reboots"), attaches it as a virtio-blk device, then boots
# the kernel ELF passed as the last argument.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
cd "$ROOT"

IMG=target/trellis-store.img
mkdir -p target
if [ ! -f "$IMG" ]; then
    dd if=/dev/zero of="$IMG" bs=1M count=8 status=none
fi

# Last arg is the kernel ELF (appended by cargo's runner mechanism).
# POSIX loop — /bin/sh may be dash.
for KERNEL in "$@"; do :; done

exec qemu-system-aarch64 \
    -M virt -cpu cortex-a53 \
    -nographic -serial mon:stdio \
    -serial unix:/tmp/trellis-uart1.sock,server=on,wait=off \
    -drive if=none,id=trellis-store,file="$IMG",format=raw \
    -device virtio-blk-device,drive=trellis-store \
    -kernel "$KERNEL"
