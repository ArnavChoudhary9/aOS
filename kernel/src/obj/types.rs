//! The object types. Most are empty placeholders: the phase that implements
//! each one adds its fields. Growing a type grows its slab, which the
//! compile-time budget check in the parent module catches.

use aos_kcore::quota::QuotaRef;

/// Filled in by phase 1.5.
pub struct Thread;

/// Filled in by phase 1.6.
pub struct AddrSpace;

/// Filled in by phase 2.3.
pub struct Endpoint;

/// Filled in by phase 2.4.
pub struct Notification;

/// A process's capability table, and so the kernel's idea of the process.
/// Slots arrive in phase 2.2.
pub struct CapTable {
    /// Pays for what this process creates.
    // Read from phase 2.2 (`obj_create`).
    #[allow(dead_code)]
    pub quota: QuotaRef,
}

/// Filled in by phase 2.3.
pub struct Reply;

/// Filled in by phase 2.8.
pub struct IrqHandler;

/// Filled in by phase 2.8.
pub struct IoPortRange;
