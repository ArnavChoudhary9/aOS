//! The kernel's Global Descriptor Table.
//!
//! Long mode ignores segment bases and limits, but still needs a GDT for the
//! privilege level of code and data and to locate the TSS.
//!
//! | Selector | Entry              |
//! | -------- | ------------------ |
//! | `0x00`   | null               |
//! | `0x08`   | kernel code        |
//! | `0x10`   | kernel data        |
//! | `0x1B`   | user data (RPL 3)  |
//! | `0x23`   | user code (RPL 3)  |
//! | `0x28`   | TSS (two slots)    |
//!
//! The order is dictated by `syscall`/`sysret` (phase 1.6). The `STAR` MSR
//! holds only two base selectors, and the CPU derives the others by adding:
//! `syscall` loads CS = base and SS = base + 8 (kernel code, then kernel
//! data); `sysretq` loads SS = base + 8 and CS = base + 16 (user data, then
//! user code), with base = 0x10.

use core::arch::asm;
use core::cell::UnsafeCell;
use core::mem::size_of;

use super::tss::Tss;

pub const KERNEL_CS: u16 = 0x08;
pub const KERNEL_DS: u16 = 0x10;
pub const USER_DS: u16 = 0x18 | 3;
pub const USER_CS: u16 = 0x20 | 3;
pub const TSS_SELECTOR: u16 = 0x28;

const ENTRIES: usize = 7;

// Flat 64-bit descriptors: present, accessed bit preset, DPL 0 or 3. Code
// segments have the long-mode (L) bit.
const KERNEL_CODE: u64 = 0x00AF_9B00_0000_FFFF;
const KERNEL_DATA: u64 = 0x00CF_9300_0000_FFFF;
const USER_DATA: u64 = 0x00CF_F300_0000_FFFF;
const USER_CODE: u64 = 0x00AF_FB00_0000_FFFF;

const _: () = {
    assert!(KERNEL_CS as usize == 8);
    assert!(KERNEL_DS == KERNEL_CS + 8);
    // sysretq with STAR[63:48] = KERNEL_DS: SS = base + 8, CS = base + 16.
    assert!(USER_DS == (KERNEL_DS + 8) | 3);
    assert!(USER_CS == (KERNEL_DS + 16) | 3);
    assert!(TSS_SELECTOR as usize / 8 + 2 == ENTRIES);
};

/// A CPU's GDT. Writable because the TSS address is only known at run time
/// (KASLR) and `ltr` sets the descriptor's busy bit.
#[repr(C, align(16))]
pub struct Gdt(UnsafeCell<[u64; ENTRIES]>);

// SAFETY: a `Gdt` is written only by `load`, once, by the CPU that owns it.
unsafe impl Sync for Gdt {}

impl Gdt {
    pub const fn new() -> Self {
        Self(UnsafeCell::new([
            0,
            KERNEL_CODE,
            KERNEL_DATA,
            USER_DATA,
            USER_CODE,
            0,
            0,
        ]))
    }
}

/// The 16-byte system descriptor for a 64-bit TSS, as (low, high) qwords.
fn tss_descriptor(base: u64) -> (u64, u64) {
    let limit = size_of::<Tss>() as u64 - 1;
    let low = (limit & 0xFFFF)
        | ((base & 0x00FF_FFFF) << 16)
        | (0x89 << 40) // present, DPL 0, type 9: available 64-bit TSS
        | (((limit >> 16) & 0xF) << 48)
        | (((base >> 24) & 0xFF) << 56);
    (low, base >> 32)
}

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: u64,
}

/// Install `gdt` on this CPU, reload every segment register and load the
/// task register with `tss`.
///
/// Loading the GS selector can clear the GS base (it does on Intel, not on
/// every AMD CPU), so per-CPU setup must come afterwards.
///
/// # Safety
/// Call once per CPU, with interrupts disabled. `gdt` and `tss` must belong
/// to this CPU alone.
pub unsafe fn load(gdt: &'static Gdt, tss: &'static Tss) {
    let table = gdt.0.get();
    let (low, high) = tss_descriptor(core::ptr::from_ref(tss) as u64);
    // SAFETY: the caller guarantees this runs once, so nothing else reads or
    // writes the table yet.
    unsafe {
        (*table)[ENTRIES - 2] = low;
        (*table)[ENTRIES - 1] = high;
    }
    let pointer = Pointer {
        limit: (ENTRIES * 8 - 1) as u16,
        base: table as u64,
    };

    // SAFETY: `pointer` describes a valid, static GDT whose selectors match
    // the constants loaded below. CS can only be changed by a far transfer,
    // so push the new selector and a return address and `retfq` to it.
    unsafe {
        asm!(
            "lgdt [{pointer}]",
            "push {cs}",
            "lea {tmp}, [rip + 2f]",
            "push {tmp}",
            "retfq",
            "2:",
            "mov ds, {ds:x}",
            "mov es, {ds:x}",
            "mov ss, {ds:x}",
            "mov fs, {null:x}",
            "mov gs, {null:x}",
            "ltr {tss:x}",
            pointer = in(reg) &pointer,
            cs = const KERNEL_CS,
            ds = in(reg) KERNEL_DS,
            null = in(reg) 0u16,
            tss = in(reg) TSS_SELECTOR,
            // `out`, not `lateout`: `tmp` is written before the later inputs
            // are read, so it must not share a register with any of them.
            tmp = out(reg) _,
            options(preserves_flags),
        );
    }
}

/// The live (CS, SS, TR) selectors, for the boot self-check.
pub fn selectors() -> (u16, u16, u16) {
    let (cs, ss, tr): (u16, u16, u16);
    // SAFETY: reading segment and task registers has no side effects.
    unsafe {
        asm!(
            "mov {cs:x}, cs",
            "mov {ss:x}, ss",
            "str {tr:x}",
            cs = out(reg) cs,
            ss = out(reg) ss,
            tr = out(reg) tr,
            options(nomem, nostack, preserves_flags),
        );
    }
    (cs, ss, tr)
}
