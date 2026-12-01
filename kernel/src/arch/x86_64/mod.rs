//! x86_64 support: boot entry, CPU control, segmentation and per-CPU data,
//! interrupts and exceptions, the interrupt controllers and timers, port I/O, UARTs, stack walking, QEMU exit.

mod acpi;
pub mod backtrace;
pub mod boot;
pub mod bootstack;
pub mod cpu;
pub mod entry;
pub mod gdt;
pub mod global_heap;
pub mod idt;
pub mod init;
pub mod interrupts;
mod ioapic;
pub mod kspace;
mod lapic;
mod mmio;
pub mod msr;
pub mod paging;
pub mod percpu;
pub mod physmem;
mod pic;
pub mod pit;
pub mod poolmem;
pub mod port;
pub mod qemu;
pub mod switch;
pub mod syscall;
#[cfg(any(
    feature = "test-pf",
    feature = "test-df",
    feature = "test-int",
    feature = "test-wp",
    feature = "test-nx",
    feature = "test-stack-overflow",
    feature = "test-timer",
    feature = "test-sched"
))]
pub mod testing;
pub mod trap;
pub mod tss;
pub mod uart;
pub mod usercopy;
pub mod uspace;
