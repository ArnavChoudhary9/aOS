//! Context switching.
//!
//! A **context** is what the CPU needs to continue a thread where it left
//! off: its kernel stack (with the callee-saved registers on top), the stack
//! pointer, and the floating-point/SSE state. This module keeps one per
//! thread slot and offers a switch that safe code can't misuse:
//!
//! - a context is **empty**, **suspended** or **current**; only a suspended
//!   one can be switched to, and exactly one is current. So no saved state is
//!   ever resumed twice, or while it is running;
//! - a context becomes suspended only by being prepared afresh, or by being
//!   switched away from, which saves it;
//! - switching requires interrupts off and no lock held;
//! - a context that runs user code holds an `Arc` to its address space, so
//!   the page tables in CR3 can't be freed under it.
//!
//! What remains the scheduler's job is *which* thread to run.

use alloc::sync::Arc;
use core::arch::{asm, naked_asm};
use core::sync::atomic::{AtomicU64, Ordering};

use super::kspace::{self, KernelStack};
use super::percpu::percpu;
use super::uspace::UserSpace;
use super::{cpu, init, interrupts, poolmem};
use crate::sync::{self, InterruptsOff, SpinLock};

/// Each thread's kernel stack: 16 KiB, with a guard page below.
pub const STACK_PAGES: u64 = 4;

const CR0_MP: u64 = 1 << 1;
const CR0_EM: u64 = 1 << 2;
const CR0_TS: u64 = 1 << 3;
const CR4_OSFXSR: u64 = 1 << 9;
const CR4_OSXMMEXCPT: u64 = 1 << 10;

/// The 512-byte `fxsave` image.
#[derive(Clone, Copy)]
#[repr(C, align(16))]
struct FxArea([u8; 512]);

impl FxArea {
    /// The state a new thread starts in: every register zero, the x87 unit
    /// and SSE in their power-on modes (all exceptions masked). Built here,
    /// not captured with `fxsave`, so nothing left in the registers by
    /// someone else can leak into a thread.
    const CLEAN: FxArea = {
        let mut image = [0; 512];
        // x87 control word 0x037F, at offset 0.
        image[0] = 0x7F;
        image[1] = 0x03;
        // MXCSR 0x1F80, at offset 24.
        image[24] = 0x80;
        image[25] = 0x1F;
        FxArea(image)
    };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Empty,
    Suspended,
    Current,
}

struct Context {
    state: State,
    /// Saved stack pointer, while suspended.
    rsp: u64,
    /// Mapped the first time the slot is used, then reused by every later
    /// thread in it.
    stack: Option<KernelStack>,
    /// `None` for a thread that stays in the kernel.
    space: Option<Arc<UserSpace>>,
    fx: FxArea,
}

impl Context {
    fn empty() -> Self {
        Context {
            state: State::Empty,
            rsp: 0,
            stack: None,
            space: None,
            fx: FxArea::CLEAN,
        }
    }
}

struct Table {
    contexts: &'static mut [Context],
    current: Option<usize>,
}

static TABLE: SpinLock<Option<Table>> = SpinLock::new(None);
/// Context switches since boot.
static SWITCHES: AtomicU64 = AtomicU64::new(0);

fn with_table<R>(f: impl FnOnce(&mut Table) -> R) -> R {
    f(TABLE.lock().as_mut().expect("switch::init not called"))
}

/// Turn on SSE for user code, and make room for `slots` contexts.
///
/// # Panics
/// If called twice, before interrupts are set up, or without pool memory.
pub fn init(slots: usize) {
    // New threads start with interrupts on, so the controllers must be ready.
    assert!(interrupts::started(), "switch::init before interrupts");
    let mut table = TABLE.lock();
    assert!(table.is_none(), "switch::init called twice");
    // SAFETY: enables SSE and makes `fxsave` cover it. The kernel is built
    // without floating point, so its own code is unaffected.
    unsafe {
        cpu::write_cr0((cpu::read_cr0() | CR0_MP) & !(CR0_EM | CR0_TS));
        cpu::write_cr4(cpu::read_cr4() | CR4_OSFXSR | CR4_OSXMMEXCPT);
        // Don't let the boot code's leftovers become the first thread's.
        asm!("fxrstor64 [{}]", in(reg) &FxArea::CLEAN, options(nostack));
    }
    *table = Some(Table {
        contexts: poolmem::pool_slice(slots, Context::empty)
            .expect("switch: no pool memory for contexts"),
        current: None,
    });
}

/// Declare that the code now running is the thread in `slot`. Its registers
/// are saved there at the first switch away.
///
/// # Panics
/// If some context is already current.
pub fn adopt_current(slot: usize) {
    with_table(|t| {
        assert!(t.current.is_none(), "a context is already current");
        t.contexts[slot].state = State::Current;
        t.current = Some(slot);
    });
}

/// Give `slot` a stack, if it has none yet. It keeps it for every later
/// thread in the slot. `false` if the pool can't supply one.
pub fn reserve_stack(slot: usize) -> bool {
    if with_table(|t| t.contexts[slot].stack.is_some()) {
        return true;
    }
    // Mapping a stack takes other locks, so do it outside the table's.
    let Some(stack) = kspace::try_new_stack(STACK_PAGES) else {
        return false;
    };
    with_table(|t| t.contexts[slot].stack = Some(stack));
    true
}

/// Forget what `slot` was going to do, releasing its address space. It will
/// never run again.
///
/// # Panics
/// If `slot` is the one running.
pub fn discard(slot: usize) {
    let space = with_table(|t| {
        let context = &mut t.contexts[slot];
        assert!(
            context.state != State::Current,
            "discarding the running context"
        );
        context.state = State::Empty;
        context.space.take()
    });
    // Dropping the last reference frees memory, which takes other locks.
    drop(space);
}

/// Set up `slot` so that the first switch to it calls `entry(arg)` on the
/// slot's own stack, with interrupts enabled, in the address space `space`.
/// Whatever the slot held before is discarded and will never run again.
///
/// # Panics
/// If `slot` is the one running, or has no stack: see [`reserve_stack`].
pub fn prepare(slot: usize, entry: extern "C" fn(u64), arg: u64, space: Option<Arc<UserSpace>>) {
    // The stack leaves the table while it is written to.
    let stack = with_table(|t| {
        assert!(
            t.contexts[slot].state != State::Current,
            "preparing the running context"
        );
        t.contexts[slot].state = State::Empty;
        t.contexts[slot].stack.take()
    });
    let stack = stack.expect("preparing a context with no stack");
    // What `switch_to` pops, lowest address first, ending in its `ret`. One
    // word of padding sits above.
    let frame: [u64; 8] = [
        0,                                             // r15
        0,                                             // r14
        arg,                                           // r13
        entry as usize as u64,                         // r12
        0,                                             // rbx
        0,                                             // rbp
        trampoline as extern "C" fn() as usize as u64, // return address
        0,
    ];
    let rsp = stack.top() - size_of_val(&frame) as u64;
    // SAFETY: the top of a mapped stack that no code is running on: the slot
    // was not current, and is `Empty` while the table lock is released.
    unsafe { (rsp as *mut [u64; 8]).write(frame) };
    let previous = with_table(|t| {
        let context = &mut t.contexts[slot];
        context.rsp = rsp;
        context.stack = Some(stack);
        context.fx = FxArea::CLEAN;
        context.state = State::Suspended;
        core::mem::replace(&mut context.space, space)
    });
    // Dropping the last reference frees memory, which takes other locks.
    drop(previous);
}

/// Give up the running thread's address space, moving to the kernel's own
/// tables first. If this was the last reference, the space is freed.
pub fn release_space() {
    let space = {
        let _interrupts = InterruptsOff::new();
        let space = with_table(|t| {
            let current = t.current.expect("release_space before adopt_current");
            t.contexts[current].space.take()
        });
        // The context no longer has one, so no later switch brings it back.
        load_space(None);
        space
    };
    drop(space);
}

/// Make `space` (or just the kernel) the one the CPU translates with.
fn load_space(space: Option<&UserSpace>) {
    let root = space.map_or_else(|| kspace::tables().root(), UserSpace::root);
    if cpu::read_cr3() != root {
        // SAFETY: every address space maps the kernel identically, so the
        // running code, stack and data stay where they are. A user space is
        // kept alive by the context that is about to run on it.
        unsafe { cpu::write_cr3(root) };
    }
}

/// Suspend the current context and continue the one in slot `to`. Returns
/// when something switches back.
///
/// # Panics
/// If interrupts are on, a lock is held, or `to` is not suspended.
pub fn switch(to: usize) {
    assert!(!cpu::interrupts_enabled(), "switch with interrupts on");
    assert_eq!(sync::locks_held(), 0, "switch with a lock held");
    let (previous, next, stack_top, root) = with_table(|t| {
        let from = t.current.expect("switch before adopt_current");
        let state = t.contexts[to].state;
        assert!(
            state == State::Suspended,
            "switch to slot {to}, which is {state:?}"
        );
        t.contexts[from].state = State::Suspended;
        t.contexts[to].state = State::Current;
        t.current = Some(to);
        // 0 for the boot context, which never enters user mode.
        let stack_top = t.contexts[to].stack.as_ref().map_or(0, KernelStack::top);
        let root = t.contexts[to].space.clone();
        let base = t.contexts.as_mut_ptr();
        // SAFETY: both indices were bounds-checked above.
        unsafe { (base.add(from), base.add(to), stack_top, root) }
    });
    // The kernel half is the same everywhere, so this can happen before the
    // stacks change over. `to`'s own reference keeps the space alive.
    load_space(root.as_deref());
    drop(root);
    SWITCHES.fetch_add(1, Ordering::Relaxed);
    // Where the CPU goes when it next enters from user mode (phase 1.6).
    init::set_kernel_stack(stack_top);
    percpu()
        .kernel_rsp_scratch
        .store(stack_top, Ordering::Relaxed);
    // SAFETY: the table lock is released, but interrupts are off and this is
    // the only CPU, so nothing touches the table until the other thread runs,
    // and these two entries not before this switch is complete. They differ
    // (`to` was suspended, `from` current). `next` holds a state saved by an
    // earlier switch or built by `prepare`, resumed only this once.
    unsafe {
        asm!("fxsave64 [{}]", in(reg) &raw mut (*previous).fx, options(nostack));
        asm!("fxrstor64 [{}]", in(reg) &raw const (*next).fx, options(nostack));
        switch_to(&raw mut (*previous).rsp, (*next).rsp);
    }
}

/// How many times [`switch`] has switched.
#[cfg(feature = "test-sched")]
pub fn count() -> u64 {
    SWITCHES.load(Ordering::Relaxed)
}

/// Save the callee-saved registers on this stack, store the stack pointer at
/// `previous_rsp`, move to `next_rsp` and restore from there. The caller-saved
/// registers need no saving: to the compiler this is an ordinary call. Flags
/// don't either: both sides run with interrupts off.
///
/// # Safety
/// `next_rsp` must point at such a saved state on a stack nothing else is
/// using, and `previous_rsp` must be writable.
#[unsafe(naked)]
unsafe extern "C" fn switch_to(previous_rsp: *mut u64, next_rsp: u64) {
    naked_asm!(
        "push rbp",
        "push rbx",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "mov [rdi], rsp",
        "mov rsp, rsi",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbx",
        "pop rbp",
        "ret",
    )
}

/// Where a new context's first `ret` lands, with `entry` in R12 and `arg` in
/// R13.
#[unsafe(naked)]
extern "C" fn trampoline() {
    naked_asm!(
        "mov rdi, r12",
        "mov rsi, r13",
        // Ends the frame-pointer chain: backtraces stop here.
        "xor ebp, ebp",
        "and rsp, -16",
        "call {start}",
        "ud2",
        start = sym start,
    )
}

extern "C" fn start(entry: u64, arg: u64) -> ! {
    // SAFETY: `prepare` put a real `extern "C" fn(u64)` in R12.
    let entry = unsafe { core::mem::transmute::<usize, extern "C" fn(u64)>(entry as usize) };
    // SAFETY: `init` checked that interrupts are set up. A new thread holds
    // no locks.
    unsafe { cpu::enable_interrupts() };
    crate::sched::run_thread(entry, arg)
}
