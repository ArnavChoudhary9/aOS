//! A fixed-capacity table of one kind of object, with generation-checked
//! references.
//!
//! A [`Slab`] never grows and never fragments: every slot has the same size,
//! and allocating or freeing one takes constant time. An object is named by
//! an [`ObjRef`], an index plus the slot's **generation** at the time of
//! allocation. Freeing a slot moves it to the next generation, so a reference
//! kept past that point stops resolving instead of silently naming whatever
//! is allocated there next.

/// A reference to an object in a slab. Safe to keep for any length of time:
/// it resolves only while that same object is alive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjRef {
    index: u32,
    generation: u32,
}

impl ObjRef {
    pub fn index(self) -> u32 {
        self.index
    }

    pub fn generation(self) -> u32 {
        self.generation
    }

    /// The reference as one word, for places that can hold only a number.
    /// Never 0, since generations start at 1.
    pub fn to_bits(self) -> u64 {
        (u64::from(self.generation) << 32) | u64::from(self.index)
    }
}

/// Generations start here, so an all-zero `ObjRef` never resolves.
const FIRST_GENERATION: u32 = 1;
/// "No next slot" in the free list.
const NONE: u32 = u32::MAX;

enum State<T> {
    Vacant { next_free: u32 },
    Occupied(T),
}

/// One slot of a slab's storage.
pub struct Slot<T> {
    generation: u32,
    state: State<T>,
}

impl<T> Slot<T> {
    pub const fn vacant() -> Self {
        Slot {
            generation: FIRST_GENERATION,
            state: State::Vacant { next_free: NONE },
        }
    }
}

pub struct Slab<'a, T> {
    slots: &'a mut [Slot<T>],
    free_head: u32,
    in_use: u32,
}

impl<'a, T> Slab<'a, T> {
    /// An empty slab whose capacity is the length of `slots`. Anything the
    /// storage held before is dropped.
    ///
    /// # Panics
    /// If there are `u32::MAX` slots or more.
    pub fn new(slots: &'a mut [Slot<T>]) -> Self {
        let len = u32::try_from(slots.len()).expect("slab too large");
        assert!(len < NONE, "slab too large");
        for (i, slot) in slots.iter_mut().enumerate() {
            let next = i as u32 + 1;
            *slot = Slot::vacant();
            slot.state = State::Vacant {
                next_free: if next == len { NONE } else { next },
            };
        }
        Slab {
            free_head: if len == 0 { NONE } else { 0 },
            slots,
            in_use: 0,
        }
    }

    pub fn capacity(&self) -> u32 {
        self.slots.len() as u32
    }

    pub fn in_use(&self) -> u32 {
        self.in_use
    }

    /// Store `value` in a free slot. If the slab is full, `value` comes back.
    pub fn alloc(&mut self, value: T) -> Result<ObjRef, T> {
        let index = self.free_head;
        let Some(slot) = self.slots.get_mut(index as usize) else {
            return Err(value);
        };
        let State::Vacant { next_free } = slot.state else {
            unreachable!("the free list holds an occupied slot");
        };
        self.free_head = next_free;
        slot.state = State::Occupied(value);
        self.in_use += 1;
        Ok(ObjRef {
            index,
            generation: slot.generation,
        })
    }

    /// Remove and return the object `r` names, or `None` if `r` is stale.
    pub fn free(&mut self, r: ObjRef) -> Option<T> {
        self.get(r)?;
        let slot = &mut self.slots[r.index as usize];
        let vacant = State::Vacant {
            next_free: self.free_head,
        };
        let State::Occupied(value) = core::mem::replace(&mut slot.state, vacant) else {
            unreachable!("`get` found the slot occupied");
        };
        self.in_use -= 1;
        match slot.generation.checked_add(1) {
            Some(next) => {
                slot.generation = next;
                self.free_head = r.index;
            }
            // Out of generations: reusing the slot would let a very old
            // reference resolve again, so retire it for good.
            None => slot.state = State::Vacant { next_free: NONE },
        }
        Some(value)
    }

    /// The reference to whatever is in slot `index` now.
    pub fn ref_at(&self, index: u32) -> Option<ObjRef> {
        let slot = self.slots.get(index as usize)?;
        matches!(slot.state, State::Occupied(_)).then_some(ObjRef {
            index,
            generation: slot.generation,
        })
    }

    pub fn get(&self, r: ObjRef) -> Option<&T> {
        match self.slots.get(r.index as usize)? {
            Slot {
                generation,
                state: State::Occupied(value),
            } if *generation == r.generation => Some(value),
            _ => None,
        }
    }

    pub fn get_mut(&mut self, r: ObjRef) -> Option<&mut T> {
        match self.slots.get_mut(r.index as usize)? {
            Slot {
                generation,
                state: State::Occupied(value),
            } if *generation == r.generation => Some(value),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn storage<T>(n: usize) -> Vec<Slot<T>> {
        (0..n).map(|_| Slot::vacant()).collect()
    }

    #[test]
    fn fills_up_then_refuses_and_returns_the_value() {
        let mut s = storage(3);
        let mut slab = Slab::new(&mut s);
        let refs: Vec<_> = (0..3).map(|i| slab.alloc(i).unwrap()).collect();
        assert_eq!(slab.alloc(99), Err(99));
        assert_eq!(slab.in_use(), 3);
        for (i, r) in refs.iter().enumerate() {
            assert_eq!(slab.get(*r), Some(&i));
        }
    }

    #[test]
    fn stale_references_are_rejected_after_reuse() {
        let mut s = storage(1);
        let mut slab = Slab::new(&mut s);
        let old = slab.alloc('a').unwrap();
        assert_eq!(slab.free(old), Some('a'));
        assert_eq!(slab.get(old), None, "stale before reuse");
        let new = slab.alloc('b').unwrap();
        assert_eq!(new.index(), old.index(), "the slot is reused");
        assert_ne!(new.generation(), old.generation());
        assert_eq!(slab.get(old), None, "stale after reuse");
        assert_eq!(slab.get_mut(old), None);
        assert_eq!(slab.free(old), None, "a stale free changes nothing");
        assert_eq!(slab.get(new), Some(&'b'));
        assert_eq!(slab.in_use(), 1);
    }

    #[test]
    fn double_free_does_not_corrupt_the_free_list() {
        let mut s = storage(2);
        let mut slab = Slab::new(&mut s);
        let a = slab.alloc(1).unwrap();
        assert!(slab.free(a).is_some());
        assert!(slab.free(a).is_none());
        let b = slab.alloc(2).unwrap();
        let c = slab.alloc(3).unwrap();
        assert_ne!(b.index(), c.index());
        assert!(slab.alloc(4).is_err());
    }

    #[test]
    fn zeroed_and_out_of_range_references_never_resolve() {
        let mut s = storage(2);
        let mut slab = Slab::new(&mut s);
        slab.alloc(1).unwrap();
        let zero = ObjRef {
            index: 0,
            generation: 0,
        };
        let far = ObjRef {
            index: 2,
            generation: FIRST_GENERATION,
        };
        assert_eq!(slab.get(zero), None);
        assert_eq!(slab.get(far), None);
    }

    #[test]
    fn a_slot_out_of_generations_is_retired() {
        let mut s = storage(2);
        let mut slab = Slab::new(&mut s);
        slab.slots[0].generation = u32::MAX;
        let last = slab.alloc(1).unwrap();
        assert_eq!(last.generation(), u32::MAX);
        assert_eq!(slab.free(last), Some(1));
        assert_eq!(slab.get(last), None);
        let other = slab.alloc(2).unwrap();
        assert_eq!(other.index(), 1, "slot 0 is never handed out again");
        assert!(slab.alloc(3).is_err());
    }

    #[test]
    fn exhaust_free_all_and_refill() {
        let mut s = storage(100);
        let mut slab = Slab::new(&mut s);
        for round in 0..3 {
            let refs: Vec<_> = (0..100).map(|i| slab.alloc(i + round).unwrap()).collect();
            assert!(slab.alloc(0).is_err());
            // Odd slots first, so the free list ends up shuffled.
            for r in refs.iter().skip(1).step_by(2).chain(refs.iter().step_by(2)) {
                assert!(slab.free(*r).is_some());
            }
            assert_eq!(slab.in_use(), 0);
            assert!(refs.iter().all(|r| slab.get(*r).is_none()));
        }
    }

    #[test]
    fn ref_at_names_only_what_is_there_now() {
        let mut s = storage(2);
        let mut slab = Slab::new(&mut s);
        assert_eq!(slab.ref_at(0), None);
        let old = slab.alloc(1).unwrap();
        assert_eq!(slab.ref_at(0), Some(old));
        slab.free(old);
        assert_eq!(slab.ref_at(0), None);
        let new = slab.alloc(2).unwrap();
        assert_eq!(slab.ref_at(0), Some(new));
        assert_eq!(slab.ref_at(2), None);
    }

    #[test]
    fn an_empty_slab_refuses() {
        let mut s = storage::<u8>(0);
        assert_eq!(Slab::new(&mut s).alloc(1), Err(1));
    }

    #[test]
    fn dropping_happens_on_free() {
        use std::rc::Rc;
        let value = Rc::new(());
        let mut s = storage(1);
        let mut slab = Slab::new(&mut s);
        let r = slab.alloc(value.clone()).unwrap();
        assert_eq!(Rc::strong_count(&value), 2);
        drop(slab.free(r));
        assert_eq!(Rc::strong_count(&value), 1);
    }
}
