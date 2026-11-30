//! Model-specific registers.

use core::arch::asm;

/// Local APIC base address and mode bits.
pub const IA32_APIC_BASE: u32 = 0x1B;
/// Segment selectors for `syscall` and `sysret`.
pub const IA32_STAR: u32 = 0xC000_0081;
/// Where `syscall` jumps in 64-bit mode.
pub const IA32_LSTAR: u32 = 0xC000_0082;
/// RFLAGS bits `syscall` clears.
pub const IA32_SFMASK: u32 = 0xC000_0084;
/// Extended feature enables (syscall, no-execute).
pub const IA32_EFER: u32 = 0xC000_0080;
/// The GS segment base in use now.
pub const IA32_GS_BASE: u32 = 0xC000_0101;
/// The value `swapgs` exchanges with the GS base.
pub const IA32_KERNEL_GS_BASE: u32 = 0xC000_0102;

/// # Safety
/// `msr` must exist on this CPU (otherwise `rdmsr` raises #GP).
pub unsafe fn read(msr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    // SAFETY: the caller guarantees the MSR exists.
    unsafe {
        asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi,
             options(nomem, nostack, preserves_flags))
    };
    (u64::from(hi) << 32) | u64::from(lo)
}

/// # Safety
/// `msr` must exist, and writing `value` must be valid: MSRs reconfigure the
/// CPU and can break memory safety.
pub unsafe fn write(msr: u32, value: u64) {
    // SAFETY: the caller upholds the contract above.
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") value as u32, in("edx") (value >> 32) as u32,
             options(nostack, preserves_flags))
    };
}
