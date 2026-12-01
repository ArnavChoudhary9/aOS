//! Kernel objects.
//!
//! Each type of object lives in its own fixed-size slab, carved from the
//! kernel pool at boot, and every object is charged to a process's quota.
//! Code refers to an object by [`ObjRef`] (index and generation), never by a
//! pointer kept across calls: after the object is destroyed, the reference
//! simply stops resolving.
//!
//! One lock covers all the slabs and quotas, so there is no lock order to get
//! wrong between "charge the quota" and "take a slot". It is also the
//! capability lock: see [`captable`].
//!
//! # When an object dies
//!
//! An object that capabilities refer to lives until the last one that counts
//! is deleted (`aos-caps` has the rules). Objects the kernel keeps for
//! itself have none, and are destroyed directly with [`destroy`].

mod aspace;
mod captable;
mod selftest;
mod thread;
mod types;

use aos_caps::Object;
use aos_kcore::FRAME_SIZE;
use aos_kcore::quota::{
    self, Charge, CreateError, Header, ObjType, Owned, Quota, QuotaRef, RemoveError,
};
use aos_kcore::slab::{ObjRef, Slab, Slot};

pub use aspace::AddrSpace;
pub use captable::{CapTable, new_cap_table, take_doomed_thread};
pub use selftest::selftest;
pub use thread::{BlockReason, Thread, ThreadState, UserStart};
pub use types::{Endpoint, IoPortRange, IrqHandler, Notification, Reply};

use crate::arch::x86_64::poolmem;
use crate::mem::phys;
use crate::sync::SpinLock;

/// Process quotas that can exist at once, including the kernel's.
const QUOTAS: usize = 512;

/// Threads that can exist at once. The scheduler's tables are this long too.
pub const THREADS: usize = 1024;

/// The most pool memory the slabs may take. The smallest pool is 16 MiB, and
/// the page tables, heap and stacks need the rest.
const BUDGET_BYTES: u64 = 8 << 20;

/// Pool memory for `capacity` slots of `T`, in whole frames.
const fn slab_bytes<T>(capacity: usize) -> u64 {
    (capacity as u64 * size_of::<Slot<T>>() as u64).div_ceil(FRAME_SIZE) * FRAME_SIZE
}

/// A type of kernel object: which slab holds it.
pub trait KernelObject: Sized + 'static {
    const TYPE: ObjType;
    /// The quota slab and this type's slab, borrowed together.
    fn slabs(objects: &mut Objects)
    -> (&mut Slab<'static, Quota>, &mut Slab<'static, Owned<Self>>);
}

/// Declares the slabs. This table is the one place that lists each object
/// type with its capacity.
macro_rules! slabs {
    ($($ty:ident: $field:ident[$capacity:expr],)*) => {
        pub struct Objects {
            quotas: Slab<'static, Quota>,
            $($field: Slab<'static, Owned<$ty>>,)*
            kernel_quota: QuotaRef,
            /// The age the next capability table gets.
            next_table_age: u64,
            /// A list through [`Thread::next_doomed`].
            doomed_threads: Option<ObjRef>,
        }

        $(impl KernelObject for $ty {
            const TYPE: ObjType = ObjType::$ty;
            fn slabs(
                o: &mut Objects,
            ) -> (&mut Slab<'static, Quota>, &mut Slab<'static, Owned<Self>>) {
                (&mut o.quotas, &mut o.$field)
            }
        })*

        const SLAB_BYTES: u64 =
            slab_bytes::<Quota>(QUOTAS) $(+ slab_bytes::<Owned<$ty>>($capacity))*;

        impl Objects {
            fn new() -> Option<Self> {
                let mut quotas = new_slab(QUOTAS)?;
                let kernel_quota = QuotaRef(quotas.alloc(Quota::unlimited()).ok()?);
                Some(Objects {
                    $($field: new_slab($capacity)?,)*
                    quotas,
                    kernel_quota,
                    next_table_age: 0,
                    doomed_threads: None,
                })
            }

            /// (name, capacity) of each object slab.
            fn capacities(&self) -> [(&'static str, u32); ObjType::COUNT] {
                [$((ObjType::$ty.name(), self.$field.capacity()),)*]
            }

            /// The header of the object a capability names.
            fn header_mut(&mut self, object: Object) -> Option<&mut Header> {
                match object.ty {
                    $(ObjType::$ty => {
                        self.$field.get_mut(object.id).map(|o| &mut o.header)
                    })*
                }
            }

            /// Destroy and drop the object a capability named. `false` if it
            /// doesn't exist.
            fn remove(&mut self, object: Object) -> bool {
                match object.ty {
                    $(ObjType::$ty => quota::destroy(
                        &mut self.quotas,
                        &mut self.$field,
                        object.ty,
                        object.id,
                    )
                    .is_some(),)*
                }
            }
        }
    };
}

slabs! {
    Thread: threads[THREADS],
    AddrSpace: address_spaces[512],
    Endpoint: endpoints[4096],
    Notification: notifications[4096],
    CapTable: cap_tables[512],
    Reply: replies[4096],
    IrqHandler: irq_handlers[64],
    IoPortRange: io_port_ranges[128],
}

const _: () = assert!(
    SLAB_BYTES <= BUDGET_BYTES,
    "kernel object slabs exceed their share of the pool: lower a capacity"
);

fn new_slab<T>(capacity: usize) -> Option<Slab<'static, T>> {
    Some(Slab::new(poolmem::pool_slice(capacity, Slot::vacant)?))
}

static OBJECTS: SpinLock<Option<Objects>> = SpinLock::new(None);

fn with_objects<R>(f: impl FnOnce(&mut Objects) -> R) -> R {
    f(OBJECTS.lock().as_mut().expect("obj::init not called"))
}

/// Carve the slabs out of the kernel pool.
///
/// # Panics
/// If called twice, or if the pool can't hold them.
pub fn init() {
    let mut objects = OBJECTS.lock();
    assert!(objects.is_none(), "kernel objects initialized twice");
    let before = phys::free_frame_count();
    let new = Objects::new().expect("kobj: the pool cannot hold the slabs");
    let taken = (before - phys::free_frame_count()) as u64 * FRAME_SIZE;
    assert_eq!(taken, SLAB_BYTES, "kobj: slab size accounting is wrong");

    // One line, built from the table above.
    let capacities = core::fmt::from_fn(|f| {
        for (name, capacity) in new.capacities() {
            write!(f, "{name}={capacity} ")?;
        }
        write!(f, "quota={QUOTAS}")
    });
    let (total, free) = (phys::frame_count(), phys::free_frame_count());
    kinfo!(
        "kobj: slabs {capacities} size={} KiB pool_used={}%",
        SLAB_BYTES / 1024,
        ((total - free) * 100).div_ceil(total)
    );
    *objects = Some(new);
}

/// The kernel's own, unlimited quota.
pub fn kernel_quota() -> QuotaRef {
    with_objects(|o| o.kernel_quota)
}

/// A new quota for a process.
pub fn create_quota(quota: Quota) -> Option<QuotaRef> {
    with_objects(|o| o.quotas.alloc(quota).ok().map(QuotaRef))
}

/// Remove a quota nothing is charged to.
pub fn destroy_quota(r: QuotaRef) -> Result<(), RemoveError> {
    with_objects(|o| quota::remove_quota(&mut o.quotas, r))
}

impl Objects {
    fn create_charged<T: KernelObject>(
        &mut self,
        owner: QuotaRef,
        charge: Charge,
        object: T,
    ) -> Result<ObjRef, CreateError> {
        let (quotas, slab) = T::slabs(self);
        quota::create_charged(quotas, slab, T::TYPE, owner, charge, object)
    }
}

/// Create an object, charged to `owner`.
pub fn create<T: KernelObject>(owner: QuotaRef, object: T) -> Result<ObjRef, CreateError> {
    create_charged(owner, Charge::default(), object)
}

/// [`create`] for an object that takes memory beyond its slot.
pub fn create_charged<T: KernelObject>(
    owner: QuotaRef,
    charge: Charge,
    object: T,
) -> Result<ObjRef, CreateError> {
    with_objects(|o| o.create_charged(owner, charge, object))
}

/// Run `f` on the capability tables, with the capability lock held. `f` must
/// not call back into this module. Afterwards, the caller has the scheduler
/// end any thread that lost its last capability.
pub fn with_caps<R>(f: impl FnOnce(&mut Objects) -> R) -> R {
    with_objects(f)
}

/// How many capabilities count for the object `r` names. 0 if `r` is stale.
pub fn cap_count<T: KernelObject>(r: ObjRef) -> u32 {
    with_objects(|o| T::slabs(o).1.get(r).map_or(0, |owned| owned.header.caps()))
}

/// Destroy an object and refund its owner. `None` if `r` is stale.
///
/// # Panics
/// If capabilities still count for it: deleting them is how it dies.
pub fn destroy<T: KernelObject>(r: ObjRef) -> Option<T> {
    with_objects(|o| {
        let (quotas, slab) = T::slabs(o);
        quota::destroy(quotas, slab, T::TYPE, r)
    })
}

/// Run `f` on the object `r` names, with the object lock held. `None` if `r`
/// is stale. `f` must not call back into this module.
pub fn with<T: KernelObject, R>(r: ObjRef, f: impl FnOnce(&mut T) -> R) -> Option<R> {
    with_objects(|o| T::slabs(o).1.get_mut(r).map(|owned| f(&mut owned.object)))
}
