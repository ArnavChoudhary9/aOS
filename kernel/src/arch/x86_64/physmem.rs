//! Physical memory as the bootloader describes it, and access to it.
//!
//! Limine maps physical memory at a fixed offset in the higher half, the
//! **higher-half direct map** (HHDM). The offset is randomized each boot.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use aos_kcore::FRAME_SIZE;
use aos_kcore::frame::words_for;
use aos_kcore::memmap::{self, Plan, PlanError};
use limine::memory_map::{Entry, EntryType};

use super::boot::{HHDM, MEMMAP};

static HHDM_OFFSET: AtomicU64 = AtomicU64::new(0);

/// The virtual address of physical address `phys` in the direct map. Valid
/// only after [`boot_memory`].
pub fn phys_to_virt(phys: u64) -> u64 {
    HHDM_OFFSET.load(Ordering::Relaxed) + phys
}

pub fn hhdm_offset() -> u64 {
    HHDM_OFFSET.load(Ordering::Relaxed)
}

/// One line of the memory map.
#[derive(Clone, Copy)]
pub struct MapEntry {
    pub base: u64,
    pub len: u64,
    pub kind: &'static str,
    pub usable: bool,
    /// Backed by RAM (as opposed to reserved or device address space).
    pub ram: bool,
}

impl From<&&Entry> for MapEntry {
    fn from(entry: &&Entry) -> Self {
        let (kind, ram) = match entry.entry_type {
            EntryType::USABLE => ("usable", true),
            EntryType::RESERVED => ("reserved", false),
            EntryType::ACPI_RECLAIMABLE => ("acpi-reclaimable", true),
            EntryType::ACPI_NVS => ("acpi-nvs", true),
            EntryType::BAD_MEMORY => ("bad-memory", true),
            EntryType::BOOTLOADER_RECLAIMABLE => ("bootloader-reclaimable", true),
            EntryType::EXECUTABLE_AND_MODULES => ("kernel-and-modules", true),
            EntryType::FRAMEBUFFER => ("framebuffer", false),
            _ => ("unknown", false),
        };
        MapEntry {
            base: entry.base,
            len: entry.length,
            kind,
            usable: entry.entry_type == EntryType::USABLE,
            ram,
        }
    }
}

pub struct BootMemory {
    pub plan: Plan,
    /// Storage for the pool's frame bitmap: the first bytes of the pool.
    pub pool_bitmap: &'static mut [u64],
}

#[derive(Debug)]
pub enum BootMemoryError {
    NoMemoryMap,
    NoHhdm,
    // Read only through `Debug`, in the panic message.
    Plan(#[allow(dead_code)] PlanError),
}

/// The memory map. Empty if Limine did not provide one.
pub fn memory_map() -> impl Iterator<Item = MapEntry> + Clone {
    let entries: &[&Entry] = MEMMAP.get_response().map_or(&[], |r| r.entries());
    entries.iter().map(MapEntry::from)
}

/// Plan the use of physical memory and hand out the pool bitmap. It reads
/// the bootloader's map itself, so the memory it hands out is known to be
/// usable RAM.
///
/// # Panics
/// If called twice: the bitmap is an exclusive borrow.
pub fn boot_memory() -> Result<BootMemory, BootMemoryError> {
    static TAKEN: AtomicBool = AtomicBool::new(false);
    assert!(
        !TAKEN.swap(true, Ordering::SeqCst),
        "boot memory taken twice"
    );

    let hhdm = HHDM.get_response().ok_or(BootMemoryError::NoHhdm)?;
    HHDM_OFFSET.store(hhdm.offset(), Ordering::Relaxed);
    if MEMMAP.get_response().is_none() {
        return Err(BootMemoryError::NoMemoryMap);
    }

    let usable = memory_map().filter(|e| e.usable).map(|e| (e.base, e.len));
    let plan = memmap::plan(usable).map_err(BootMemoryError::Plan)?;

    let words = words_for((plan.pool.len / FRAME_SIZE) as usize);
    assert!(words as u64 * 8 <= plan.pool.len);
    // SAFETY: the pool is usable RAM according to the bootloader's map, so
    // neither the kernel image, the boot stack nor any Limine structure lies
    // in it, and the HHDM maps it writable. It is page-aligned and large
    // enough. `TAKEN` guarantees this is the only reference, and the
    // allocator built on it reserves these frames.
    let pool_bitmap =
        unsafe { core::slice::from_raw_parts_mut(phys_to_virt(plan.pool.base) as *mut u64, words) };
    Ok(BootMemory { plan, pool_bitmap })
}
