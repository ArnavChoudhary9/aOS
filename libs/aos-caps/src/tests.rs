use std::collections::{HashMap, HashSet};

use aos_kcore::slab::{Slab, Slot as SlabSlot};

use super::*;

const TABLES: usize = 12;
const OTHERS: usize = 32;
const SLOTS: u32 = 16;

struct Table {
    age: u64,
    slots: Vec<Slot>,
    dying: Option<u16>,
}

/// A [`Store`] in vectors. The slabs hand out the same kind of names the
/// kernel uses, indices reused with new generations.
struct Model {
    tables: Slab<'static, Table>,
    others: Slab<'static, ()>,
    /// How many capabilities count for each live object.
    refs: Vec<(Object, u32)>,
    /// Tables the model made without a counted capability.
    roots: Vec<Object>,
    destroyed: Vec<Object>,
    next_age: u64,
}

fn leak<T>(n: usize) -> &'static mut [SlabSlot<T>] {
    Box::leak((0..n).map(|_| SlabSlot::vacant()).collect())
}

impl Model {
    fn new() -> Self {
        Model {
            tables: Slab::new(leak(TABLES)),
            others: Slab::new(leak(OTHERS)),
            refs: Vec::new(),
            roots: Vec::new(),
            destroyed: Vec::new(),
            next_age: 0,
        }
    }

    fn new_table(&mut self) -> Option<Object> {
        let age = self.next_age;
        let id = self
            .tables
            .alloc(Table {
                age,
                slots: vec![Slot::EMPTY; SLOTS as usize],
                dying: None,
            })
            .ok()?;
        self.next_age += 1;
        let object = Object {
            ty: ObjType::CapTable,
            id,
        };
        self.refs.push((object, 0));
        Some(object)
    }

    fn new_root(&mut self) -> Object {
        let table = self.new_table().unwrap();
        self.roots.push(table);
        table
    }

    fn new_other(&mut self, ty: ObjType) -> Option<Object> {
        let id = self.others.alloc(()).ok()?;
        let object = Object { ty, id };
        self.refs.push((object, 0));
        Some(object)
    }

    fn count(&self, object: Object) -> Option<u32> {
        self.refs.iter().find(|(o, _)| *o == object).map(|r| r.1)
    }

    fn alive(&self, object: Object) -> bool {
        self.count(object).is_some()
    }

    /// Every occupied slot.
    fn caps(&self) -> Vec<(SlotId, Slot)> {
        let mut found = Vec::new();
        for table in 0..TABLES as u16 {
            let Some(info) = self.table(table) else {
                continue;
            };
            for index in 0..info.len as u16 {
                let at = SlotId { table, index };
                let slot = *self.slot(at).unwrap();
                if slot.cap.is_some() {
                    found.push((at, slot));
                }
            }
        }
        found
    }

    /// Everything that must hold after every operation.
    fn check(&self) {
        let slots: HashMap<(u16, u16), Slot> = self
            .caps()
            .into_iter()
            .map(|(at, s)| ((at.table, at.index), s))
            .collect();
        let get = |at: SlotId| {
            *slots
                .get(&(at.table, at.index))
                .unwrap_or_else(|| panic!("dangling link to {at:?}"))
        };

        // Empty slots have no links.
        for table in 0..TABLES as u16 {
            for index in 0..SLOTS as u16 {
                if let Some(s) = self.slot(SlotId { table, index })
                    && s.cap.is_none()
                {
                    assert!(
                        s.parent.is_none()
                            && s.first_child.is_none()
                            && s.prev_sibling.is_none()
                            && s.next_sibling.is_none(),
                        "an empty slot has links"
                    );
                }
            }
        }

        let mut counted: Vec<(Object, u32)> = self.refs.iter().map(|r| (r.0, 0)).collect();
        let mut listed = HashSet::new();
        for (&(table, index), slot) in &slots {
            let at = SlotId { table, index };
            let cap = slot.cap.unwrap();
            let holder = self.table(table).unwrap();
            assert!(self.alive(cap.object), "a cap to a destroyed object");
            assert!(may_hold(self, holder, cap.object).is_ok(), "age rule");
            if counts(holder, cap.object) {
                counted.iter_mut().find(|r| r.0 == cap.object).unwrap().1 += 1;
            }

            match slot.parent {
                None => assert!(
                    slot.prev_sibling.is_none() && slot.next_sibling.is_none(),
                    "a root with siblings"
                ),
                Some(parent) => {
                    let parent = get(parent).cap.unwrap();
                    assert_eq!(parent.object, cap.object, "derived to another object");
                    assert!(parent.rights.contains(cap.rights), "rights grew");
                    assert!(parent.badge == 0 || parent.badge == cap.badge, "badge");
                }
            }

            // The child list is well formed, and each child is in one list.
            let mut previous = None;
            let mut next = slot.first_child;
            while let Some(child) = next {
                assert!(
                    listed.insert((child.table, child.index)),
                    "listed twice, or a cycle"
                );
                let links = get(child);
                assert_eq!(links.parent, Some(at), "child of another");
                assert_eq!(links.prev_sibling, previous, "backward link");
                previous = next;
                next = links.next_sibling;
            }

            // Following parents ends.
            let mut up = slot.parent;
            for _ in 0..slots.len() {
                up = up.and_then(|p| get(p).parent);
            }
            assert!(up.is_none(), "a cycle of parents");
        }
        for (&key, slot) in &slots {
            assert_eq!(slot.parent.is_some(), listed.contains(&key), "unlisted");
        }
        assert_eq!(counted, self.refs, "reference counts");

        // Nothing leaks: every object is reachable from a root table.
        let mut reached = self.roots.clone();
        let mut next = 0;
        while next < reached.len() {
            let object = reached[next];
            next += 1;
            if object.ty != ObjType::CapTable {
                continue;
            }
            let table = object.id.index() as u16;
            for (&(t, _), slot) in &slots {
                let target = slot.cap.unwrap().object;
                if t == table && !reached.contains(&target) {
                    reached.push(target);
                }
            }
        }
        for &(object, _) in &self.refs {
            assert!(reached.contains(&object), "leaked: {object:?}");
        }
    }
}

impl Store for Model {
    fn table(&self, table: u16) -> Option<TableInfo> {
        let id = self.tables.ref_at(table.into())?;
        let t = self.tables.get(id)?;
        Some(TableInfo {
            id,
            age: t.age,
            len: t.slots.len() as u32,
        })
    }

    fn slot(&self, at: SlotId) -> Option<&Slot> {
        let id = self.tables.ref_at(at.table.into())?;
        self.tables.get(id)?.slots.get(usize::from(at.index))
    }

    fn slot_mut(&mut self, at: SlotId) -> Option<&mut Slot> {
        let id = self.tables.ref_at(at.table.into())?;
        self.tables
            .get_mut(id)?
            .slots
            .get_mut(usize::from(at.index))
    }

    fn add_ref(&mut self, object: Object) {
        self.refs.iter_mut().find(|r| r.0 == object).unwrap().1 += 1;
    }

    fn drop_ref(&mut self, object: Object) -> bool {
        let r = self.refs.iter_mut().find(|r| r.0 == object).unwrap();
        r.1 -= 1;
        r.1 == 0
    }

    fn destroy(&mut self, object: Object) {
        assert_eq!(self.count(object), Some(0), "destroyed while referred to");
        self.refs.retain(|r| r.0 != object);
        if object.ty == ObjType::CapTable {
            let table = self.tables.free(object.id).expect("destroyed twice");
            assert!(table.slots.iter().all(|s| s.cap.is_none()), "caps left");
        } else {
            self.others.free(object.id).expect("destroyed twice");
        }
        self.destroyed.push(object);
    }

    fn dying_link(&mut self, table: u16) -> &mut Option<u16> {
        let id = self.tables.ref_at(table.into()).unwrap();
        &mut self.tables.get_mut(id).unwrap().dying
    }
}

fn slot_of(table: Object, index: u16) -> SlotId {
    SlotId {
        table: table.id.index() as u16,
        index,
    }
}

fn full(object: Object) -> Cap {
    Cap {
        object,
        rights: Rights::ALL,
        badge: 0,
    }
}

/// A model with a root table, an endpoint in its slot 1, and two more tables
/// whose capabilities are in the root's slots 2 and 3.
fn three_tables() -> (Model, [Object; 3], Object) {
    let mut m = Model::new();
    let root = m.new_root();
    let endpoint = m.new_other(ObjType::Endpoint).unwrap();
    insert(&mut m, slot_of(root, 1), full(endpoint)).unwrap();
    let a = m.new_table().unwrap();
    insert(&mut m, slot_of(root, 2), full(a)).unwrap();
    let b = m.new_table().unwrap();
    insert(&mut m, slot_of(root, 3), full(b)).unwrap();
    m.check();
    (m, [root, a, b], endpoint)
}

fn has(m: &Model, at: SlotId) -> bool {
    m.slot(at).unwrap().cap.is_some()
}

#[test]
fn a_slot_stays_small() {
    // 64 to a page.
    assert!(size_of::<Slot>() <= 64);
}

#[test]
fn revoke_removes_a_subtree_across_three_tables() {
    let (mut m, [root, a, b], endpoint) = three_tables();
    let top = slot_of(root, 1);
    let copies = [
        slot_of(a, 0),
        slot_of(b, 0),
        slot_of(root, 9),
        slot_of(a, 5),
    ];
    copy(&mut m, top, copies[0], Rights::ALL).unwrap();
    copy(&mut m, copies[0], copies[1], Rights::ALL).unwrap();
    copy(&mut m, copies[1], copies[2], Rights::ALL).unwrap();
    copy(&mut m, top, copies[3], Rights::ALL).unwrap();
    m.check();
    revoke(&mut m, top).unwrap();
    m.check();
    assert!(copies.iter().all(|&c| !has(&m, c)));
    assert!(has(&m, top) && m.alive(endpoint));
    assert_eq!(m.count(endpoint), Some(1));
}

#[test]
fn revoke_spares_siblings_and_ancestors() {
    let (mut m, [root, a, b], _) = three_tables();
    let top = slot_of(root, 1);
    let (left, right, below) = (slot_of(a, 0), slot_of(a, 1), slot_of(b, 0));
    copy(&mut m, top, left, Rights::ALL).unwrap();
    copy(&mut m, top, right, Rights::ALL).unwrap();
    copy(&mut m, left, below, Rights::ALL).unwrap();
    revoke(&mut m, left).unwrap();
    m.check();
    assert!(has(&m, top) && has(&m, left) && has(&m, right) && !has(&m, below));
}

#[test]
fn rights_only_shrink() {
    let (mut m, [root, a, _], _) = three_tables();
    let (first, second) = (slot_of(a, 0), slot_of(a, 1));
    copy(&mut m, slot_of(root, 1), first, Rights::READ).unwrap();
    copy(&mut m, first, second, Rights::ALL).unwrap();
    let rights = lookup(&m, second, None, Rights::NONE).unwrap().rights;
    assert_eq!(rights, Rights::READ);
    m.check();
}

#[test]
fn a_badge_is_set_once_and_kept() {
    let (mut m, [root, a, _], _) = three_tables();
    let (badged, again, copied) = (slot_of(a, 0), slot_of(a, 1), slot_of(a, 2));
    mint(&mut m, slot_of(root, 1), badged, Rights::READ, 7).unwrap();
    for badge in [7, 8] {
        assert_eq!(
            mint(&mut m, badged, again, Rights::ALL, badge),
            Err(Error::BadArg)
        );
    }
    assert!(!has(&m, again));
    copy(&mut m, badged, copied, Rights::ALL).unwrap();
    assert_eq!(lookup(&m, copied, None, Rights::NONE).unwrap().badge, 7);
    m.check();
}

#[test]
fn deleting_the_middle_of_a_chain_keeps_the_rest_revocable() {
    let (mut m, [root, a, b], _) = three_tables();
    let top = slot_of(root, 1);
    let (middle, low, other) = (slot_of(a, 0), slot_of(b, 0), slot_of(b, 1));
    copy(&mut m, top, other, Rights::ALL).unwrap();
    copy(&mut m, top, middle, Rights::ALL).unwrap();
    copy(&mut m, middle, low, Rights::ALL).unwrap();
    copy(&mut m, middle, slot_of(b, 2), Rights::ALL).unwrap();
    delete(&mut m, middle).unwrap();
    m.check();
    assert_eq!(m.slot(low).unwrap().parent, Some(top));
    revoke(&mut m, top).unwrap();
    m.check();
    assert!(!has(&m, low) && !has(&m, other) && !has(&m, slot_of(b, 2)));
}

#[test]
fn deleting_a_root_leaves_its_children_as_roots() {
    let (mut m, [root, a, _], endpoint) = three_tables();
    let (x, y) = (slot_of(a, 0), slot_of(a, 1));
    copy(&mut m, slot_of(root, 1), x, Rights::ALL).unwrap();
    copy(&mut m, slot_of(root, 1), y, Rights::ALL).unwrap();
    delete(&mut m, slot_of(root, 1)).unwrap();
    m.check();
    revoke(&mut m, x).unwrap();
    assert!(has(&m, y), "no longer related");
    delete(&mut m, x).unwrap();
    assert!(m.alive(endpoint));
    delete(&mut m, y).unwrap();
    assert!(!m.alive(endpoint), "the last cap destroys the object");
    m.check();
}

#[test]
fn errors() {
    let (mut m, [root, a, _], _) = three_tables();
    let (empty, endpoint) = (slot_of(root, 9), slot_of(root, 1));
    let outside = slot_of(root, SLOTS as u16);
    let nowhere = SlotId {
        table: 99,
        index: 0,
    };
    for at in [empty, outside, nowhere] {
        assert_eq!(delete(&mut m, at), Err(Error::InvalidCap));
        assert_eq!(revoke(&mut m, at), Err(Error::InvalidCap));
        assert_eq!(
            copy(&mut m, at, slot_of(a, 0), Rights::ALL),
            Err(Error::InvalidCap)
        );
    }
    for to in [outside, nowhere] {
        assert_eq!(
            copy(&mut m, endpoint, to, Rights::ALL),
            Err(Error::InvalidCap)
        );
    }
    assert_eq!(
        copy(&mut m, endpoint, endpoint, Rights::ALL),
        Err(Error::BadArg),
        "taken"
    );
    assert_eq!(
        lookup(&m, endpoint, Some(ObjType::Thread), Rights::NONE),
        Err(Error::WrongType)
    );
    copy(&mut m, endpoint, empty, Rights::READ).unwrap();
    assert_eq!(
        lookup(&m, empty, Some(ObjType::Endpoint), Rights::WRITE),
        Err(Error::NoRights)
    );
    m.check();
}

#[test]
fn the_age_rule_forbids_cycles() {
    let (mut m, [root, a, b], _) = three_tables();
    let (to_a, to_b) = (slot_of(root, 2), slot_of(root, 3));
    // Itself, and an older holder: allowed.
    copy(&mut m, to_a, slot_of(a, 0), Rights::ALL).unwrap();
    copy(&mut m, to_b, slot_of(a, 1), Rights::ALL).unwrap();
    // A younger table may not hold an older one: this would close a cycle.
    assert_eq!(
        copy(&mut m, to_a, slot_of(b, 0), Rights::ALL),
        Err(Error::BadArg)
    );
    insert(&mut m, slot_of(root, 0), full(root)).unwrap();
    assert_eq!(
        copy(&mut m, slot_of(root, 0), slot_of(a, 2), Rights::ALL),
        Err(Error::BadArg)
    );
    assert_eq!(m.count(root), Some(0), "a self-cap doesn't count");
    assert_eq!(m.count(a), Some(1));
    m.check();
}

#[test]
fn a_self_capability_does_not_keep_a_table_alive() {
    let (mut m, [root, a, _], _) = three_tables();
    copy(&mut m, slot_of(root, 2), slot_of(a, 0), Rights::ALL).unwrap();
    delete(&mut m, slot_of(root, 2)).unwrap();
    assert!(!m.alive(a));
    m.check();
}

#[test]
fn deleting_a_self_capability_destroys_nothing() {
    let (mut m, [root, ..], _) = three_tables();
    insert(&mut m, slot_of(root, 0), full(root)).unwrap();
    delete(&mut m, slot_of(root, 0)).unwrap();
    assert!(m.alive(root));
    m.check();
}

#[test]
fn destroying_a_table_destroys_what_only_it_held_without_recursion() {
    let (mut m, [root, a, b], endpoint) = three_tables();
    // a holds the only caps to b and to the endpoint.
    copy(&mut m, slot_of(root, 3), slot_of(a, 0), Rights::ALL).unwrap();
    copy(&mut m, slot_of(root, 1), slot_of(a, 1), Rights::ALL).unwrap();
    delete(&mut m, slot_of(root, 3)).unwrap();
    delete(&mut m, slot_of(root, 1)).unwrap();
    assert!(m.alive(b) && m.alive(endpoint));
    delete(&mut m, slot_of(root, 2)).unwrap();
    assert!(!m.alive(a) && !m.alive(b) && !m.alive(endpoint));
    m.check();
}

#[test]
fn a_destroyed_table_hands_its_derivations_up() {
    let (mut m, [root, a, b], _) = three_tables();
    let (top, in_a) = (slot_of(root, 1), slot_of(a, 0));
    let in_b = slot_of(b, 0);
    copy(&mut m, top, in_a, Rights::ALL).unwrap();
    copy(&mut m, in_a, in_b, Rights::ALL).unwrap();
    delete(&mut m, slot_of(root, 2)).unwrap();
    m.check();
    assert_eq!(m.slot(in_b).unwrap().parent, Some(top));
}

/// The exception in `revoke`: the only counted capability to a table derives
/// from its capability to itself.
#[test]
fn revoking_through_a_self_capability_may_destroy_its_table() {
    let mut m = Model::new();
    let root = m.new_root();
    let a = m.new_table().unwrap();
    insert(&mut m, slot_of(root, 0), full(a)).unwrap();
    let own = slot_of(a, 0);
    copy(&mut m, slot_of(root, 0), own, Rights::ALL).unwrap();
    copy(&mut m, own, slot_of(root, 1), Rights::ALL).unwrap();
    copy(&mut m, own, slot_of(a, 1), Rights::ALL).unwrap();
    delete(&mut m, slot_of(root, 0)).unwrap();
    m.check();
    revoke(&mut m, own).unwrap();
    assert!(!m.alive(a));
    m.check();
}

#[test]
fn a_chain_of_thousands_is_revoked_without_recursion() {
    // Run with a stack far too small for one frame per link.
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let mut m = Model::new();
            let root = m.new_root();
            let id = root.id;
            m.tables.get_mut(id).unwrap().slots = vec![Slot::EMPTY; 4096];
            let endpoint = m.new_other(ObjType::Endpoint).unwrap();
            insert(&mut m, slot_of(root, 0), full(endpoint)).unwrap();
            for i in 1..4096 {
                copy(&mut m, slot_of(root, i - 1), slot_of(root, i), Rights::ALL).unwrap();
            }
            revoke(&mut m, slot_of(root, 0)).unwrap();
            assert_eq!(m.count(endpoint), Some(1));
        })
        .unwrap()
        .join()
        .unwrap();
}

/// A seeded xorshift generator, so a failure can be replayed.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> Option<T> {
        (!items.is_empty()).then(|| items[self.below(items.len() as u64) as usize])
    }
}

const SEEDS: u64 = 40;
const STEPS: u32 = 2000;

/// Random operations, with every invariant checked after each one.
#[test]
fn fuzz() {
    // What happened, to prove the interesting cases were reached.
    let (mut done, mut cascades, mut refused_by_age, mut revoked) = (0u32, 0u32, 0u32, 0u32);
    for seed in 1..=SEEDS {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut m = Model::new();
        let root = m.new_root();
        insert(&mut m, slot_of(root, 0), full(root)).unwrap();
        for step in 0..STEPS {
            let caps: Vec<_> = m.caps().iter().map(|c| c.0).collect();
            let tables: Vec<u16> = (0..TABLES as u16)
                .filter(|&t| m.table(t).is_some())
                .collect();
            let anywhere = SlotId {
                table: rng.pick(&tables).unwrap(),
                index: rng.below(SLOTS.into()) as u16,
            };
            let source = rng.pick(&caps);
            let (gone, held) = (m.destroyed.len(), caps.len());
            let result = match rng.below(10) {
                // A new object, into an empty slot.
                0 | 1 => {
                    if vacant(&m, anywhere).is_err() {
                        continue;
                    }
                    let object = match rng.below(3) {
                        0 => m.new_table(),
                        1 => m.new_other(ObjType::Endpoint),
                        _ => m.new_other(ObjType::Thread),
                    };
                    let Some(object) = object else { continue };
                    let result = insert(&mut m, anywhere, full(object));
                    if result.is_err() {
                        // Only a table too old for the holder is refused.
                        assert_eq!(object.ty, ObjType::CapTable);
                        m.destroy(object);
                    }
                    result
                }
                2..=5 => match source {
                    Some(source) => {
                        let mask = Rights::from_bits(rng.below(32) as u32).unwrap();
                        let badge = if rng.below(4) == 0 { rng.below(3) } else { 0 };
                        mint(&mut m, source, anywhere, mask, badge)
                    }
                    None => continue,
                },
                6..=8 => match source {
                    // Slot 0 of the root stays, so there is always a table.
                    Some(source) => delete(&mut m, source),
                    None => continue,
                },
                _ => match source {
                    Some(source) => {
                        let result = revoke(&mut m, source);
                        revoked += (m.caps().len() < held) as u32;
                        result
                    }
                    None => continue,
                },
            };
            match result {
                Ok(()) => done += 1,
                Err(Error::BadArg) if vacant(&m, anywhere).is_ok() => refused_by_age += 1,
                Err(Error::BadArg) => {}
                Err(e) => panic!("seed {seed} step {step}: unexpected {e:?}"),
            }
            cascades += (m.destroyed.len() > gone + 1) as u32;
            m.check();
        }
        // Emptying the root frees everything: nothing can leak.
        for index in 0..SLOTS as u16 {
            let _ = delete(&mut m, slot_of(root, index));
            m.check();
        }
        assert_eq!(m.refs, [(root, 0)], "seed {seed}: left over");
    }
    assert!(done > 10_000, "only {done} operations succeeded");
    assert!(cascades > 100, "only {cascades} cascades");
    assert!(refused_by_age > 100, "only {refused_by_age} age refusals");
    assert!(revoked > 500, "only {revoked} revokes did anything");
}
