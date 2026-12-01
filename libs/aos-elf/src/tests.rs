//! Tests on hand-built ELF files: a good one, and many broken ones.

use super::*;

const PHOFF: usize = 64;
const TEXT_OFFSET: u64 = 0x1000;
const DATA_OFFSET: u64 = 0x2000;
const FILE_LEN: usize = 0x3000;

/// (type, flags, file offset, address, file size, memory size)
type Header = (u32, u32, u64, u64, u64, u64);

const R: u32 = 4;

/// A small static-PIE: code at 0x1000, then data at 0x2000 holding the
/// dynamic section, a relocation table and a word to relocate.
struct Fixture {
    kind: u16,
    entry: u64,
    headers: Vec<Header>,
    dynamic: Vec<(u64, u64)>,
    /// (offset, info, addend)
    rela: Vec<(u64, u64, u64)>,
}

const DYNAMIC_AT: u64 = 0x2000;
const RELA_AT: u64 = 0x2100;
const TARGET: u64 = 0x2800;

impl Fixture {
    fn new() -> Self {
        Fixture {
            kind: ET_DYN,
            entry: 0x1010,
            headers: vec![
                (PT_LOAD, R | PF_X, TEXT_OFFSET, 0x1000, 0x200, 0x200),
                // 0x1000 bytes from the file, then bss.
                (PT_LOAD, R | PF_W, DATA_OFFSET, 0x2000, 0x1000, 0x2800),
                (PT_DYNAMIC, R | PF_W, DATA_OFFSET, DYNAMIC_AT, 0x40, 0x40),
            ],
            dynamic: vec![
                (DT_RELA, RELA_AT),
                (DT_RELASZ, 24),
                (DT_RELAENT, 24),
                (DT_NULL, 0),
            ],
            rela: vec![(TARGET, u64::from(R_X86_64_RELATIVE), 0x1010)],
        }
    }

    fn build(&self) -> Vec<u8> {
        let mut f = vec![0u8; FILE_LEN];
        let mut put = |at: usize, b: &[u8]| f[at..at + b.len()].copy_from_slice(b);
        put(0, b"\x7fELF\x02\x01\x01");
        put(16, &self.kind.to_le_bytes());
        put(18, &EM_X86_64.to_le_bytes());
        put(24, &self.entry.to_le_bytes());
        put(32, &(PHOFF as u64).to_le_bytes());
        put(54, &(PROGRAM_HEADER_SIZE as u16).to_le_bytes());
        put(56, &(self.headers.len() as u16).to_le_bytes());
        for (i, &(kind, flags, offset, address, file, memory)) in self.headers.iter().enumerate() {
            let at = PHOFF + i * PROGRAM_HEADER_SIZE;
            put(at, &kind.to_le_bytes());
            put(at + 4, &flags.to_le_bytes());
            for (field, value) in [(8, offset), (16, address), (32, file), (40, memory)] {
                put(at + field, &value.to_le_bytes());
            }
        }
        for (i, &(tag, value)) in self.dynamic.iter().enumerate() {
            let at = DATA_OFFSET as usize + i * 16;
            put(at, &tag.to_le_bytes());
            put(at + 8, &value.to_le_bytes());
        }
        for (i, &(offset, info, addend)) in self.rela.iter().enumerate() {
            let at = (DATA_OFFSET + (RELA_AT - 0x2000)) as usize + i * 24;
            put(at, &offset.to_le_bytes());
            put(at + 8, &info.to_le_bytes());
            put(at + 16, &addend.to_le_bytes());
        }
        put(TEXT_OFFSET as usize, &[0xC3; 0x200]);
        f
    }

    fn error(&self) -> Error {
        Elf::parse(&self.build()).expect_err("should be refused")
    }
}

fn with(change: impl FnOnce(&mut Fixture)) -> Fixture {
    let mut f = Fixture::new();
    change(&mut f);
    f
}

#[test]
fn parses_a_static_pie() {
    let file = Fixture::new().build();
    let elf = Elf::parse(&file).unwrap();
    assert_eq!(elf.kind, Kind::PositionIndependent);
    assert_eq!(elf.entry, 0x1010);
    assert_eq!(elf.span(), (0x1000, 0x5000));
    let [text, data] = elf.segments() else {
        panic!("two segments")
    };
    assert!(text.executable && !text.writable);
    assert_eq!(text.data, &[0xC3; 0x200]);
    assert!(data.writable && !data.executable);
    assert_eq!((data.data.len(), data.memory_size), (0x1000, 0x2800));
    assert_eq!(
        elf.relocations().collect::<Vec<_>>(),
        [Relocation {
            offset: TARGET,
            addend: 0x1010
        }]
    );
}

#[test]
fn parses_a_fixed_executable() {
    let f = with(|f| {
        f.kind = ET_EXEC;
        f.headers.truncate(2);
    });
    let file = f.build();
    let elf = Elf::parse(&file).unwrap();
    assert_eq!(elf.kind, Kind::Fixed);
    assert_eq!(elf.relocations().count(), 0);
}

#[test]
fn relocation_may_target_bss_and_none_is_skipped() {
    let f = with(|f| {
        // The last 8 bytes of the data segment, past its file data.
        f.rela = vec![
            (0x47f8, u64::from(R_X86_64_RELATIVE), 1),
            (0, u64::from(R_X86_64_NONE), 0),
        ];
        f.dynamic[1].1 = 48;
    });
    assert_eq!(Elf::parse(&f.build()).unwrap().relocations().count(), 1);
}

#[test]
fn refuses_other_machines_and_types() {
    let good = Fixture::new().build();
    for (at, value, error) in [
        (0, 0, Error::NotElf),
        (4, 1, Error::WrongMachine),   // 32-bit
        (5, 2, Error::WrongMachine),   // big-endian
        (18, 40, Error::WrongMachine), // ARM
        (16, 1, Error::WrongType),     // relocatable object
        (16, 4, Error::WrongType),     // core dump
        (54, 32, Error::BadProgramHeaders),
    ] {
        let mut file = good.clone();
        file[at] = value;
        assert_eq!(Elf::parse(&file).unwrap_err(), error, "byte {at}");
    }
}

#[test]
fn refuses_what_needs_a_dynamic_linker_or_tls() {
    assert_eq!(
        with(|f| f.headers[2].0 = PT_INTERP).error(),
        Error::DynamicallyLinked
    );
    assert_eq!(
        with(|f| f.headers[2].0 = PT_TLS).error(),
        Error::ThreadLocalStorage
    );
    assert_eq!(
        with(|f| f.dynamic[2] = (DT_NEEDED, 1)).error(),
        Error::DynamicallyLinked
    );
    assert_eq!(
        with(|f| f.dynamic[2] = (DT_PLTRELSZ, 24)).error(),
        Error::DynamicallyLinked
    );
    for tag in [DT_REL, DT_RELR, DT_TEXTREL] {
        assert_eq!(
            with(|f| f.dynamic[2] = (tag, 0)).error(),
            Error::BadDynamicSection
        );
    }
}

#[test]
fn refuses_other_relocations() {
    // R_X86_64_64, which needs a symbol lookup.
    assert_eq!(
        with(|f| f.rela[0].1 = 1).error(),
        Error::UnsupportedRelocation(1)
    );
    // RELATIVE must not name a symbol.
    assert_eq!(
        with(|f| f.rela[0].1 |= 5 << 32).error(),
        Error::UnsupportedRelocation(R_X86_64_RELATIVE)
    );
}

#[test]
fn refuses_relocations_outside_data() {
    for offset in [
        0x1100,       // in code
        0x4800,       // just past the data segment
        0x47fc,       // straddles its end
        0x2804,       // misaligned
        0x10_0000,    // nowhere
        u64::MAX - 7, // would overflow
    ] {
        assert_eq!(
            with(|f| f.rela[0].0 = offset).error(),
            Error::BadRelocation,
            "{offset:#x}"
        );
    }
}

#[test]
fn refuses_a_bad_dynamic_section() {
    // A table that isn't in any segment's file data.
    assert_eq!(
        with(|f| f.dynamic[0].1 = 0x4000).error(),
        Error::BadDynamicSection
    );
    assert_eq!(
        with(|f| f.dynamic[1].1 = 23).error(),
        Error::BadDynamicSection
    );
    assert_eq!(
        with(|f| f.dynamic[2].1 = 32).error(),
        Error::BadDynamicSection
    );
    // A size with no table.
    assert_eq!(
        with(|f| f.dynamic[0] = (0x6fff_fff9, 0)).error(),
        Error::BadDynamicSection
    );
    assert_eq!(
        with(|f| f.kind = ET_EXEC).error(),
        Error::BadDynamicSection,
        "an executable with relocations"
    );
}

#[test]
fn refuses_bad_segments() {
    // More file than memory.
    assert_eq!(with(|f| f.headers[0].5 = 0x100).error(), Error::BadSegment);
    // File data past the end of the file.
    assert_eq!(
        with(|f| {
            f.headers[0].4 = 0x10_0000;
            f.headers[0].5 = 0x10_0000;
        })
        .error(),
        Error::Truncated
    );
    assert_eq!(
        with(|f| f.headers[0].2 = u64::MAX).error(),
        Error::Truncated
    );
    // Addresses that overflow, also only when rounded up to a page.
    for address in [u64::MAX, u64::MAX - 0x300] {
        assert_eq!(
            with(|f| f.headers[0].3 = address).error(),
            Error::BadSegment
        );
    }
    // Data starting in the code's page.
    assert_eq!(
        with(|f| f.headers[1].3 = 0x1800).error(),
        Error::OverlappingSegments
    );
    assert_eq!(
        with(|f| f.headers.swap(0, 1)).error(),
        Error::OverlappingSegments
    );
    assert_eq!(with(|f| f.headers[1].5 = MAX_SPAN).error(), Error::TooLarge);
    assert_eq!(with(|f| f.headers.clear()).error(), Error::NoSegments);
    assert_eq!(
        with(|f| {
            f.headers = (0..MAX_SEGMENTS as u64 + 1)
                .map(|i| (PT_LOAD, R | PF_X, 0, 0x1000 * (i + 1), 8, 8))
                .collect();
        })
        .error(),
        Error::TooManySegments
    );
}

#[test]
fn refuses_an_entry_outside_code() {
    for entry in [0, 0x1200, 0x2000, u64::MAX] {
        assert_eq!(with(|f| f.entry = entry).error(), Error::BadEntry);
    }
}

/// Whatever parses must be safe to load.
fn check_invariants(elf: &Elf) {
    let (start, end) = elf.span();
    assert!(start < end && end - start <= MAX_SPAN);
    let mut previous_end = 0;
    for s in elf.segments() {
        assert!(s.data.len() as u64 <= s.memory_size);
        assert!(s.first_page() >= previous_end);
        previous_end = s.end_of_pages();
    }
    for r in elf.relocations() {
        assert!(r.offset >= start && r.offset + 8 <= end && r.offset % 8 == 0);
    }
}

#[test]
fn no_truncation_panics() {
    let file = Fixture::new().build();
    for len in 0..file.len() {
        if let Ok(elf) = Elf::parse(&file[..len]) {
            check_invariants(&elf);
        }
    }
}

#[test]
fn no_corrupted_byte_panics() {
    let good = Fixture::new().build();
    // The headers, the dynamic section and the relocation table.
    let interesting = (0..PHOFF + 3 * PROGRAM_HEADER_SIZE)
        .chain(0x2000..0x2040)
        .chain(0x2100..0x2118);
    let mut accepted = 0;
    for at in interesting {
        for value in [0, 1, 2, 3, 7, 8, 0x10, 0x7f, 0x80, 0xfe, 0xff] {
            let mut file = good.clone();
            file[at] = value;
            if let Ok(elf) = Elf::parse(&file) {
                check_invariants(&elf);
                accepted += 1;
            }
        }
    }
    assert!(accepted > 0, "some changes are harmless");
}

#[test]
fn random_corruption_never_panics() {
    let good = Fixture::new().build();
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut random = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for _ in 0..20_000 {
        let mut file = good.clone();
        for _ in 0..1 + random(6) {
            // Whole fields of extreme values, in the headers.
            let at = random(PHOFF + 3 * PROGRAM_HEADER_SIZE - 8);
            let value: u64 = [0, 1, 0xfff, 0x1000, 1 << 63, u64::MAX, u64::MAX - 0xfff][random(7)];
            file[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }
        if let Ok(elf) = Elf::parse(&file) {
            check_invariants(&elf);
        }
    }
}
