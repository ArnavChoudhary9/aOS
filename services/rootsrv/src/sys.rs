//! The parts that need `unsafe`: the entry point, the system calls (still the
//! temporary ones) and reading what the kernel handed over. This is the seed
//! of `libaos`.

use core::arch::asm;

use aos_abi::bootinfo::BootInfo;

const THREAD_EXIT: u64 = 2;
const DEBUG_PUTS: u64 = 3;
/// Debug only: ends a test boot. Ignored on a normal one.
const DEBUG_SHUTDOWN: u64 = 4;

fn syscall(number: u64, a0: u64, a1: u64) -> u64 {
    let result;
    // SAFETY: the kernel's system call convention: it preserves RBX, RBP and
    // R12–R15, and the CPU overwrites RCX and R11.
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") number => result,
            inlateout("rdi") a0 => _,
            inlateout("rsi") a1 => _,
            lateout("rdx") _, lateout("r8") _, lateout("r9") _, lateout("r10") _,
            lateout("rcx") _, lateout("r11") _,
            options(nostack),
        )
    };
    result
}

pub fn puts(text: &[u8]) {
    syscall(DEBUG_PUTS, text.as_ptr() as u64, text.len() as u64);
}

pub fn debug_shutdown(status: u64) {
    syscall(DEBUG_SHUTDOWN, status, 0);
}

pub fn thread_exit() -> ! {
    syscall(THREAD_EXIT, 0, 0);
    // SAFETY: exit doesn't return; fault if it ever does.
    unsafe { asm!("ud2", options(noreturn)) }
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
