//! The stack the bootloader gives the kernel, used until the kernel has one of
//! its own.
//!
//! It has **no guard page**: overflowing it silently overwrites whatever lies
//! below, and the machine may then reset, or not, depending on what that
//! happens to be. So the kernel asks for far more than it needs, fills the
//! unused part with a pattern on arrival, and later checks how deep the
//! pattern was disturbed. A boot path that grows too deep then fails the same
//! way every time, long before it can overflow.

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

use limine::request::StackSizeRequest;

/// What the kernel asks the bootloader for. (Its default is 64 KiB.)
pub const SIZE: u64 = 256 * 1024;

#[used]
#[unsafe(link_section = ".requests")]
static REQUEST: StackSizeRequest = StackSizeRequest::new().with_size(SIZE);

const PATTERN: u64 = 0x5afe_57ac_5afe_57ac;
/// Left unpainted at the bottom, in case the stack was already partly used on
/// arrival.
const MARGIN: u64 = 8 * 1024;
/// Left unpainted just below the stack pointer.
const NEAR: u64 = 256;

/// Where the painted region starts (its lowest address), and the stack
/// pointer when it was painted. 0 if nothing was painted.
static BOTTOM: AtomicU64 = AtomicU64::new(0);
static TOP: AtomicU64 = AtomicU64::new(0);

/// Fill the unused part of the bootloader's stack with the pattern. Call
/// once, first thing, on that stack.
pub(super) fn paint() {
    // Without the bootloader's word for the size, writing there isn't safe.
    if REQUEST.get_response().is_none() {
        return;
    }
    let rsp: u64;
    // SAFETY: reads the stack pointer.
    unsafe { asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)) };
    let bottom = (rsp - (SIZE - MARGIN)) & !7;
    let words = (rsp - NEAR - bottom) / 8;
    // SAFETY: the bootloader granted `SIZE` bytes of stack, and execution is
    // near its top, so `bottom..rsp - NEAR` is unused stack. One instruction
    // does the filling: no call that would itself use the memory being
    // written. DF is clear, per the ABI.
    unsafe {
        asm!(
            "rep stosq",
            inout("rdi") bottom => _,
            inout("rcx") words => _,
            in("rax") PATTERN,
            options(nostack, preserves_flags),
        )
    };
    BOTTOM.store(bottom, Ordering::Relaxed);
    TOP.store(rsp, Ordering::Relaxed);
}

/// The most of the bootloader's stack used since [`paint`], in bytes. `None`
/// if it wasn't painted. Call while still on that stack.
pub fn deepest_use() -> Option<u64> {
    let (bottom, top) = (BOTTOM.load(Ordering::Relaxed), TOP.load(Ordering::Relaxed));
    if bottom == 0 {
        return None;
    }
    let untouched = (bottom..top).step_by(8).find(|&address| {
        // SAFETY: an aligned word of the bootloader's stack, which stays
        // mapped; read only, and no reference is made.
        unsafe { (address as *const u64).read_volatile() != PATTERN }
    });
    // Everything from the first disturbed word up has been in use. The
    // unpainted margin below counts as unused.
    let used_from_paint = top - untouched.unwrap_or(top);
    Some(used_from_paint + (SIZE - MARGIN).saturating_sub(top - bottom))
}
