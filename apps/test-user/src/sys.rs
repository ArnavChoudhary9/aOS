//! System calls: number in RAX, arguments in RDI and RSI, result in RAX.
//! Every wrapper also checks the kernel's promises about the other registers.

use core::arch::asm;

const PUTC: u64 = 0;
pub const YIELD: u64 = 1;
const EXIT: u64 = 2;
pub const PUTS: u64 = 3;
pub const UNKNOWN: u64 = 999;

pub const OK: u64 = 0;
pub const ENOSYS: u64 = -38i64 as u64;
pub const EFAULT: u64 = -14i64 as u64;
pub const EINVAL: u64 = -22i64 as u64;

/// Values put in the callee-saved registers before a call.
const KEPT: [u64; 4] = [0x1212, 0x1313, 0x1414, 0x1515];

fn syscall(number: u64, a0: u64, a1: u64) -> u64 {
    let result;
    let (mut r12, mut r13, mut r14, mut r15) = (KEPT[0], KEPT[1], KEPT[2], KEPT[3]);
    let (rdi, rsi, rdx, r8, r9, r10): (u64, u64, u64, u64, u64, u64);
    // SAFETY: the kernel's system call convention. RCX and R11 are
    // overwritten by the CPU.
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") number => result,
            inlateout("rdi") a0 => rdi,
            inlateout("rsi") a1 => rsi,
            inlateout("rdx") u64::MAX => rdx,
            inlateout("r8") u64::MAX => r8,
            inlateout("r9") u64::MAX => r9,
            inlateout("r10") u64::MAX => r10,
            inout("r12") r12,
            inout("r13") r13,
            inout("r14") r14,
            inout("r15") r15,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        )
    };
    if [r12, r13, r14, r15] != KEPT || [rdi, rsi, rdx, r8, r9, r10] != [0; 6] {
        // SAFETY: meant to fault: the kernel changed a register it must keep,
        // or returned something in one it must clear.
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
