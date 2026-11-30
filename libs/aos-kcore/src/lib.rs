//! Pure kernel logic: no hardware, no `unsafe`, testable with `cargo test`.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod acpi;
pub mod directmap;
pub mod frame;
pub mod memmap;
pub mod quota;
pub mod runqueue;
pub mod slab;
pub mod time;
pub mod user;

/// Bytes in a physical page frame.
pub const FRAME_SIZE: u64 = 4096;
