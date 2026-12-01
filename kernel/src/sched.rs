//! The scheduler: preemptive, fixed priorities, round-robin within each.
//!
//! The highest-priority ready thread runs. Threads of equal priority take
//! turns of [`TIMESLICE_TICKS`]. The code that booted the kernel is the
//! **idle thread**, at priority 0, so there is always something to run.
//!
//! # Lock discipline
//!
//! - The scheduler lock may be taken before the kernel-object lock, never
//!   after it: don't call in here from inside `obj::with`.
//! - **No lock is held across a context switch.** The next thread would
//!   inherit it, and deadlock the moment it asked for it. So a switch is
//!   decided with the scheduler lock held, and made after releasing it.
//!   [`switch::switch`] checks this.
//! - Interrupts stay **off** from the decision to the switch. With one CPU
//!   that is what keeps the decision true until it is carried out. (SMP will
//!   need more.)
//!
//! # A thread's end
//!
//! A thread ends by [`exit`]ing, or when the last capability to it is deleted
//! ([`reap_doomed`]). One that exits while capabilities remain stays as an
//! [`Exited`](ThreadState::Exited) object until they are gone.
//!
//! # When preemption happens
//!
//! A timer tick or a wake-up only records that a switch is due. It happens on
//! the way out of the interrupt ([`preempt_point`]), or, for a wake-up from
//! thread code with interrupts on, before [`wake`] returns.

use alloc::sync::Arc;
use core::fmt;
use core::sync::atomic::Ordering;

use aos_kcore::quota::{Charge, CreateError, QuotaRef};
use aos_kcore::runqueue::RunQueue;
use aos_kcore::slab::ObjRef;

use crate::arch::x86_64::uspace::UserSpace;
use crate::arch::x86_64::{cpu, percpu::percpu, switch, syscall};
use crate::obj::{self, AddrSpace, BlockReason, CapTable, Thread, ThreadState, UserStart};
use crate::sync::{InterruptsOff, SpinLock};

/// A turn is five 10 ms ticks.
const TIMESLICE_TICKS: u8 = 5;
/// Only the idle thread runs at this priority.
const IDLE_PRIORITY: u8 = 0;

/// Why the scheduler is being asked to pick a thread.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Why {
    /// The turn is over, or given up: equals may run.
    Yield,
    /// Something more important became ready.
    Preempt,
    /// The current thread has to wait.
    Block(BlockReason),
    /// The current thread is finished.
    Exit,
}

struct Scheduler {
    ready: RunQueue<{ obj::THREADS }>,
    /// `None` until [`init`].
    current: Option<ObjRef>,
    idle: Option<ObjRef>,
    /// A switch that is due.
    pending: Option<Why>,
    /// Threads that exist, including idle.
    threads: usize,
}

static SCHEDULER: SpinLock<Scheduler> = SpinLock::new(Scheduler {
    ready: RunQueue::new(),
    current: None,
    idle: None,
    pending: None,
    threads: 0,
});

/// Run `f` on a thread the scheduler knows to be alive.
fn thread<R>(r: ObjRef, f: impl FnOnce(&mut Thread) -> R) -> R {
    obj::with(r, f).expect("sched: a scheduled thread no longer exists")
}

impl Scheduler {
    fn priority_of(&self, r: ObjRef) -> u8 {
        thread(r, |t| t.priority)
    }

    fn make_ready(&mut self, r: ObjRef, at_front: bool) {
        let priority = thread(r, |t| {
            t.state = ThreadState::Ready;
            t.priority
        });
        let queued = if at_front {
            self.ready.push_front(r, priority)
        } else {
            self.ready.push_back(r, priority)
        };
        queued.expect("sched: a thread is queued twice");
    }

    /// Note that a switch is due. A finished turn also covers a preemption,
    /// so it is not downgraded to one.
    fn request(&mut self, why: Why) {
        if self.pending != Some(Why::Yield) {
            self.pending = Some(why);
        }
    }

    /// Decide what runs next and update everyone's state. `Some` if the CPU
    /// has to switch.
    fn pick(&mut self, why: Why) -> Option<ObjRef> {
        let current = self.current?;
        self.pending = None;
        let priority = self.priority_of(current);
        let waiting = self.ready.highest();
        let stays = match why {
            Why::Yield => waiting.is_none_or(|p| p < priority),
            Why::Preempt => waiting.is_none_or(|p| p <= priority),
            Why::Block(_) | Why::Exit => false,
        };
        if stays {
            if why == Why::Yield {
                thread(current, |t| t.timeslice = TIMESLICE_TICKS);
            }
            return None;
        }

        match why {
            Why::Yield => {
                thread(current, |t| t.timeslice = TIMESLICE_TICKS);
                self.make_ready(current, false);
            }
            // It keeps its place and the rest of its turn.
            Why::Preempt => self.make_ready(current, true),
            Why::Block(reason) => thread(current, |t| t.state = ThreadState::Blocked(reason)),
            // Freeing the object while still running on its stack is safe:
            // with interrupts off, nothing can reuse the slot before the
            // switch, and the stack stays with the slot.
            Why::Exit => {
                if obj::cap_count::<Thread>(current) > 0 {
                    thread(current, |t| t.state = ThreadState::Exited);
                } else {
                    obj::destroy::<Thread>(current).expect("sched: exiting twice");
                }
                self.threads -= 1;
            }
        }
        let (next, _) = self
            .ready
            .pop_highest()
            .expect("sched: the idle thread is always ready or running");
        thread(next, |t| t.state = ThreadState::Running);
        self.current = Some(next);
        Some(next)
    }
}

/// Pick and switch. Interrupts must be off.
fn reschedule(why: Why) {
    let next = SCHEDULER.lock().pick(why);
    // The lock is released here, before the switch.
    if let Some(next) = next {
        percpu()
            .current_thread
            .store(next.to_bits(), Ordering::Relaxed);
        switch::switch(next.index() as usize);
    }
}

/// Make the running code the idle thread. Call once, after interrupts are
/// set up.
pub fn init() {
    let idle = obj::create(
        obj::kernel_quota(),
        Thread::new("idle", IDLE_PRIORITY, ThreadState::Running, TIMESLICE_TICKS),
    )
    .expect("sched: no slot for the idle thread");
    switch::init(obj::THREADS);
    switch::adopt_current(idle.index() as usize);
    {
        let mut scheduler = SCHEDULER.lock();
        scheduler.current = Some(idle);
        scheduler.idle = Some(idle);
        scheduler.threads = 1;
    }
    percpu()
        .current_thread
        .store(idle.to_bits(), Ordering::Relaxed);
    kinfo!(
        "sched: ready, {} ms turns; this is the idle thread",
        u64::from(TIMESLICE_TICKS) * 1000 / crate::time::TICKS_PER_SECOND
    );
}

/// Start a kernel thread running `entry(arg)`; it ends when `entry` returns.
/// If its priority is higher than the caller's, and interrupts are on, it
/// runs before this returns.
///
/// # Panics
/// On priority 0, which belongs to the idle thread.
#[cfg_attr(not(feature = "test-sched"), allow(dead_code))]
pub fn spawn(
    name: &'static str,
    priority: u8,
    entry: extern "C" fn(u64),
    arg: u64,
) -> Result<ObjRef, CreateError> {
    let thread = Thread::new(name, priority, ThreadState::Ready, TIMESLICE_TICKS);
    start(thread, entry, arg, None)
}

/// Start a thread that runs user code in the address space `space` names,
/// beginning as `at` describes.
///
/// # Panics
/// As [`spawn`], or if `space` is stale.
pub fn spawn_user(
    name: &'static str,
    priority: u8,
    space: ObjRef,
    at: UserStart,
) -> Result<ObjRef, CreateError> {
    let space: Arc<UserSpace> = obj::with(space, |a: &mut AddrSpace| a.space.clone())
        .expect("sched: no such address space");
    let mut thread = Thread::new(name, priority, ThreadState::Ready, TIMESLICE_TICKS);
    thread.user = Some(at);
    start(thread, first_user_entry, 0, Some(space))
}

/// A user thread's life in the kernel before it leaves for user mode.
extern "C" fn first_user_entry(_: u64) {
    let current = SCHEDULER.lock().current.expect("sched: not initialized");
    let at = thread(current, |t| t.user).expect("sched: not a user thread");
    syscall::enter_user(at.rip, at.rsp, at.args)
}

fn start(
    thread: Thread,
    entry: extern "C" fn(u64),
    arg: u64,
    space: Option<Arc<UserSpace>>,
) -> Result<ObjRef, CreateError> {
    let priority = thread.priority;
    assert!(priority > IDLE_PRIORITY, "priority 0 is the idle thread's");
    let new = {
        // Until it is queued, nobody else may see the new thread.
        let _interrupts = InterruptsOff::new();
        let new = create_with_stack(obj::kernel_quota(), thread)?;
        switch::prepare(new.index() as usize, entry, arg, space);
        let mut scheduler = SCHEDULER.lock();
        scheduler.make_ready(new, false);
        scheduler.threads += 1;
        let current = scheduler.current.expect("sched: spawn before init");
        if priority > scheduler.priority_of(current) {
            scheduler.request(Why::Preempt);
        }
        new
    };
    preempt_if_interruptible();
    Ok(new)
}

/// Create the thread object and make sure its slot has a stack, both charged
/// to `owner`. Interrupts must be off, so nobody sees it half made.
fn create_with_stack(owner: QuotaRef, thread: Thread) -> Result<ObjRef, CreateError> {
    // The stack is charged to whoever has a thread in the slot, though it
    // stays with the slot afterwards.
    let charge = Charge {
        pages: switch::STACK_PAGES as u32,
        pt_pages: 0,
    };
    let new = obj::create_charged(owner, charge, thread)?;
    if !switch::reserve_stack(new.index() as usize) {
        obj::destroy::<Thread>(new).expect("sched: created just now");
        return Err(CreateError::OutOfMemory);
    }
    Ok(new)
}

/// A thread that isn't started, charged to `owner`: what `obj_create` makes.
pub fn create_inactive(owner: QuotaRef) -> Result<ObjRef, CreateError> {
    let _interrupts = InterruptsOff::new();
    create_with_stack(
        owner,
        Thread::new("thread", 1, ThreadState::Inactive, TIMESLICE_TICKS),
    )
}

/// End every thread that has lost its last capability. If the running one
/// has, this doesn't return. Call with no lock held, after deleting
/// capabilities, with interrupts off since before the deletion.
pub fn reap_doomed() {
    assert!(!cpu::interrupts_enabled(), "sched: reaping unprotected");
    let mut ends_here = false;
    while let Some(doomed) = obj::take_doomed_thread() {
        if doomed.to_bits() == current_bits() {
            ends_here = true;
        } else {
            kill(doomed);
        }
    }
    if ends_here {
        kinfo!(
            "sched: {} deleted the last capability to itself",
            current_description()
        );
        exit();
    }
}

/// Destroy a thread that isn't running, wherever it is.
///
/// Its kernel stack is abandoned, and nothing on it is dropped. So **a thread
/// must own nothing there while it can be preempted or blocked**: a reference
/// or an allocation would leak. Capability calls can't be preempted, and
/// nothing else holds such a thing across a switch.
fn kill(target: ObjRef) {
    {
        let mut scheduler = SCHEDULER.lock();
        match thread(target, |t| t.state) {
            ThreadState::Ready => {
                assert!(scheduler.ready.remove(target), "sched: ready, not queued");
                scheduler.threads -= 1;
            }
            // Phase 2.3 also has to take it out of what it is blocked on.
            ThreadState::Blocked(_) => scheduler.threads -= 1,
            ThreadState::Inactive | ThreadState::Exited => {}
            ThreadState::Running => unreachable!("sched: killing the running thread"),
        }
        obj::destroy::<Thread>(target).expect("sched: killing a missing thread");
    }
    switch::discard(target.index() as usize);
}

/// The running thread's capability table. `None` if it has none, or the one
/// it had is destroyed.
pub fn current_captable() -> Option<ObjRef> {
    let current = SCHEDULER.lock().current.expect("sched: not initialized");
    thread(current, |t| t.captable).filter(|&t| obj::with(t, |_: &mut CapTable| ()).is_some())
}

/// The running thread, as `ObjRef::to_bits`.
pub fn current_bits() -> u64 {
    percpu().current_thread.load(Ordering::Relaxed)
}

/// Names the running thread in messages: its name and slot.
pub fn current_description() -> impl fmt::Display {
    let current = SCHEDULER.lock().current.expect("sched: not initialized");
    let name = thread(current, |t| t.name);
    fmt::from_fn(move |f| write!(f, "{}#{}", name, current.index()))
}

/// Add to the running thread's debug output, logging each finished line.
pub fn console_write(bytes: &[u8]) {
    let current = SCHEDULER.lock().current.expect("sched: not initialized");
    for &byte in bytes {
        // The object lock is released before logging.
        if let Some(line) = thread(current, |t| t.line.push(byte)) {
            kinfo!("user: {}", line.as_str());
        }
    }
}

/// Let another thread of the same or higher priority run.
pub fn yield_now() {
    let _interrupts = InterruptsOff::new();
    reschedule(Why::Yield);
}

/// Wait until [`wake`] is called for this thread.
///
/// To avoid missing a wake-up that arrives between checking a condition and
/// blocking, hold an [`InterruptsOff`] across both.
///
/// # Panics
/// If the idle thread calls it, or a lock is held.
#[cfg_attr(not(feature = "test-sched"), allow(dead_code))]
pub fn block(reason: BlockReason) {
    let _interrupts = InterruptsOff::new();
    {
        let scheduler = SCHEDULER.lock();
        assert!(
            scheduler.current != scheduler.idle,
            "the idle thread can't block"
        );
    }
    reschedule(Why::Block(reason));
}

/// Make a blocked thread ready. `false` if `target` isn't blocked, or no
/// longer exists.
#[cfg_attr(not(feature = "test-sched"), allow(dead_code))]
pub fn wake(target: ObjRef) -> bool {
    let woken = {
        let mut scheduler = SCHEDULER.lock();
        let blocked = obj::with(target, |t: &mut Thread| {
            matches!(t.state, ThreadState::Blocked(_)).then_some(t.priority)
        })
        .flatten();
        if let Some(priority) = blocked {
            thread(target, |t| t.timeslice = TIMESLICE_TICKS);
            scheduler.make_ready(target, false);
            let current = scheduler.current.expect("sched: wake before init");
            if priority > scheduler.priority_of(current) {
                scheduler.request(Why::Preempt);
            }
        }
        blocked.is_some()
    };
    preempt_if_interruptible();
    woken
}

/// How many threads can still run, the idle thread included. Inactive and
/// exited ones don't count.
pub fn thread_count() -> usize {
    SCHEDULER.lock().threads
}

/// If thread code has interrupts on (so it holds no lock), switch now rather
/// than at the next interrupt.
fn preempt_if_interruptible() {
    if cpu::interrupts_enabled() {
        let _interrupts = InterruptsOff::new();
        preempt_point();
    }
}

/// Carry out a switch that is due. Called with interrupts off, on the way out
/// of an interrupt that arrived while they were on, so no lock is held.
pub fn preempt_point() {
    let due = SCHEDULER.lock().pending.take();
    if let Some(why) = due {
        reschedule(why);
    }
}

/// The timer's part: count down the current thread's turn.
pub fn on_tick() {
    let mut scheduler = SCHEDULER.lock();
    let Some(current) = scheduler.current else {
        return;
    };
    // The idle thread has no turns: anything ready preempts it.
    if Some(current) == scheduler.idle {
        return;
    }
    let over = thread(current, |t| {
        t.timeslice = t.timeslice.saturating_sub(1);
        t.timeslice == 0
    });
    if over {
        scheduler.request(Why::Yield);
    }
}

/// The first Rust code of every spawned thread.
pub fn run_thread(entry: extern "C" fn(u64), arg: u64) -> ! {
    entry(arg);
    exit()
}

/// End the current thread.
pub fn exit() -> ! {
    let _interrupts = InterruptsOff::new();
    // While this thread still exists: if it was the last in its address
    // space, that frees the space.
    switch::release_space();
    reschedule(Why::Exit);
    unreachable!("an exited thread ran again");
}
