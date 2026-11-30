//! Kernel time: the time-stamp counter for "what time is it", and the timer
//! tick for "wake me regularly".
//!
//! The TSC's frequency is measured against the PIT as the first thing the
//! kernel does, so every log timestamp is on the same, accurate scale.

use core::sync::atomic::{AtomicU64, Ordering};

use aos_kcore::time::ticks_to_ns;

use crate::arch::x86_64::{cpu, pit};

static BOOT_TSC: AtomicU64 = AtomicU64::new(0);
/// A placeholder until [`init`] measures it, in case that panics and logs.
static TSC_HZ: AtomicU64 = AtomicU64::new(1_000_000_000);
/// Timer ticks per second: one every 10 ms.
pub const TICKS_PER_SECOND: u64 = 100;
/// 10 ms timer ticks since interrupts were enabled.
static TICKS: AtomicU64 = AtomicU64::new(0);

/// Record the boot time and measure the TSC (about 50 ms). Call once, first
/// thing.
pub fn init() {
    BOOT_TSC.store(cpu::rdtsc(), Ordering::Relaxed);
    let hz = pit::tsc_hz();
    assert!(hz > 0, "time: the TSC is not running");
    TSC_HZ.store(hz, Ordering::Relaxed);
}

pub fn tsc_hz() -> u64 {
    TSC_HZ.load(Ordering::Relaxed)
}

/// Nanoseconds since [`init`]. Never goes backwards on one CPU.
pub fn now_ns() -> u64 {
    let elapsed = cpu::rdtsc().wrapping_sub(BOOT_TSC.load(Ordering::Relaxed));
    ticks_to_ns(elapsed, tsc_hz().max(1))
}

pub fn uptime_ms() -> u64 {
    now_ns() / 1_000_000
}

/// Called by the timer interrupt.
pub fn on_tick() {
    TICKS.fetch_add(1, Ordering::SeqCst);
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::SeqCst)
}

/// Wait until `count` more ticks have arrived. Interrupts must be enabled.
///
/// It polls rather than halting: a halted CPU would never wake to notice that
/// the ticks had stopped.
///
/// # Panics
/// If `limit_ns` passes first.
pub fn wait_ticks(count: u64, limit_ns: u64) {
    let target = ticks() + count;
    let deadline = now_ns() + limit_ns;
    while ticks() < target {
        assert!(
            now_ns() < deadline,
            "timer: {} of {count} ticks still missing after {} ms",
            target - ticks(),
            limit_ns / 1_000_000
        );
        core::hint::spin_loop();
    }
}

/// `test-timer`: 200 ticks must take 2000 ms ± 10% by the TSC.
///
/// # Panics
/// If they don't.
#[cfg(feature = "test-timer")]
pub fn test_timer() {
    const TICKS_WANTED: u64 = 200;
    const LIMIT_NS: u64 = 10_000_000_000;
    // Start on a tick boundary.
    wait_ticks(1, LIMIT_NS);
    let start = now_ns();
    wait_ticks(TICKS_WANTED, LIMIT_NS);
    let ms = (now_ns() - start) / 1_000_000;
    kinfo!("timer: {TICKS_WANTED} ticks in {ms} ms");
    assert!(
        (1800..=2200).contains(&ms),
        "timer: 200 ticks should take 2000 ms +-10%, took {ms} ms"
    );
}
