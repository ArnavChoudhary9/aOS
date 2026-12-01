//! What the kernel and userspace must agree on: the system call interface and
//! the boot information. This is **kabi**, versioned by [`KABI_VERSION`].
//!
//! # System call register convention
//!
//! The instruction is `syscall`. This table is the one definition of what each
//! register means.
//!
//! | Register | Going in | Coming out |
//! | --- | --- | --- |
//! | RAX | system call number ([`Syscall`]) | [`Error`] |
//! | RDI | capability slot (the first argument, in calls that name none) | badge, on receive |
//! | RSI | [`Label`] | label, on receive |
//! | RDX | [`MsgInfo`] | message info, on receive |
//! | R10 | MR0 | MR0, on receive |
//! | R8 | MR1 | MR1, on receive |
//! | R9 | MR2 | MR2, on receive |
//! | R12 | MR3 | MR3, on receive |
//! | R13 | MR4 | MR4, on receive |
//! | R14 | MR5 | MR5, on receive |
//! | R15 | reply slot, for `recv` and `reply_recv` | preserved |
//! | RCX, R11 | — | clobbered: the CPU puts RIP and RFLAGS here |
//! | RBX, RBP, RSP | — | preserved |
//!
//! **A register that carries no result is preserved.** So a system call that
//! receives nothing changes only RAX, RCX and R11.
//!
//! Calls that carry no message take their arguments **in order** in RDI,
//! RSI, RDX, R10 and R8, and return any values in RDI, RSI and RDX. Each one
//! is listed with [`Syscall`].
//!
//! The six **message registers** MR0–MR5 hold the first
//! [`FAST_PAYLOAD`] bytes of a message's payload, little-endian, MR0 first. The
//! rest travels in the [`IpcBuffer`].
//!
//! # Adding to the interface
//!
//! - New system calls, errors, object types, rights and flags go **at the end**.
//!   An existing number never changes meaning and is never reused.
//! - Anything added raises the minor version. A program only sees a new error
//!   from a call or flag that is new, so old programs never meet one.
//! - A change that would break an existing program raises the major version.
//! - Fields that are reserved must be zero going in, so they can be given a
//!   meaning later.
//!
//! The [`DebugSyscall`] numbers are **not** part of kabi: they may change
//! or disappear.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod bootinfo;
mod error;
mod ipc_buffer;
mod message;
mod object;
mod rights;
pub mod rootsrv_slots;
mod syscall;

pub use error::Error;
pub use ipc_buffer::IpcBuffer;
pub use message::{
    FAST_PAYLOAD, Label, MAX_CAPS, MAX_PAYLOAD, MESSAGE_REGISTERS, MsgFlags, MsgInfo,
};
pub use object::ObjType;
pub use rights::Rights;
pub use syscall::{DebugSyscall, Syscall};

/// The kernel interface version, (major, minor). A program built for major N
/// runs on any kernel with major N and at least its minor.
pub const KABI_VERSION: (u16, u16) = (1, 0);

/// The most slots a capability table can have.
pub const MAX_CAPTABLE_SLOTS: usize = 4096;
