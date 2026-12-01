//! Typed arrays in kernel-pool memory: permanent ones, and single pages that
//! are freed when dropped.

use core::mem::MaybeUninit;
use core::ops::{Deref, DerefMut};
use core::ptr::NonNull;

use aos_kcore::FRAME_SIZE;

use super::physmem::{hhdm_offset, phys_to_virt};
use crate::mem::phys;

/// Take enough frames from the kernel pool for `len` values of `T`, fill them
/// with `init`, and hand them out for the rest of the kernel's life. `None`
/// if the pool can't supply them.
///
/// The memory is reached through the direct map. It is never freed.
pub fn pool_slice<T>(len: usize, mut init: impl FnMut() -> T) -> Option<&'static mut [T]> {
    const {
        assert!(align_of::<T>() as u64 <= FRAME_SIZE);
        assert!(size_of::<T>() > 0);
    }
    let bytes = len.checked_mul(size_of::<T>())?;
    let frames = bytes.div_ceil(FRAME_SIZE as usize).max(1);
    let base = phys_to_virt(phys::alloc_frames(frames)?) as *mut MaybeUninit<T>;
    // SAFETY: the allocator just gave these frames to us alone, and their
    // address goes nowhere but into this slice, so nothing else can free or
    // alias them. The direct map covers the pool read-write. The base is
    // frame-aligned, which satisfies `T`, and the frames hold `len` values.
    // `MaybeUninit` is valid whatever the memory contains.
    let memory = unsafe { core::slice::from_raw_parts_mut(base, len) };
    for slot in memory.iter_mut() {
        slot.write(init());
    }
    // SAFETY: every element was written just above.
    Some(unsafe { memory.assume_init_mut() })
}

/// `N` values of `T` in a pool frame of their own, which is freed when this
/// is dropped.
pub struct PoolArray<T, const N: usize> {
    values: NonNull<[T; N]>,
}

// SAFETY: it owns its values and their frame, like a `Box`.
unsafe impl<T: Send, const N: usize> Send for PoolArray<T, N> {}

impl<T: Copy, const N: usize> PoolArray<T, N> {
    /// Every value is `value`. `None` if the pool has no frame left.
    pub fn new(value: T) -> Option<Self> {
        const {
            assert!(align_of::<T>() as u64 <= FRAME_SIZE);
            assert!(size_of::<[T; N]>() as u64 <= FRAME_SIZE);
        }
        let first = phys_to_virt(phys::alloc_frames(1)?) as *mut T;
        for i in 0..N {
            // SAFETY: the allocator gave us the frame alone; the direct map
            // covers it, it is aligned for `T`, and `N` values fit. Written
            // one at a time, so no copy of the array is built on the stack.
            unsafe { first.add(i).write(value) };
        }
        // A direct-map address is never null.
        NonNull::new(first.cast()).map(|values| PoolArray { values })
    }
}

impl<T, const N: usize> Deref for PoolArray<T, N> {
    type Target = [T; N];
    fn deref(&self) -> &[T; N] {
        // SAFETY: initialized by `new`, and borrowed through `self`, the only
        // way to them.
        unsafe { self.values.as_ref() }
    }
}

impl<T, const N: usize> DerefMut for PoolArray<T, N> {
    fn deref_mut(&mut self) -> &mut [T; N] {
        // SAFETY: as in `deref`, and `&mut self` makes this the only borrow.
        unsafe { self.values.as_mut() }
    }
}

impl<T, const N: usize> Drop for PoolArray<T, N> {
    fn drop(&mut self) {
        // SAFETY: the values are live until here, and nothing borrows them.
        unsafe { self.values.drop_in_place() };
        phys::free_frames(self.values.as_ptr() as u64 - hhdm_offset(), 1);
    }
}
