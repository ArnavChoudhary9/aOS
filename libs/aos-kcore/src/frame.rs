//! A bitmap frame allocator over a caller-provided bitmap.
//!
//! Frames are indexed from 0; the caller maps indices to addresses. A set
//! bit means "in use". Allocation is first fit, scanning from the start:
//! simple, and fast enough for the kernel pool (at most 16 Ki frames).

/// Why [`BitmapAllocator::free`] or [`BitmapAllocator::reserve`] refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The range reaches past the last frame.
    OutOfRange,
    /// `free` named a frame that is not in use. Nothing was freed.
    NotAllocated,
}

pub struct BitmapAllocator<'a> {
    bitmap: &'a mut [u64],
    frames: usize,
    free: usize,
}

/// Bitmap words needed to track `frames` frames.
pub const fn words_for(frames: usize) -> usize {
    frames.div_ceil(64)
}

impl<'a> BitmapAllocator<'a> {
    /// Track `frames` frames, all initially free. `bitmap` may hold garbage.
    /// Returns `None` if it is shorter than [`words_for`]`(frames)`.
    pub fn new(bitmap: &'a mut [u64], frames: usize) -> Option<Self> {
        if bitmap.len() < words_for(frames) {
            return None;
        }
        bitmap.fill(0);
        Some(Self {
            bitmap,
            frames,
            free: frames,
        })
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn free_frames(&self) -> usize {
        self.free
    }

    pub fn is_used(&self, index: usize) -> bool {
        self.bitmap[index / 64] & (1 << (index % 64)) != 0
    }

    fn set(&mut self, index: usize, used: bool) {
        let bit = 1u64 << (index % 64);
        if used {
            self.bitmap[index / 64] |= bit;
        } else {
            self.bitmap[index / 64] &= !bit;
        }
    }

    fn end_of(&self, start: usize, count: usize) -> Result<usize, FrameError> {
        match start.checked_add(count) {
            Some(end) if end <= self.frames => Ok(end),
            _ => Err(FrameError::OutOfRange),
        }
    }

    /// Allocate `count` contiguous frames and return the first one's index.
    /// `None` if there is no such run, or if `count` is 0.
    pub fn alloc(&mut self, count: usize) -> Option<usize> {
        if count == 0 || count > self.free {
            return None;
        }
        let mut run = 0;
        let mut index = 0;
        while index < self.frames {
            // Skip a completely full word at once.
            if index % 64 == 0 && self.bitmap[index / 64] == u64::MAX {
                run = 0;
                index += 64;
                continue;
            }
            if self.is_used(index) {
                run = 0;
            } else {
                run += 1;
                if run == count {
                    let start = index + 1 - count;
                    for i in start..=index {
                        self.set(i, true);
                    }
                    self.free -= count;
                    return Some(start);
                }
            }
            index += 1;
        }
        None
    }

    /// Return frames to the allocator. All of them must be in use, so a
    /// double free is reported instead of corrupting the free count.
    pub fn free(&mut self, start: usize, count: usize) -> Result<(), FrameError> {
        let end = self.end_of(start, count)?;
        if (start..end).any(|i| !self.is_used(i)) {
            return Err(FrameError::NotAllocated);
        }
        for i in start..end {
            self.set(i, false);
        }
        self.free += count;
        Ok(())
    }

    /// Mark frames as in use. Overlapping earlier reservations or
    /// allocations is allowed.
    pub fn reserve(&mut self, start: usize, count: usize) -> Result<(), FrameError> {
        let end = self.end_of(start, count)?;
        for i in start..end {
            if !self.is_used(i) {
                self.set(i, true);
                self.free -= 1;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// xorshift64*: a small deterministic PRNG, to avoid a dependency.
    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
        }
    }

    #[test]
    fn round_trip_with_a_dirty_bitmap() {
        let mut words = [u64::MAX; 2];
        let mut a = BitmapAllocator::new(&mut words, 100).unwrap();
        assert_eq!(a.free_frames(), 100);
        let x = a.alloc(1).unwrap();
        let y = a.alloc(1).unwrap();
        assert_ne!(x, y);
        a.free(x, 1).unwrap();
        a.free(y, 1).unwrap();
        assert_eq!(a.free_frames(), 100);
    }

    #[test]
    fn too_small_a_bitmap_is_refused() {
        let mut words = [0; 1];
        assert!(BitmapAllocator::new(&mut words, 65).is_none());
        assert!(BitmapAllocator::new(&mut words, 64).is_some());
    }

    #[test]
    fn contiguous_runs_cross_words_and_skip_holes() {
        let mut words = [0; 3];
        let mut a = BitmapAllocator::new(&mut words, 192).unwrap();
        assert_eq!(a.alloc(60), Some(0));
        assert_eq!(a.alloc(10), Some(60));
        a.free(0, 60).unwrap();
        // The 60-frame hole is too small for 61.
        assert_eq!(a.alloc(61), Some(70));
        assert_eq!(a.alloc(60), Some(0));
    }

    #[test]
    fn full_words_are_skipped_correctly() {
        let mut words = [0; 3];
        let mut a = BitmapAllocator::new(&mut words, 192).unwrap();
        a.reserve(0, 128).unwrap();
        assert_eq!(a.alloc(2), Some(128));
    }

    #[test]
    fn exhaustion_returns_none() {
        let mut words = [0; 1];
        let mut a = BitmapAllocator::new(&mut words, 10).unwrap();
        assert_eq!(a.alloc(11), None);
        assert_eq!(a.alloc(0), None);
        assert_eq!(a.alloc(10), Some(0));
        assert_eq!(a.alloc(1), None);
    }

    #[test]
    fn bad_frees_change_nothing() {
        let mut words = [0; 1];
        let mut a = BitmapAllocator::new(&mut words, 10).unwrap();
        a.alloc(2).unwrap();
        // Frame 2 is free, so the whole call is refused.
        assert_eq!(a.free(0, 3), Err(FrameError::NotAllocated));
        assert_eq!(a.free_frames(), 8);
        assert_eq!(a.free(9, 2), Err(FrameError::OutOfRange));
        assert_eq!(a.free(usize::MAX, 2), Err(FrameError::OutOfRange));
        a.free(0, 2).unwrap();
        assert_eq!(a.free(0, 1), Err(FrameError::NotAllocated));
    }

    #[test]
    fn overlapping_reservations_count_once() {
        let mut words = [0; 1];
        let mut a = BitmapAllocator::new(&mut words, 20).unwrap();
        a.reserve(2, 5).unwrap();
        a.reserve(4, 8).unwrap();
        assert_eq!(a.free_frames(), 10);
        assert_eq!(a.reserve(19, 2), Err(FrameError::OutOfRange));
        assert_eq!(a.free_frames(), 10);
        assert_eq!(a.alloc(3), Some(12));
    }

    /// Random operations checked against a simple model: no frame is ever
    /// handed out twice, and `alloc` fails only when no run exists.
    #[test]
    fn random_operations_never_hand_out_a_frame_twice() {
        const FRAMES: usize = 300;
        for seed in 1..=20u64 {
            let mut rng = Rng(seed);
            let mut words = [0; words_for(FRAMES)];
            let mut a = BitmapAllocator::new(&mut words, FRAMES).unwrap();
            let mut used = [false; FRAMES];
            let mut live: Vec<(usize, usize)> = Vec::new();
            for step in 0..2000 {
                if live.is_empty() || rng.below(5) < 3 {
                    let n = 1 + rng.below(12);
                    let fits = used.split(|&u| u).any(|run| run.len() >= n);
                    match a.alloc(n) {
                        Some(start) => {
                            for slot in &mut used[start..start + n] {
                                assert!(!*slot, "seed {seed} step {step}: double handout");
                                *slot = true;
                            }
                            live.push((start, n));
                        }
                        None => assert!(!fits, "seed {seed} step {step}: missed a free run"),
                    }
                } else {
                    let (start, n) = live.swap_remove(rng.below(live.len()));
                    a.free(start, n).unwrap();
                    used[start..start + n].fill(false);
                }
                let model_free = used.iter().filter(|&&u| !u).count();
                assert_eq!(a.free_frames(), model_free, "seed {seed} step {step}");
            }
        }
    }
}
