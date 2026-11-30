//! Bringing up this CPU's tables, in the one order that works.

use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use super::{cpu, gdt, idt, msr, percpu, tss};

static GDT: gdt::Gdt = gdt::Gdt::new();
static TSS: tss::CpuTss = tss::CpuTss::new();
/// The loaded TSS, published for the double-fault dump.
static LOADED_TSS: AtomicPtr<tss::Tss> = AtomicPtr::new(core::ptr::null_mut());

/// The boot CPU's TSS. Panics before [`init_boot_cpu`].
pub fn boot_tss() -> &'static tss::Tss {
    // SAFETY: the pointer is null or was made from a `&'static Tss`.
    let tss = unsafe { LOADED_TSS.load(Ordering::Relaxed).as_ref() };
    tss.expect("TSS not loaded yet")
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
    LOADED_TSS.store(core::ptr::from_ref(tss).cast_mut(), Ordering::Relaxed);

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

    // SAFETY: single call, interrupts disabled, GDT and TSS loaded above.
    unsafe { idt::load() };
    kinfo!("idt: loaded 256 vectors, ist: #DF=1 NMI=2 #MC=3");
}
