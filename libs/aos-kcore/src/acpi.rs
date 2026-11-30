//! Just enough ACPI: find the MADT, which describes the interrupt
//! controllers.
//!
//! The firmware leaves a chain of tables in physical memory:
//!
//! ```text
//! RSDP ──► XSDT (64-bit pointers) ──► … "APIC" (the MADT) …
//!     └──► RSDT (32-bit pointers)     used when there is no XSDT
//! ```
//!
//! Every table carries a checksum: all its bytes add up to 0 (mod 256). The
//! parser reads through [`PhysMemory`], so it can be tested on made-up
//! tables.

/// Read access to physical memory.
pub trait PhysMemory {
    /// Fill `buf` from physical address `phys`. `false` if that can't be read.
    fn read(&mut self, phys: u64, buf: &mut [u8]) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcpiError {
    /// This physical address can't be read.
    Unreadable(u64),
    /// No "RSD PTR " where the RSDP should be.
    NoRsdp,
    /// The table at this address has the wrong checksum.
    BadChecksum(u64),
    /// The table at this address, or an entry in it, has an impossible length.
    BadLength(u64),
    /// The root table has the wrong signature.
    BadRoot(u64),
    NoMadt,
    /// More I/O APICs or overrides than the parser keeps.
    TooMany,
}

pub const MAX_IO_APICS: usize = 4;
pub const MAX_OVERRIDES: usize = 16;

/// Tables larger than this are treated as corrupt.
const MAX_TABLE: u32 = 64 * 1024;
/// The header every table after the RSDP starts with.
const HEADER: u32 = 36;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IoApicInfo {
    pub id: u8,
    /// Physical address of its registers.
    pub address: u32,
    /// The first global system interrupt (GSI) it handles.
    pub gsi_base: u32,
}

/// "ISA interrupt `source` is really wired to GSI `gsi`."
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Override {
    pub source: u8,
    pub gsi: u32,
    /// Polarity in bits 0–1, trigger mode in bits 2–3.
    pub flags: u16,
}

/// How to program the I/O APIC for one interrupt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IrqRoute {
    pub gsi: u32,
    pub active_low: bool,
    pub level_triggered: bool,
}

/// What the Multiple APIC Description Table says.
#[derive(Clone, Copy, Debug)]
pub struct Madt {
    /// Physical address of each CPU's local APIC registers.
    pub lapic_address: u64,
    /// Enabled processors.
    pub cpus: u32,
    io_apics: [IoApicInfo; MAX_IO_APICS],
    io_apic_count: usize,
    overrides: [Override; MAX_OVERRIDES],
    override_count: usize,
}

impl Madt {
    pub fn io_apics(&self) -> &[IoApicInfo] {
        &self.io_apics[..self.io_apic_count]
    }

    pub fn overrides(&self) -> &[Override] {
        &self.overrides[..self.override_count]
    }

    /// Where ISA interrupt `irq` arrives. Without an override it is the GSI
    /// of the same number, edge-triggered and active high, as on the ISA bus.
    pub fn isa_route(&self, irq: u8) -> IrqRoute {
        match self.overrides().iter().find(|o| o.source == irq) {
            // 0b00 means "as the bus does it"; 0b11 is the other choice.
            Some(o) => IrqRoute {
                gsi: o.gsi,
                active_low: o.flags & 0b11 == 0b11,
                level_triggered: (o.flags >> 2) & 0b11 == 0b11,
            },
            None => IrqRoute {
                gsi: u32::from(irq),
                active_low: false,
                level_triggered: false,
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Acpi {
    /// RSDP revision: 0 is ACPI 1.0, 2 and later have an XSDT.
    pub revision: u8,
    pub used_xsdt: bool,
    pub madt: Madt,
}

fn read<const N: usize>(mem: &mut impl PhysMemory, phys: u64) -> Result<[u8; N], AcpiError> {
    let mut buf = [0; N];
    if mem.read(phys, &mut buf) {
        Ok(buf)
    } else {
        Err(AcpiError::Unreadable(phys))
    }
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("eight bytes"))
}

fn checksum_ok(mem: &mut impl PhysMemory, phys: u64, len: u32) -> Result<(), AcpiError> {
    let mut sum = 0u8;
    let mut chunk = [0u8; 64];
    let mut done = 0;
    while done < len {
        let part = &mut chunk[..(len - done).min(64) as usize];
        let at = phys + u64::from(done);
        if !mem.read(at, part) {
            return Err(AcpiError::Unreadable(at));
        }
        sum = part.iter().fold(sum, |s, &b| s.wrapping_add(b));
        done += part.len() as u32;
    }
    match sum {
        0 => Ok(()),
        _ => Err(AcpiError::BadChecksum(phys)),
    }
}

/// Check a table's length and checksum; return its signature and length.
fn table(mem: &mut impl PhysMemory, phys: u64) -> Result<([u8; 4], u32), AcpiError> {
    let header = read::<8>(mem, phys)?;
    let len = u32_at(&header, 4);
    if !(HEADER..=MAX_TABLE).contains(&len) {
        return Err(AcpiError::BadLength(phys));
    }
    checksum_ok(mem, phys, len)?;
    Ok((header[..4].try_into().expect("four bytes"), len))
}

/// Parse from the RSDP at physical address `rsdp` down to the MADT.
pub fn parse(mem: &mut impl PhysMemory, rsdp: u64) -> Result<Acpi, AcpiError> {
    // The ACPI 1.0 RSDP: 20 bytes.
    let v1 = read::<20>(mem, rsdp)?;
    if &v1[..8] != b"RSD PTR " {
        return Err(AcpiError::NoRsdp);
    }
    checksum_ok(mem, rsdp, 20)?;
    let revision = v1[15];
    let mut root = u64::from(u32_at(&v1, 16));
    let mut used_xsdt = false;
    if revision >= 2 {
        let v2 = read::<36>(mem, rsdp)?;
        let len = u32_at(&v2, 20);
        if !(36..=256).contains(&len) {
            return Err(AcpiError::BadLength(rsdp));
        }
        checksum_ok(mem, rsdp, len)?;
        let xsdt = u64_at(&v2, 24);
        if xsdt != 0 {
            (root, used_xsdt) = (xsdt, true);
        }
    }

    let (signature, len) = table(mem, root)?;
    let (expected, width) = if used_xsdt {
        (*b"XSDT", 8)
    } else {
        (*b"RSDT", 4)
    };
    if signature != expected {
        return Err(AcpiError::BadRoot(root));
    }
    for i in 0..(len - HEADER) / width {
        let at = root + u64::from(HEADER + i * width);
        let entry = if used_xsdt {
            u64::from_le_bytes(read::<8>(mem, at)?)
        } else {
            u64::from(u32::from_le_bytes(read::<4>(mem, at)?))
        };
        // Only the MADT is checked: a broken table we don't use is no
        // reason to stop.
        if read::<4>(mem, entry)? == *b"APIC" {
            let (_, len) = table(mem, entry)?;
            return Ok(Acpi {
                revision,
                used_xsdt,
                madt: madt(mem, entry, len)?,
            });
        }
    }
    Err(AcpiError::NoMadt)
}

fn madt(mem: &mut impl PhysMemory, phys: u64, len: u32) -> Result<Madt, AcpiError> {
    // After the header: LAPIC address and flags, then variable-length entries.
    const ENTRIES: u32 = HEADER + 8;
    if len < ENTRIES {
        return Err(AcpiError::BadLength(phys));
    }
    let mut madt = Madt {
        lapic_address: u64::from(u32::from_le_bytes(read::<4>(
            mem,
            phys + u64::from(HEADER),
        )?)),
        cpus: 0,
        io_apics: [IoApicInfo::default(); MAX_IO_APICS],
        io_apic_count: 0,
        overrides: [Override::default(); MAX_OVERRIDES],
        override_count: 0,
    };
    let mut offset = ENTRIES;
    while offset + 2 <= len {
        let at = phys + u64::from(offset);
        let [kind, size] = read::<2>(mem, at)?;
        // A size below 2 would loop forever.
        if size < 2 || offset + u32::from(size) > len {
            return Err(AcpiError::BadLength(at));
        }
        let need = |n: u8| {
            if size >= n {
                Ok(())
            } else {
                Err(AcpiError::BadLength(at))
            }
        };
        match kind {
            // Processor local APIC. Flag bit 0: enabled.
            0 => {
                need(8)?;
                madt.cpus += u32::from(read::<8>(mem, at)?[4] & 1);
            }
            // I/O APIC.
            1 => {
                need(12)?;
                let e = read::<12>(mem, at)?;
                *madt
                    .io_apics
                    .get_mut(madt.io_apic_count)
                    .ok_or(AcpiError::TooMany)? = IoApicInfo {
                    id: e[2],
                    address: u32_at(&e, 4),
                    gsi_base: u32_at(&e, 8),
                };
                madt.io_apic_count += 1;
            }
            // Interrupt source override. Bus 0 (ISA) is the only one defined.
            2 => {
                need(10)?;
                let e = read::<10>(mem, at)?;
                if e[2] == 0 {
                    *madt
                        .overrides
                        .get_mut(madt.override_count)
                        .ok_or(AcpiError::TooMany)? = Override {
                        source: e[3],
                        gsi: u32_at(&e, 4),
                        flags: u16::from_le_bytes([e[8], e[9]]),
                    };
                    madt.override_count += 1;
                }
            }
            // 64-bit LAPIC address, replacing the 32-bit one.
            5 => {
                need(12)?;
                madt.lapic_address = u64_at(&read::<12>(mem, at)?, 4);
            }
            _ => {}
        }
        offset += u32::from(size);
    }
    Ok(madt)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0xf_0000;
    const RSDP: u64 = BASE;
    const ROOT: u64 = BASE + 0x100;
    const OTHER: u64 = BASE + 0x200;
    const MADT_AT: u64 = BASE + 0x300;

    struct Ram(Vec<u8>);

    impl PhysMemory for Ram {
        fn read(&mut self, phys: u64, buf: &mut [u8]) -> bool {
            let Some(start) = phys.checked_sub(BASE).map(|s| s as usize) else {
                return false;
            };
            match self.0.get(start..start + buf.len()) {
                Some(bytes) => {
                    buf.copy_from_slice(bytes);
                    true
                }
                None => false,
            }
        }
    }

    impl Ram {
        fn put(&mut self, at: u64, bytes: &[u8]) {
            let start = (at - BASE) as usize;
            self.0[start..start + bytes.len()].copy_from_slice(bytes);
        }
    }

    /// Set the byte at `at` so that `bytes` sums to 0.
    fn seal(bytes: &mut [u8], at: usize) {
        bytes[at] = 0;
        let sum = bytes.iter().fold(0u8, |s, &b| s.wrapping_add(b));
        bytes[at] = sum.wrapping_neg();
    }

    fn sdt(signature: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut t = vec![0; 36];
        t[..4].copy_from_slice(signature);
        t.extend_from_slice(body);
        let len = t.len() as u32;
        t[4..8].copy_from_slice(&len.to_le_bytes());
        seal(&mut t, 9);
        t
    }

    /// Like q35: one CPU, one I/O APIC, IRQ0 → GSI 2, IRQ9 level/high.
    fn q35_entries() -> Vec<u8> {
        let mut e = vec![0, 8, 0, 0, 1, 0, 0, 0];
        e.extend([1, 12, 0, 0]);
        e.extend(0xfec0_0000u32.to_le_bytes());
        e.extend(0u32.to_le_bytes());
        for (source, gsi, flags) in [(0u8, 2u32, 0u16), (9, 9, 0x0d)] {
            e.extend([2, 10, 0, source]);
            e.extend(gsi.to_le_bytes());
            e.extend(flags.to_le_bytes());
        }
        // An entry type the parser skips.
        e.extend([4, 6, 0xff, 0, 0, 1]);
        e
    }

    fn tables(revision: u8, entries: &[u8]) -> Ram {
        let mut ram = Ram(vec![0; 0x1000]);
        let mut rsdp = vec![0; 36];
        rsdp[..8].copy_from_slice(b"RSD PTR ");
        rsdp[15] = revision;
        let (root_sig, pointers): (&[u8; 4], Vec<u8>) = if revision >= 2 {
            rsdp[20..24].copy_from_slice(&36u32.to_le_bytes());
            rsdp[24..32].copy_from_slice(&ROOT.to_le_bytes());
            let p = [OTHER, MADT_AT].iter().flat_map(|a| a.to_le_bytes());
            (b"XSDT", p.collect())
        } else {
            rsdp[16..20].copy_from_slice(&(ROOT as u32).to_le_bytes());
            let p = [OTHER, MADT_AT]
                .iter()
                .flat_map(|a| (*a as u32).to_le_bytes());
            (b"RSDT", p.collect())
        };
        seal(&mut rsdp[..20], 8);
        if revision >= 2 {
            seal(&mut rsdp, 32);
        }
        ram.put(RSDP, &rsdp);
        ram.put(ROOT, &sdt(root_sig, &pointers));
        // Deliberately bad checksum: nobody should care.
        let mut other = sdt(b"FACP", &[1, 2, 3]);
        other[9] ^= 1;
        ram.put(OTHER, &other);
        let mut body = 0xfee0_0000u32.to_le_bytes().to_vec();
        body.extend(1u32.to_le_bytes());
        body.extend_from_slice(entries);
        ram.put(MADT_AT, &sdt(b"APIC", &body));
        ram
    }

    #[test]
    fn parses_an_acpi_1_rsdt() {
        let acpi = parse(&mut tables(0, &q35_entries()), RSDP).unwrap();
        assert!(!acpi.used_xsdt);
        let m = acpi.madt;
        assert_eq!(m.lapic_address, 0xfee0_0000);
        assert_eq!(m.cpus, 1);
        assert_eq!(
            m.io_apics(),
            [IoApicInfo {
                id: 0,
                address: 0xfec0_0000,
                gsi_base: 0
            }]
        );
        assert_eq!(m.overrides().len(), 2);
    }

    #[test]
    fn prefers_the_xsdt() {
        let acpi = parse(&mut tables(2, &q35_entries()), RSDP).unwrap();
        assert!(acpi.used_xsdt);
        assert_eq!(acpi.revision, 2);
        assert_eq!(acpi.madt.cpus, 1);
    }

    #[test]
    fn overrides_decide_where_isa_irqs_arrive() {
        let m = parse(&mut tables(0, &q35_entries()), RSDP).unwrap().madt;
        let route = |gsi, active_low, level_triggered| IrqRoute {
            gsi,
            active_low,
            level_triggered,
        };
        assert_eq!(m.isa_route(0), route(2, false, false), "the PIT");
        assert_eq!(m.isa_route(9), route(9, false, true), "level, high");
        assert_eq!(m.isa_route(4), route(4, false, false), "no override");
    }

    #[test]
    fn active_low_and_a_64_bit_lapic_address() {
        let mut e = vec![2, 10, 0, 5, 5, 0, 0, 0, 0x0f, 0];
        e.extend([5, 12, 0, 0]);
        e.extend(0x1_fee0_0000u64.to_le_bytes());
        let m = parse(&mut tables(0, &e), RSDP).unwrap().madt;
        assert!(m.isa_route(5).active_low && m.isa_route(5).level_triggered);
        assert_eq!(m.lapic_address, 0x1_fee0_0000);
    }

    #[test]
    fn a_corrupt_table_is_refused() {
        for at in [RSDP + 16, ROOT + 36, MADT_AT + 40] {
            let mut ram = tables(0, &q35_entries());
            ram.0[(at - BASE) as usize] ^= 0x80;
            assert!(
                matches!(parse(&mut ram, RSDP), Err(AcpiError::BadChecksum(_))),
                "flipped {at:#x}"
            );
        }
    }

    #[test]
    fn bad_entry_lengths_end_the_parse() {
        for entries in [
            vec![0, 0],        // would never advance
            vec![0, 1, 0],     // shorter than its own header
            vec![1, 12, 0, 0], // runs past the table
            vec![1, 4, 0, 0],  // too short for an I/O APIC
        ] {
            assert!(
                matches!(
                    parse(&mut tables(0, &entries), RSDP),
                    Err(AcpiError::BadLength(_))
                ),
                "{entries:?}"
            );
        }
    }

    #[test]
    fn missing_pieces_are_errors() {
        let mut ram = tables(0, &[]);
        assert_eq!(parse(&mut ram, RSDP + 16).unwrap_err(), AcpiError::NoRsdp);
        assert_eq!(parse(&mut ram, 0).unwrap_err(), AcpiError::Unreadable(0));
        ram.put(MADT_AT, &sdt(b"SSDT", &[0; 8]));
        assert_eq!(parse(&mut ram, RSDP).unwrap_err(), AcpiError::NoMadt);
    }

    #[test]
    fn more_io_apics_than_fit() {
        let one = [1, 12, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let entries = one.repeat(MAX_IO_APICS + 1);
        assert_eq!(
            parse(&mut tables(0, &entries), RSDP).unwrap_err(),
            AcpiError::TooMany
        );
    }
}
