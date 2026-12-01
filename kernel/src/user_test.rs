//! Tests that run user code: `apps/test-user`, embedded in the kernel and
//! loaded like any program, with each thread in an address space of its own.

use alloc::sync::Arc;

use crate::loader;
use crate::obj::{self, AddrSpace, UserStart};
use crate::sched;
use crate::sync::InterruptsOff;
use crate::time;

/// The program's ELF file, built by `cargo xtask`.
static PROGRAM: &[u8] = include_bytes!(env!("AOS_TEST_USER"));

const PRIORITY: u8 = 10;
const LIMIT_NS: u64 = 20_000_000_000;

/// Something in the kernel for user code to try to reach. Each test process
/// is told its address: one that really is mapped, or refusing it would prove
/// nothing.
static SECRET: [u8; 8] = *b"kernel!!";

/// What a thread should do: see `apps/test-user`.
#[derive(Clone, Copy)]
struct Mode(u64, &'static str);

/// Start a user thread in a new process.
fn spawn(Mode(mode, name): Mode, aslr: bool) {
    let process = loader::load(PROGRAM, aslr).expect("user test: cannot load");
    let at = UserStart {
        rip: process.entry,
        rsp: process.initial_rsp(),
        args: [mode, &raw const SECRET as u64],
    };
    let space = obj::create(
        obj::kernel_quota(),
        AddrSpace {
            space: Arc::new(process.space),
        },
    )
    .expect("user test: no address space object");
    sched::spawn_user(name, PRIORITY, space, at).expect("user test: spawn failed");
    // The thread keeps the memory alive; the object isn't needed any more.
    assert!(obj::destroy::<AddrSpace>(space).is_some());
}

/// Run one thread per mode, all started together, until all have ended.
fn run_threads(modes: &[Mode], aslr: bool) {
    {
        let _interrupts = InterruptsOff::new();
        for &mode in modes {
            spawn(mode, aslr);
        }
    }
    let deadline = time::now_ns() + LIMIT_NS;
    while sched::thread_count() > 1 {
        assert!(time::now_ns() < deadline, "user test: threads never ended");
        sched::yield_now();
    }
}

/// Run `modes`, then once more, and check that the second run left the pool
/// as it found it: nothing of an address space is leaked. (The first run may
/// map kernel stacks, which are kept for reuse.)
#[cfg(any(feature = "test-user", feature = "test-isolation"))]
fn run_twice(modes: &[Mode], aslr: bool) {
    run_threads(modes, aslr);
    let free = crate::mem::phys::free_frame_count();
    run_threads(modes, aslr);
    assert_eq!(
        crate::mem::phys::free_frame_count(),
        free,
        "user test: memory leaked"
    );
}

pub fn run(aslr: bool) {
    kinfo!("user: test program is {} bytes", PROGRAM.len());

    #[cfg(feature = "test-user")]
    {
        run_threads(&[Mode(1, "u1"), Mode(2, "u2")], aslr);
        // `flags` needs a partner that gets preempted.
        run_twice(&[Mode(2, "u2"), Mode(11, "flags")], aslr);
        kinfo!("m1: done");
    }

    #[cfg(feature = "test-user-gp")]
    {
        // `gp` goes first, so u2 prints only after it has been killed.
        run_threads(&[Mode(3, "gp"), Mode(2, "u2")], aslr);
        kinfo!("m1-gp: done");
    }

    #[cfg(feature = "test-isolation")]
    {
        run_twice(
            &[
                Mode(5, "read-kernel"),
                Mode(6, "write-code"),
                Mode(7, "execute-stack"),
                Mode(8, "read-null"),
                Mode(9, "fake-interrupt"),
                Mode(10, "port-output"),
                Mode(12, "write-read-only"),
                Mode(13, "store-idt"),
                Mode(14, "store-gdt"),
            ],
            aslr,
        );
        kinfo!("isolation: done, all forbidden accesses stopped, no memory lost");
    }

    #[cfg(feature = "test-badptr")]
    {
        run_threads(&[Mode(4, "badptr")], aslr);
        kinfo!("badptr: done");
    }
}
