//! The boot information: what the kernel tells the first process about the
//! machine, in read-only memory.
//!
//! **It never holds a kernel virtual address,** which would undo KASLR. Every
//! address here is physical.
//!
//! The layout has no padding the compiler chose: each gap is a `reserved`
//! field, so the kernel can copy the struct out byte for byte.

/// `"aOSboot1"`.
pub const MAGIC: u64 = u64::from_le_bytes(*b"aOSboot1");

pub const MAX_MEMORY_REGIONS: usize = 128;
pub const MAX_MODULES: usize = 8;
pub const CMDLINE_LEN: usize = 256;
pub const MODULE_NAME_LEN: usize = 32;

/// What a [`MemoryRegion`] is.
pub mod memory {
    pub const OTHER: u32 = 0;
    pub const USABLE: u32 = 1;
    pub const RESERVED: u32 = 2;
    pub const ACPI_RECLAIMABLE: u32 = 3;
    pub const ACPI_NVS: u32 = 4;
    pub const BAD: u32 = 5;
    pub const BOOTLOADER: u32 = 6;
    pub const KERNEL_AND_MODULES: u32 = 7;
    pub const FRAMEBUFFER: u32 = 8;
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct MemoryRegion {
    pub base: u64,
    pub len: u64,
    /// One of [`memory`].
    pub kind: u32,
    pub reserved: u32,
}

impl MemoryRegion {
    pub const EMPTY: MemoryRegion = MemoryRegion {
        base: 0,
        len: 0,
        kind: memory::OTHER,
        reserved: 0,
    };
}

/// A file the bootloader loaded beside the kernel.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Module {
    /// The file name, padded with zeros.
    pub name: [u8; MODULE_NAME_LEN],
    /// Physical address.
    pub base: u64,
    pub len: u64,
}

impl Module {
    pub const EMPTY: Module = Module {
        name: [0; MODULE_NAME_LEN],
        base: 0,
        len: 0,
    };

    pub fn name(&self) -> &str {
        let len = self.name.iter().position(|&b| b == 0);
        core::str::from_utf8(&self.name[..len.unwrap_or(MODULE_NAME_LEN)]).unwrap_or("")
    }
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Framebuffer {
    /// Physical address; 0 if there is no framebuffer.
    pub base: u64,
    pub width: u32,
    pub height: u32,
    /// Bytes per row.
    pub pitch: u32,
    pub bits_per_pixel: u32,
}

impl Framebuffer {
    pub const NONE: Framebuffer = Framebuffer {
        base: 0,
        width: 0,
        height: 0,
        pitch: 0,
        bits_per_pixel: 0,
    };
}

#[derive(Clone, Copy)]
#[repr(C)]
pub struct BootInfo {
    pub magic: u64,
    pub kabi_major: u16,
    pub kabi_minor: u16,
    /// 1 if layouts are randomized, 0 with `aslr=off`.
    pub aslr: u32,
    /// The time-stamp counter's frequency, so userspace can tell time.
    pub tsc_hz: u64,
    /// Physical address of the ACPI root pointer.
    pub rsdp: u64,
    /// Random bytes for a program on a CPU without `rdrand`.
    pub boot_seed: [u8; 32],
    pub cmdline: [u8; CMDLINE_LEN],
    pub cmdline_len: u32,
    /// How many entries of `memory`, and of `modules`, are used.
    pub memory_count: u32,
    pub module_count: u32,
    pub reserved: u32,
    pub framebuffer: Framebuffer,
    pub memory: [MemoryRegion; MAX_MEMORY_REGIONS],
    pub modules: [Module; MAX_MODULES],
}

impl BootInfo {
    pub fn cmdline(&self) -> &str {
        let len = (self.cmdline_len as usize).min(CMDLINE_LEN);
        core::str::from_utf8(&self.cmdline[..len]).unwrap_or("")
    }

    pub fn memory(&self) -> &[MemoryRegion] {
        &self.memory[..(self.memory_count as usize).min(MAX_MEMORY_REGIONS)]
    }

    pub fn modules(&self) -> &[Module] {
        &self.modules[..(self.module_count as usize).min(MAX_MODULES)]
    }
}

const _: () = {
    // No hidden padding: the size is the sum of the fields.
    let fields = 8
        + 2
        + 2
        + 4
        + 8
        + 8
        + 32
        + CMDLINE_LEN
        + 4 * 4
        + size_of::<Framebuffer>()
        + size_of::<[MemoryRegion; MAX_MEMORY_REGIONS]>()
        + size_of::<[Module; MAX_MODULES]>();
    assert!(size_of::<BootInfo>() == fields);
    assert!(size_of::<MemoryRegion>() == 8 + 8 + 4 + 4);
    assert!(size_of::<Module>() == MODULE_NAME_LEN + 8 + 8);
    assert!(size_of::<Framebuffer>() == 8 + 4 * 4);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_the_space_a_layout_reserves() {
        // `aos-loader` sets four pages aside for it.
        assert!(size_of::<BootInfo>() <= 4 * 4096);
    }

    #[test]
    fn module_names() {
        let mut m = Module::EMPTY;
        assert_eq!(m.name(), "");
        m.name[..4].copy_from_slice(b"abcd");
        assert_eq!(m.name(), "abcd");
        m.name = [b'x'; MODULE_NAME_LEN];
        assert_eq!(m.name().len(), MODULE_NAME_LEN);
    }

    #[test]
    fn magic_spells_the_name() {
        assert_eq!(&MAGIC.to_le_bytes(), b"aOSboot1");
    }
}
