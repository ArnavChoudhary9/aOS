//! The Interrupt Descriptor Table.
//!
//! All 256 entries are interrupt gates (interrupts stay off in the handler)
//! with DPL 0, so user code cannot raise them with `int`. Double fault, NMI
//! and machine check switch to their own IST stacks (see [`super::tss`]).

use core::arch::asm;
use core::cell::UnsafeCell;
use core::mem::size_of;

use super::{entry, gdt, tss};

const VECTORS: usize = 256;
/// Present, DPL 0, 64-bit interrupt gate.
const INTERRUPT_GATE: u8 = 0x8E;

pub const NMI: u8 = 2;
pub const DOUBLE_FAULT: u8 = 8;
pub const MACHINE_CHECK: u8 = 18;

/// A 16-byte long-mode gate descriptor.
#[derive(Clone, Copy)]
#[repr(C)]
struct Gate {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attributes: u8,
    offset_middle: u16,
    offset_high: u32,
    reserved: u32,
}

const _: () = assert!(size_of::<Gate>() == 16);

impl Gate {
    const MISSING: Gate = Gate {
        offset_low: 0,
        selector: 0,
        ist: 0,
        type_attributes: 0,
        offset_middle: 0,
        offset_high: 0,
        reserved: 0,
    };

    fn interrupt(handler: u64, ist: u8) -> Gate {
        Gate {
            offset_low: handler as u16,
            selector: gdt::KERNEL_CS,
            ist,
            type_attributes: INTERRUPT_GATE,
            offset_middle: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
            reserved: 0,
        }
    }
}

#[repr(C, align(16))]
struct Idt(UnsafeCell<[Gate; VECTORS]>);

// SAFETY: written only by `load`, once, before the CPU can read it.
unsafe impl Sync for Idt {}

static IDT: Idt = Idt(UnsafeCell::new([Gate::MISSING; VECTORS]));

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: u64,
}

fn ist_for(vector: u8) -> u8 {
    match vector {
        DOUBLE_FAULT => tss::IST_DOUBLE_FAULT,
        NMI => tss::IST_NMI,
        MACHINE_CHECK => tss::IST_MACHINE_CHECK,
        _ => 0,
    }
}

/// Fill the IDT and load it.
///
/// # Safety
/// Call once, with interrupts disabled, after the GDT and TSS are loaded.
pub unsafe fn load() {
    let table = IDT.0.get();
    for vector in 0..=u8::MAX {
        let gate = Gate::interrupt(entry::stub_address(vector), ist_for(vector));
        // SAFETY: single call (caller's contract), and the CPU does not use
        // this table until `lidt` below.
        unsafe { (*table)[usize::from(vector)] = gate };
    }
    let pointer = Pointer {
        limit: (VECTORS * size_of::<Gate>() - 1) as u16,
        base: table as u64,
    };
    // SAFETY: `pointer` describes a static, fully initialized IDT whose
    // handlers are the stubs in `entry`.
    unsafe { asm!("lidt [{}]", in(reg) &pointer, options(readonly, nostack, preserves_flags)) };
}
