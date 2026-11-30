//! Bringing up this CPU's tables, in the one order that works.

use super::{gdt, msr, percpu, tss};

static GDT: gdt::Gdt = gdt::Gdt::new();
static TSS: tss::CpuTss = tss::CpuTss::new();

/// Load the GDT and TSS and set up per-CPU data for the boot CPU, logging
/// and verifying each step.
///
/// # Safety
/// Call exactly once, on the boot CPU, with interrupts disabled.
pub unsafe fn init_boot_cpu() {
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
    kinfo!(
        "tss: loaded ist1={:#x} ist2={:#x} ist3={:#x}",
        tss.ist(tss::IST_DOUBLE_FAULT),
        tss.ist(tss::IST_NMI),
        tss.ist(tss::IST_MACHINE_CHECK)
    );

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
}
