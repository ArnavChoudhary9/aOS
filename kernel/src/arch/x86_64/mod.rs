//! x86_64 support: boot entry, CPU control, segmentation and per-CPU data,
//! interrupts and exceptions, port I/O, UARTs, stack walking, QEMU exit.

pub mod backtrace;
pub mod boot;
pub mod cpu;
pub mod entry;
pub mod gdt;
pub mod global_heap;
pub mod idt;
pub mod init;
pub mod kspace;
pub mod msr;
mod paging;
pub mod percpu;
pub mod physmem;
pub mod poolmem;
pub mod port;
pub mod qemu;
#[cfg(any(
    feature = "test-pf",
    feature = "test-df",
    feature = "test-int",
    feature = "test-wp",
    feature = "test-nx",
    feature = "test-stack-overflow"
))]
pub mod testing;
pub mod trap;
pub mod tss;
pub mod uart;
