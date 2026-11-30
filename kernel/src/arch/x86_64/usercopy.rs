//! Reading user memory without trusting it.
//!
//! Two defences. The address range is checked to lie in the user half, so a
//! user can't make the kernel read kernel memory for it. And the copy may
//! still fault, on memory that isn't mapped: the page-fault handler knows the
//! one instruction that can, and resumes at a **fixup** that reports failure.

use core::arch::naked_asm;

use aos_kcore::user::is_user_range;

/// Copy `len` bytes. Returns 0, or 1 if the one instruction that touches
/// memory faulted.
///
/// # Safety
/// `to` must be valid for `len` bytes of writing, and `from..from + len` must
/// be in the user half, where a fault is recoverable.
#[unsafe(naked)]
unsafe extern "C" fn copy_raw(to: *mut u8, from: u64, len: usize) -> u64 {
    naked_asm!(
        "mov rcx, rdx",
        ".global usercopy_access",
        "usercopy_access:",
        "rep movsb",
        "xor eax, eax",
        "ret",
        ".global usercopy_fixup",
        "usercopy_fixup:",
        "mov eax, 1",
        "ret",
    )
}

unsafe extern "C" {
    static usercopy_access: u8;
    static usercopy_fixup: u8;
}

/// Where to resume if a kernel page fault at `rip` is a failed user access.
pub(super) fn fixup_for(rip: u64) -> Option<u64> {
    // Only the symbols' addresses are used.
    (rip == &raw const usercopy_access as u64).then_some(&raw const usercopy_fixup as u64)
}

/// Memory the user named isn't something it can read.
#[derive(Debug, PartialEq, Eq)]
pub struct Fault;

/// Fill `to` from the current address space's user memory at `from`.
pub fn copy_from_user(to: &mut [u8], from: u64) -> Result<(), Fault> {
    if !is_user_range(from, to.len() as u64) {
        return Err(Fault);
    }
    // SAFETY: `to` is a unique slice of that length, and the source was just
    // checked to be in the user half.
    match unsafe { copy_raw(to.as_mut_ptr(), from, to.len()) } {
        0 => Ok(()),
        _ => Err(Fault),
    }
}
