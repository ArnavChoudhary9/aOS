//! The legacy 8254 timer (PIT): the one clock whose frequency is known, so
//! everything else is measured against it.

use aos_kcore::time::{median, rate_hz};

use super::cpu;
use super::port::{inb, outb};

/// The PIT's input clock.
const HZ: u64 = 1_193_182;
/// Ticks in one measurement: about 10 ms.
pub const SAMPLE_TICKS: u16 = 11_932;

const CHANNEL_2: u16 = 0x42;
const COMMAND: u16 = 0x43;
/// System control port B: channel 2's gate (bit 0), speaker (bit 1) and
/// output (bit 5).
const PORT_B: u16 = 0x61;
const GATE: u8 = 1 << 0;
const SPEAKER: u8 = 1 << 1;
const OUTPUT: u8 = 1 << 5;
/// Give up after this many TSC cycles: seconds on any CPU.
const TIMEOUT_CYCLES: u64 = 1 << 34;

/// Run one 10 ms countdown on channel 2, calling `counter` as it starts and
/// as it ends.
///
/// Channel 2 is polled, needs no interrupts, and otherwise only drives the PC
/// speaker.
///
/// # Panics
/// If the countdown never finishes.
fn countdown(mut counter: impl FnMut() -> u64) -> (u64, u64) {
    // SAFETY: channel 2 and port B affect only this timer and the speaker,
    // which stays off. Port B is restored afterwards.
    unsafe {
        let saved = inb(PORT_B);
        outb(PORT_B, (saved & !SPEAKER) | GATE);
        // Channel 2, low then high byte, mode 0: the output goes high when
        // the count reaches zero. Writing the high byte starts it.
        outb(COMMAND, 0b1011_0000);
        let [low, high] = SAMPLE_TICKS.to_le_bytes();
        outb(CHANNEL_2, low);
        outb(CHANNEL_2, high);
        let start = counter();
        let began = cpu::rdtsc();
        while inb(PORT_B) & OUTPUT == 0 {
            assert!(
                cpu::rdtsc().wrapping_sub(began) < TIMEOUT_CYCLES,
                "pit: channel 2 never finished counting"
            );
        }
        let end = counter();
        outb(PORT_B, saved);
        (start, end)
    }
}

/// The frequency in Hz of a counter, measured over several countdowns.
/// `counter` is read at both ends and `advanced(start, end)` says how far it
/// moved.
pub fn measure_hz(mut counter: impl FnMut() -> u64, advanced: impl Fn(u64, u64) -> u64) -> u64 {
    let samples: [u64; 5] = core::array::from_fn(|_| {
        let (start, end) = countdown(&mut counter);
        rate_hz(advanced(start, end), u64::from(SAMPLE_TICKS), HZ)
    });
    median(samples)
}

/// The time-stamp counter's frequency.
pub fn tsc_hz() -> u64 {
    measure_hz(cpu::rdtsc, |start, end| end.wrapping_sub(start))
}

/// Make channel 0 raise ISA IRQ 0 about 100 times a second, to test
/// interrupt routing.
#[cfg(feature = "test-timer")]
pub fn start_periodic_irq0() {
    const CHANNEL_0: u16 = 0x40;
    // SAFETY: channel 0 only raises IRQ 0, which reaches the CPU only if the
    // I/O APIC is told to deliver it.
    unsafe {
        outb(COMMAND, 0b0011_0100); // channel 0, low/high, mode 2 (periodic)
        let [low, high] = SAMPLE_TICKS.to_le_bytes();
        outb(CHANNEL_0, low);
        outb(CHANNEL_0, high);
    }
}
