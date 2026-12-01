//! The aOS microkernel.
//!
//! Limine loads this PIE kernel at a randomized (KASLR) address and jumps to
//! `arch::x86_64::boot::kmain`, which hands over to [`kernel_main`]. For now
//! the kernel sets itself up, starts rootsrv and idles. When the cmdline
//! contains `gate` (the test harness), rootsrv ends the run by exiting QEMU.

#![no_std]
#![no_main]
// `unsafe` lives only under `arch/`; the compiler enforces it.
#![deny(unsafe_code)]

// First, so its macros are in scope for every module below.
#[macro_use]
mod log;
#[allow(unsafe_code)]
mod arch;
extern crate alloc;

mod boot;
mod caps;
mod loader;
mod mem;
mod obj;
mod panic;
mod random;
mod sched;
#[cfg(feature = "test-sched")]
mod sched_test;
mod sync;
mod syscall;
mod time;
#[cfg(user_tests)]
mod user_test;

use arch::x86_64::physmem::MemoryMap;
use arch::x86_64::{boot::BootInfo, bootstack, cpu, init, interrupts, kspace};
use sync::SpinLock;

/// What the second stage of boot needs from the first, which runs on a stack
/// it abandons.
static BOOT_INFO: SpinLock<Option<(BootInfo, &'static MemoryMap)>> = SpinLock::new(None);

/// Kernel stack sizes, in 4 KiB pages.
const BOOT_STACK_PAGES: u64 = 16;
const IST_STACK_PAGES: u64 = 4;

/// The address `kernel/linker.ld` links the kernel at. The KASLR slide is
/// the difference between where Limine put it and this.
const LINK_BASE: u64 = 0xffff_ffff_8000_0000;

/// Architecture-independent kernel entry, called by `kmain` once the boot
/// protocol has been read.
fn kernel_main(info: BootInfo) -> ! {
    let bad_level = log::init(info.cmdline);
    time::init();

    if !info.base_revision_supported {
        kerror!("Limine base revision 3 not supported, halting");
        cpu::halt_forever();
    }

    kprintln!(
        "aOS kernel {} base={:#x} phys={:#x}",
        env!("CARGO_PKG_VERSION"),
        info.virtual_base,
        info.physical_base,
    );
    // `xtask symbolize` and `xtask gdb` read this line to undo KASLR.
    kinfo!("slide={:#x}", info.virtual_base.wrapping_sub(LINK_BASE));
    kinfo!(
        "limine: rev={} hhdm={} memmap={} modules={} framebuffer={} rsdp={} cmdline={:?}",
        info.loaded_revision,
        yes_no(info.has_hhdm),
        yes_no(info.has_memmap),
        info.modules().len(),
        yes_no(info.framebuffer.is_some()),
        yes_no(info.rsdp.is_some()),
        info.cmdline,
    );
    kinfo!(
        "time: tsc {} MHz, measured against the PIT; invariant={}",
        time::tsc_hz() / 1_000_000,
        yes_no(cpu::invariant_tsc()),
    );
    if let Some(level) = bad_level {
        kwarn!("unknown log level `{level}` on the cmdline; using info");
    }
    kdebug!("debug logging enabled");

    init::init_boot_cpu();
    let map = mem::phys::init();
    mem::phys::selftest();

    // From here on the kernel runs on its own page tables...
    kspace::init(map, info.virtual_base, info.physical_base);
    init::use_guarded_ist_stacks(core::array::from_fn(|_| kspace::new_stack(IST_STACK_PAGES)));
    // ...and then on its own stack.
    let stack = kspace::new_stack(BOOT_STACK_PAGES);
    kspace::selftest(&stack);
    kinfo!(
        "stack: boot stack {:#x}..{:#x}, guard page below",
        stack.bottom(),
        stack.top()
    );
    // Everything deep in early boot is done: check the margin on the
    // bootloader's stack, which has no guard page.
    if let Some(used) = bootstack::deepest_use() {
        kinfo!(
            "stack: early boot used {} KiB of the bootloader's {} KiB",
            used.div_ceil(1024),
            bootstack::SIZE / 1024
        );
        assert!(
            used <= bootstack::SIZE / 2,
            "boot: more than half of the bootloader's stack was used"
        );
    }
    *BOOT_INFO.lock() = Some((info, map));
    kspace::run_on_stack(stack, kernel_main_on_own_stack)
}

/// The rest of boot. Nothing of the bootloader's is in use any more.
// The fault tests never return, so what follows them is knowingly
// unreachable.
#[cfg_attr(
    any(feature = "test-df", feature = "test-stack-overflow"),
    allow(unreachable_code, unused_variables)
)]
extern "C" fn kernel_main_on_own_stack() -> ! {
    let (info, map) = BOOT_INFO.lock().take().expect("saved by kernel_main");
    mem::reclaim_bootloader_memory();
    mem::heap::init();
    mem::heap::test_heap();
    obj::init();
    obj::selftest();

    let rsdp = info.rsdp.expect("the bootloader reported no ACPI RSDP");
    #[cfg_attr(not(feature = "test-timer"), allow(unused_variables))]
    let madt = interrupts::start(rsdp);
    // Two ticks: they arrive, and the first one was acknowledged.
    time::wait_ticks(2, 1_000_000_000);
    kinfo!("timer: ticking every 10 ms, interrupts on");
    sched::init();

    #[cfg(feature = "test-panic")]
    test_panic();
    #[cfg(feature = "test-pf")]
    arch::x86_64::testing::page_fault();
    #[cfg(feature = "test-df")]
    arch::x86_64::testing::double_fault();
    #[cfg(feature = "test-wp")]
    arch::x86_64::testing::write_to_text();
    #[cfg(feature = "test-nx")]
    arch::x86_64::testing::execute_data();
    #[cfg(feature = "test-stack-overflow")]
    kinfo!("overflowed to {}", arch::x86_64::testing::overflow_stack(0));
    #[cfg(feature = "test-int")]
    {
        assert!(
            arch::x86_64::testing::interrupt_returns(),
            "registers changed across an interrupt"
        );
        kinfo!("test-int: returned from interrupt, registers intact");
    }

    #[cfg(feature = "test-timer")]
    {
        time::test_timer();
        arch::x86_64::testing::route_pit(&madt);
    }

    #[cfg(feature = "test-sched")]
    sched_test::run();
    random::init();
    #[cfg(user_tests)]
    user_test::run(loader::aslr_enabled(info.cmdline));

    // Userspace. Under the gate harness (`cargo xtask gate`), rootsrv ends
    // the run once it is up.
    boot::rootsrv::start(&info, map);
    if info.cmdline.split_whitespace().any(|word| word == "gate") {
        boot::rootsrv::wait_for_shutdown();
    }

    // This is the idle thread: it runs when nothing else can. An interrupt
    // that makes a thread ready switches to it on the way out.
    loop {
        cpu::wait_for_interrupt();
    }
}

/// `test-panic` feature: panic a couple of calls deep, so the backtrace has
/// several frames to show.
#[cfg(feature = "test-panic")]
#[inline(never)]
fn test_panic() {
    test_panic_inner(3);
}

#[cfg(feature = "test-panic")]
#[inline(never)]
fn test_panic_inner(depth: u32) {
    if depth == 0 {
        panic!("test-panic: deliberate panic");
    }
    test_panic_inner(depth - 1);
}

fn yes_no(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}
