//! Typed, permanent arrays in kernel-pool memory.

use core::mem::MaybeUninit;

use aos_kcore::FRAME_SIZE;

use super::physmem::phys_to_virt;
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
