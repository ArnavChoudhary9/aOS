//! Setting up physical memory, and the kernel pool's frame allocator.

use aos_kcore::FRAME_SIZE;
use aos_kcore::frame::BitmapAllocator;
use aos_kcore::memmap::PhysRange;

use super::{BOOTLOADER_RAM, FREE_RAM};
use crate::arch::x86_64::physmem::{self, BootMemory, MemoryMap};
use crate::sync::SpinLock;

struct Pool {
    base: u64,
    frames: BitmapAllocator<'static>,
}

static POOL: SpinLock<Option<Pool>> = SpinLock::new(None);

/// Log the memory map, reserve the kernel pool and record free RAM. Returns
/// the kernel's copy of the map.
pub fn init() -> &'static MemoryMap {
    let BootMemory {
        map,
        plan,
        pool_bitmap,
    } = match physmem::boot_memory() {
        Ok(memory) => memory,
        Err(e) => panic!("cannot set up physical memory: {e:?}"),
    };

    let mut ram = 0;
    for e in map.entries() {
        if e.bootloader
            && let Some(part) = PhysRange::usable_part(e.base, e.len)
        {
            BOOTLOADER_RAM.lock().push(part);
        }
        kinfo!(
            "mem: map {:#012x}..{:#012x} {:>8} KiB {}",
            e.base,
            e.base + e.len,
            e.len / 1024,
            e.kind
        );
        if e.ram {
            ram += e.len;
        }
    }
    kinfo!(
        "mem: map ram={} KiB hhdm={:#x}",
        ram / 1024,
        physmem::hhdm_offset()
    );

    let frame_count = (plan.pool.len / FRAME_SIZE) as usize;
    let bitmap_frames = (size_of_val(pool_bitmap) as u64).div_ceil(FRAME_SIZE) as usize;
    let mut frames = BitmapAllocator::new(pool_bitmap, frame_count)
        .expect("boot_memory sizes the bitmap for the pool");
    frames
        .reserve(0, bitmap_frames)
        .expect("the bitmap fits in the pool");
    kinfo!(
        "mem: pool at {:#x}..{:#x}, {} frames, {} used by its bitmap",
        plan.pool.base,
        plan.pool.end(),
        frame_count,
        bitmap_frames
    );
    *POOL.lock() = Some(Pool {
        base: plan.pool.base,
        frames,
    });

    kinfo!(
        "mem: usable={} KiB pool={} KiB free_ram={} KiB",
        plan.usable / 1024,
        plan.pool.len / 1024,
        plan.free.total() / 1024
    );
    if plan.free.dropped > 0 {
        kwarn!(
            "mem: free-RAM table full; {} KiB left unused",
            plan.free.dropped / 1024
        );
    }
    let mut free_ram = FREE_RAM.lock();
    *free_ram = plan.free;
    for r in free_ram.ranges() {
        kdebug!("mem: free ram {:#x}..{:#x}", r.base, r.end());
    }
    map
}

fn with_pool<T>(f: impl FnOnce(&mut Pool) -> T) -> T {
    f(POOL.lock().as_mut().expect("mem::phys::init not called"))
}

/// Allocate `count` contiguous frames from the kernel pool and return their
/// physical address. The contents are undefined.
pub fn alloc_frames(count: usize) -> Option<u64> {
    with_pool(|p| {
        let index = p.frames.alloc(count)?;
        Some(p.base + index as u64 * FRAME_SIZE)
    })
}

/// Return frames obtained from [`alloc_frames`].
///
/// # Panics
/// On an address outside the pool, or a double free: both are kernel bugs.
pub fn free_frames(phys: u64, count: usize) {
    with_pool(|p| {
        let offset = phys
            .checked_sub(p.base)
            .filter(|o| o.is_multiple_of(FRAME_SIZE))
            .unwrap_or_else(|| panic!("freeing {phys:#x}, not a pool frame"));
        if let Err(e) = p.frames.free((offset / FRAME_SIZE) as usize, count) {
            panic!("freeing {count} frames at {phys:#x}: {e:?}");
        }
    });
}

/// Frames in the kernel pool, free or not.
pub fn frame_count() -> usize {
    with_pool(|p| p.frames.frames())
}

pub fn free_frame_count() -> usize {
    with_pool(|p| p.frames.free_frames())
}

/// Boot self-check: allocate and free frames and confirm the free count
/// returns to where it started.
pub fn selftest() {
    const SINGLES: usize = 1000;
    const RUN: usize = 64;
    let before = free_frame_count();

    let mut taken = [0u64; SINGLES];
    for i in 0..SINGLES {
        let frame = alloc_frames(1).expect("selftest: pool exhausted");
        // First fit on a pool with nothing freed yet: strictly increasing.
        assert!(i == 0 || frame > taken[i - 1], "selftest: repeated frame");
        taken[i] = frame;
    }
    let run = alloc_frames(RUN).expect("selftest: no contiguous run");
    assert!(run > taken[SINGLES - 1], "selftest: run overlaps");
    assert_eq!(free_frame_count(), before - SINGLES - RUN);

    // Free every other frame first, to leave holes along the way.
    for parity in [0, 1] {
        for frame in taken.iter().skip(parity).step_by(2) {
            free_frames(*frame, 1);
        }
    }
    free_frames(run, RUN);
    assert_eq!(free_frame_count(), before, "selftest: frames leaked");
    kinfo!("mem: selftest ok ({} frames free)", before);
}
