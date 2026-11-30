//! The local APIC: each CPU's interrupt controller and timer (xAPIC mode).

use core::sync::atomic::{AtomicU64, Ordering};

use super::mmio::Mmio;
use super::{kspace, msr, pit};

/// The LAPIC page, for [`end_of_interrupt`], which must not take a lock.
static REGISTERS: AtomicU64 = AtomicU64::new(0);

const ID: u64 = 0x020;
const TASK_PRIORITY: u64 = 0x080;
const END_OF_INTERRUPT: u64 = 0x0B0;
const SPURIOUS: u64 = 0x0F0;
const LVT_TIMER: u64 = 0x320;
const LVT_LINT0: u64 = 0x350;
const TIMER_INITIAL: u64 = 0x380;
const TIMER_CURRENT: u64 = 0x390;
const TIMER_DIVIDE: u64 = 0x3E0;

const SOFTWARE_ENABLE: u32 = 1 << 8;
const MASKED: u32 = 1 << 16;
const PERIODIC: u32 = 1 << 17;
const DIVIDE_BY_16: u32 = 0b0011;

const BASE_ENABLE: u64 = 1 << 11;
const BASE_X2APIC: u64 = 1 << 10;

fn registers() -> Mmio {
    let address = REGISTERS.load(Ordering::Acquire);
    assert!(address != 0, "lapic used before init");
    Mmio::from_address(address)
}

/// Write a LAPIC register. The callers below only use values that are safe.
fn write(register: u64, value: u32) {
    // SAFETY: every caller is in this module and writes a documented value
    // that only changes interrupt delivery, whose vectors the IDT covers.
    unsafe { registers().write(register, value) };
}

/// Map this CPU's LAPIC (at `phys`, from the MADT) and enable it, with
/// spurious interrupts on `spurious_vector`. Interrupts stay disabled.
///
/// # Panics
/// If called twice, or if the CPU's LAPIC is somewhere else, disabled, or in
/// x2APIC mode.
pub(super) fn init(phys: u64, spurious_vector: u8) {
    // SAFETY: this MSR exists on every CPU with a local APIC.
    let base = unsafe { msr::read(msr::IA32_APIC_BASE) };
    assert!(
        base & BASE_ENABLE != 0 && base & BASE_X2APIC == 0,
        "lapic: not in xAPIC mode (IA32_APIC_BASE={base:#x})"
    );
    assert_eq!(
        base & 0x000F_FFFF_FFFF_F000,
        phys,
        "lapic: the MADT and IA32_APIC_BASE disagree"
    );
    // SAFETY: the check above shows this is the LAPIC's register page.
    let mmio = unsafe { kspace::map_mmio(phys) };
    assert!(
        REGISTERS
            .compare_exchange(0, mmio.address(), Ordering::AcqRel, Ordering::Acquire)
            .is_ok(),
        "lapic initialized twice"
    );

    write(LVT_TIMER, MASKED);
    // LINT0 carries the 8259's interrupts ("virtual wire"). We don't want
    // them. LINT1, the NMI line, stays as the firmware set it.
    write(LVT_LINT0, MASKED);
    // Accept every priority.
    write(TASK_PRIORITY, 0);
    write(SPURIOUS, SOFTWARE_ENABLE | u32::from(spurious_vector));
}

/// This CPU's APIC ID, which names it as an interrupt destination.
pub fn id() -> u8 {
    (registers().read(ID) >> 24) as u8
}

/// Tell the LAPIC the current interrupt is handled, so it can deliver others
/// of the same or lower priority.
pub fn end_of_interrupt() {
    write(END_OF_INTERRUPT, 0);
}

/// The timer's rate after the divider, measured against the PIT.
pub fn calibrate_timer() -> u64 {
    write(TIMER_DIVIDE, DIVIDE_BY_16);
    // Masked, one-shot: it only counts.
    write(LVT_TIMER, MASKED);
    write(TIMER_INITIAL, u32::MAX);
    let hz = pit::measure_hz(
        || u64::from(registers().read(TIMER_CURRENT)),
        // The LAPIC timer counts down.
        |start, end| start.saturating_sub(end),
    );
    write(TIMER_INITIAL, 0);
    hz
}

/// Raise `vector` every `count` timer ticks.
pub fn start_periodic(vector: u8, count: u32) {
    assert!(count != 0, "lapic: a zero count stops the timer");
    write(TIMER_DIVIDE, DIVIDE_BY_16);
    write(LVT_TIMER, PERIODIC | u32::from(vector));
    write(TIMER_INITIAL, count);
}
