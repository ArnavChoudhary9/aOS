//! System calls. `aos-abi` defines the numbers and the register convention.
//!
//! Every argument comes from user mode and is checked here before use.

use aos_abi::{DebugSyscall, Error, Syscall};

use crate::arch::x86_64::usercopy;
use crate::boot::rootsrv;
use crate::{caps, sched};

/// The registers that carry arguments and results, in the order calls
/// without a message take them. All go back to the user, so a call changes
/// only those that carry a result.
pub struct Args {
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub r10: u64,
    pub r8: u64,
}

/// Carry out system call `number` for the current thread. The result goes to
/// RAX. Runs with interrupts on.
pub fn dispatch(number: u64, args: &mut Args) -> Error {
    let Some(call) = Syscall::from_raw(number) else {
        return debug(number, args.rdi, args.rsi);
    };
    let Args {
        rdi,
        rsi,
        rdx,
        r10,
        r8,
    } = *args;
    let result = match call {
        Syscall::DebugPutc => {
            sched::console_write(&[rdi as u8]);
            Ok(())
        }
        Syscall::Yield => {
            sched::yield_now();
            Ok(())
        }
        Syscall::ThreadExit => sched::exit(),
        Syscall::CapCopy => caps::mint(rdi, rsi, rdx, r10, 0),
        Syscall::CapMint => caps::mint(rdi, rsi, rdx, r10, r8),
        Syscall::CapDelete => caps::delete(rdi),
        Syscall::CapRevoke => caps::revoke(rdi),
        Syscall::CapInfo => caps::info(rdi).map(|cap| {
            args.rdi = cap.object.ty as u64;
            args.rsi = cap.rights.bits().into();
            args.rdx = cap.badge;
        }),
        Syscall::ObjCreate => caps::create(rdi, rsi, rdx),
        // The rest arrive in later M2 phases.
        _ => Err(Error::BadArg),
    };
    result.err().unwrap_or(Error::Ok)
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
