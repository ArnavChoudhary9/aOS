//! The kernel heap: enables `alloc` (`Box`, `Vec`, …) inside the kernel.
//!
//! A fixed 4 MiB from the kernel pool. Do not allocate or free in interrupt
//! handlers, or while handling a kernel fault. (Ending a faulting *user*
//! thread frees memory, which is safe: no kernel code was interrupted.) Kernel objects don't live here: they come from fixed
//! slabs ([`crate::obj`]).

use crate::arch::x86_64::global_heap::KernelHeap;
use crate::arch::x86_64::kspace;

#[global_allocator]
static HEAP: KernelHeap = KernelHeap::new();

pub fn init() {
    HEAP.init(kspace::heap_memory());
    kinfo!("heap: {} KiB ready", kspace::HEAP_SIZE / 1024);
}

/// `test-heap` feature: grow a `Vec` to 100k items, sum it, and check that
/// dropping it returns the memory.
#[cfg(feature = "test-heap")]
pub fn test_heap() {
    use alloc::vec::Vec;

    const N: u64 = 100_000;
    let before = HEAP.used();
    {
        let mut v = Vec::new();
        for i in 0..N {
            v.push(i);
        }
        let sum: u64 = v.iter().sum();
        assert_eq!(sum, N * (N - 1) / 2, "test-heap: wrong sum");
        kinfo!(
            "test-heap: {} items, sum={sum}, {} bytes in use",
            v.len(),
            HEAP.used()
        );
    }
    assert_eq!(HEAP.used(), before, "test-heap: memory not returned");
    kinfo!("test-heap: ok");
}

#[cfg(not(feature = "test-heap"))]
pub fn test_heap() {}
