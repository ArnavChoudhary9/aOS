//! Clock arithmetic.

const NS_PER_SEC: u128 = 1_000_000_000;

/// Nanoseconds taken by `ticks` of a counter running at `hz`.
///
/// # Panics
/// If `hz` is 0.
pub fn ticks_to_ns(ticks: u64, hz: u64) -> u64 {
    // 128 bits: `ticks * 1e9` overflows 64 after a few seconds.
    let ns = u128::from(ticks) * NS_PER_SEC / u128::from(hz);
    u64::try_from(ns).unwrap_or(u64::MAX)
}

/// The rate of a counter that advanced by `delta` while a reference clock
/// running at `reference_hz` counted `reference_ticks`.
///
/// # Panics
/// If `reference_ticks` is 0.
pub fn rate_hz(delta: u64, reference_ticks: u64, reference_hz: u64) -> u64 {
    let hz = u128::from(delta) * u128::from(reference_hz) / u128::from(reference_ticks);
    u64::try_from(hz).unwrap_or(u64::MAX)
}

/// The middle value. One disturbed measurement (an interrupt, or the host
/// pausing the VM) can't move it far.
pub fn median<const N: usize>(mut samples: [u64; N]) -> u64 {
    const { assert!(N % 2 == 1, "an odd number of samples has a middle") };
    samples.sort_unstable();
    samples[N / 2]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_without_overflow() {
        assert_eq!(ticks_to_ns(3_000, 3_000_000_000), 1_000);
        // A day at 5 GHz.
        let day = 86_400 * 5_000_000_000;
        assert_eq!(ticks_to_ns(day, 5_000_000_000), 86_400 * 1_000_000_000);
        assert_eq!(ticks_to_ns(u64::MAX, 1), u64::MAX, "saturates");
    }

    #[test]
    fn rate_from_a_pit_countdown() {
        // 11932 PIT ticks are just over 10 ms.
        let hz = rate_hz(30_000_000, 11_932, 1_193_182);
        assert!((2_999_000_000..=3_000_100_000).contains(&hz), "{hz}");
    }

    #[test]
    fn median_ignores_outliers() {
        assert_eq!(median([10, 11, 900, 9, 1]), 10);
        assert_eq!(median([5]), 5);
    }
}
