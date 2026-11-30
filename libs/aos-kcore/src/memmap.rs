//! Deciding who gets which physical memory.
//!
//! Usable RAM is split in two:
//!
//! - the **kernel pool**, which the kernel allocates its own objects and
//!   page tables from;
//! - **free RAM**, which the kernel only records. It is handed to userspace
//!   later, where memsrv decides who gets it.
//!
//! Nothing below 1 MiB (the legacy BIOS area, including frame 0) goes to
//! either.

use crate::FRAME_SIZE;

/// Memory below this address is never used.
pub const LOW_MEMORY_LIMIT: u64 = 1 << 20;
pub const POOL_MIN: u64 = 16 << 20;
pub const POOL_MAX: u64 = 64 << 20;
/// The pool is this fraction of usable RAM, within the limits above.
pub const POOL_DIVISOR: u64 = 16;
pub const MAX_FREE_RANGES: usize = 64;

/// A page-aligned range of physical memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhysRange {
    pub base: u64,
    pub len: u64,
}

impl PhysRange {
    pub fn end(self) -> u64 {
        self.base + self.len
    }

    /// The whole frames of `base..base+len` at or above 1 MiB, if any.
    pub fn usable_part(base: u64, len: u64) -> Option<PhysRange> {
        let end = base.saturating_add(len) / FRAME_SIZE * FRAME_SIZE;
        let base = base
            .max(LOW_MEMORY_LIMIT)
            .checked_next_multiple_of(FRAME_SIZE)?;
        (end > base).then(|| PhysRange {
            base,
            len: end - base,
        })
    }
}

/// The usable RAM outside the kernel pool.
#[derive(Clone, Debug)]
pub struct FreeRam {
    ranges: [PhysRange; MAX_FREE_RANGES],
    n: usize,
    /// Bytes that did not fit in the table and are therefore unused.
    pub dropped: u64,
}

impl FreeRam {
    pub const fn new() -> Self {
        Self {
            ranges: [PhysRange { base: 0, len: 0 }; MAX_FREE_RANGES],
            n: 0,
            dropped: 0,
        }
    }

    pub fn ranges(&self) -> &[PhysRange] {
        &self.ranges[..self.n]
    }

    pub fn total(&self) -> u64 {
        self.ranges().iter().map(|r| r.len).sum()
    }

    /// Add a range. When the table is full, the smallest range is dropped.
    pub fn push(&mut self, range: PhysRange) {
        if range.len == 0 {
            return;
        }
        if self.n < MAX_FREE_RANGES {
            self.ranges[self.n] = range;
            self.n += 1;
            return;
        }
        if let Some(smallest) = self.ranges.iter_mut().min_by_key(|r| r.len) {
            if smallest.len < range.len {
                self.dropped += smallest.len;
                *smallest = range;
            } else {
                self.dropped += range.len;
            }
        }
    }
}

impl Default for FreeRam {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug)]
pub struct Plan {
    /// Usable RAM at or above 1 MiB, in bytes: `pool + free + dropped`.
    pub usable: u64,
    pub pool: PhysRange,
    pub free: FreeRam,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanError {
    /// No single usable region can hold a pool of this many bytes.
    NoRoomForPool { needed: u64, largest: u64 },
}

/// The pool size for `usable` bytes of RAM, rounded down to whole frames.
pub fn pool_size(usable: u64) -> u64 {
    (usable / POOL_DIVISOR).clamp(POOL_MIN, POOL_MAX) / FRAME_SIZE * FRAME_SIZE
}

/// Split the usable regions, given as `(base, len)` and not overlapping,
/// into the kernel pool and free RAM. The pool is carved from the start of
/// the largest region.
pub fn plan<I>(usable_regions: I) -> Result<Plan, PlanError>
where
    I: Iterator<Item = (u64, u64)> + Clone,
{
    let parts = usable_regions.filter_map(|(base, len)| PhysRange::usable_part(base, len));
    let usable = parts.clone().map(|r| r.len).sum();
    let needed = pool_size(usable);
    let (largest_index, largest) = parts
        .clone()
        .enumerate()
        .max_by_key(|(_, r)| r.len)
        .unwrap_or_default();
    if largest.len < needed {
        return Err(PlanError::NoRoomForPool {
            needed,
            largest: largest.len,
        });
    }
    let pool = PhysRange {
        base: largest.base,
        len: needed,
    };
    let mut free = FreeRam::new();
    for (index, range) in parts.enumerate() {
        if index == largest_index {
            free.push(PhysRange {
                base: pool.end(),
                len: range.len - needed,
            });
        } else {
            free.push(range);
        }
    }
    Ok(Plan { usable, pool, free })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    #[test]
    fn low_memory_and_partial_frames_are_excluded() {
        assert_eq!(PhysRange::usable_part(0, 0x9_FC00), None);
        assert_eq!(
            PhysRange::usable_part(0, 2 * MIB),
            Some(PhysRange {
                base: MIB,
                len: MIB
            })
        );
        assert_eq!(
            PhysRange::usable_part(2 * MIB + 1, 3 * FRAME_SIZE),
            Some(PhysRange {
                base: 2 * MIB + FRAME_SIZE,
                len: 2 * FRAME_SIZE
            })
        );
        assert_eq!(PhysRange::usable_part(2 * MIB + 1, 100), None);
        assert_eq!(PhysRange::usable_part(u64::MAX - 10, 100), None);
    }

    #[test]
    fn pool_size_is_clamped() {
        assert_eq!(pool_size(128 * MIB), 16 * MIB);
        assert_eq!(pool_size(512 * MIB), 32 * MIB);
        assert_eq!(pool_size(8192 * MIB), 64 * MIB);
        assert_eq!(pool_size(300 * MIB + 5000) % FRAME_SIZE, 0);
    }

    #[test]
    fn pool_comes_from_the_largest_region() {
        let regions = [(0, MIB), (MIB, 20 * MIB), (100 * MIB, 400 * MIB)];
        let p = plan(regions.into_iter()).unwrap();
        assert_eq!(p.usable, 420 * MIB);
        assert_eq!(p.pool.base, 100 * MIB);
        assert_eq!(p.pool.len, pool_size(420 * MIB));
        assert_eq!(p.pool.len + p.free.total(), p.usable);
        for r in p.free.ranges() {
            assert!(r.base >= LOW_MEMORY_LIMIT);
            assert!(r.end() <= p.pool.base || r.base >= p.pool.end());
        }
    }

    #[test]
    fn a_region_exactly_the_pool_size_leaves_no_empty_range() {
        let p = plan([(MIB, 16 * MIB)].into_iter()).unwrap();
        assert_eq!(p.pool.len, 16 * MIB);
        assert!(p.free.ranges().is_empty());
    }

    #[test]
    fn too_little_contiguous_memory_is_an_error() {
        let e = plan([(MIB, 8 * MIB), (32 * MIB, 8 * MIB)].into_iter()).unwrap_err();
        assert_eq!(
            e,
            PlanError::NoRoomForPool {
                needed: 16 * MIB,
                largest: 8 * MIB
            }
        );
        assert!(plan(core::iter::empty()).is_err());
    }

    #[test]
    fn a_full_table_drops_the_smallest_ranges() {
        let mut free = FreeRam::new();
        for i in 0..MAX_FREE_RANGES as u64 {
            free.push(PhysRange {
                base: i * MIB,
                len: 2 * FRAME_SIZE,
            });
        }
        free.push(PhysRange {
            base: 900 * MIB,
            len: FRAME_SIZE,
        });
        assert_eq!(free.dropped, FRAME_SIZE);
        free.push(PhysRange {
            base: 901 * MIB,
            len: MIB,
        });
        assert_eq!(free.dropped, 3 * FRAME_SIZE);
        assert!(free.ranges().iter().any(|r| r.len == MIB));
    }
}
