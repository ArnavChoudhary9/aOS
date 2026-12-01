//! Where the parts of a process go in its address space.
//!
//! Each part gets its own randomly chosen, 2 MiB-aligned slot, so knowing
//! where one is says nothing about the others. Used by the kernel for
//! rootsrv, and later by every service that starts processes.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod entropy;

pub use entropy::{Entropy, Rng};

pub const PAGE: u64 = 4096;
/// The alignment of every randomly chosen slot.
pub const SLOT: u64 = 2 << 20;

/// Random slots are chosen in `LOWEST..HIGHEST`. Above 4 GiB, so a small
/// number mistaken for a pointer faults.
pub const LOWEST: u64 = 1 << 32;
pub const HIGHEST: u64 = 0x0000_7fff_0000_0000;

/// A thread's initial stack.
pub const STACK_PAGES: u64 = 16;
/// Address space set aside for the heap to grow into.
pub const HEAP_RESERVE: u64 = 1 << 32;

// With randomization off (`aslr=off`), everything is where these say.
pub const FIXED_IMAGE: u64 = 0x0000_0001_0000_0000;
pub const FIXED_HEAP: u64 = 0x0000_0002_0000_0000;
pub const FIXED_STARTUP: u64 = 0x0000_0004_0000_0000;
pub const FIXED_IPC_BUFFER: u64 = 0x0000_0004_0100_0000;
pub const FIXED_CRASH_RING: u64 = 0x0000_0004_0200_0000;
pub const FIXED_STACK_TOP: u64 = 0x0000_7000_0000_0000;

/// The pages a program covers, in its own file's addresses.
#[derive(Clone, Copy, Debug)]
pub struct Image {
    pub start: u64,
    pub end: u64,
    /// It can only be loaded at those addresses (`ET_EXEC`).
    pub fixed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Added to every address in the program file. 0 for a fixed program.
    pub bias: u64,
    /// Where the program's first page lands.
    pub image_base: u64,
    /// One past the stack; the initial stack pointer is just below.
    pub stack_top: u64,
    /// The lowest stack page. The page below it stays unmapped.
    pub stack_bottom: u64,
    pub heap_base: u64,
    /// What a new process is told: bootinfo for rootsrv.
    pub startup_page: u64,
    pub ipc_buffer: u64,
    pub crash_ring: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutError {
    /// The program's addresses are not page-aligned, are empty, or lie
    /// outside user memory.
    BadImage,
    /// A fixed program sits where something else must go.
    Collision,
}

/// A range that is taken: start and end.
#[derive(Clone, Copy, Default)]
struct Range(u64, u64);

/// Lowest address a program may occupy, and one past the highest.
const USER_MIN: u64 = 0x1_0000;
const USER_TOP: u64 = 0x0000_7fff_ffff_f000;

struct Taken {
    ranges: [Range; 8],
    len: usize,
}

impl Taken {
    /// Whether `start..end`, with a slot's gap on each side, is free.
    fn is_free(&self, start: u64, end: u64) -> bool {
        self.ranges[..self.len]
            .iter()
            .all(|r| end.saturating_add(SLOT) <= r.0 || start >= r.1.saturating_add(SLOT))
    }

    fn add(&mut self, start: u64, end: u64) {
        self.ranges[self.len] = Range(start, end);
        self.len += 1;
    }

    /// A random free slot for `size` bytes.
    fn place(&mut self, rng: &mut impl Rng, size: u64) -> u64 {
        let slots = (HIGHEST - LOWEST - size.next_multiple_of(SLOT)) / SLOT + 1;
        loop {
            // The bias of `%` is negligible: far fewer slots than 2^64.
            let start = LOWEST + rng.next_u64() % slots * SLOT;
            if self.is_free(start, start + size) {
                self.add(start, start + size);
                return start;
            }
        }
    }

    fn claim(&mut self, start: u64, size: u64) -> Result<u64, LayoutError> {
        if !self.is_free(start, start + size) {
            return Err(LayoutError::Collision);
        }
        self.add(start, start + size);
        Ok(start)
    }
}

impl Layout {
    /// Choose a layout for `image`: random if there is an `rng`, otherwise
    /// the fixed addresses.
    pub fn new(image: Image, mut rng: Option<&mut impl Rng>) -> Result<Layout, LayoutError> {
        let Image { start, end, fixed } = image;
        let aligned = start.is_multiple_of(PAGE) && end.is_multiple_of(PAGE);
        // Far smaller than the space slots come from, so one always fits.
        let fits = end > start && end - start <= 1 << 40;
        if !aligned || !fits || (fixed && !(start >= USER_MIN && end <= USER_TOP)) {
            return Err(LayoutError::BadImage);
        }
        let size = end - start;
        // The stack with its guard page below.
        let stack_size = (STACK_PAGES + 1) * PAGE;
        let mut taken = Taken {
            ranges: [Range::default(); 8],
            len: 0,
        };
        // A fixed program first: the rest must keep clear of it.
        if fixed {
            taken.add(start, end);
        }
        let mut put = |fixed_at: u64, size: u64| match rng.as_deref_mut() {
            Some(rng) => Ok(taken.place(rng, size)),
            None => taken.claim(fixed_at, size),
        };
        let image_base = if fixed {
            start
        } else {
            put(FIXED_IMAGE, size)?
        };
        let heap_base = put(FIXED_HEAP, HEAP_RESERVE)?;
        let startup_page = put(FIXED_STARTUP, 4 * PAGE)?;
        let ipc_buffer = put(FIXED_IPC_BUFFER, PAGE)?;
        let crash_ring = put(FIXED_CRASH_RING, PAGE)?;
        let guard = put(FIXED_STACK_TOP - stack_size, stack_size)?;
        Ok(Layout {
            // Wraps for a position-independent program linked above where it
            // lands; adding the bias wraps back.
            bias: image_base.wrapping_sub(start),
            image_base,
            stack_top: guard + stack_size,
            stack_bottom: guard + PAGE,
            heap_base,
            startup_page,
            ipc_buffer,
            crash_ring,
        })
    }
}

#[cfg(test)]
mod tests;
