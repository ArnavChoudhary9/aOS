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

/// How the kernel's direct map should cover a region.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DirectMap {
    /// Not RAM the kernel may touch: left unmapped.
    None,
    ReadWrite,
    /// The kernel image: it must only be writable through its own mapping.
    ReadOnly,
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
    /// Used by the bootloader until the kernel stops needing its data.
    pub bootloader: bool,
    pub direct_map: DirectMap,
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
        let direct_map = match entry.entry_type {
            EntryType::BAD_MEMORY => DirectMap::None,
            EntryType::EXECUTABLE_AND_MODULES => DirectMap::ReadOnly,
            _ if ram => DirectMap::ReadWrite,
            _ => DirectMap::None,
        };
        MapEntry {
            base: entry.base,
            len: entry.length,
            kind,
            usable: entry.entry_type == EntryType::USABLE,
            ram,
            bootloader: entry.entry_type == EntryType::BOOTLOADER_RECLAIMABLE,
            direct_map,
        }
    }
}

const MAX_MAP_ENTRIES: usize = 128;

/// The kernel's own copy of the memory map. The bootloader's lives in memory
/// the kernel reclaims.
#[derive(Clone, Copy)]
pub struct MemoryMap {
    entries: [MapEntry; MAX_MAP_ENTRIES],
    len: usize,
}

impl MemoryMap {
    const EMPTY: MapEntry = MapEntry {
        base: 0,
        len: 0,
        kind: "",
        usable: false,
        ram: false,
        bootloader: false,
        direct_map: DirectMap::None,
    };

    pub fn entries(&self) -> &[MapEntry] {
        &self.entries[..self.len]
    }
}

pub struct BootMemory {
    pub map: MemoryMap,
    pub plan: Plan,
    /// Storage for the pool's frame bitmap: the first bytes of the pool.
    pub pool_bitmap: &'static mut [u64],
}

#[derive(Debug)]
pub enum BootMemoryError {
    NoMemoryMap,
    NoHhdm,
    MemoryMapTooLong,
    // Read only through `Debug`, in the panic message.
    Plan(#[allow(dead_code)] PlanError),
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
    let response = MEMMAP.get_response().ok_or(BootMemoryError::NoMemoryMap)?;
    let entries = response.entries();
    if entries.len() > MAX_MAP_ENTRIES {
        return Err(BootMemoryError::MemoryMapTooLong);
    }
    let mut map = MemoryMap {
        entries: [MemoryMap::EMPTY; MAX_MAP_ENTRIES],
        len: entries.len(),
    };
    for (slot, entry) in map.entries.iter_mut().zip(entries) {
        *slot = MapEntry::from(entry);
    }

    let usable = map
        .entries()
        .iter()
        .filter(|e| e.usable)
        .map(|e| (e.base, e.len));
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
    Ok(BootMemory {
        map,
        plan,
        pool_bitmap,
    })
}
