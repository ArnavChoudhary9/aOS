//! The capability system calls, on the current thread's table. The rules are
//! `aos-caps`; this turns the numbers a program passes into slots, and makes
//! new objects.
//!
//! Every argument comes from user mode. A slot number names nothing until it
//! is checked against a table's size.
//!
//! Each call runs with interrupts off from start to finish, so what it checked
//! stays true and nobody sees a half-done change. A long [`revoke`] therefore
//! delays interrupts, in proportion to what it deletes.

use alloc::sync::Arc;

use aos_abi::{Error, MAX_CAPTABLE_SLOTS, ObjType, Rights};
use aos_caps::{Cap, Object, SlotId};
use aos_kcore::quota::{Charge, CreateError, QuotaRef};
use aos_kcore::slab::ObjRef;

use crate::arch::x86_64::uspace::UserSpace;
use crate::obj::{self, AddrSpace, CapTable, Endpoint, Notification};
use crate::sched;
use crate::sync::InterruptsOff;

/// Slot `index` of the live table `table`.
fn slot_in(table: ObjRef, index: u64) -> Result<SlotId, Error> {
    // Cut to 16 bits, a huge number could name a real slot.
    Ok(SlotId {
        table: table.index() as u16,
        index: u16::try_from(index).map_err(|_| Error::InvalidCap)?,
    })
}

fn current_table() -> Result<ObjRef, Error> {
    sched::current_captable().ok_or(Error::InvalidCap)
}

/// `cap_copy`, and with a `badge`, `cap_mint`.
pub fn mint(source: u64, table: u64, to: u64, rights: u64, badge: u64) -> Result<(), Error> {
    let _interrupts = InterruptsOff::new();
    let own = current_table()?;
    let (source, table) = (slot_in(own, source)?, slot_in(own, table)?);
    let rights = u32::try_from(rights)
        .ok()
        .and_then(Rights::from_bits)
        .ok_or(Error::BadArg)?;
    obj::with_caps(|c| {
        let table = aos_caps::lookup(c, table, Some(ObjType::CapTable), Rights::WRITE)?;
        // A capability in a slot always names a live object.
        let to = slot_in(table.object.id, to)?;
        aos_caps::mint(c, source, to, rights, badge)
    })
}

pub fn delete(slot: u64) -> Result<(), Error> {
    let _interrupts = InterruptsOff::new();
    let at = slot_in(current_table()?, slot)?;
    obj::with_caps(|c| aos_caps::delete(c, at))?;
    // Doesn't return if the caller just ended itself.
    sched::reap_doomed();
    Ok(())
}

pub fn revoke(slot: u64) -> Result<(), Error> {
    let _interrupts = InterruptsOff::new();
    let at = slot_in(current_table()?, slot)?;
    obj::with_caps(|c| aos_caps::revoke(c, at))?;
    sched::reap_doomed();
    Ok(())
}

pub fn info(slot: u64) -> Result<Cap, Error> {
    let _interrupts = InterruptsOff::new();
    let at = slot_in(current_table()?, slot)?;
    obj::with_caps(|c| aos_caps::lookup(c, at, None, Rights::NONE))
}

/// `obj_create`: a new object in the caller's slot `to`, charged to the
/// caller's quota.
pub fn create(ty: u64, to: u64, arg: u64) -> Result<(), Error> {
    let _interrupts = InterruptsOff::new();
    let own = current_table()?;
    let ty = ObjType::from_raw(ty).ok_or(Error::BadArg)?;
    // The slot first: nothing is made that has nowhere to go.
    let to = slot_in(own, to)?;
    obj::with_caps(|c| aos_caps::vacant(c, to))?;
    let quota = obj::with(own, |t: &mut CapTable| t.quota()).ok_or(Error::InvalidCap)?;

    let id = new_object(ty, quota, arg)?;
    let cap = Cap {
        object: Object { ty, id },
        rights: Rights::ALL,
        badge: 0,
    };
    // The slot is still empty, and a new table is younger than the caller's.
    obj::with_caps(|c| aos_caps::insert(c, to, cap)).expect("caps: a checked slot refused");
    Ok(())
}

/// Make an object that has no capability yet. On failure, nothing is kept or
/// charged.
fn new_object(ty: ObjType, quota: QuotaRef, arg: u64) -> Result<ObjRef, Error> {
    // Only a table takes an argument. Elsewhere it is reserved.
    if ty != ObjType::CapTable && arg != 0 {
        return Err(Error::BadArg);
    }
    let created = match ty {
        ObjType::Endpoint => obj::create(quota, Endpoint),
        ObjType::Notification => obj::create(quota, Notification),
        ObjType::CapTable => {
            let size = usize::try_from(arg)
                .ok()
                .filter(|n| (1..=MAX_CAPTABLE_SLOTS).contains(n))
                .ok_or(Error::BadArg)?;
            obj::new_cap_table(quota, quota, size)
        }
        ObjType::AddrSpace => {
            let space = UserSpace::new().map_err(|_| Error::NoMemory)?;
            // Its top page table.
            let charge = Charge {
                pages: 0,
                pt_pages: 1,
            };
            let space = AddrSpace {
                space: Arc::new(space),
            };
            obj::create_charged(quota, charge, space)
        }
        // Configured and started by phase 2.6.
        ObjType::Thread => sched::create_inactive(quota),
        // The kernel makes replies (2.3); the others come from rootsrv's
        // control capabilities (2.8).
        ObjType::Reply | ObjType::IrqHandler | ObjType::IoPortRange => return Err(Error::BadArg),
    };
    created.map_err(|e| match e {
        CreateError::QuotaExceeded => Error::QuotaExceeded,
        CreateError::SlabFull | CreateError::OutOfMemory => Error::NoMemory,
        // A quota outlives the tables that spend from it.
        CreateError::NoSuchQuota => unreachable!("caps: the caller has no quota"),
    })
}
