//! The thread object: what the scheduler knows about a thread. Its saved
//! registers, FPU state and kernel stack are kept by
//! `arch::x86_64::switch`, in the entry with the same slot index, because
//! handling them takes `unsafe`.

/// What a blocked thread is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockReason {
    /// A plain [`wake`](crate::sched::wake). IPC adds its own reasons (2.3).
    #[cfg_attr(not(feature = "test-sched"), allow(dead_code))]
    Event,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadState {
    /// In the run queue.
    Ready,
    Running,
    // The reason is for debugging and, later, `thread_info` (2.6).
    Blocked(#[allow(dead_code)] BlockReason),
}

pub struct Thread {
    /// For people reading logs.
    #[allow(dead_code)]
    pub name: &'static str,
    pub state: ThreadState,
    /// 0–255; higher runs first. 0 is the idle thread's.
    pub priority: u8,
    /// Ticks left in this turn.
    pub timeslice: u8,
}

impl Thread {
    pub fn new(name: &'static str, priority: u8, state: ThreadState, timeslice: u8) -> Self {
        Thread {
            name,
            state,
            priority,
            timeslice,
        }
    }
}
