//! Basic CPU control and identification.

use core::arch::asm;
use core::arch::x86_64::{__cpuid, __cpuid_count, CpuidResult};

/// Disable interrupts and halt this CPU forever.
pub fn halt_forever() -> ! {
    loop {
        // SAFETY: `cli; hlt` only stops this CPU; it touches no memory.
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) };
    }
}

/// Disable interrupts, returning whether they were enabled.
pub fn disable_interrupts() -> bool {
    let rflags: u64;
    // SAFETY: saving RFLAGS and then clearing IF is always sound in ring 0.
    // No `nomem`: this must stay a compiler barrier, so that accesses in a
    // critical section cannot move above it.
    unsafe { asm!("pushfq", "pop {}", "cli", out(reg) rflags) };
    rflags & RFLAGS_IF != 0
}

/// Re-enable interrupts if `were_enabled` (from [`disable_interrupts`]).
pub fn restore_interrupts(were_enabled: bool) {
    if were_enabled {
        // SAFETY: interrupts were on before the matching disable, so the
        // kernel was prepared to take them. A compiler barrier, as above.
        unsafe { asm!("sti", options(nostack)) };
    }
}

/// CR2: the address that caused the last page fault.
pub fn read_cr2() -> u64 {
    let value: u64;
    // SAFETY: reading CR2 in ring 0 has no side effects.
    unsafe { asm!("mov {}, cr2", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

macro_rules! control_register {
    ($read:ident, $write:ident, $name:literal) => {
        pub fn $read() -> u64 {
            let value: u64;
            // SAFETY: reading a control register in ring 0 has no side effects.
            unsafe {
                asm!(concat!("mov {}, ", $name), out(reg) value,
                     options(nomem, nostack, preserves_flags))
            };
            value
        }

        /// # Safety
        /// Control registers change how the CPU treats memory; the new value
        /// must keep the running kernel valid.
        pub unsafe fn $write(value: u64) {
            // SAFETY: the caller's contract. A compiler barrier (no `nomem`).
            unsafe { asm!(concat!("mov ", $name, ", {}"), in(reg) value, options(nostack)) };
        }
    };
}

control_register!(read_cr0, write_cr0, "cr0");
control_register!(read_cr4, write_cr4, "cr4");

/// RFLAGS interrupt-enable flag.
const RFLAGS_IF: u64 = 1 << 9;

/// Read the time-stamp counter.
pub fn rdtsc() -> u64 {
    let lo: u32;
    let hi: u32;
    // SAFETY: `rdtsc` only reads a counter into edx:eax.
    unsafe {
        asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags))
    };
    (u64::from(hi) << 32) | u64::from(lo)
}

/// Execute `cpuid` for `leaf` (subleaf 0).
pub fn cpuid(leaf: u32) -> CpuidResult {
    __cpuid_count(leaf, 0)
}

/// The highest standard `cpuid` leaf this CPU supports.
pub fn cpuid_max_leaf() -> u32 {
    __cpuid(0).eax
}

/// The current frame pointer (RBP).
#[inline(always)]
pub fn frame_pointer() -> u64 {
    let rbp: u64;
    // SAFETY: copying RBP into a register touches no memory.
    unsafe { asm!("mov {}, rbp", out(reg) rbp, options(nomem, nostack, preserves_flags)) };
    rbp
}
