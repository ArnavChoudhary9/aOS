//! System calls. These numbers are temporary: `aos-abi` defines the real
//! interface in phase 2.1.
//!
//! Every argument comes from user mode and is checked here before use.

use crate::arch::x86_64::usercopy;
use crate::boot::rootsrv;
use crate::sched;

const DEBUG_PUTC: u64 = 0;
const YIELD: u64 = 1;
const THREAD_EXIT: u64 = 2;
/// `debug_putc` for a whole buffer: (address, length).
const DEBUG_PUTS: u64 = 3;
/// rootsrv only: (status) ends a test boot. See [`rootsrv`].
const DEBUG_SHUTDOWN: u64 = 4;

/// The longest buffer one `debug_puts` takes.
const PUTS_MAX: u64 = 256;

const OK: u64 = 0;
/// Errors are negative numbers, as in Unix.
const ENOSYS: u64 = -38i64 as u64;
const EFAULT: u64 = -14i64 as u64;
const EINVAL: u64 = -22i64 as u64;

/// Carry out system call `number` for the current thread. Runs with
/// interrupts on.
pub fn dispatch(number: u64, a0: u64, a1: u64) -> u64 {
    match number {
        DEBUG_PUTC => {
            sched::console_write(&[a0 as u8]);
            OK
        }
        YIELD => {
            sched::yield_now();
            OK
        }
        THREAD_EXIT => sched::exit(),
        DEBUG_PUTS => debug_puts(a0, a1),
        DEBUG_SHUTDOWN if rootsrv::debug_shutdown(a0) => OK,
        _ => ENOSYS,
    }
}

fn debug_puts(address: u64, len: u64) -> u64 {
    if len > PUTS_MAX {
        return EINVAL;
    }
    let mut buffer = [0; PUTS_MAX as usize];
    let text = &mut buffer[..len as usize];
    if usercopy::copy_from_user(text, address).is_err() {
        kinfo!("syscall: debug_puts: EFAULT for {len} bytes at {address:#x}");
        return EFAULT;
    }
    sched::console_write(text);
    OK
}

/// A system call was about to return somewhere that isn't user memory.
pub fn bad_return(rip: u64) -> ! {
    kwarn!("user thread killed: system call would return to {rip:#x}");
    sched::exit()
}
