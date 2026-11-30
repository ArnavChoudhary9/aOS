//! A mapped page of device registers.

use aos_kcore::FRAME_SIZE;

/// One page of memory-mapped registers, from
/// [`kspace::map_mmio`](super::kspace::map_mmio).
#[derive(Clone, Copy)]
pub struct Mmio {
    base: u64,
}

impl Mmio {
    pub(super) fn new(base: u64) -> Self {
        Self { base }
    }

    pub fn address(self) -> u64 {
        self.base
    }

    /// Rebuild from [`address`](Self::address), for code that keeps it in an
    /// atomic so that interrupt handlers need no lock.
    pub(super) fn from_address(base: u64) -> Self {
        Self { base }
    }

    /// The register at `offset`.
    fn register(self, offset: u64) -> *mut u32 {
        assert!(
            offset < FRAME_SIZE && offset.is_multiple_of(4),
            "bad register offset {offset:#x}"
        );
        (self.base + offset) as *mut u32
    }

    pub fn read(self, offset: u64) -> u32 {
        // SAFETY: an aligned address inside a mapped register page.
        unsafe { self.register(offset).read_volatile() }
    }

    /// # Safety
    /// A register write reconfigures hardware: the value must be one the
    /// device and the rest of the kernel can cope with.
    pub unsafe fn write(self, offset: u64, value: u32) {
        // SAFETY: as in `read`; the effect is the caller's contract.
        unsafe { self.register(offset).write_volatile(value) };
    }
}
