//! System calls, written out by hand: the convention in `aos-abi` is checked
//! here independently of `libaos`. Every call these tests make returns only
//! an error code in RAX, so every other register must come back unchanged.

use core::arch::asm;

use aos_abi::{DebugSyscall, Error, Syscall};

const PUTC: u64 = Syscall::DebugPutc as u64;
pub const YIELD: u64 = Syscall::Yield as u64;
const EXIT: u64 = Syscall::ThreadExit as u64;
pub const PUTS: u64 = DebugSyscall::Puts as u64;
pub const UNKNOWN: u64 = 999;

pub const OK: u64 = Error::Ok as u64;
pub const BAD_ARG: u64 = Error::BadArg as u64;
pub const FAULT: u64 = Error::Fault as u64;

/// Values for the registers that carry no argument: RDX, R10, R8, R9 and
/// R12–R15, each one different.
const KEPT: [u64; 8] = [
    0x0d0d, 0x1010, 0x0808, 0x0909, 0x1212, 0x1313, 0x1414, 0x1515,
];

fn syscall(number: u64, a0: u64, a1: u64) -> u64 {
    let result;
    let (rdi, rsi): (u64, u64);
    let mut kept = KEPT;
    let [rdx, r10, r8, r9, r12, r13, r14, r15] = &mut kept;
    // SAFETY: the kernel's system call convention. RCX and R11 are
    // overwritten by the CPU.
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") number => result,
            inlateout("rdi") a0 => rdi,
            inlateout("rsi") a1 => rsi,
            inlateout("rdx") *rdx,
            inlateout("r10") *r10,
            inlateout("r8") *r8,
            inlateout("r9") *r9,
            inlateout("r12") *r12,
            inlateout("r13") *r13,
            inlateout("r14") *r14,
            inlateout("r15") *r15,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        )
    };
    if kept != KEPT || (rdi, rsi) != (a0, a1) {
        // SAFETY: meant to fault: the kernel changed a register it must keep.
        unsafe { asm!("ud2", options(noreturn)) }
    }
    result
}

pub fn putc(byte: u8) -> u64 {
    syscall(PUTC, byte.into(), 0)
}

pub fn puts(text: &[u8]) -> u64 {
    puts_raw(text.as_ptr() as u64, text.len() as u64)
}

pub fn puts_raw(address: u64, len: u64) -> u64 {
    syscall(PUTS, address, len)
}

pub fn unknown() -> u64 {
    syscall(UNKNOWN, 0, 0)
}

pub fn thread_exit() -> ! {
    syscall(EXIT, 0, 0);
    // SAFETY: meant to fault: exit must not return.
    unsafe { asm!("ud2", options(noreturn)) }
}
