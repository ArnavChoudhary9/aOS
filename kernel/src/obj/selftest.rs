//! Boot self-check of the object slabs and quotas, on the live ones.

use alloc::vec::Vec;

use aos_kcore::quota::{CreateError, ObjType, Quota, RemoveError};

use super::{
    CapTable, Endpoint, create, create_quota, destroy, destroy_quota, kernel_quota, new_cap_table,
    with,
};

/// Fill the endpoint slab, empty it and refill it; check that references
/// from the first round are dead, and that a quota stops its process (and
/// only its process).
///
/// # Panics
/// If anything behaves differently.
pub fn selftest() {
    let kernel = kernel_quota();

    let mut first = Vec::new();
    let full = loop {
        match create(kernel, Endpoint) {
            Ok(r) => first.push(r),
            Err(e) => break e,
        }
    };
    assert_eq!(full, CreateError::SlabFull, "selftest: endpoint slab");
    let capacity = first.len();
    assert!(capacity > 0, "selftest: no endpoint slots");
    for &r in &first {
        assert!(destroy::<Endpoint>(r).is_some(), "selftest: lost endpoint");
    }

    let second: Vec<_> = (0..capacity)
        .map(|_| create(kernel, Endpoint).expect("selftest: slots not returned"))
        .collect();
    for &stale in &first {
        assert!(
            with(stale, |_: &mut Endpoint| ()).is_none(),
            "selftest: stale reference resolved"
        );
        assert!(
            destroy::<Endpoint>(stale).is_none(),
            "selftest: stale reference destroyed something"
        );
    }
    for r in second {
        assert!(destroy::<Endpoint>(r).is_some(), "selftest: lost endpoint");
    }

    // A process allowed two endpoints and one capability table.
    let mut limits = [0; ObjType::COUNT];
    limits[ObjType::Endpoint as usize] = 2;
    limits[ObjType::CapTable as usize] = 1;
    let quota = Quota::new(limits, 0).with_pages(1);
    let process = create_quota(quota).expect("selftest: no quota slot");
    let table = new_cap_table(process, process, 1).expect("selftest: captable");
    let a = create(process, Endpoint).expect("selftest: first endpoint");
    let b = create(process, Endpoint).expect("selftest: second endpoint");
    assert_eq!(
        create(process, Endpoint),
        Err(CreateError::QuotaExceeded),
        "selftest: quota not enforced"
    );
    let other = create(kernel, Endpoint).expect("selftest: quota leaked to others");
    assert_eq!(
        destroy_quota(process),
        Err(RemoveError::InUse),
        "selftest: removed a quota in use"
    );
    for r in [a, b, other] {
        assert!(destroy::<Endpoint>(r).is_some(), "selftest: lost endpoint");
    }
    assert!(destroy::<CapTable>(table).is_some(), "selftest: captable");
    destroy_quota(process).expect("selftest: refunds incomplete");

    kinfo!("kobj: selftest ok ({capacity} endpoints filled twice, quota enforced)");
}
