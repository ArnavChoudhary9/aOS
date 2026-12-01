//! The thread object: what the scheduler knows about a thread. Its saved
//! registers, FPU state and kernel stack are kept by
//! `arch::x86_64::switch`, in the entry with the same slot index, because
//! handling them takes `unsafe`.

use aos_kcore::slab::ObjRef;

/// What a blocked thread is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockReason {
    /// A plain [`wake`](crate::sched::wake). IPC adds its own reasons (2.3).
    #[cfg_attr(not(feature = "test-sched"), allow(dead_code))]
    Event,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadState {
    /// Created through a capability and never started. Phase 2.6 configures
    /// and starts such threads.
    Inactive,
    /// In the run queue.
    Ready,
    Running,
    // The reason is for debugging and, later, `thread_info` (2.6).
    Blocked(#[allow(dead_code)] BlockReason),
    /// Finished, but capabilities to it remain: the object lasts until they
    /// are gone.
    Exited,
}

/// Where a user thread begins.
#[derive(Clone, Copy)]
pub struct UserStart {
    pub rip: u64,
    pub rsp: u64,
    /// Passed in RDI and RSI.
    pub args: [u64; 2],
}

const LINE: usize = 96;

/// What a thread has written with `debug_putc` but not yet ended with a
/// newline. Per thread, so threads can't garble each other's lines.
#[derive(Clone, Copy)]
pub struct LineBuffer {
    bytes: [u8; LINE],
    len: usize,
}

impl LineBuffer {
    pub const fn new() -> Self {
        LineBuffer {
            bytes: [0; LINE],
            len: 0,
        }
    }

    /// Add one byte. Returns a finished line at a newline, or when full.
    /// Anything but printable ASCII becomes `?`, so user output can't forge
    /// kernel lines or control the terminal.
    pub fn push(&mut self, byte: u8) -> Option<LineBuffer> {
        if byte != b'\n' {
            self.bytes[self.len] = if (b' '..=b'~').contains(&byte) {
                byte
            } else {
                b'?'
            };
            self.len += 1;
            if self.len < LINE {
                return None;
            }
        }
        Some(core::mem::replace(self, LineBuffer::new()))
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).expect("only ASCII is stored")
    }
}

pub struct Thread {
    /// For people reading logs.
    pub name: &'static str,
    pub state: ThreadState,
    /// 0–255; higher runs first. 0 is the idle thread's.
    pub priority: u8,
    /// Ticks left in this turn.
    pub timeslice: u8,
    /// `None` for a kernel thread.
    pub user: Option<UserStart>,
    /// Where its system calls look capabilities up. Not a counted reference:
    /// if the table is destroyed, every slot becomes invalid.
    pub captable: Option<ObjRef>,
    /// The list of threads that lost their last capability.
    pub next_doomed: Option<ObjRef>,
    pub line: LineBuffer,
}

impl Thread {
    pub fn new(name: &'static str, priority: u8, state: ThreadState, timeslice: u8) -> Self {
        Thread {
            name,
            state,
            priority,
            timeslice,
            user: None,
            captable: None,
            next_doomed: None,
            line: LineBuffer::new(),
        }
    }
}
