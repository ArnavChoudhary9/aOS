//! `test-sched`: preemption, per-thread FPU state, priorities, blocking and
//! thread exit, on real threads.

use core::sync::atomic::{AtomicU32, Ordering};

use crate::arch::x86_64::switch;
use crate::arch::x86_64::testing::{FpState, load_fp, read_fp};
use crate::mem::phys;
use crate::obj::BlockReason;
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

/// # Panics
/// If the scheduler misbehaves.
pub fn run() {
    preemption();
    priorities_and_blocking();
    exit_and_reuse();
    kinfo!("sched: done");
}
