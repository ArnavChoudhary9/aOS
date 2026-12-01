//! System calls. `aos-abi` defines the numbers and the register convention.
//!
//! Every argument comes from user mode and is checked here before use.

use aos_abi::{DebugSyscall, Error, Syscall};

use crate::arch::x86_64::usercopy;
use crate::boot::rootsrv;
use crate::sched;

/// Carry out system call `number` for the current thread, with its first two
/// argument registers (RDI and RSI). What it returns goes to RAX. Runs with
/// interrupts on.
pub fn dispatch(number: u64, a0: u64, a1: u64) -> Error {
    let Some(call) = Syscall::from_raw(number) else {
        return debug(number, a0, a1);
    };
    match call {
        Syscall::DebugPutc => {
            sched::console_write(&[a0 as u8]);
            Error::Ok
        }
        Syscall::Yield => {
            sched::yield_now();
            Error::Ok
        }
        Syscall::ThreadExit => sched::exit(),
        // The rest arrive in later M2 phases.
        _ => Error::BadArg,
    }
}

/// The calls outside kabi, and every number that means nothing.
fn debug(number: u64, a0: u64, a1: u64) -> Error {
    match DebugSyscall::from_raw(number) {
        Some(DebugSyscall::Puts) => debug_puts(a0, a1),
        Some(DebugSyscall::Shutdown) if rootsrv::debug_shutdown(a0) => Error::Ok,
        _ => Error::BadArg,
    }
}

fn debug_puts(address: u64, len: u64) -> Error {
    if len > DebugSyscall::PUTS_MAX {
        return Error::BadArg;
    }
    let mut buffer = [0; DebugSyscall::PUTS_MAX as usize];
    let text = &mut buffer[..len as usize];
    if usercopy::copy_from_user(text, address).is_err() {
        kinfo!("syscall: debug_puts: EFAULT for {len} bytes at {address:#x}");
        return Error::Fault;
    }
    sched::console_write(text);
    Error::Ok
}

/// A system call was about to return somewhere that isn't user memory.
pub fn bad_return(rip: u64) -> ! {
    kwarn!("user thread killed: system call would return to {rip:#x}");
    sched::exit()
}
