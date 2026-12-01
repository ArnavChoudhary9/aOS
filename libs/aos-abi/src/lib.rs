//! What the kernel and userspace must agree on. So far only the boot
//! information; phase 2.1 adds the system call interface.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod bootinfo;

/// The kernel interface version, (major, minor). A program built for major N
/// runs on any kernel with major N and at least its minor.
pub const KABI_VERSION: (u16, u16) = (1, 0);
