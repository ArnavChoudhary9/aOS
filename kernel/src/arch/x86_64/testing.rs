//! Deliberate faults for the exception gates. Each exists only under its
//! cargo feature.

#[allow(unused_imports)]
use core::arch::asm;

/// `test-pf`: write to an address nothing maps.
#[cfg(feature = "test-pf")]
#[inline(never)]
pub fn page_fault() {
    // SAFETY: intentionally faulting; 0xdead0000 is unmapped, so nothing is
    // modified, and the #PF handler never returns.
    unsafe { asm!("mov qword ptr [{}], 1", in(reg) 0xdead_0000u64, options(nostack)) };
}

/// `test-df`: fault with an unusable stack. The #PF cannot push its frame,
/// which makes it a double fault, and only the IST stack lets that one be
/// delivered. (A real stack overflow needs the guard page from phase 1.2.)
#[cfg(feature = "test-df")]
#[inline(never)]
pub fn double_fault() -> ! {
    // SAFETY: intentionally destroying the stack; control never comes back
    // because the #DF handler never returns.
    unsafe { asm!("mov rsp, {}", "push rax", in(reg) 0xdead_0000u64, options(noreturn)) };
}

/// `test-int`: raise a harmless vector and check that `trap_common` restores
/// the registers and returns. Returns true if they survived.
#[cfg(feature = "test-int")]
#[inline(never)]
pub fn interrupt_returns() -> bool {
    const PATTERN: u64 = 0x1111_1111_1111_1111;
    let (rax, rcx, rdx, rsi, rdi, r8, r9, r10, r11): (u64, u64, u64, u64, u64, u64, u64, u64, u64);
    let (r12, r13, r14, r15): (u64, u64, u64, u64);
    // SAFETY: vector 0x40 has a handler that logs and returns; every
    // register the asm changes is declared.
    unsafe {
        asm!(
            "int 0x40",
            inout("rax") PATTERN => rax,
            inout("rcx") PATTERN * 2 => rcx,
            inout("rdx") PATTERN * 3 => rdx,
            inout("rsi") PATTERN * 4 => rsi,
            inout("rdi") PATTERN * 5 => rdi,
            inout("r8") PATTERN * 6 => r8,
            inout("r9") PATTERN * 7 => r9,
            inout("r10") PATTERN * 8 => r10,
            inout("r11") PATTERN * 9 => r11,
            inout("r12") PATTERN * 10 => r12,
            inout("r13") PATTERN * 11 => r13,
            inout("r14") PATTERN * 12 => r14,
            inout("r15") PATTERN * 13 => r15,
        );
    }
    [
        rax, rcx, rdx, rsi, rdi, r8, r9, r10, r11, r12, r13, r14, r15,
    ]
    .iter()
    .zip(1u64..)
    .all(|(&value, k)| value == PATTERN * k)
}
