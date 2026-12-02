MEMORY {
    BOOT2 : ORIGIN = 0x10000000, LENGTH = 0x100
    /* Raspberry Pi Pico: 2 MiB external QSPI flash. */
    FLASH : ORIGIN = 0x10000100, LENGTH = 2048K - 0x100
    /* RP2040 SRAM: 4×64 KiB striped banks + 2×4 KiB direct banks. */
    RAM : ORIGIN = 0x20000000, LENGTH = 256K
    SRAM4 : ORIGIN = 0x20040000, LENGTH = 4k
    SRAM5 : ORIGIN = 0x20041000, LENGTH = 4k
}

EXTERN(BOOT2_FIRMWARE)

SECTIONS {
    /* Second-stage bootloader — must be first in flash (0x10000000). */
    .boot2 ORIGIN(BOOT2) :
    {
        KEEP(*(.boot2));
    } > BOOT2
} INSERT BEFORE .text;
