//! The kernel's spinlock.
//!
//! [`SpinLock`] disables interrupts for as long as it is held. Otherwise an
//! interrupt handler that takes the same lock on the same CPU would spin
//! forever, waiting for code it has itself interrupted. All shared kernel
//! data lives behind this type, which keeps the kernel ready for SMP.

use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU32, Ordering};

use spin::mutex::{SpinMutex, SpinMutexGuard};

use crate::arch::x86_64::cpu;

/// Spinlocks held on this CPU (there is only one so far).
static HELD: AtomicU32 = AtomicU32::new(0);

/// How many spinlocks this CPU holds. A context switch requires none.
pub fn locks_held() -> u32 {
    HELD.load(Ordering::Relaxed)
}

/// Counts one held lock for as long as it exists.
struct Counted;

impl Counted {
    fn new() -> Self {
        HELD.fetch_add(1, Ordering::Relaxed);
        Counted
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        HELD.fetch_sub(1, Ordering::Relaxed);
    }
}

pub struct SpinLock<T> {
    inner: SpinMutex<T>,
}

impl<T> SpinLock<T> {
    pub const fn new(value: T) -> Self {
        Self {
            inner: SpinMutex::new(value),
        }
    }

    /// Disable interrupts, then spin until the lock is free.
    pub fn lock(&self) -> SpinLockGuard<'_, T> {
        let interrupts = InterruptsOff::new();
        SpinLockGuard {
            guard: self.inner.lock(),
            _counted: Counted::new(),
            _interrupts: interrupts,
        }
    }

    /// Like [`lock`](Self::lock), but gives up if the lock is taken.
    pub fn try_lock(&self) -> Option<SpinLockGuard<'_, T>> {
        let interrupts = InterruptsOff::new();
        let guard = self.inner.try_lock()?;
        Some(SpinLockGuard {
            guard,
            _counted: Counted::new(),
            _interrupts: interrupts,
        })
    }
}

/// Interrupts stay disabled while this exists; dropping it restores the
/// previous state, so nested uses work. A thread that switches away while
/// holding one gets its own state back when it resumes.
pub struct InterruptsOff {
    were_enabled: bool,
}

impl InterruptsOff {
    pub fn new() -> Self {
        Self {
            were_enabled: cpu::disable_interrupts(),
        }
    }
}

impl Drop for InterruptsOff {
    fn drop(&mut self) {
        cpu::restore_interrupts(self.were_enabled);
    }
}

pub struct SpinLockGuard<'a, T> {
    // Field order matters: fields drop in declaration order, so the lock is
    // released *before* interrupts come back on.
    guard: SpinMutexGuard<'a, T>,
    _counted: Counted,
    _interrupts: InterruptsOff,
}

impl<T> Deref for SpinLockGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T> DerefMut for SpinLockGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}
