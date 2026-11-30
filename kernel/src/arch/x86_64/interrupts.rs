//! Bringing up interrupts: ACPI, then the controllers, then the timer.
//!
//! | Vector      | Source                                             |
//! | ----------- | -------------------------------------------------- |
//! | 0–31        | CPU exceptions                                     |
//! | 0x20        | LAPIC timer (the 8259 is parked at 0x20–0x2F, masked) |
//! | 0x30 + GSI  | device interrupts through the I/O APIC             |
//! | 0xFF        | LAPIC spurious                                     |

use core::sync::atomic::{AtomicBool, Ordering};

use aos_kcore::acpi::Madt;

use super::{acpi, cpu, init, ioapic, lapic, pic};
use crate::time;

pub const TIMER_VECTOR: u8 = 0x20;
#[cfg(feature = "test-timer")]
pub const IRQ_VECTOR_BASE: u8 = 0x30;
pub const SPURIOUS_VECTOR: u8 = 0xFF;

/// Discover the interrupt controllers, set them up, start the 10 ms timer and
/// enable interrupts. Returns what the MADT said.
///
/// # Panics
/// If called twice or before the IDT is loaded, or if the machine's ACPI
/// tables or APICs are unusable.
pub fn start(rsdp: u64) -> Madt {
    assert!(
        !STARTED.swap(true, Ordering::SeqCst),
        "interrupts started twice"
    );
    assert!(init::boot_cpu_ready(), "interrupts before the IDT");

    let tables = match acpi::read(rsdp) {
        Ok(tables) => tables,
        Err(e) => panic!("acpi: {e:x?} (rsdp at {rsdp:#x})"),
    };
    let madt = tables.madt;
    kinfo!(
        "acpi: rsdp={rsdp:#x} revision={} root={}",
        tables.revision,
        if tables.used_xsdt { "XSDT" } else { "RSDT" }
    );
    kinfo!(
        "acpi: madt lapic={:#x} cpus={} ioapics={} overrides={}",
        madt.lapic_address,
        madt.cpus,
        madt.io_apics().len(),
        madt.overrides().len()
    );
    for o in madt.overrides() {
        kdebug!(
            "acpi: override isa irq {} -> gsi {} flags={:#x}",
            o.source,
            o.gsi,
            o.flags
        );
    }

    pic::disable();
    lapic::init(madt.lapic_address, SPURIOUS_VECTOR);
    let &[io_apic] = madt.io_apics() else {
        panic!(
            "ioapic: exactly one is supported, found {}",
            madt.io_apics().len()
        );
    };
    let lines = ioapic::init(io_apic);
    kinfo!(
        "apic: lapic id={} enabled, ioapic id={} gsi {}..{} masked, 8259 off",
        lapic::id(),
        io_apic.id,
        io_apic.gsi_base,
        io_apic.gsi_base + lines
    );

    let lapic_hz = lapic::calibrate_timer();
    let per_tick = u32::try_from(lapic_hz / time::TICKS_PER_SECOND).expect("lapic: timer too fast");
    kinfo!("timer: tsc_hz={} lapic_10ms={per_tick}", time::tsc_hz());
    lapic::start_periodic(TIMER_VECTOR, per_tick);
    // SAFETY: the IDT is loaded (checked above), the 8259 and every I/O APIC
    // line are masked, and the only live source is the timer set up above.
    unsafe { cpu::enable_interrupts() };
    READY.store(true, Ordering::SeqCst);
    madt
}

static STARTED: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);

/// Whether [`start`] has finished.
pub(super) fn started() -> bool {
    READY.load(Ordering::SeqCst)
}

/// The timer's interrupt handler.
pub(super) fn on_timer() {
    // Handlers don't log. The only lock taken is the scheduler's, which is
    // held only with interrupts off, so the interrupted code can't hold it.
    time::on_tick();
    // Before any thread switch, or the next thread would run with the timer
    // blocked.
    lapic::end_of_interrupt();
    crate::sched::on_tick();
}
