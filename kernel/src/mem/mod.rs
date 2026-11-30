//! Physical memory ownership.
//!
//! The kernel keeps two things apart:
//!
//! - the **kernel pool** ([`phys`]), allocated from by the kernel itself;
//! - [`FreeRam`], the rest of usable RAM. The kernel only remembers it, to
//!   hand it to userspace (phases 1.7 and 2.5).

pub mod heap;
pub mod phys;

use aos_kcore::memmap::FreeRam;

use crate::sync::SpinLock;

static FREE_RAM: SpinLock<FreeRam> = SpinLock::new(FreeRam::new());
/// Memory the bootloader still occupies, until [`reclaim_bootloader_memory`].
static BOOTLOADER_RAM: SpinLock<FreeRam> = SpinLock::new(FreeRam::new());

/// Add the bootloader's memory to free RAM.
///
/// Call only once the kernel is on its own page tables, GDT and stack, and
/// holds copies of everything it needs from the bootloader's responses.
pub fn reclaim_bootloader_memory() {
    let reclaimed = core::mem::take(&mut *BOOTLOADER_RAM.lock());
    let mut free = FREE_RAM.lock();
    for range in reclaimed.ranges() {
        free.push(*range);
    }
    kinfo!(
        "mem: reclaimed {} KiB from the bootloader, free_ram={} KiB",
        reclaimed.total() / 1024,
        free.total() / 1024
    );
}
