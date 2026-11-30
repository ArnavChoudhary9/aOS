//! The address-space object.

use alloc::sync::Arc;

use crate::arch::x86_64::uspace::UserSpace;

/// A user address space. Its threads hold references of their own, so the
/// memory outlives this object while any of them runs.
pub struct AddrSpace {
    pub space: Arc<UserSpace>,
}
