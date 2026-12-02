//! RP2040 (Raspberry Pi Pico) board support for Trellis OS.
//!
//! Phase 0/1 reference board (Cortex-M0+, `thumbv6m-none-eabi`, 264 KB RAM).
//! Will expose UART0 and GPIO/LED as catalog resources via a board
//! manifest — the first real catalog entry per spec.md.
//!
//! HAL crate selection (`rp2040-hal` vs `embassy-rp`) is decided at M5;
//! Phase 0 favors the lighter non-async option.

#![no_std]

extern crate resource_core;
