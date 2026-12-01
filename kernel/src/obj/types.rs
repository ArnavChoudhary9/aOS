//! The object types not yet in use. They are empty placeholders: the phase that implements
//! each one adds its fields. Growing a type grows its slab, which the
//! compile-time budget check in the parent module catches.

/// Filled in by phase 2.3.
pub struct Endpoint;

/// Filled in by phase 2.4.
pub struct Notification;

/// Filled in by phase 2.3.
pub struct Reply;

/// Filled in by phase 2.8.
pub struct IrqHandler;

/// Filled in by phase 2.8.
pub struct IoPortRange;
