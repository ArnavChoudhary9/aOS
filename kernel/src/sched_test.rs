//! `test-sched`: preemption, per-thread FPU state, priorities, blocking and
//! thread exit, on real threads.

use core::sync::atomic::{AtomicU32, Ordering};

use aos_abi::{ObjType, Rights};
use aos_caps::{Cap, Object, SlotId};
use aos_kcore::slab::ObjRef;

use crate::arch::x86_64::switch;
use crate::arch::x86_64::testing::{FpState, load_fp, read_fp};
use crate::mem::phys;
use crate::obj::{self, BlockReason, CapTable, Thread, ThreadState};
use crate::sched;
use crate::sync::InterruptsOff;
use crate::time;

const LINES: u32 = 10;
/// A worker's pause between lines: less than a turn, so each turn prints one
/// or two.
const PAUSE_NS: u64 = 30_000_000;
const LIMIT_NS: u64 = 20_000_000_000;
const NAMES: [&str; 2] = ["A", "B"];

/// A state no other thread has: its own register values, rounding mode and
/// x87 precision.
fn fp_pattern(id: u64) -> FpState {
    // Both rounding fields are two bits; setting others would fault.
    let rounding = (id % 3) as u16 + 1;
    FpState {
        xmm: core::array::from_fn(|i| 0xA05_0000_0000_0000 | (id << 32) | i as u64),
        // The power-on value, with another rounding mode (bits 13–14).
        mxcsr: 0x1F80 | (u32::from(rounding) << 13),
        // Likewise (bits 10–11).
        x87_control: 0x037F | (rounding << 10),
    }
}

/// Print ten lines, never yielding: only preemption lets the other worker in.
extern "C" fn worker(id: u64) {
    let clean = FpState {
        xmm: [0; 32],
        mxcsr: 0x1F80,
        x87_control: 0x037F,
    };
    assert_eq!(read_fp(), clean, "sched: a new thread's FPU is not clean");
    let mine = fp_pattern(id);
    load_fp(&mine);
    let name = NAMES[id as usize];
    for line in 0..LINES {
        kinfo!("sched: {name} {line}");
        let until = time::now_ns() + PAUSE_NS;
        while time::now_ns() < until {
            core::hint::spin_loop();
        }
        assert_eq!(read_fp(), mine, "sched: {name}'s FPU state changed");
    }
}

/// Times the blocker got past a [`sched::block`].
static WOKEN: AtomicU32 = AtomicU32::new(0);
const ROUNDS: u32 = 3;

extern "C" fn blocker(_: u64) {
    for _ in 0..ROUNDS {
        sched::block(BlockReason::Event);
        WOKEN.fetch_add(1, Ordering::SeqCst);
    }
}

extern "C" fn brief(_: u64) {}

/// Let the other threads finish. Called by the idle thread, which runs again
/// only when they are done or blocked.
fn wait_for_threads() {
    let deadline = time::now_ns() + LIMIT_NS;
    while sched::thread_count() > 1 {
        assert!(time::now_ns() < deadline, "sched: threads never finished");
        sched::yield_now();
    }
}

/// Two equal threads take turns, each keeping its own FPU state.
fn preemption() {
    let switches = switch::count();
    {
        // Both must exist before either runs: A outranks this thread.
        let _interrupts = InterruptsOff::new();
        for (id, name) in NAMES.into_iter().enumerate() {
            sched::spawn(name, 10, worker, id as u64).expect("sched: spawn");
        }
        kinfo!("sched: started A,B");
    }
    wait_for_threads();
    kinfo!(
        "sched: A and B finished, FPU state intact, {} context switches",
        switch::count() - switches
    );
}

/// A higher-priority thread runs the moment it is spawned or woken.
fn priorities_and_blocking() {
    let high = sched::spawn("blocker", 20, blocker, 0).expect("sched: spawn");
    // It outranked us, so it has already run, and blocked.
    assert_eq!(WOKEN.load(Ordering::SeqCst), 0);
    for round in 1..=ROUNDS {
        assert!(sched::wake(high), "sched: blocker was not blocked");
        assert_eq!(
            WOKEN.load(Ordering::SeqCst),
            round,
            "sched: the woken thread did not preempt at once"
        );
    }
    assert_eq!(sched::thread_count(), 1);
    assert!(!sched::wake(high), "sched: woke a finished thread");
    kinfo!("sched: block and wake ok, higher priority preempts at once");
}

/// Finished threads give back everything: their slots and stacks are reused.
fn exit_and_reuse() {
    sched::spawn("brief", 20, brief, 0).expect("sched: spawn");
    let before = phys::free_frame_count();
    for _ in 0..200 {
        sched::spawn("brief", 20, brief, 0).expect("sched: spawn");
    }
    assert_eq!(sched::thread_count(), 1, "sched: threads left over");
    assert_eq!(
        phys::free_frame_count(),
        before,
        "sched: threads leak memory"
    );
    kinfo!("sched: 200 threads came and went without using more memory");
}

/// Times a thread from [`killed_by_deleting_its_capability`] got to run.
static RAN: AtomicU32 = AtomicU32::new(0);

extern "C" fn counted(_: u64) {
    RAN.fetch_add(1, Ordering::SeqCst);
}

/// Deleting the last capability to a thread destroys it, whatever it is
/// doing; a thread that exits first stays until then.
fn killed_by_deleting_its_capability() {
    let kernel = obj::kernel_quota();
    let table = obj::new_cap_table(kernel, kernel, 1).expect("sched: no table");
    let at = SlotId {
        table: table.index() as u16,
        index: 0,
    };
    let give = |thread: ObjRef| {
        let cap = Cap {
            object: Object {
                ty: ObjType::Thread,
                id: thread,
            },
            rights: Rights::ALL,
            badge: 0,
        };
        obj::with_caps(|c| aos_caps::insert(c, at, cap)).expect("sched: no capability");
    };
    let delete = |thread: ObjRef| {
        {
            let _interrupts = InterruptsOff::new();
            obj::with_caps(|c| aos_caps::delete(c, at)).expect("sched: nothing to delete");
            sched::reap_doomed();
        }
        assert!(
            obj::with(thread, |_: &mut Thread| ()).is_none(),
            "sched: a thread outlived its last capability"
        );
        assert_eq!(sched::thread_count(), 1, "sched: miscounted");
    };

    // Never started.
    let inactive = sched::create_inactive(kernel).expect("sched: create");
    give(inactive);
    delete(inactive);

    // Ready: with interrupts off, it can't run first.
    let ready = {
        let _interrupts = InterruptsOff::new();
        let ready = sched::spawn("ready", 10, counted, 0).expect("sched: spawn");
        give(ready);
        delete(ready);
        ready
    };
    assert_eq!(RAN.load(Ordering::SeqCst), 0, "sched: a killed thread ran");
    assert!(!sched::wake(ready));

    // Blocked.
    let blocked = sched::spawn("blocked", 20, blocker, 0).expect("sched: spawn");
    give(blocked);
    delete(blocked);

    // Exited: the capability keeps the object, and its slot.
    let exited = {
        let _interrupts = InterruptsOff::new();
        let exited = sched::spawn("exits", 10, counted, 0).expect("sched: spawn");
        give(exited);
        exited
    };
    wait_for_threads();
    assert_eq!(RAN.load(Ordering::SeqCst), 1);
    assert!(
        obj::with(exited, |t: &mut Thread| t.state) == Some(ThreadState::Exited),
        "sched: an exited thread with a capability is gone"
    );
    let next = sched::create_inactive(kernel).expect("sched: create");
    assert_ne!(next.index(), exited.index(), "sched: reused a live slot");
    assert!(obj::destroy::<Thread>(next).is_some());
    delete(exited);

    assert!(obj::destroy::<CapTable>(table).is_some());
    kinfo!("sched: deleting its last capability ends a thread in any state");
}

/// # Panics
/// If the scheduler misbehaves.
pub fn run() {
    preemption();
    priorities_and_blocking();
    exit_and_reuse();
    killed_by_deleting_its_capability();
    kinfo!("sched: done");
}
