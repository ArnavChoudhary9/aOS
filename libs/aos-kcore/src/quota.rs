//! Per-process limits on kernel memory.
//!
//! Every kernel object is charged to a [`Quota`] when it is created and
//! refunded when it is destroyed. The quota records live in a slab of their
//! own, and each object remembers which one paid for it ([`Owned`]), so a
//! refund can't go to the wrong process. [`create`] and [`destroy`] are the
//! only places where objects and charges change together.

use crate::slab::{ObjRef, Slab};

/// The kinds of kernel object, which quotas are counted by. Defined in
/// `aos-abi`, because userspace names them too.
pub use aos_abi::ObjType;

/// How much one process may use, and how much it does.
#[derive(Debug)]
pub struct Quota {
    limits: [u32; ObjType::COUNT],
    used: [u32; ObjType::COUNT],
    pt_limit: u32,
    pt_used: u32,
    page_limit: u32,
    pages_used: u32,
}

/// Kernel memory an object takes beyond its slab slot, in pages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Charge {
    /// Memory of its own: a thread's stack, a capability table's slots.
    pub pages: u32,
    /// Page tables.
    pub pt_pages: u32,
}

impl Quota {
    /// A quota with these limits on each object type (indexed by `ObjType`)
    /// and on page-table pages. No other memory is allowed: see
    /// [`with_pages`](Self::with_pages).
    pub const fn new(limits: [u32; ObjType::COUNT], pt_pages: u32) -> Self {
        Quota {
            limits,
            used: [0; ObjType::COUNT],
            pt_limit: pt_pages,
            pt_used: 0,
            page_limit: 0,
            pages_used: 0,
        }
    }

    /// Allow `pages` pages of memory that objects take for themselves.
    pub const fn with_pages(mut self, pages: u32) -> Self {
        self.page_limit = pages;
        self
    }

    /// The kernel's own quota. Slab capacities and the pool still apply.
    pub const fn unlimited() -> Self {
        Self::new([u32::MAX; ObjType::COUNT], u32::MAX).with_pages(u32::MAX)
    }

    pub fn used(&self, ty: ObjType) -> u32 {
        self.used[ty as usize]
    }

    pub fn pt_pages_used(&self) -> u32 {
        self.pt_used
    }

    pub fn pages_used(&self) -> u32 {
        self.pages_used
    }

    pub fn is_unused(&self) -> bool {
        self.pt_used == 0 && self.pages_used == 0 && self.used.iter().all(|&n| n == 0)
    }

    /// Count one more object of type `ty`, unless that exceeds the limit.
    pub fn charge(&mut self, ty: ObjType) -> Result<(), QuotaExceeded> {
        let i = ty as usize;
        if self.used[i] >= self.limits[i] {
            return Err(QuotaExceeded);
        }
        self.used[i] += 1;
        Ok(())
    }

    /// # Panics
    /// If nothing of that type is charged: a kernel bug.
    pub fn refund(&mut self, ty: ObjType) {
        let i = ty as usize;
        self.used[i] = self.used[i]
            .checked_sub(1)
            .expect("quota refund without a charge");
    }

    /// Count `pages` more page-table pages, all or nothing.
    pub fn charge_pt_pages(&mut self, pages: u32) -> Result<(), QuotaExceeded> {
        match self.pt_used.checked_add(pages) {
            Some(total) if total <= self.pt_limit => {
                self.pt_used = total;
                Ok(())
            }
            _ => Err(QuotaExceeded),
        }
    }

    /// # Panics
    /// If fewer than `pages` are charged: a kernel bug.
    pub fn refund_pt_pages(&mut self, pages: u32) {
        self.pt_used = self
            .pt_used
            .checked_sub(pages)
            .expect("page-table refund without a charge");
    }

    /// Count one object and its memory, all or nothing.
    fn charge_object(&mut self, ty: ObjType, charge: Charge) -> Result<(), QuotaExceeded> {
        let pages = self
            .pages_used
            .checked_add(charge.pages)
            .filter(|&n| n <= self.page_limit)
            .ok_or(QuotaExceeded)?;
        self.charge(ty)?;
        if let Err(e) = self.charge_pt_pages(charge.pt_pages) {
            self.refund(ty);
            return Err(e);
        }
        self.pages_used = pages;
        Ok(())
    }

    fn refund_object(&mut self, ty: ObjType, charge: Charge) {
        self.refund(ty);
        self.refund_pt_pages(charge.pt_pages);
        self.pages_used = self
            .pages_used
            .checked_sub(charge.pages)
            .expect("page refund without a charge");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuotaExceeded;

/// Names a [`Quota`] in the quota slab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuotaRef(pub ObjRef);

/// What the kernel keeps about every object, whatever its type.
#[derive(Clone, Copy, Debug)]
pub struct Header {
    owner: QuotaRef,
    charge: Charge,
    /// Capabilities keeping it alive. Objects the kernel manages itself have
    /// none.
    caps: u32,
}

impl Header {
    pub fn owner(&self) -> QuotaRef {
        self.owner
    }

    pub fn caps(&self) -> u32 {
        self.caps
    }

    pub fn add_cap(&mut self) {
        self.caps = self.caps.checked_add(1).expect("too many capabilities");
    }

    /// `true` if that was the last.
    ///
    /// # Panics
    /// If there was none: a kernel bug.
    pub fn drop_cap(&mut self) -> bool {
        self.caps = self
            .caps
            .checked_sub(1)
            .expect("dropped a capability that wasn't counted");
        self.caps == 0
    }
}

/// An object together with its [`Header`].
pub struct Owned<T> {
    pub header: Header,
    pub object: T,
}

impl<T> Owned<T> {
    pub fn owner(&self) -> QuotaRef {
        self.header.owner
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateError {
    /// The owner reference is stale: that process is gone.
    NoSuchQuota,
    /// The owner has used up its allowance.
    QuotaExceeded,
    /// Every slot of this type is taken, system-wide.
    SlabFull,
    /// There is no memory left for it.
    OutOfMemory,
}

/// Charge `owner` and put `object` in `slab`. On failure nothing changes.
pub fn create<T>(
    quotas: &mut Slab<'_, Quota>,
    slab: &mut Slab<'_, Owned<T>>,
    ty: ObjType,
    owner: QuotaRef,
    object: T,
) -> Result<ObjRef, CreateError> {
    create_charged(quotas, slab, ty, owner, Charge::default(), object)
}

/// [`create`] for an object that takes memory of its own. The memory is
/// refunded with the object.
pub fn create_charged<T>(
    quotas: &mut Slab<'_, Quota>,
    slab: &mut Slab<'_, Owned<T>>,
    ty: ObjType,
    owner: QuotaRef,
    charge: Charge,
    object: T,
) -> Result<ObjRef, CreateError> {
    let quota = quotas.get_mut(owner.0).ok_or(CreateError::NoSuchQuota)?;
    quota
        .charge_object(ty, charge)
        .map_err(|_| CreateError::QuotaExceeded)?;
    let header = Header {
        owner,
        charge,
        caps: 0,
    };
    slab.alloc(Owned { header, object }).map_err(|_| {
        quota.refund_object(ty, charge);
        CreateError::SlabFull
    })
}

/// Remove the object `r` names and refund its owner. `None` if `r` is stale.
///
/// # Panics
/// If capabilities still count for it, or the owner's quota no longer exists,
/// which [`remove_quota`] prevents.
pub fn destroy<T>(
    quotas: &mut Slab<'_, Quota>,
    slab: &mut Slab<'_, Owned<T>>,
    ty: ObjType,
    r: ObjRef,
) -> Option<T> {
    let Owned { header, object } = slab.free(r)?;
    assert_eq!(header.caps, 0, "destroyed an object that has capabilities");
    quotas
        .get_mut(header.owner.0)
        .expect("a quota outlives its objects")
        .refund_object(ty, header.charge);
    Some(object)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoveError {
    NoSuchQuota,
    /// Objects or page-table pages are still charged to it.
    InUse,
}

/// Remove a quota nothing is charged to.
pub fn remove_quota(quotas: &mut Slab<'_, Quota>, r: QuotaRef) -> Result<(), RemoveError> {
    if !quotas.get(r.0).ok_or(RemoveError::NoSuchQuota)?.is_unused() {
        return Err(RemoveError::InUse);
    }
    quotas.free(r.0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slab::Slot;

    fn storage<T>(n: usize) -> Vec<Slot<T>> {
        (0..n).map(|_| Slot::vacant()).collect()
    }

    fn limits(ty: ObjType, n: u32) -> [u32; ObjType::COUNT] {
        let mut l = [0; ObjType::COUNT];
        l[ty as usize] = n;
        l
    }

    #[test]
    fn charge_refuses_over_the_limit_and_refund_makes_room() {
        let mut q = Quota::new(limits(ObjType::Thread, 2), 0);
        assert_eq!(q.charge(ObjType::Thread), Ok(()));
        assert_eq!(q.charge(ObjType::Thread), Ok(()));
        assert_eq!(q.charge(ObjType::Thread), Err(QuotaExceeded));
        assert_eq!(q.used(ObjType::Thread), 2, "a refusal charges nothing");
        assert_eq!(q.charge(ObjType::Endpoint), Err(QuotaExceeded));
        q.refund(ObjType::Thread);
        assert_eq!(q.charge(ObjType::Thread), Ok(()));
    }

    #[test]
    fn page_table_pages_are_all_or_nothing() {
        let mut q = Quota::new([0; ObjType::COUNT], 4);
        assert_eq!(q.charge_pt_pages(3), Ok(()));
        assert_eq!(q.charge_pt_pages(2), Err(QuotaExceeded));
        assert_eq!(q.pt_pages_used(), 3);
        assert_eq!(q.charge_pt_pages(u32::MAX), Err(QuotaExceeded), "overflow");
        assert!(!q.is_unused());
        q.refund_pt_pages(3);
        assert!(q.is_unused());
    }

    #[test]
    #[should_panic(expected = "without a charge")]
    fn refunding_nothing_is_a_bug() {
        Quota::unlimited().refund(ObjType::Reply);
    }

    #[test]
    fn create_and_destroy_keep_the_owner_charged_exactly() {
        let (mut qs, mut os) = (storage(2), storage(8));
        let mut quotas = Slab::new(&mut qs);
        let mut slab = Slab::new(&mut os);
        let ty = ObjType::Endpoint;
        let a = QuotaRef(quotas.alloc(Quota::new(limits(ty, 1), 0)).ok().unwrap());
        let b = QuotaRef(quotas.alloc(Quota::new(limits(ty, 5), 0)).ok().unwrap());

        let first = create(&mut quotas, &mut slab, ty, a, 'a').unwrap();
        assert_eq!(slab.get(first).unwrap().owner(), a);
        assert_eq!(
            create(&mut quotas, &mut slab, ty, a, 'x'),
            Err(CreateError::QuotaExceeded)
        );
        // One process hitting its limit doesn't affect another.
        create(&mut quotas, &mut slab, ty, b, 'b').unwrap();
        assert_eq!(destroy(&mut quotas, &mut slab, ty, first), Some('a'));
        assert_eq!(quotas.get(a.0).unwrap().used(ty), 0);
        assert_eq!(quotas.get(b.0).unwrap().used(ty), 1);
        assert_eq!(destroy(&mut quotas, &mut slab, ty, first), None);
        assert_eq!(quotas.get(a.0).unwrap().used(ty), 0, "no double refund");
    }

    #[test]
    fn a_full_slab_leaves_the_quota_untouched() {
        let (mut qs, mut os) = (storage(1), storage(1));
        let mut quotas = Slab::new(&mut qs);
        let mut slab = Slab::new(&mut os);
        let q = QuotaRef(quotas.alloc(Quota::unlimited()).ok().unwrap());
        let ty = ObjType::Reply;
        create(&mut quotas, &mut slab, ty, q, 1).unwrap();
        assert_eq!(
            create(&mut quotas, &mut slab, ty, q, 2),
            Err(CreateError::SlabFull)
        );
        assert_eq!(quotas.get(q.0).unwrap().used(ty), 1);
    }

    #[test]
    fn memory_is_charged_all_or_nothing_and_refunded() {
        let (mut qs, mut os) = (storage(1), storage(4));
        let mut quotas = Slab::new(&mut qs);
        let mut slab = Slab::new(&mut os);
        let ty = ObjType::Thread;
        let q = quotas.alloc(Quota::new(limits(ty, 3), 1).with_pages(10));
        let q = QuotaRef(q.ok().unwrap());
        let big = Charge {
            pages: 8,
            pt_pages: 1,
        };
        let first = create_charged(&mut quotas, &mut slab, ty, q, big, ()).unwrap();
        for charge in [
            Charge {
                pages: 3,
                pt_pages: 0,
            },
            Charge {
                pages: 0,
                pt_pages: 1,
            },
            Charge {
                pages: u32::MAX,
                pt_pages: 0,
            },
        ] {
            assert_eq!(
                create_charged(&mut quotas, &mut slab, ty, q, charge, ()),
                Err(CreateError::QuotaExceeded)
            );
        }
        let used = quotas.get(q.0).unwrap();
        assert_eq!(
            (used.used(ty), used.pages_used(), used.pt_pages_used()),
            (1, 8, 1),
            "a refusal charges nothing"
        );
        destroy(&mut quotas, &mut slab, ty, first);
        assert!(quotas.get(q.0).unwrap().is_unused());
    }

    #[test]
    #[should_panic(expected = "has capabilities")]
    fn destroying_an_object_with_capabilities_is_a_bug() {
        let (mut qs, mut os) = (storage(1), storage(1));
        let mut quotas = Slab::new(&mut qs);
        let mut slab = Slab::new(&mut os);
        let q = QuotaRef(quotas.alloc(Quota::unlimited()).ok().unwrap());
        let r = create(&mut quotas, &mut slab, ObjType::Reply, q, ()).unwrap();
        slab.get_mut(r).unwrap().header.add_cap();
        destroy(&mut quotas, &mut slab, ObjType::Reply, r);
    }

    #[test]
    fn a_quota_in_use_cannot_be_removed() {
        let (mut qs, mut os) = (storage(1), storage(1));
        let mut quotas = Slab::new(&mut qs);
        let mut slab = Slab::new(&mut os);
        let q = QuotaRef(quotas.alloc(Quota::unlimited()).ok().unwrap());
        let ty = ObjType::Thread;
        let t = create(&mut quotas, &mut slab, ty, q, ()).unwrap();
        assert_eq!(remove_quota(&mut quotas, q), Err(RemoveError::InUse));
        destroy(&mut quotas, &mut slab, ty, t);
        assert_eq!(remove_quota(&mut quotas, q), Ok(()));
        assert_eq!(remove_quota(&mut quotas, q), Err(RemoveError::NoSuchQuota));
        assert_eq!(
            create(&mut quotas, &mut slab, ty, q, ()),
            Err(CreateError::NoSuchQuota)
        );
    }
}
