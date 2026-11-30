//! Pure kernel logic: no hardware, no `unsafe`, testable with `cargo test`.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod directmap;
pub mod frame;
pub mod memmap;

/// Bytes in a physical page frame.
pub const FRAME_SIZE: u64 = 4096;
