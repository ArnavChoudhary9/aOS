//! Reading the firmware's ACPI tables. The parsing itself is in
//! [`aos_kcore::acpi`], where it is tested on the host.

use aos_kcore::acpi::{self, Acpi, AcpiError, PhysMemory};

use super::kspace;

struct Firmware;

impl PhysMemory for Firmware {
    fn read(&mut self, phys: u64, buf: &mut [u8]) -> bool {
        // SAFETY: the addresses come from the bootloader and the firmware's
        // own tables, which are ordinary memory (RAM or BIOS ROM). A corrupt
        // pointer into device space is a firmware bug we can't detect.
        unsafe { kspace::copy_from_phys(phys, buf) }
    }
}

/// Parse the tables, starting from the RSDP at physical address `rsdp`.
pub fn read(rsdp: u64) -> Result<Acpi, AcpiError> {
    acpi::parse(&mut Firmware, rsdp)
}
