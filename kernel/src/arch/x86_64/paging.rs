//! x86_64 4-level page tables, walked and built by hand.
//!
//! A virtual address splits into four 9-bit table indices and a page offset:
//!
//! ```text
//!   47       39 38     30 29     21 20     12 11        0
//!  | PML4 index | PDPT    | PD      | PT      | offset    |
//! ```
//!
//! A PD entry with the `HUGE` bit maps 2 MiB directly, with no PT. Tables are
//! pool frames, edited through the direct map.
//!
//! Mapping memory can create a second, writable route to anything, so none of
//! this is visible outside `arch`. [`kspace`](super::kspace) offers the safe
//! operations built on it.

use core::arch::asm;

use aos_kcore::FRAME_SIZE;
use aos_kcore::directmap::LARGE_PAGE;

use super::physmem::phys_to_virt;
use crate::mem::phys;

pub const PRESENT: u64 = 1 << 0;
pub const WRITABLE: u64 = 1 << 1;
/// User mode may use the page. Needed on every level of the walk.
pub const USER: u64 = 1 << 2;
/// With `CACHE_DISABLE`, selects uncached (PAT entry 3) for device registers.
pub const WRITE_THROUGH: u64 = 1 << 3;
pub const CACHE_DISABLE: u64 = 1 << 4;
/// In a leaf of a 2 MiB mapping (at the PD level).
pub const HUGE: u64 = 1 << 7;
/// Survives a CR3 reload: for mappings every address space shares.
pub const GLOBAL: u64 = 1 << 8;
pub const NO_EXECUTE: u64 = 1 << 63;
const ADDRESS_MASK: u64 = 0x000F_FFFF_FFFF_F000;

const ENTRIES: u64 = 512;
/// The first PML4 index of the higher (kernel) half.
const KERNEL_HALF: u64 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapError {
    NotAligned,
    AlreadyMapped,
    OutOfMemory,
    /// Not an address a user mapping may have.
    NotUser,
}

/// Where a virtual address leads.
#[derive(Clone, Copy)]
pub struct Translation {
    pub phys: u64,
    /// The leaf entry's flag bits.
    pub flags: u64,
}

/// A set of page tables, identified by the physical address of its PML4.
#[derive(Clone, Copy)]
pub struct PageTables {
    root: u64,
}

/// Bit position of the table index at `level` (4 = PML4, 1 = PT).
const fn shift(level: u32) -> u32 {
    12 + 9 * (level - 1)
}

const fn index(vaddr: u64, level: u32) -> u64 {
    (vaddr >> shift(level)) & (ENTRIES - 1)
}

/// Free the table at `table`, which is at `level` (1 = PT), with everything
/// under it. Only for user tables, which hold no 2 MiB pages.
fn free_tree(table: u64, level: u32) {
    for i in 0..ENTRIES {
        let entry = read_entry(table, i);
        if entry & PRESENT == 0 {
            continue;
        }
        assert!(entry & HUGE == 0, "a large page in user memory");
        if level > 1 {
            free_tree(entry & ADDRESS_MASK, level - 1);
        } else {
            phys::free_frames(entry & ADDRESS_MASK, 1);
        }
    }
    phys::free_frames(table, 1);
}

/// A fresh, zeroed table frame.
fn new_table() -> Result<u64, MapError> {
    let frame = phys::alloc_frames(1).ok_or(MapError::OutOfMemory)?;
    // SAFETY: a frame just allocated from the pool belongs to nobody else,
    // and the direct map covers it.
    unsafe { core::ptr::write_bytes(phys_to_virt(frame) as *mut u8, 0, FRAME_SIZE as usize) };
    Ok(frame)
}

fn entry_ptr(table: u64, index: u64) -> *mut u64 {
    debug_assert!(index < ENTRIES);
    (phys_to_virt(table) + index * 8) as *mut u64
}

fn read_entry(table: u64, index: u64) -> u64 {
    // SAFETY: `table` is a page-table frame (only this module creates the
    // values passed here) and `index` is below 512.
    unsafe { entry_ptr(table, index).read_volatile() }
}

/// # Safety
/// The new entry must not invalidate or alias memory that safe code relies
/// on, if these tables are (or become) active.
unsafe fn write_entry(table: u64, index: u64, value: u64) {
    // SAFETY: as in `read_entry`; the effect is the caller's contract.
    unsafe { entry_ptr(table, index).write_volatile(value) };
}

impl PageTables {
    /// Empty tables.
    pub(super) fn new() -> Result<Self, MapError> {
        Ok(Self { root: new_table()? })
    }

    pub fn root(&self) -> u64 {
        self.root
    }

    /// Give every kernel-half PML4 entry its PDPT now. Address spaces copy
    /// those 256 entries, so anything mapped in the kernel half later appears
    /// in all of them with nothing to synchronize.
    pub(super) fn populate_kernel_half(&mut self) -> Result<(), MapError> {
        for i in KERNEL_HALF..ENTRIES {
            if read_entry(self.root, i) & PRESENT == 0 {
                let table = new_table()?;
                // SAFETY: points an empty slot at an empty table, which maps
                // nothing.
                unsafe { write_entry(self.root, i, table | PRESENT | WRITABLE) };
            }
        }
        Ok(())
    }

    /// Make this table's upper half the same as `kernel`'s. Both then share
    /// every table below those entries.
    pub(super) fn share_kernel_half(&mut self, kernel: PageTables) {
        for i in KERNEL_HALF..ENTRIES {
            let entry = read_entry(kernel.root, i);
            // A user bit here would open the whole 512 GiB to user mode,
            // subject to the leaves.
            assert!(entry & USER == 0, "kernel mapping marked for user mode");
            // SAFETY: the kernel's own mappings, which every address space
            // must have, at the same addresses.
            unsafe { write_entry(self.root, i, entry) };
        }
    }

    /// Free everything the lower half leads to, and the PML4 itself.
    ///
    /// # Safety
    /// Every page and table below the lower half must belong to these tables
    /// alone, and no CPU may be using them.
    pub(super) unsafe fn free_user_half(&mut self) {
        for i in 0..KERNEL_HALF {
            let entry = read_entry(self.root, i);
            if entry & PRESENT != 0 {
                free_tree(entry & ADDRESS_MASK, 3);
            }
        }
        phys::free_frames(self.root, 1);
    }

    /// The table at `level - 1` under `table`, created if missing. `access`
    /// is `USER` for the lower half, else 0.
    fn child(&mut self, table: u64, i: u64, access: u64) -> Result<u64, MapError> {
        let entry = read_entry(table, i);
        if entry & PRESENT != 0 {
            if entry & HUGE != 0 {
                return Err(MapError::AlreadyMapped);
            }
            return Ok(entry & ADDRESS_MASK);
        }
        let new = new_table()?;
        // Intermediate entries allow everything their half may have; the
        // leaf decides.
        // SAFETY: points an empty slot at an empty table.
        unsafe { write_entry(table, i, new | PRESENT | WRITABLE | access) };
        Ok(new)
    }

    /// # Safety
    /// See [`write_entry`].
    unsafe fn map_at(
        &mut self,
        vaddr: u64,
        phys: u64,
        flags: u64,
        leaf_level: u32,
    ) -> Result<(), MapError> {
        let size = 1u64 << shift(leaf_level);
        if !vaddr.is_multiple_of(size) || !phys.is_multiple_of(size) {
            return Err(MapError::NotAligned);
        }
        let lower_half = index(vaddr, 4) < KERNEL_HALF;
        assert!(
            flags & USER == 0 || lower_half,
            "user access to kernel address {vaddr:#x}"
        );
        let access = if lower_half { flags & USER } else { 0 };
        let mut table = self.root;
        for level in ((leaf_level + 1)..=4).rev() {
            table = self.child(table, index(vaddr, level), access)?;
        }
        let i = index(vaddr, leaf_level);
        if read_entry(table, i) & PRESENT != 0 {
            return Err(MapError::AlreadyMapped);
        }
        let huge = if leaf_level > 1 { HUGE } else { 0 };
        // SAFETY: the caller's contract; only an empty slot is filled, so no
        // stale TLB entry can exist for it.
        unsafe { write_entry(table, i, phys | flags | huge | PRESENT) };
        Ok(())
    }

    /// Map one 4 KiB page. Existing mappings are never replaced.
    ///
    /// # Safety
    /// `phys` must be memory that may be reached through `vaddr` with
    /// `flags` without breaking any safe reference.
    pub(super) unsafe fn map_4k(
        &mut self,
        vaddr: u64,
        phys: u64,
        flags: u64,
    ) -> Result<(), MapError> {
        // SAFETY: forwarded to the caller.
        unsafe { self.map_at(vaddr, phys, flags, 1) }
    }

    /// Map one 2 MiB page.
    ///
    /// # Safety
    /// As [`map_4k`](Self::map_4k), for the whole 2 MiB.
    pub(super) unsafe fn map_2m(
        &mut self,
        vaddr: u64,
        phys: u64,
        flags: u64,
    ) -> Result<(), MapError> {
        const _: () = assert!(LARGE_PAGE == 1 << shift(2));
        // SAFETY: forwarded to the caller.
        unsafe { self.map_at(vaddr, phys, flags, 2) }
    }

    /// The entry mapping `vaddr`, as (table, index, level).
    fn leaf(&self, vaddr: u64) -> Option<(u64, u64, u32)> {
        let mut table = self.root;
        for level in (1..=4).rev() {
            let i = index(vaddr, level);
            let entry = read_entry(table, i);
            if entry & PRESENT == 0 {
                return None;
            }
            if level == 1 || entry & HUGE != 0 {
                return Some((table, i, level));
            }
            table = entry & ADDRESS_MASK;
        }
        None
    }

    pub fn translate(&self, vaddr: u64) -> Option<Translation> {
        let (table, i, level) = self.leaf(vaddr)?;
        let entry = read_entry(table, i);
        let offset_mask = (1u64 << shift(level)) - 1;
        Some(Translation {
            phys: (entry & ADDRESS_MASK & !offset_mask) + (vaddr & offset_mask),
            flags: entry & !ADDRESS_MASK,
        })
    }

    /// Remove a 4 KiB mapping, flush it from this CPU's TLB, and return the
    /// frame it pointed to. The tables themselves are kept.
    ///
    /// # Safety
    /// Nothing may still use `vaddr`.
    pub(super) unsafe fn unmap_4k(&mut self, vaddr: u64) -> Option<u64> {
        let (table, i, level) = self.leaf(vaddr)?;
        if level != 1 {
            return None;
        }
        let entry = read_entry(table, i);
        // SAFETY: the caller guarantees the page is no longer used. `invlpg`
        // also drops global entries, which a CR3 reload would not.
        unsafe {
            write_entry(table, i, 0);
            asm!("invlpg [{}]", in(reg) vaddr, options(nostack, preserves_flags));
        }
        Some(entry & ADDRESS_MASK)
    }
}
