//! Tests that run user code: `apps/test-user`, embedded in the kernel, with
//! each thread in an address space of its own. ELF loading and randomized
//! layouts replace the fixed addresses here in phase 1.7.

use alloc::sync::Arc;

use aos_kcore::FRAME_SIZE;
use aos_kcore::quota::QuotaRef;

use crate::arch::x86_64::uspace::{Access, UserSpace};
use crate::obj::{self, AddrSpace, UserStart};
use crate::sched;
use crate::sync::InterruptsOff;
use crate::time;

/// The program as a flat binary, built by `cargo xtask`.
static PROGRAM: &[u8] = include_bytes!(env!("AOS_TEST_USER"));

const CODE: u64 = 0x40_0000;
const READ_ONLY: u64 = 0x50_0000;
const DATA: u64 = 0x60_0000;
const STACK_TOP: u64 = 0x7fff_0000;
const STACK_PAGES: u64 = 4;
const PRIORITY: u8 = 10;
const LIMIT_NS: u64 = 20_000_000_000;

/// Something in the kernel for user code to try to reach. Each test process
/// is told its address (at the start of its data page): an address that
/// really is mapped, or refusing it would prove nothing.
static SECRET: [u8; 8] = *b"kernel!!";

/// What a thread should do: see `apps/test-user`.
#[derive(Clone, Copy)]
struct Mode(u64, &'static str);

/// An address space holding the program: code, a read-only page, a data page
/// and a stack with an unmapped page below it.
fn load() -> UserSpace {
    let mut space = UserSpace::new().expect("user test: no memory for tables");
    let mut map = |vaddr, access, contents: &[u8]| {
        space
            .map_new_page(vaddr, access, contents)
            .expect("user test: mapping failed")
    };
    for (i, page) in PROGRAM.chunks(FRAME_SIZE as usize).enumerate() {
        map(CODE + i as u64 * FRAME_SIZE, Access::ReadExecute, page);
    }
    map(READ_ONLY, Access::Read, b"read only");
    let secret = &raw const SECRET as u64;
    map(DATA, Access::ReadWrite, &secret.to_le_bytes());
    for i in 1..=STACK_PAGES {
        map(STACK_TOP - i * FRAME_SIZE, Access::ReadWrite, &[]);
    }
    space
}

/// Start a user thread in a new address space.
fn spawn(owner: QuotaRef, Mode(mode, name): Mode) {
    let space = obj::create(
        owner,
        AddrSpace {
            space: Arc::new(load()),
        },
    )
    .expect("user test: no address space object");
    sched::spawn_user(
        name,
        PRIORITY,
        space,
        UserStart {
            rip: CODE,
            // As after a `call`: the ABI's alignment at function entry.
            rsp: STACK_TOP - 8,
            arg: mode,
        },
    )
    .expect("user test: spawn failed");
    // The thread keeps the memory alive; the object isn't needed any more.
    assert!(obj::destroy::<AddrSpace>(space).is_some());
}

/// Run one thread per mode, all started together, until all have ended.
fn run_threads(modes: &[Mode]) {
    {
        let _interrupts = InterruptsOff::new();
        for &mode in modes {
            spawn(obj::kernel_quota(), mode);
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
fn run_twice(modes: &[Mode]) {
    run_threads(modes);
    let free = crate::mem::phys::free_frame_count();
    run_threads(modes);
    assert_eq!(
        crate::mem::phys::free_frame_count(),
        free,
        "user test: memory leaked"
    );
}

pub fn run() {
    kinfo!("user: test program is {} bytes", PROGRAM.len());

    #[cfg(feature = "test-user")]
    {
        run_threads(&[Mode(1, "u1"), Mode(2, "u2")]);
        // `flags` needs a partner that gets preempted.
        run_twice(&[Mode(2, "u2"), Mode(11, "flags")]);
        kinfo!("m1: done");
    }

    #[cfg(feature = "test-user-gp")]
    {
        // `gp` goes first, so u2 prints only after it has been killed.
        run_threads(&[Mode(3, "gp"), Mode(2, "u2")]);
        kinfo!("m1-gp: done");
    }

    #[cfg(feature = "test-isolation")]
    {
        run_twice(&[
            Mode(5, "read-kernel"),
            Mode(6, "write-code"),
            Mode(7, "execute-stack"),
            Mode(8, "read-null"),
            Mode(9, "fake-interrupt"),
            Mode(10, "port-output"),
            Mode(12, "write-read-only"),
            Mode(13, "store-idt"),
            Mode(14, "store-gdt"),
        ]);
        kinfo!("isolation: done, all forbidden accesses stopped, no memory lost");
    }

    #[cfg(feature = "test-badptr")]
    {
        run_threads(&[Mode(4, "badptr")]);
        kinfo!("badptr: done");
    }
}
