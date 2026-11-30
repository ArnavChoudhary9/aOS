//! The Task State Segment and the interrupt stacks.
//!
//! In long mode the TSS no longer switches tasks. It only tells the CPU
//! which stack to switch to:
//!
//! - `rsp0`: the kernel stack used on entry from user mode (set per thread
//!   from phase 1.5);
//! - `ist1..ist7`: stacks an IDT entry can demand unconditionally. Double
//!   fault, NMI and machine check get one each, because they can arrive when
//!   the current stack is unusable. A kernel stack overflow, for example,
//!   page-faults, cannot push the fault frame, and double-faults: without a
//!   known-good stack that becomes a triple fault and a silent reboot.

use core::cell::UnsafeCell;
use core::mem::{offset_of, size_of};

/// Size of each IST stack.
pub const IST_STACK_SIZE: usize = 16 * 1024;

// IST indices as used in IDT entries (phase 0.5). 0 means "no IST".
pub const IST_DOUBLE_FAULT: u8 = 1;
pub const IST_NMI: u8 = 2;
pub const IST_MACHINE_CHECK: u8 = 3;
const IST_COUNT: usize = 3;

/// The hardware-defined 64-bit TSS layout.
#[repr(C, packed)]
pub struct Tss {
    reserved0: u32,
    rsp: [u64; 3],
    reserved1: u64,
    ist: [u64; 7],
    reserved2: u64,
    reserved3: u16,
    iopb_offset: u16,
}

const _: () = {
    assert!(size_of::<Tss>() == 104);
    assert!(offset_of!(Tss, rsp) == 4);
    assert!(offset_of!(Tss, ist) == 36);
    assert!(offset_of!(Tss, iopb_offset) == 102);
};

// The early IST stacks, used until the kernel has its own page tables. Then
// they are replaced by stacks with guard pages (`CpuTss::set_ist`).
#[repr(C, align(16))]
struct Stack(UnsafeCell<[u8; IST_STACK_SIZE]>);

/// One CPU's TSS together with its IST stacks.
pub struct CpuTss {
    tss: UnsafeCell<Tss>,
    stacks: [Stack; IST_COUNT],
}

// SAFETY: the TSS is written only by `init`, once, by its owning CPU; after
// that only the hardware uses it and the stacks.
unsafe impl Sync for CpuTss {}

impl CpuTss {
    pub const fn new() -> Self {
        Self {
            tss: UnsafeCell::new(Tss {
                reserved0: 0,
                rsp: [0; 3],
                reserved1: 0,
                ist: [0; 7],
                reserved2: 0,
                reserved3: 0,
                // At or past the segment limit: no I/O permission bitmap, so
                // user mode may use no ports. Phase 2.8 adds the bitmap.
                iopb_offset: size_of::<Tss>() as u16,
            }),
            stacks: [const { Stack(UnsafeCell::new([0; IST_STACK_SIZE])) }; IST_COUNT],
        }
    }

    /// Point IST1..=IST3 at their stacks and return the finished TSS.
    ///
    /// # Safety
    /// Call once, before the TSS is loaded.
    pub unsafe fn init(&'static self) -> &'static Tss {
        let tss = self.tss.get();
        let mut ist = [0u64; 7];
        for (slot, stack) in ist.iter_mut().zip(&self.stacks) {
            // Stacks grow down, so the CPU is given the top (still aligned).
            *slot = stack.0.get() as u64 + IST_STACK_SIZE as u64;
        }
        // SAFETY: the caller guarantees nothing else uses the TSS yet. The
        // write goes through a raw pointer because the struct is packed.
        unsafe {
            (&raw mut (*tss).ist).write_unaligned(ist);
            &*tss
        }
    }

    /// The stack top in IST slot `index` (1..=7).
    pub fn ist(&self, index: u8) -> u64 {
        // SAFETY: reads one slot through a raw pointer, forming no reference
        // to the TSS.
        let ist = unsafe { (&raw const (*self.tss.get()).ist).read_unaligned() };
        ist[usize::from(index - 1)]
    }

    /// Set the stack the CPU switches to when it enters the kernel from user
    /// mode.
    ///
    /// # Safety
    /// `top` must be the top of the running thread's kernel stack, or 0 for a
    /// thread that never runs user code.
    pub unsafe fn set_rsp0(&self, top: u64) {
        // SAFETY: an unaligned write into the TSS, which the CPU reads only
        // on a privilege change; the value is the caller's contract.
        unsafe {
            (&raw mut (*self.tss.get()).rsp)
                .cast::<u64>()
                .write_unaligned(top)
        };
    }

    /// Point IST slot `index` (1..=7) at a new stack. The CPU reads the slot
    /// each time it delivers such an interrupt.
    ///
    /// # Safety
    /// `top` must be the top of a mapped stack used for nothing else, and no
    /// interrupt using this slot may be in progress.
    pub unsafe fn set_ist(&self, index: u8, top: u64) {
        let slot = usize::from(index - 1);
        assert!(slot < 7);
        // SAFETY: an in-bounds, unaligned write into the TSS; the effect on
        // interrupt delivery is the caller's contract.
        unsafe {
            (&raw mut (*self.tss.get()).ist)
                .cast::<u64>()
                .add(slot)
                .write_unaligned(top)
        };
    }
}
