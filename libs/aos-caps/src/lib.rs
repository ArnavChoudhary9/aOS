//! Capability tables, the derivation tree, and when objects die.
//!
//! A **capability** names a kernel object and says what its holder may do
//! with it. It sits in a **slot** of a **table**. Where the tables and
//! objects are kept is the caller's business, behind [`Store`]: the kernel
//! keeps them in its slabs, the tests in vectors.
//!
//! # The derivation tree
//!
//! A capability made from another one, by [`copy`] or [`mint`], is its
//! **child**, whichever table it is put in. [`revoke`] deletes all of a
//! capability's descendants and keeps the capability itself. [`delete`]
//! removes one capability; its children move up to its parent, which can
//! still revoke them. Deleting a capability with no parent leaves its
//! children without one.
//!
//! The links name slots by [`SlotId`], across tables. Siblings form a doubly
//! linked list; a capability with no parent has no siblings.
//!
//! # When an object dies
//!
//! An object is destroyed when the last capability to it that **counts** is
//! deleted. Destroying a table deletes what is in it, which may destroy more
//! objects; this is a loop, never recursion.
//!
//! Counting alone would never free tables that hold each other, so:
//!
//! - a capability to a table may be put only in that table, or in an **older**
//!   one (the age rule);
//! - a table's capability to **itself** doesn't count.
//!
//! So every counted capability to a table is held by an older table. No cycle
//! can form, and every object stays reachable from a table that was never
//! counted: one no capability ever counted for, like the first process's.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

use aos_abi::{Error, ObjType, Rights};
use aos_kcore::slab::ObjRef;

/// A slot anywhere: which table (its index among tables), and where in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotId {
    pub table: u16,
    pub index: u16,
}

/// A kernel object. The type is part of the name: each type is numbered apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Object {
    pub ty: ObjType,
    pub id: ObjRef,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cap {
    pub object: Object,
    pub rights: Rights,
    /// 0 for none. Set once, by [`mint`]; copies keep it.
    pub badge: u64,
}

/// One slot of a table: perhaps a capability, and its place in the tree.
#[derive(Clone, Copy, Debug)]
pub struct Slot {
    cap: Option<Cap>,
    parent: Option<SlotId>,
    first_child: Option<SlotId>,
    prev_sibling: Option<SlotId>,
    next_sibling: Option<SlotId>,
}

impl Slot {
    pub const EMPTY: Slot = Slot {
        cap: None,
        parent: None,
        first_child: None,
        prev_sibling: None,
        next_sibling: None,
    };

    pub fn cap(&self) -> Option<Cap> {
        self.cap
    }
}

impl Default for Slot {
    fn default() -> Self {
        Slot::EMPTY
    }
}

/// What the operations need to know about a table.
#[derive(Clone, Copy, Debug)]
pub struct TableInfo {
    /// The table as an object.
    pub id: ObjRef,
    /// Smaller is older. No two tables have the same.
    pub age: u64,
    /// How many slots it has.
    pub len: u32,
}

/// Where the tables and objects are.
///
/// A live table keeps its index (that of its `ObjRef`) until it is
/// destroyed, by which time its slots are empty, so no link can name them.
pub trait Store {
    /// The live table with this index.
    fn table(&self, table: u16) -> Option<TableInfo>;
    /// `None` if there is no such table or it has no such slot.
    fn slot(&self, at: SlotId) -> Option<&Slot>;
    fn slot_mut(&mut self, at: SlotId) -> Option<&mut Slot>;
    /// One more capability counts for `object`.
    fn add_ref(&mut self, object: Object);
    /// One fewer. `true` if none is left: `object` is about to be destroyed.
    fn drop_ref(&mut self, object: Object) -> bool;
    /// Nothing refers to `object` any more. A table's slots are empty by now.
    fn destroy(&mut self, object: Object);
    /// A spare word in each table, for the list of tables being destroyed.
    fn dying_link(&mut self, table: u16) -> &mut Option<u16>;
}

// A link always names an occupied slot of a live table; anything else is a
// bug here.
fn linked(store: &mut impl Store, at: SlotId) -> &mut Slot {
    store.slot_mut(at).expect("caps: a dangling link")
}

fn occupied(store: &impl Store, at: SlotId) -> Result<(Slot, Cap), Error> {
    let slot = store.slot(at).ok_or(Error::InvalidCap)?;
    let cap = slot.cap.ok_or(Error::InvalidCap)?;
    Ok((*slot, cap))
}

/// Whether a capability for `object` in `holder` keeps it alive: all but a
/// table's capability to itself.
fn counts(holder: TableInfo, object: Object) -> bool {
    !(object.ty == ObjType::CapTable && object.id == holder.id)
}

/// The age rule.
fn may_hold(store: &impl Store, holder: TableInfo, object: Object) -> Result<(), Error> {
    if object.ty != ObjType::CapTable || object.id == holder.id {
        return Ok(());
    }
    let target = u16::try_from(object.id.index())
        .ok()
        .and_then(|i| store.table(i))
        .filter(|t| t.id == object.id)
        .ok_or(Error::InvalidCap)?;
    if holder.age < target.age {
        Ok(())
    } else {
        Err(Error::BadArg)
    }
}

/// Check that `at` is an existing, empty slot.
///
/// [`Error::InvalidCap`] if there is no such slot, [`Error::BadArg`] if it is
/// taken.
pub fn vacant(store: &impl Store, at: SlotId) -> Result<(), Error> {
    match store.slot(at).ok_or(Error::InvalidCap)?.cap {
        None => Ok(()),
        Some(_) => Err(Error::BadArg),
    }
}

/// The capability at `at`, if it is for the right type and has every right in
/// `rights`.
pub fn lookup(
    store: &impl Store,
    at: SlotId,
    ty: Option<ObjType>,
    rights: Rights,
) -> Result<Cap, Error> {
    let (_, cap) = occupied(store, at)?;
    if ty.is_some_and(|ty| ty != cap.object.ty) {
        return Err(Error::WrongType);
    }
    if !cap.rights.contains(rights) {
        return Err(Error::NoRights);
    }
    Ok(cap)
}

/// Put `cap` in the empty slot `at`, as a child of `parent`.
fn put(store: &mut impl Store, at: SlotId, cap: Cap, parent: Option<SlotId>) -> Result<(), Error> {
    vacant(store, at)?;
    let holder = store.table(at.table).ok_or(Error::InvalidCap)?;
    may_hold(store, holder, cap.object)?;
    let mut new = Slot {
        cap: Some(cap),
        ..Slot::EMPTY
    };
    if let Some(parent) = parent {
        let first = linked(store, parent).first_child.replace(at);
        if let Some(first) = first {
            linked(store, first).prev_sibling = Some(at);
        }
        new.parent = Some(parent);
        new.next_sibling = first;
    }
    *linked(store, at) = new;
    if counts(holder, cap.object) {
        store.add_ref(cap.object);
    }
    Ok(())
}

/// Put the first capability to a new object in `at`: one derived from none.
pub fn insert(store: &mut impl Store, at: SlotId, cap: Cap) -> Result<(), Error> {
    put(store, at, cap, None)
}

/// Make a child of `source` in the empty slot `to`, with the rights of
/// `source` that are also in `mask`.
pub fn copy(store: &mut impl Store, source: SlotId, to: SlotId, mask: Rights) -> Result<(), Error> {
    mint(store, source, to, mask, 0)
}

/// [`copy`], also giving the new capability `badge` if it isn't 0. A badge
/// can't be changed: [`Error::BadArg`] if `source` has one already.
pub fn mint(
    store: &mut impl Store,
    source: SlotId,
    to: SlotId,
    mask: Rights,
    badge: u64,
) -> Result<(), Error> {
    let (_, cap) = occupied(store, source)?;
    if badge != 0 && cap.badge != 0 {
        return Err(Error::BadArg);
    }
    let child = Cap {
        object: cap.object,
        rights: cap.rights & mask,
        badge: if badge != 0 { badge } else { cap.badge },
    };
    put(store, to, child, Some(source))
}

/// Empty the occupied slot `at`, moving its children up into its place in the
/// tree. Returns what it held, and whether that counted.
fn unlink(store: &mut impl Store, at: SlotId) -> (Cap, bool) {
    let slot = core::mem::replace(linked(store, at), Slot::EMPTY);
    let cap = slot.cap.expect("caps: a link to an empty slot");
    let holder = store.table(at.table).expect("caps: a slot without a table");

    // Re-parent the children. With no parent to move to, each becomes a
    // root, which has no siblings.
    let mut last_child = None;
    let mut next = slot.first_child;
    while let Some(child) = next {
        let links = linked(store, child);
        next = links.next_sibling;
        links.parent = slot.parent;
        if slot.parent.is_none() {
            links.prev_sibling = None;
            links.next_sibling = None;
        }
        last_child = Some(child);
    }

    if let Some(parent) = slot.parent {
        // What fills the gap: the children, else nothing.
        let (first, last) = match (slot.first_child, last_child) {
            (Some(first), Some(last)) => {
                linked(store, first).prev_sibling = slot.prev_sibling;
                linked(store, last).next_sibling = slot.next_sibling;
                (Some(first), Some(last))
            }
            _ => (None, None),
        };
        match slot.prev_sibling {
            Some(prev) => linked(store, prev).next_sibling = first.or(slot.next_sibling),
            None => linked(store, parent).first_child = first.or(slot.next_sibling),
        }
        if let Some(after) = slot.next_sibling {
            linked(store, after).prev_sibling = last.or(slot.prev_sibling);
        }
    }
    (cap, counts(holder, cap.object))
}

/// Destroy an object nothing counts for any more, and everything that dies
/// with it. Tables waiting their turn form a list through [`Store::dying_link`],
/// so however deep the chain, this needs no memory and no recursion.
fn destroy(store: &mut impl Store, object: Object) {
    if object.ty != ObjType::CapTable {
        store.destroy(object);
        return;
    }
    let index = |object: Object| object.id.index() as u16;
    let mut dying = Some(index(object));
    *store.dying_link(index(object)) = None;
    while let Some(table) = dying {
        dying = *store.dying_link(table);
        let info = store.table(table).expect("caps: a dying table is gone");
        for slot in 0..info.len {
            let at = SlotId {
                table,
                index: slot as u16,
            };
            if store.slot(at).is_none_or(|s| s.cap.is_none()) {
                continue;
            }
            let (cap, counted) = unlink(store, at);
            if counted && store.drop_ref(cap.object) {
                if cap.object.ty == ObjType::CapTable {
                    let other = index(cap.object);
                    *store.dying_link(other) = dying;
                    dying = Some(other);
                } else {
                    store.destroy(cap.object);
                }
            }
        }
        store.destroy(Object {
            ty: ObjType::CapTable,
            id: info.id,
        });
    }
}

/// Delete the capability at `at`. Its children move up to its parent. If it
/// was the last to count for its object, the object is destroyed.
pub fn delete(store: &mut impl Store, at: SlotId) -> Result<(), Error> {
    occupied(store, at)?;
    let (cap, counted) = unlink(store, at);
    if counted && store.drop_ref(cap.object) {
        destroy(store, cap.object);
    }
    Ok(())
}

/// Delete every capability derived from the one at `at`, which stays.
///
/// One exception to "stays": if `at` is a table's capability to itself, which
/// doesn't count, and revoking removes the last capability that did, the
/// table is destroyed, `at` with it.
pub fn revoke(store: &mut impl Store, at: SlotId) -> Result<(), Error> {
    occupied(store, at)?;
    // Walk down to a leaf, delete it, and continue from its parent. Each
    // link is followed down once, so this takes time in proportion to the
    // number of descendants, and no stack.
    let mut node = at;
    loop {
        let slot = *linked(store, node);
        if let Some(child) = slot.first_child {
            node = child;
            continue;
        }
        if node == at {
            return Ok(());
        }
        let parent = slot.parent.expect("caps: a descendant with no parent");
        let (cap, counted) = unlink(store, node);
        if counted && store.drop_ref(cap.object) {
            // Only possible in the exception above: every descendant is for
            // the same object as `at`, which otherwise still counts for it.
            // Whatever is left of the tree goes with the table.
            destroy(store, cap.object);
            return Ok(());
        }
        node = parent;
    }
}

#[cfg(test)]
mod tests;
