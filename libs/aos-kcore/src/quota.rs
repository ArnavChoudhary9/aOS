//! Per-process limits on kernel memory.
//!
//! Every kernel object is charged to a [`Quota`] when it is created and
//! refunded when it is destroyed. The quota records live in a slab of their
//! own, and each object remembers which one paid for it ([`Owned`]), so a
//! refund can't go to the wrong process. [`create`] and [`destroy`] are the
//! only places where objects and charges change together.

use crate::slab::{ObjRef, Slab};

/// The kinds of kernel object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjType {
    Thread,
    AddrSpace,
    Endpoint,
    Notification,
    CapTable,
    Reply,
    IrqHandler,
    IoPortRange,
}

impl ObjType {
    pub const COUNT: usize = 8;

    pub const ALL: [ObjType; Self::COUNT] = [
        ObjType::Thread,
        ObjType::AddrSpace,
        ObjType::Endpoint,
        ObjType::Notification,
        ObjType::CapTable,
        ObjType::Reply,
        ObjType::IrqHandler,
        ObjType::IoPortRange,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            ObjType::Thread => "thread",
            ObjType::AddrSpace => "aspace",
            ObjType::Endpoint => "endpoint",
            ObjType::Notification => "notification",
            ObjType::CapTable => "captable",
            ObjType::Reply => "reply",
            ObjType::IrqHandler => "irqhandler",
            ObjType::IoPortRange => "ioportrange",
        }
    }
}

/// How much one process may use, and how much it does.
#[derive(Debug)]
pub struct Quota {
    limits: [u32; ObjType::COUNT],
    used: [u32; ObjType::COUNT],
    pt_limit: u32,
    pt_used: u32,
}

impl Quota {
    /// A quota with these limits on each object type (indexed by `ObjType`)
    /// and on page-table pages.
    pub const fn new(limits: [u32; ObjType::COUNT], pt_pages: u32) -> Self {
        Quota {
            limits,
            used: [0; ObjType::COUNT],
            pt_limit: pt_pages,
            pt_used: 0,
        }
    }

    /// The kernel's own quota. Slab capacities and the pool still apply.
    pub const fn unlimited() -> Self {
        Self::new([u32::MAX; ObjType::COUNT], u32::MAX)
    }

    pub fn used(&self, ty: ObjType) -> u32 {
        self.used[ty as usize]
    }

    pub fn pt_pages_used(&self) -> u32 {
        self.pt_used
    }

    pub fn is_unused(&self) -> bool {
        self.pt_used == 0 && self.used.iter().all(|&n| n == 0)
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuotaExceeded;

/// Names a [`Quota`] in the quota slab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuotaRef(pub ObjRef);

/// An object together with the quota that paid for it.
pub struct Owned<T> {
    owner: QuotaRef,
    pub object: T,
}

impl<T> Owned<T> {
    pub fn owner(&self) -> QuotaRef {
        self.owner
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
}

/// Charge `owner` and put `object` in `slab`. On failure nothing changes.
pub fn create<T>(
    quotas: &mut Slab<'_, Quota>,
    slab: &mut Slab<'_, Owned<T>>,
    ty: ObjType,
    owner: QuotaRef,
    object: T,
) -> Result<ObjRef, CreateError> {
    let quota = quotas.get_mut(owner.0).ok_or(CreateError::NoSuchQuota)?;
    quota.charge(ty).map_err(|_| CreateError::QuotaExceeded)?;
    slab.alloc(Owned { owner, object }).map_err(|_| {
        quota.refund(ty);
        CreateError::SlabFull
    })
}

/// Remove the object `r` names and refund its owner. `None` if `r` is stale.
///
/// # Panics
/// If the owner's quota no longer exists, which [`remove_quota`] prevents.
pub fn destroy<T>(
    quotas: &mut Slab<'_, Quota>,
    slab: &mut Slab<'_, Owned<T>>,
    ty: ObjType,
    r: ObjRef,
) -> Option<T> {
    let Owned { owner, object } = slab.free(r)?;
    quotas
        .get_mut(owner.0)
        .expect("a quota outlives its objects")
        .refund(ty);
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
    fn all_lists_every_type_in_index_order() {
        for (i, ty) in ObjType::ALL.iter().enumerate() {
            assert_eq!(*ty as usize, i);
        }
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
