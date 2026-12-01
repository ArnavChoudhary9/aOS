//! The parts that need `unsafe`: the entry point, reading what the kernel
//! handed over, and deliberately doing wrong for the tests. System calls are
//! in `libaos`; the entry point joins it in phase 3.2.

use aos_abi::bootinfo::BootInfo;
use aos_abi::{DebugSyscall, Error, Syscall};
use libaos::sys::raw;

/// Make a system call that doesn't exist, to see it refused. A number that
/// does exist isn't made.
pub fn unknown_syscall(number: u64) -> Option<Result<(), Error>> {
    if Syscall::from_raw(number).is_some() || DebugSyscall::from_raw(number).is_some() {
        return None;
    }
    // SAFETY: no call has this number, so the kernel does nothing but refuse.
    Some(Error::result(unsafe {
        raw::syscall(number, &mut Default::default())
    }))
}

/// Where the kernel starts the program, with the address of the boot
/// information in RDI.
#[unsafe(no_mangle)]
extern "C" fn _start(bootinfo_address: u64) -> ! {
    // SAFETY: the kernel's entry convention: it mapped a `BootInfo` at this
    // address, read-only, for the life of the process.
    let info = unsafe { &*(bootinfo_address as *const BootInfo) };
    crate::main(info)
}

/// Try to change the boot information, which is mapped read-only: this must
/// fault. For the test that proves it.
pub fn scribble(info: &BootInfo) {
    // SAFETY: meant to fault. Nothing reads the value afterwards.
    unsafe { (&raw const info.magic as *mut u64).write_volatile(0) };
}

/// Where this program was loaded.
pub fn image_base() -> u64 {
    unsafe extern "C" {
        static __image_start: u8;
    }
    // Only the symbol's address is used.
    &raw const __image_start as u64
}
