//! The ready queue of a fixed-priority, round-robin scheduler.
//!
//! One first-in, first-out list per priority (0–255, higher runs first), plus
//! a bitmap of the non-empty lists, so finding the next thread takes the same
//! few steps however many are ready. The lists are **intrusive**: their links
//! live in a table indexed by the thread's slab slot, so nothing is ever
//! allocated.

use crate::slab::ObjRef;

const PRIORITIES: usize = 256;
/// "No node".
const NIL: u16 = u16::MAX;

#[derive(Clone, Copy)]
struct Node {
    queued: Option<ObjRef>,
    priority: u8,
    prev: u16,
    next: u16,
}

#[derive(Clone, Copy)]
struct List {
    head: u16,
    tail: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueError {
    /// The thread's slot index is past the queue's size.
    OutOfRange,
    /// A thread in this slot is already in the queue.
    AlreadyQueued,
}

/// A ready queue for threads in slab slots `0..N`.
pub struct RunQueue<const N: usize> {
    nodes: [Node; N],
    lists: [List; PRIORITIES],
    /// Bit `p` is set while list `p` has a thread.
    ready: [u64; PRIORITIES / 64],
}

impl<const N: usize> RunQueue<N> {
    pub const fn new() -> Self {
        const { assert!(N < NIL as usize, "slot indices must fit below NIL") };
        RunQueue {
            nodes: [Node {
                queued: None,
                priority: 0,
                prev: NIL,
                next: NIL,
            }; N],
            lists: [List {
                head: NIL,
                tail: NIL,
            }; PRIORITIES],
            ready: [0; PRIORITIES / 64],
        }
    }

    /// The highest priority with a ready thread.
    pub fn highest(&self) -> Option<u8> {
        self.ready
            .iter()
            .enumerate()
            .rev()
            .find(|&(_, &word)| word != 0)
            .map(|(i, &word)| (i * 64 + 63 - word.leading_zeros() as usize) as u8)
    }

    /// Queue `thread` behind the others of its priority.
    pub fn push_back(&mut self, thread: ObjRef, priority: u8) -> Result<(), QueueError> {
        let i = self.claim(thread, priority)?;
        let tail = self.lists[usize::from(priority)].tail;
        self.link(i, priority, tail, NIL);
        Ok(())
    }

    /// Queue `thread` ahead of the others of its priority: for a thread that
    /// was preempted and has not had its turn yet.
    pub fn push_front(&mut self, thread: ObjRef, priority: u8) -> Result<(), QueueError> {
        let i = self.claim(thread, priority)?;
        let head = self.lists[usize::from(priority)].head;
        self.link(i, priority, NIL, head);
        Ok(())
    }

    /// Take the first thread of the highest ready priority.
    pub fn pop_highest(&mut self) -> Option<(ObjRef, u8)> {
        let priority = self.highest()?;
        let i = self.lists[usize::from(priority)].head;
        let thread = self.nodes[usize::from(i)]
            .queued
            .expect("a listed node is queued");
        self.unlink(i);
        Some((thread, priority))
    }

    /// Take `thread` out, wherever it is. `false` if it isn't queued.
    pub fn remove(&mut self, thread: ObjRef) -> bool {
        let index = thread.index() as usize;
        match self.nodes.get(index) {
            Some(node) if node.queued == Some(thread) => {
                self.unlink(index as u16);
                true
            }
            _ => false,
        }
    }

    fn claim(&mut self, thread: ObjRef, priority: u8) -> Result<u16, QueueError> {
        let index = thread.index() as usize;
        let node = self.nodes.get_mut(index).ok_or(QueueError::OutOfRange)?;
        if node.queued.is_some() {
            return Err(QueueError::AlreadyQueued);
        }
        node.queued = Some(thread);
        node.priority = priority;
        Ok(index as u16)
    }

    /// Put node `i` between `prev` and `next` in list `priority`.
    fn link(&mut self, i: u16, priority: u8, prev: u16, next: u16) {
        let p = usize::from(priority);
        self.nodes[usize::from(i)].prev = prev;
        self.nodes[usize::from(i)].next = next;
        match prev {
            NIL => self.lists[p].head = i,
            _ => self.nodes[usize::from(prev)].next = i,
        }
        match next {
            NIL => self.lists[p].tail = i,
            _ => self.nodes[usize::from(next)].prev = i,
        }
        self.ready[p / 64] |= 1 << (p % 64);
    }

    fn unlink(&mut self, i: u16) {
        let Node {
            prev,
            next,
            priority,
            ..
        } = self.nodes[usize::from(i)];
        let p = usize::from(priority);
        match prev {
            NIL => self.lists[p].head = next,
            _ => self.nodes[usize::from(prev)].next = next,
        }
        match next {
            NIL => self.lists[p].tail = prev,
            _ => self.nodes[usize::from(next)].prev = prev,
        }
        if self.lists[p].head == NIL {
            self.ready[p / 64] &= !(1 << (p % 64));
        }
        self.nodes[usize::from(i)].queued = None;
    }
}

impl<const N: usize> Default for RunQueue<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;
    use crate::slab::{Slab, Slot};

    /// `n` distinct references, with slot indices 0..n.
    fn threads(n: usize) -> Vec<ObjRef> {
        let mut storage: Vec<Slot<()>> = (0..n).map(|_| Slot::vacant()).collect();
        let mut slab = Slab::new(&mut storage);
        (0..n).map(|_| slab.alloc(()).unwrap()).collect()
    }

    fn drain<const N: usize>(q: &mut RunQueue<N>) -> Vec<(ObjRef, u8)> {
        core::iter::from_fn(|| q.pop_highest()).collect()
    }

    #[test]
    fn empty() {
        let mut q = RunQueue::<4>::new();
        assert_eq!(q.highest(), None);
        assert_eq!(q.pop_highest(), None);
    }

    #[test]
    fn first_in_first_out_within_a_priority() {
        let t = threads(3);
        let mut q = RunQueue::<3>::new();
        for &r in &t {
            q.push_back(r, 7).unwrap();
        }
        assert_eq!(drain(&mut q), [(t[0], 7), (t[1], 7), (t[2], 7)]);
    }

    #[test]
    fn higher_priority_first_across_the_whole_range() {
        // Both ends, and both sides of every bitmap word boundary.
        let priorities = [0, 63, 64, 127, 128, 191, 192, 255];
        let t = threads(priorities.len());
        let mut q = RunQueue::<8>::new();
        for (&r, &p) in t.iter().zip(&priorities) {
            q.push_back(r, p).unwrap();
        }
        let order: Vec<u8> = drain(&mut q).iter().map(|&(_, p)| p).collect();
        assert_eq!(order, [255, 192, 191, 128, 127, 64, 63, 0]);
        assert_eq!(q.highest(), None, "every bit cleared");
    }

    #[test]
    fn push_front_goes_first() {
        let t = threads(3);
        let mut q = RunQueue::<3>::new();
        q.push_back(t[0], 5).unwrap();
        q.push_front(t[1], 5).unwrap();
        q.push_back(t[2], 5).unwrap();
        assert_eq!(drain(&mut q), [(t[1], 5), (t[0], 5), (t[2], 5)]);
    }

    #[test]
    fn remove_from_head_middle_and_tail() {
        let t = threads(5);
        let mut q = RunQueue::<5>::new();
        for &r in &t {
            q.push_back(r, 255).unwrap();
        }
        for i in [0, 2, 4] {
            assert!(q.remove(t[i]));
            assert!(!q.remove(t[i]), "already gone");
        }
        assert_eq!(drain(&mut q), [(t[1], 255), (t[3], 255)]);
    }

    #[test]
    fn refuses_duplicates_and_out_of_range() {
        let t = threads(3);
        let mut q = RunQueue::<2>::new();
        q.push_back(t[0], 1).unwrap();
        assert_eq!(q.push_back(t[0], 9), Err(QueueError::AlreadyQueued));
        assert_eq!(q.push_front(t[0], 1), Err(QueueError::AlreadyQueued));
        assert_eq!(q.push_back(t[2], 1), Err(QueueError::OutOfRange));
        assert!(!q.remove(t[2]));
        assert_eq!(drain(&mut q), [(t[0], 1)]);
    }

    #[test]
    fn a_stale_reference_cannot_remove_the_new_thread() {
        let mut storage = [Slot::vacant()];
        let mut slab = Slab::new(&mut storage);
        let old = slab.alloc(()).unwrap();
        slab.free(old);
        let new = slab.alloc(()).unwrap();
        let mut q = RunQueue::<1>::new();
        q.push_back(new, 3).unwrap();
        assert!(!q.remove(old));
        assert_eq!(q.pop_highest(), Some((new, 3)));
    }

    #[test]
    fn random_operations_match_a_simple_model() {
        const N: usize = 32;
        let t = threads(N);
        let mut q = RunQueue::<N>::new();
        // The model: (thread, priority), in queue order within a priority.
        let mut model: VecDeque<(ObjRef, u8)> = VecDeque::new();
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut random = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let best = |model: &VecDeque<(ObjRef, u8)>| model.iter().map(|&(_, p)| p).max();
        for _ in 0..20_000 {
            let thread = t[random(N as u64) as usize];
            // Few priorities, so lists get long.
            let priority = [0, 1, 64, 255][random(4) as usize];
            let present = model.iter().position(|&(r, _)| r == thread);
            match random(4) {
                op @ (0 | 1) => {
                    let result = if op == 0 {
                        q.push_back(thread, priority)
                    } else {
                        q.push_front(thread, priority)
                    };
                    assert_eq!(result.is_ok(), present.is_none());
                    if present.is_none() {
                        if op == 0 {
                            model.push_back((thread, priority));
                        } else {
                            model.push_front((thread, priority));
                        }
                    }
                }
                2 => {
                    assert_eq!(q.remove(thread), present.is_some());
                    if let Some(i) = present {
                        model.remove(i);
                    }
                }
                _ => {
                    let expected = best(&model).map(|top| {
                        let i = model.iter().position(|&(_, p)| p == top).unwrap();
                        model.remove(i).unwrap()
                    });
                    assert_eq!(q.pop_highest(), expected);
                }
            }
            assert_eq!(q.highest(), best(&model));
        }
    }
}
