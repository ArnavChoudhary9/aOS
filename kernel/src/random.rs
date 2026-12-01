//! The kernel's random numbers: `rdrand`, or the weaker fallback described in
//! [`aos_loader::Entropy`].

use aos_loader::{Entropy, Rng};

use crate::arch::x86_64::cpu;
use crate::sync::SpinLock;

type Source = Entropy<fn() -> Option<u64>, fn() -> u64>;

static ENTROPY: SpinLock<Source> = SpinLock::new(Entropy::new(cpu::rdrand, cpu::rdtsc));

/// A handle on the kernel's generator.
pub struct KernelRng;

impl Rng for KernelRng {
    fn next_u64(&mut self) -> u64 {
        ENTROPY.lock().next_u64()
    }
}

/// Draw one number and log where randomness comes from.
pub fn init() {
    KernelRng.next_u64();
    if ENTROPY.lock().fallbacks == 0 {
        kinfo!("entropy: rdrand");
    } else {
        kwarn!("entropy: no rdrand; using the time-stamp counter, which is guessable");
    }
}
