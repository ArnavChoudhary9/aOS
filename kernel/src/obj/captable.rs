//! The capability table object, and the kernel's [`Store`] for `aos-caps`.
//!
//! # The capability lock
//!
//! Derivation links cross tables, so a lock per table would protect nothing:
//! one operation may change slots in any of them, and destroy objects of any
//! type. So **the one kernel-object lock is also the capability lock.**
//! Whatever runs inside [`with_caps`](super::with_caps) sees the tables, the
//! slots and the reference counts consistent. With one CPU this costs
//! nothing; SMP can split it later.

use aos_abi::{MAX_CAPTABLE_SLOTS, ObjType};
use aos_caps::{Object, Slot, SlotId, Store, TableInfo};
use aos_kcore::FRAME_SIZE;
use aos_kcore::quota::{Charge, CreateError, QuotaRef};
use aos_kcore::slab::ObjRef;

use super::{Objects, Thread};
use crate::arch::x86_64::poolmem::PoolArray;

/// Slots live in pool frames of this many each, so a table needs no
/// contiguous memory.
const SLOTS_PER_PAGE: usize = 64;
const MAX_PAGES: usize = MAX_CAPTABLE_SLOTS.div_ceil(SLOTS_PER_PAGE);

const _: () = assert!(SLOTS_PER_PAGE * size_of::<Slot>() <= FRAME_SIZE as usize);

type Page = PoolArray<Slot, SLOTS_PER_PAGE>;

/// A process's capability table, and so the kernel's idea of the process.
pub struct CapTable {
    /// Pays for what is created through this table.
    quota: QuotaRef,
    size: u32,
    /// For the age rule: smaller is older.
    age: u64,
    next_dying: Option<u16>,
    pages: [Option<Page>; MAX_PAGES],
}

impl CapTable {
    pub fn quota(&self) -> QuotaRef {
        self.quota
    }
}

/// Create a table of `size` empty slots, charged to `owner`. What is created
/// through it is charged to `quota`.
///
/// # Panics
/// If `size` is 0 or more than [`MAX_CAPTABLE_SLOTS`].
pub fn new_cap_table(owner: QuotaRef, quota: QuotaRef, size: usize) -> Result<ObjRef, CreateError> {
    assert!(
        (1..=MAX_CAPTABLE_SLOTS).contains(&size),
        "captable: bad size {size}"
    );
    let count = size.div_ceil(SLOTS_PER_PAGE);
    let mut pages: [Option<Page>; MAX_PAGES] = [const { None }; MAX_PAGES];
    // On failure, the pages taken so far are dropped, and so freed.
    for page in &mut pages[..count] {
        *page = Some(Page::new(Slot::EMPTY).ok_or(CreateError::OutOfMemory)?);
    }
    super::with_objects(|o| {
        let table = CapTable {
            quota,
            size: size as u32,
            age: o.next_table_age,
            next_dying: None,
            pages,
        };
        let charge = Charge {
            pages: count as u32,
            pt_pages: 0,
        };
        let r = o.create_charged(owner, charge, table)?;
        o.next_table_age += 1;
        Ok(r)
    })
}

impl Objects {
    fn cap_table(&self, index: u16) -> Option<(ObjRef, &CapTable)> {
        let r = self.cap_tables.ref_at(index.into())?;
        Some((r, &self.cap_tables.get(r)?.object))
    }

    fn cap_table_mut(&mut self, index: u16) -> Option<&mut CapTable> {
        let r = self.cap_tables.ref_at(index.into())?;
        Some(&mut self.cap_tables.get_mut(r)?.object)
    }
}

impl Store for Objects {
    fn table(&self, table: u16) -> Option<TableInfo> {
        self.cap_table(table).map(|(id, t)| TableInfo {
            id,
            age: t.age,
            len: t.size,
        })
    }

    fn slot(&self, at: SlotId) -> Option<&Slot> {
        let (_, table) = self.cap_table(at.table)?;
        let i = usize::from(at.index);
        if i >= table.size as usize {
            return None;
        }
        Some(&table.pages[i / SLOTS_PER_PAGE].as_ref()?[i % SLOTS_PER_PAGE])
    }

    fn slot_mut(&mut self, at: SlotId) -> Option<&mut Slot> {
        let table = self.cap_table_mut(at.table)?;
        let i = usize::from(at.index);
        if i >= table.size as usize {
            return None;
        }
        Some(&mut table.pages[i / SLOTS_PER_PAGE].as_mut()?[i % SLOTS_PER_PAGE])
    }

    fn add_ref(&mut self, object: Object) {
        self.header_mut(object)
            .expect("captable: a capability to a missing object")
            .add_cap();
    }

    fn drop_ref(&mut self, object: Object) -> bool {
        self.header_mut(object)
            .expect("captable: a capability to a missing object")
            .drop_cap()
    }

    fn destroy(&mut self, object: Object) {
        if object.ty == ObjType::Thread {
            // The scheduler may know it, and its lock comes before this one:
            // leave it for `sched::reap_doomed`.
            let next = self.doomed_threads.replace(object.id);
            self.threads
                .get_mut(object.id)
                .expect("captable: a doomed thread is missing")
                .object
                .next_doomed = next;
            return;
        }
        // Dropping it frees what it owns: a table's pages, an address space.
        assert!(self.remove(object), "captable: destroyed twice");
    }

    fn dying_link(&mut self, table: u16) -> &mut Option<u16> {
        &mut self
            .cap_table_mut(table)
            .expect("captable: a dying table is missing")
            .next_dying
    }
}

/// A thread whose last capability is gone, for the scheduler to end.
pub fn take_doomed_thread() -> Option<ObjRef> {
    super::with_objects(|o| {
        let first = o.doomed_threads?;
        let thread: &mut Thread = &mut o
            .threads
            .get_mut(first)
            .expect("captable: a doomed thread is missing")
            .object;
        o.doomed_threads = thread.next_doomed.take();
        Some(first)
    })
}
