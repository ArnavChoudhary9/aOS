use std::collections::HashSet;

use super::*;

/// A deterministic generator for tests.
struct Xorshift(u64);

impl Rng for Xorshift {
    fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

const PIE: Image = Image {
    start: 0,
    end: 0x5000,
    fixed: false,
};

/// Every range a layout uses, with the stack including its guard.
fn ranges(l: &Layout, image: Image) -> [(u64, u64); 6] {
    let size = image.end - image.start;
    [
        (l.image_base, l.image_base + size),
        (l.stack_bottom - PAGE, l.stack_top),
        (l.heap_base, l.heap_base + HEAP_RESERVE),
        (l.startup_page, l.startup_page + 4 * PAGE),
        (l.ipc_buffer, l.ipc_buffer + PAGE),
        (l.crash_ring, l.crash_ring + PAGE),
    ]
}

fn check(l: &Layout, image: Image) {
    let r = ranges(l, image);
    for (i, &(start, end)) in r.iter().enumerate() {
        assert!(start >= USER_MIN && end <= USER_TOP, "{start:#x}..{end:#x}");
        assert!(start.is_multiple_of(PAGE));
        for &(other_start, other_end) in &r[i + 1..] {
            assert!(
                end + PAGE <= other_start || other_end + PAGE <= start,
                "overlap or no gap: {start:#x}..{end:#x} {other_start:#x}..{other_end:#x}"
            );
        }
    }
    assert_eq!(l.stack_top - l.stack_bottom, STACK_PAGES * PAGE);
    assert_eq!(image.start.wrapping_add(l.bias), l.image_base);
}

#[test]
fn random_layouts_are_valid_and_differ() {
    let mut rng = Xorshift(0x1234_5678);
    let mut bases = HashSet::new();
    let mut stacks = HashSet::new();
    for _ in 0..10_000 {
        let l = Layout::new(PIE, Some(&mut rng)).unwrap();
        check(&l, PIE);
        for slot in [
            l.image_base,
            l.heap_base,
            l.startup_page,
            l.stack_bottom - PAGE,
        ] {
            assert!(slot.is_multiple_of(SLOT) && slot >= LOWEST);
        }
        bases.insert(l.image_base);
        stacks.insert(l.stack_top);
    }
    assert!(bases.len() > 9_990 && stacks.len() > 9_990);
}

#[test]
fn the_whole_range_is_used() {
    let mut rng = Xorshift(99);
    let bases: Vec<u64> = (0..2_000)
        .map(|_| Layout::new(PIE, Some(&mut rng)).unwrap().image_base)
        .collect();
    let spread = HIGHEST - LOWEST;
    assert!(bases.iter().any(|&b| b < LOWEST + spread / 10));
    assert!(bases.iter().any(|&b| b > HIGHEST - spread / 10));
}

#[test]
fn no_rng_means_the_fixed_layout() {
    let l = Layout::new(PIE, None::<&mut Xorshift>).unwrap();
    check(&l, PIE);
    assert_eq!(l.image_base, FIXED_IMAGE);
    assert_eq!(l.bias, FIXED_IMAGE);
    assert_eq!(l.stack_top, FIXED_STACK_TOP);
    assert_eq!(l.heap_base, FIXED_HEAP);
    assert_eq!(l.startup_page, FIXED_STARTUP);
    assert_eq!(Layout::new(PIE, None::<&mut Xorshift>).unwrap(), l);
}

#[test]
fn a_fixed_program_stays_put_and_the_rest_avoids_it() {
    let image = Image {
        start: 0x40_0000,
        end: 0x48_0000,
        fixed: true,
    };
    for rng in [None, Some(&mut Xorshift(5))] {
        let l = Layout::new(image, rng).unwrap();
        check(&l, image);
        assert_eq!((l.image_base, l.bias), (0x40_0000, 0));
    }
}

#[test]
fn random_slots_avoid_a_fixed_program_among_them() {
    // Occupies most of the first terabyte above LOWEST.
    let image = Image {
        start: LOWEST,
        end: LOWEST + (1 << 40),
        fixed: true,
    };
    let mut rng = Xorshift(7);
    for _ in 0..2_000 {
        check(&Layout::new(image, Some(&mut rng)).unwrap(), image);
    }
}

#[test]
fn bad_images_are_refused() {
    for (start, end, fixed) in [
        (0, 0, false),                                        // empty
        (0x2000, 0x1000, false),                              // backwards
        (1, 0x1001, false),                                   // unaligned
        (0, (1 << 40) + PAGE, false),                         // absurdly large
        (0, 0x1000, true),                                    // the null page
        (USER_TOP - PAGE, USER_TOP + PAGE, true),             // past user memory
        (0xffff_ffff_8000_0000, 0xffff_ffff_8000_1000, true), // kernel
    ] {
        let image = Image { start, end, fixed };
        assert_eq!(
            Layout::new(image, Some(&mut Xorshift(1))),
            Err(LayoutError::BadImage),
            "{start:#x}..{end:#x}"
        );
    }
}

#[test]
fn a_fixed_program_in_the_way_of_a_fixed_slot_is_an_error() {
    let image = Image {
        start: FIXED_HEAP,
        end: FIXED_HEAP + PAGE,
        fixed: true,
    };
    assert_eq!(
        Layout::new(image, None::<&mut Xorshift>),
        Err(LayoutError::Collision)
    );
}

#[test]
fn entropy_prefers_the_hardware_and_retries_it() {
    let mut calls = 0;
    let mut e = Entropy::new(
        || {
            calls += 1;
            (calls % 5 == 0).then_some(calls)
        },
        || panic!("the clock is not needed"),
    );
    assert_eq!(e.next_u64(), 5);
    assert_eq!(e.next_u64(), 10);
    assert_eq!(e.fallbacks, 0);
}

#[test]
fn entropy_falls_back_when_the_hardware_fails() {
    for broken in [None, Some(u64::MAX)] {
        let mut tries = 0;
        let mut time = 0;
        let mut e = Entropy::new(
            || {
                tries += 1;
                broken
            },
            || {
                time += 1;
                time
            },
        );
        let values: HashSet<u64> = (0..1000).map(|_| e.next_u64()).collect();
        assert_eq!(values.len(), 1000);
        assert_eq!(e.fallbacks, 1000);
        assert_eq!(tries, 10_000, "ten tries each");
    }
}

#[test]
fn fallback_differs_with_the_clock() {
    let first = Entropy::new(|| None, || 1000).next_u64();
    let second = Entropy::new(|| None, || 1001).next_u64();
    assert!((first ^ second).count_ones() > 10, "{first:#x} {second:#x}");
}
