/* Trellis OS — aarch64 QEMU virt memory layout.
 * RAM base 0x4000_0000, size 128 MiB (QEMU virt default).
 * PL011 UART at 0x0900_0000 (not in this image — MMIO only). */

ENTRY(_start)

SECTIONS
{
    . = 0x40080000;

    .text : {
        *(.text .text.*)
    }

    . = ALIGN(8);
    .rodata : {
        *(.rodata .rodata.*)
    }

    . = ALIGN(8);
    .data : {
        *(.data .data.*)
    }

    . = ALIGN(8);
    .bss : {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        __bss_end = .;
    }

    /DISCARD/ : {
        *(.ARM.exidx*)
        *(.ARM.extab*)
        *(.comment)
        *(.note*)
    }
}
