//! Bringing up this CPU's tables, in the one order that works.

use core::sync::atomic::{AtomicBool, Ordering};

use super::kspace::KernelStack;
use super::{cpu, gdt, idt, msr, percpu, syscall, tss};

static GDT: gdt::Gdt = gdt::Gdt::new();
static TSS: tss::CpuTss = tss::CpuTss::new();

static READY: AtomicBool = AtomicBool::new(false);

/// Whether [`init_boot_cpu`] has finished, so exceptions and interrupts have
/// somewhere to go.
pub fn boot_cpu_ready() -> bool {
    READY.load(Ordering::SeqCst)
}

/// The top of the boot CPU's IST stack `index`, for the double-fault dump.
pub fn ist_stack_top(index: u8) -> u64 {
    TSS.ist(index)
}

/// Move the double-fault, NMI and machine-check stacks onto stacks that have
/// guard pages.
pub fn use_guarded_ist_stacks(stacks: [KernelStack; 3]) {
    let slots = [tss::IST_DOUBLE_FAULT, tss::IST_NMI, tss::IST_MACHINE_CHECK];
    for (slot, stack) in slots.into_iter().zip(stacks) {
        // SAFETY: a `KernelStack` is a fresh mapped stack, consumed here so
        // nothing else can use it. We are not inside an exception handler.
        unsafe { TSS.set_ist(slot, stack.top()) };
    }
    log_ist("tss: guarded ist stacks");
}

/// Record the running thread's kernel stack, for entries from user mode.
pub(super) fn set_kernel_stack(top: u64) {
    // SAFETY: only `switch` calls this, with the stack of the thread it is
    // switching to.
    unsafe { TSS.set_rsp0(top) };
}

fn log_ist(what: &str) {
    kinfo!(
        "{what} ist1={:#x} ist2={:#x} ist3={:#x}",
        TSS.ist(tss::IST_DOUBLE_FAULT),
        TSS.ist(tss::IST_NMI),
        TSS.ist(tss::IST_MACHINE_CHECK)
    );
}

/// Load the GDT, TSS, per-CPU data and IDT for the boot CPU, logging and
/// verifying each step.
///
/// Interrupts are disabled and stay that way.
///
/// # Panics
/// If called a second time.
pub fn init_boot_cpu() {
    static CALLED: AtomicBool = AtomicBool::new(false);
    assert!(
        !CALLED.swap(true, Ordering::SeqCst),
        "CPU initialized twice"
    );
    // Only the boot CPU runs kernel code so far.
    cpu::disable_interrupts();

    // SAFETY: single call (caller's contract), before the TSS is loaded.
    let tss = unsafe { TSS.init() };
    // SAFETY: single call on the only CPU, interrupts disabled; `GDT` and
    // `TSS` are used by nothing else.
    unsafe { gdt::load(&GDT, tss) };

    let (cs, ss, tr) = gdt::selectors();
    assert_eq!(
        (cs, ss, tr),
        (gdt::KERNEL_CS, gdt::KERNEL_DS, gdt::TSS_SELECTOR),
        "segment registers after loading the GDT"
    );
    kinfo!(
        "gdt: loaded cs={cs:#x} ss={ss:#x} tr={tr:#x} user_cs={:#x} user_ds={:#x}",
        gdt::USER_CS,
        gdt::USER_DS
    );
    log_ist("tss: loaded");

    // SAFETY: single call for CPU 0, after `gdt::load`.
    unsafe { percpu::init(0) };
    let expected = percpu::by_index(0);
    let via_gs = percpu::percpu();
    // SAFETY: this MSR exists on every x86_64 CPU.
    let kernel_gs = unsafe { msr::read(msr::IA32_KERNEL_GS_BASE) };
    assert!(
        core::ptr::eq(via_gs, expected),
        "gs:[0] = {via_gs:p}, expected {expected:p}"
    );
    assert_eq!(kernel_gs, 0, "IA32_KERNEL_GS_BASE");
    kinfo!("percpu: cpu{} self={via_gs:p} ok", via_gs.cpu_id);

    // SAFETY: single call, interrupts disabled, GDT and TSS loaded above.
    unsafe { idt::load() };
    kinfo!("idt: loaded 256 vectors, ist: #DF=1 NMI=2 #MC=3");
    // SAFETY: single call, after this CPU's GDT and per-CPU data.
    let umip = unsafe { syscall::init() };
    if umip {
        kinfo!("syscall: enabled, umip on");
    } else {
        kinfo!("syscall: enabled");
        kwarn!("this CPU has no UMIP: user code can learn kernel addresses");
    }
    READY.store(true, Ordering::SeqCst);
}
