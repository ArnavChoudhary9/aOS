//! The I/O APIC: routes device interrupt lines (global system interrupts,
//! GSIs) to a vector on a CPU.

use aos_kcore::acpi::{IoApicInfo, IrqRoute};

use super::kspace;
use super::mmio::Mmio;
use crate::sync::SpinLock;

// Two registers in memory: write a register number to SELECT, then read or
// write it through WINDOW.
const SELECT: u64 = 0x00;
const WINDOW: u64 = 0x10;
const VERSION: u32 = 0x01;
const REDIRECTION: u32 = 0x10;

const ACTIVE_LOW: u32 = 1 << 13;
const LEVEL_TRIGGERED: u32 = 1 << 15;
const MASKED: u32 = 1 << 16;

struct IoApic {
    registers: Mmio,
    gsi_base: u32,
    lines: u32,
}

impl IoApic {
    fn read(&self, register: u32) -> u32 {
        // SAFETY: selecting a register changes nothing but what WINDOW shows.
        unsafe { self.registers.write(SELECT, register) };
        self.registers.read(WINDOW)
    }

    fn write(&self, register: u32, value: u32) {
        // SAFETY: only redirection entries are written, by this module, with
        // vectors the IDT covers.
        unsafe {
            self.registers.write(SELECT, register);
            self.registers.write(WINDOW, value);
        }
    }

    /// The two registers of line `line`'s redirection entry.
    fn entry(line: u32) -> (u32, u32) {
        (REDIRECTION + 2 * line, REDIRECTION + 2 * line + 1)
    }
}

/// Only one I/O APIC so far; q35 has one, with 24 lines.
static IO_APIC: SpinLock<Option<IoApic>> = SpinLock::new(None);

/// Map the I/O APIC the MADT describes and mask all its lines. Returns the
/// number of lines.
///
/// # Panics
/// If called twice.
pub(super) fn init(info: IoApicInfo) -> u32 {
    let mut slot = IO_APIC.lock();
    assert!(slot.is_none(), "ioapic initialized twice");
    // SAFETY: the MADT says an I/O APIC's registers are at this address.
    let registers = unsafe { kspace::map_mmio(u64::from(info.address)) };
    let mut io_apic = IoApic {
        registers,
        gsi_base: info.gsi_base,
        lines: 0,
    };
    // Bits 16–23: the highest redirection entry.
    io_apic.lines = ((io_apic.read(VERSION) >> 16) & 0xff) + 1;
    for line in 0..io_apic.lines {
        let (low, high) = IoApic::entry(line);
        io_apic.write(low, MASKED);
        io_apic.write(high, 0);
    }
    let lines = io_apic.lines;
    *slot = Some(io_apic);
    lines
}

fn with_line<R>(gsi: u32, f: impl FnOnce(&IoApic, u32) -> R) -> R {
    let slot = IO_APIC.lock();
    let io_apic = slot.as_ref().expect("ioapic not initialized");
    let line = gsi
        .checked_sub(io_apic.gsi_base)
        .filter(|&line| line < io_apic.lines)
        .unwrap_or_else(|| panic!("ioapic: no line for GSI {gsi}"));
    f(io_apic, line)
}

/// Send `route`'s interrupt to `vector` on the CPU with APIC ID `cpu`.
// Used by `test-timer` now, and by IRQ capabilities in phase 2.8.
#[cfg_attr(not(feature = "test-timer"), allow(dead_code))]
pub fn route(route: IrqRoute, vector: u8, cpu: u8, masked: bool) {
    let mut low = u32::from(vector);
    if route.active_low {
        low |= ACTIVE_LOW;
    }
    if route.level_triggered {
        low |= LEVEL_TRIGGERED;
    }
    if masked {
        low |= MASKED;
    }
    with_line(route.gsi, |io_apic, line| {
        let (low_register, high_register) = IoApic::entry(line);
        // Masked while half-written.
        io_apic.write(low_register, MASKED);
        io_apic.write(high_register, u32::from(cpu) << 24);
        io_apic.write(low_register, low);
    });
}

/// Stop or resume delivery of `gsi`.
#[cfg_attr(not(feature = "test-timer"), allow(dead_code))]
pub fn set_masked(gsi: u32, masked: bool) {
    with_line(gsi, |io_apic, line| {
        let (low, _) = IoApic::entry(line);
        let value = io_apic.read(low);
        io_apic.write(
            low,
            if masked {
                value | MASKED
            } else {
                value & !MASKED
            },
        );
    });
}
