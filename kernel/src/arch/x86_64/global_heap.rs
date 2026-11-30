//! A `GlobalAlloc` over `linked_list_allocator::Heap`, behind the kernel's
//! own [`SpinLock`], which keeps interrupts off while the heap is locked.

use core::alloc::{GlobalAlloc, Layout};
use core::mem::MaybeUninit;
use core::ptr::NonNull;

use linked_list_allocator::Heap;

use crate::sync::SpinLock;

pub struct KernelHeap(SpinLock<Heap>);

impl KernelHeap {
    /// A heap with no memory: every allocation fails until [`init`](Self::init).
    pub const fn new() -> Self {
        Self(SpinLock::new(Heap::empty()))
    }

    /// # Panics
    /// If the heap already has memory.
    pub fn init(&self, memory: &'static mut [MaybeUninit<u8>]) {
        self.0.lock().init_from_slice(memory);
    }

    /// Bytes currently allocated.
    #[cfg(feature = "test-heap")]
    pub fn used(&self) -> usize {
        self.0.lock().used()
    }
}

// SAFETY: `Heap` returns blocks that satisfy the layout and don't overlap
// until freed, and the lock serializes all access to it. Neither method
// unwinds.
unsafe impl GlobalAlloc for KernelHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.0
            .lock()
            .allocate_first_fit(layout)
            .map_or(core::ptr::null_mut(), NonNull::as_ptr)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `GlobalAlloc`'s contract: `ptr` came from `alloc` with this
        // layout, so it is non-null and was allocated by this heap.
        unsafe {
            self.0
                .lock()
                .deallocate(NonNull::new_unchecked(ptr), layout)
        };
    }
}
