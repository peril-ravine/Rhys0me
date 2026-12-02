//! Trellis OS kernel — boot, panic handling, UART, resource registry.
//!
//! Phase 0 scope: bare-metal skeleton, UART output, resource registry.
//! All resource vocabulary lives in `resource-core`; this crate wires it
//! to hardware. `unsafe` is quarantined to HAL/driver boundaries per
//! guide.md.

#![no_std]

extern crate resource_core;
