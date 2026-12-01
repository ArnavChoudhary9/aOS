//! User address spaces.
//!
//! A [`UserSpace`] is a PML4 whose upper half is a copy of the kernel's, so
//! the kernel is mapped the same way everywhere, and whose lower half belongs
//! to it alone. It owns every page and page table in that lower half and
//! frees them when dropped. Whoever may be running on it holds an `Arc` to
//! it (see [`switch`](super::switch)), so it can't be freed while in use.

use aos_kcore::FRAME_SIZE;
use aos_kcore::user::{USER_TOP, is_user_page};

use super::kspace;
use super::paging::{MapError, NO_EXECUTE, PageTables, USER, WRITABLE};
use super::physmem::phys_to_virt;
use crate::mem::phys;

pub struct UserSpace {
    tables: PageTables,
}

/// What user code may do with a page. Reading is always allowed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    Read,
    ReadWrite,
    ReadExecute,
    /// Only for a program that asks for it, until W^X.
    ReadWriteExecute,
}

impl Access {
    fn flags(self) -> u64 {
        USER | match self {
            Access::Read => NO_EXECUTE,
            Access::ReadWrite => WRITABLE | NO_EXECUTE,
            Access::ReadExecute => 0,
            Access::ReadWriteExecute => WRITABLE,
        }
    }
}

impl UserSpace {
    /// An address space with nothing mapped for the user.
    pub fn new() -> Result<Self, MapError> {
        let mut tables = PageTables::new()?;
        tables.share_kernel_half(kspace::tables());
        Ok(UserSpace { tables })
    }

    /// Map a new page at `vaddr`, zeroed but for `contents` at `offset`.
    /// Existing mappings are never replaced.
    ///
    /// The memory comes from the kernel pool until processes get memory of
    /// their own (phase 2.5).
    ///
    /// # Panics
    /// If `contents` doesn't fit in the page.
    pub fn map_new_page(
        &mut self,
        vaddr: u64,
        access: Access,
        offset: usize,
        contents: &[u8],
    ) -> Result<(), MapError> {
        assert!(offset <= FRAME_SIZE as usize && contents.len() <= FRAME_SIZE as usize - offset);
        if !is_user_page(vaddr) {
            return Err(MapError::NotUser);
        }
        let frame = phys::alloc_frames(1).ok_or(MapError::OutOfMemory)?;
        let memory = phys_to_virt(frame) as *mut u8;
        // SAFETY: a frame just allocated, reached through the direct map, and
        // no longer than a page is written.
        unsafe {
            memory.write_bytes(0, FRAME_SIZE as usize);
            memory
                .add(offset)
                .copy_from_nonoverlapping(contents.as_ptr(), contents.len());
        }
        // SAFETY: a fresh frame, mapped in the user half, where the kernel
        // makes no references.
        let mapped = unsafe { self.tables.map_4k(vaddr, frame, access.flags()) };
        if mapped.is_err() {
            phys::free_frames(frame, 1);
        }
        mapped
    }

    /// Store `value` at `vaddr` in this space's memory, whatever the user
    /// may do there. For a loader applying relocations. `vaddr` must be
    /// 8-byte aligned and mapped by this space.
    pub fn write_u64(&mut self, vaddr: u64, value: u64) -> Result<(), MapError> {
        if !vaddr.is_multiple_of(8) || vaddr >= USER_TOP {
            return Err(MapError::NotUser);
        }
        let target = self
            .tables
            .translate(vaddr)
            .filter(|t| t.flags & USER != 0)
            .ok_or(MapError::NotUser)?;
        // SAFETY: eight aligned bytes, so within one frame, which this space
        // owns. `&mut self` means no thread runs on it yet.
        unsafe { (phys_to_virt(target.phys) as *mut u64).write(value) };
        Ok(())
    }

    /// The physical address of the PML4, for CR3.
    pub(super) fn root(&self) -> u64 {
        self.tables.root()
    }
}

impl Drop for UserSpace {
    fn drop(&mut self) {
        // SAFETY: the last owner is gone, so no thread runs on these tables:
        // `switch` moves the CPU off a space before releasing it.
        unsafe { self.tables.free_user_half() };
    }
}
