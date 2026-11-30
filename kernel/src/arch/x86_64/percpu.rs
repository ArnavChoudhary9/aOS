//! Per-CPU data, reached through the GS segment base.
//!
//! # The `swapgs` invariant
//!
//! **While the CPU runs kernel code, `IA32_GS_BASE` points to this CPU's
//! [`PerCpu`].** User mode gets its own GS base, and the two trade places
//! with `swapgs`, which exchanges `IA32_GS_BASE` with
//! `IA32_KERNEL_GS_BASE`:
//!
//! - every entry from user mode (syscall, interrupt, exception) executes
//!   `swapgs` before touching per-CPU data;
//! - every return to user mode executes `swapgs` last;
//! - entries from kernel mode must *not* execute it (check the saved CS).
//!
//! So in the kernel `IA32_KERNEL_GS_BASE` holds the user's value, which is 0
//! until user threads exist.

use core::arch::asm;
use core::mem::offset_of;
use core::sync::atomic::{AtomicU64, Ordering};

use super::msr;

/// Only one CPU for now; SMP (stretch) raises this.
pub const MAX_CPUS: usize = 1;

/// Data private to one CPU. Fields are atomics so that shared references
/// can update them; only the owning CPU does.
#[repr(C)]
pub struct PerCpu {
    /// Address of this struct, so `gs:[0]` yields an ordinary pointer.
    self_ptr: AtomicU64,
    pub cpu_id: u32,
    /// The running thread (phase 1.5); 0 = none.
    pub current_thread: AtomicU64,
    /// Kernel stack top for the syscall entry stub (phase 1.6).
    pub kernel_rsp_scratch: AtomicU64,
    /// Where the syscall entry stub parks the user RSP (phase 1.6).
    pub user_rsp_scratch: AtomicU64,
}

// Offsets for assembly, which addresses these fields as `gs:[OFFSET]`.
pub const SELF_PTR_OFFSET: usize = 0;
pub const KERNEL_RSP_OFFSET: usize = 24;
pub const USER_RSP_OFFSET: usize = 32;

const _: () = {
    assert!(offset_of!(PerCpu, self_ptr) == SELF_PTR_OFFSET);
    assert!(offset_of!(PerCpu, kernel_rsp_scratch) == KERNEL_RSP_OFFSET);
    assert!(offset_of!(PerCpu, user_rsp_scratch) == USER_RSP_OFFSET);
};

impl PerCpu {
    const fn new(cpu_id: u32) -> Self {
        Self {
            self_ptr: AtomicU64::new(0),
            cpu_id,
            current_thread: AtomicU64::new(0),
            kernel_rsp_scratch: AtomicU64::new(0),
            user_rsp_scratch: AtomicU64::new(0),
        }
    }
}

static CPUS: [PerCpu; MAX_CPUS] = [PerCpu::new(0)];

/// Point this CPU's GS base at its `PerCpu` and return it.
///
/// # Safety
/// Call once per CPU, with interrupts disabled, *after* `gdt::load` (loading
/// a GS selector can clear the base). `cpu` must be this CPU's own index.
pub unsafe fn init(cpu: usize) -> &'static PerCpu {
    let this = &CPUS[cpu];
    let address = core::ptr::from_ref(this) as u64;
    this.self_ptr.store(address, Ordering::Relaxed);
    // SAFETY: both MSRs exist on every x86_64 CPU. The new base points to a
    // static `PerCpu`, and nothing relies on the old value.
    unsafe {
        msr::write(msr::IA32_GS_BASE, address);
        msr::write(msr::IA32_KERNEL_GS_BASE, 0);
    }
    this
}

/// This CPU's data, read through `gs:[0]`. Only valid after [`init`].
pub fn percpu() -> &'static PerCpu {
    let address: u64;
    // SAFETY: by the invariant above, in kernel mode GS points to this CPU's
    // `PerCpu`, whose first field is its own address.
    unsafe {
        asm!("mov {}, gs:[{offset}]", out(reg) address, offset = const SELF_PTR_OFFSET,
             options(nostack, preserves_flags, readonly));
        &*(address as *const PerCpu)
    }
}

/// `CPUS[cpu]`, found without using GS: the reference the self-check
/// compares [`percpu`] against.
pub fn by_index(cpu: usize) -> &'static PerCpu {
    &CPUS[cpu]
}
