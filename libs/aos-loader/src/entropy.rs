//! Random numbers for layouts.

/// A source of random numbers.
pub trait Rng {
    fn next_u64(&mut self) -> u64;
}

/// How often to ask the hardware before giving up on it for one number.
const RETRIES: u32 = 10;

/// The hardware random number generator, with a fallback.
///
/// `hardware` is `rdrand` (it may fail now and then, or always, on a CPU
/// without it). When it fails ten times running, the number comes from a
/// scrambled mix of the previous state and `clock`, the time-stamp counter.
/// That fallback is **not** cryptographically strong: someone who can guess
/// the boot time closely can guess its output.
pub struct Entropy<H, C> {
    hardware: H,
    clock: C,
    state: u64,
    /// Numbers that had to come from the fallback.
    pub fallbacks: u64,
}

/// The splitmix64 output function: every input bit affects every output bit.
fn scramble(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

impl<H: FnMut() -> Option<u64>, C: FnMut() -> u64> Entropy<H, C> {
    pub const fn new(hardware: H, clock: C) -> Self {
        Entropy {
            hardware,
            clock,
            state: 0,
            fallbacks: 0,
        }
    }
}

impl<H: FnMut() -> Option<u64>, C: FnMut() -> u64> Rng for Entropy<H, C> {
    fn next_u64(&mut self) -> u64 {
        for _ in 0..RETRIES {
            // Some CPUs have shipped with an `rdrand` stuck at all ones.
            if let Some(value) = (self.hardware)()
                && value != u64::MAX
            {
                return value;
            }
        }
        self.fallbacks += 1;
        self.state = self
            .state
            .wrapping_add(0x9e37_79b9_7f4a_7c15)
            .wrapping_add(scramble((self.clock)()));
        scramble(self.state)
    }
}
