//! A strict parser for the ELF64 programs aOS loads.
//!
//! Two kinds are accepted: **static-PIE** (`ET_DYN`), which can be loaded at
//! any address, and fixed-address executables (`ET_EXEC`), which compilers
//! such as TinyCC produce. Nothing else: no dynamic linking, no thread-local
//! storage, and no relocation but `R_X86_64_RELATIVE`.
//!
//! A program file is untrusted input. [`Elf::parse`] checks **everything** a
//! loader will use, so once it succeeds, loading can't fail half-way on a
//! malformed file, and no input makes the parser panic.
//!
//! To load a program: map the pages of each [`segment`](Elf::segments) at
//! its address plus a **bias**, copy in its file data (the rest stays zero),
//! then store `bias + addend` at `bias + offset` for each
//! [`relocation`](Elf::relocations).

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

use core::fmt;

#[cfg(test)]
mod tests;

pub const PAGE: u64 = 4096;
/// Loadable segments a program may have.
pub const MAX_SEGMENTS: usize = 16;
/// The largest address range a program may span.
pub const MAX_SPAN: u64 = 1 << 30;

const HEADER_SIZE: usize = 64;
const PROGRAM_HEADER_SIZE: usize = 56;
const RELA_SIZE: usize = 24;

const ET_EXEC: u16 = 2;
const ET_DYN: u16 = 3;
const EM_X86_64: u16 = 62;

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PT_INTERP: u32 = 3;
const PT_TLS: u32 = 7;

const PF_X: u32 = 1;
const PF_W: u32 = 2;

const DT_NULL: u64 = 0;
const DT_NEEDED: u64 = 1;
const DT_PLTRELSZ: u64 = 2;
const DT_RELA: u64 = 7;
const DT_RELASZ: u64 = 8;
const DT_RELAENT: u64 = 9;
const DT_REL: u64 = 17;
const DT_TEXTREL: u64 = 22;
const DT_RELR: u64 = 36;

const R_X86_64_NONE: u32 = 0;
const R_X86_64_RELATIVE: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Shorter than the data it claims to hold.
    Truncated,
    NotElf,
    /// Not 64-bit, little-endian, version 1, for x86-64.
    WrongMachine,
    /// Neither `ET_EXEC` nor `ET_DYN`.
    WrongType,
    BadProgramHeaders,
    NoSegments,
    TooManySegments,
    /// A segment's sizes or addresses are impossible.
    BadSegment,
    /// Two segments use the same page, or are out of order.
    OverlappingSegments,
    TooLarge,
    /// The entry point isn't in an executable segment.
    BadEntry,
    /// Needs a dynamic linker or a shared library.
    DynamicallyLinked,
    ThreadLocalStorage,
    BadDynamicSection,
    /// A relocation of a kind aOS doesn't apply.
    UnsupportedRelocation(u32),
    /// A relocation that points outside the program's data.
    BadRelocation,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let text = match self {
            Error::Truncated => "the file is truncated",
            Error::NotElf => "not an ELF file",
            Error::WrongMachine => "not a 64-bit x86-64 ELF",
            Error::WrongType => "neither an executable nor a static-PIE",
            Error::BadProgramHeaders => "bad program header table",
            Error::NoSegments => "nothing to load",
            Error::TooManySegments => "too many loadable segments",
            Error::BadSegment => "a loadable segment has impossible sizes or addresses",
            Error::OverlappingSegments => "loadable segments overlap or are out of order",
            Error::TooLarge => "the program spans too much address space",
            Error::BadEntry => "the entry point is not in executable memory",
            Error::DynamicallyLinked => "the program is dynamically linked",
            Error::ThreadLocalStorage => "thread-local storage is not supported",
            Error::BadDynamicSection => "bad dynamic section",
            Error::UnsupportedRelocation(kind) => {
                return write!(f, "unsupported relocation type {kind}");
            }
            Error::BadRelocation => "a relocation points outside the program's data",
        };
        f.write_str(text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `ET_EXEC`: loads only at the addresses in the file (bias 0).
    Fixed,
    /// `ET_DYN`: loads at any page-aligned bias.
    PositionIndependent,
}

/// A part of the program to put in memory.
#[derive(Clone, Copy, Debug)]
pub struct Segment<'a> {
    pub address: u64,
    /// Bytes of memory it occupies; those past `data` are zero.
    pub memory_size: u64,
    pub data: &'a [u8],
    pub writable: bool,
    pub executable: bool,
}

impl Segment<'_> {
    /// The first byte of the first page it touches.
    pub fn first_page(&self) -> u64 {
        self.address - self.address % PAGE
    }

    /// One past the last byte of the last page it touches.
    pub fn end_of_pages(&self) -> u64 {
        // `parse` checked that this can't overflow.
        (self.address + self.memory_size).next_multiple_of(PAGE)
    }
}

/// Store `bias + addend` (8 bytes) at address `bias + offset`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Relocation {
    pub offset: u64,
    pub addend: u64,
}

/// A program that passed every check.
#[derive(Debug)]
pub struct Elf<'a> {
    pub kind: Kind,
    pub entry: u64,
    segments: [Segment<'a>; MAX_SEGMENTS],
    count: usize,
    /// The `DT_RELA` table.
    rela: &'a [u8],
}

fn bytes(data: &[u8], at: u64, len: u64) -> Result<&[u8], Error> {
    let start = usize::try_from(at).map_err(|_| Error::Truncated)?;
    let len = usize::try_from(len).map_err(|_| Error::Truncated)?;
    let end = start.checked_add(len).ok_or(Error::Truncated)?;
    data.get(start..end).ok_or(Error::Truncated)
}

/// Little-endian reads from a slice known to be long enough.
fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("four bytes"))
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("eight bytes"))
}

impl<'a> Elf<'a> {
    pub fn parse(file: &'a [u8]) -> Result<Self, Error> {
        let header = file.get(..HEADER_SIZE).ok_or(Error::Truncated)?;
        if &header[..4] != b"\x7fELF" {
            return Err(Error::NotElf);
        }
        // 64-bit, little-endian, ELF version 1.
        if header[4..7] != [2, 1, 1] || u16_at(header, 18) != EM_X86_64 {
            return Err(Error::WrongMachine);
        }
        let kind = match u16_at(header, 16) {
            ET_EXEC => Kind::Fixed,
            ET_DYN => Kind::PositionIndependent,
            _ => return Err(Error::WrongType),
        };
        let entry = u64_at(header, 24);
        let (table_at, entry_size, entries) =
            (u64_at(header, 32), u16_at(header, 54), u16_at(header, 56));
        if usize::from(entry_size) != PROGRAM_HEADER_SIZE {
            return Err(Error::BadProgramHeaders);
        }
        let table = bytes(
            file,
            table_at,
            u64::from(entries) * PROGRAM_HEADER_SIZE as u64,
        )?;

        let empty = Segment {
            address: 0,
            memory_size: 0,
            data: &[],
            writable: false,
            executable: false,
        };
        let mut elf = Elf {
            kind,
            entry,
            segments: [empty; MAX_SEGMENTS],
            count: 0,
            rela: &[],
        };
        let mut dynamic = None;
        for header in table.as_chunks::<PROGRAM_HEADER_SIZE>().0 {
            match u32_at(header, 0) {
                PT_LOAD => elf.add_segment(file, header)?,
                PT_DYNAMIC => {
                    if dynamic.is_some() {
                        return Err(Error::BadDynamicSection);
                    }
                    dynamic = Some(bytes(file, u64_at(header, 8), u64_at(header, 32))?);
                }
                PT_INTERP => return Err(Error::DynamicallyLinked),
                PT_TLS => return Err(Error::ThreadLocalStorage),
                // Notes, stack flags and the like tell a loader nothing it
                // needs.
                _ => {}
            }
        }
        if elf.count == 0 {
            return Err(Error::NoSegments);
        }
        let (start, end) = elf.span();
        if end - start > MAX_SPAN {
            return Err(Error::TooLarge);
        }
        if !elf
            .segments()
            .iter()
            .any(|s| s.executable && (s.address..s.address + s.memory_size).contains(&entry))
        {
            return Err(Error::BadEntry);
        }
        if let Some(dynamic) = dynamic {
            elf.rela = elf.relocation_table(dynamic)?;
        }
        elf.check_relocations()?;
        Ok(elf)
    }

    fn add_segment(&mut self, file: &'a [u8], header: &[u8]) -> Result<(), Error> {
        let flags = u32_at(header, 4);
        let offset = u64_at(header, 8);
        let address = u64_at(header, 16);
        let file_size = u64_at(header, 32);
        let memory_size = u64_at(header, 40);
        if memory_size == 0 {
            return match file_size {
                0 => Ok(()),
                _ => Err(Error::BadSegment),
            };
        }
        // The end, rounded up to a page, must not overflow.
        let fits = address
            .checked_add(memory_size)
            .and_then(|end| end.checked_next_multiple_of(PAGE))
            .is_some();
        if file_size > memory_size || !fits {
            return Err(Error::BadSegment);
        }
        let segment = Segment {
            address,
            memory_size,
            data: bytes(file, offset, file_size)?,
            writable: flags & PF_W != 0,
            executable: flags & PF_X != 0,
        };
        // In address order, and no page shared: each page then has one set
        // of permissions.
        if let Some(previous) = self.segments().last()
            && segment.first_page() < previous.end_of_pages()
        {
            return Err(Error::OverlappingSegments);
        }
        *self
            .segments
            .get_mut(self.count)
            .ok_or(Error::TooManySegments)? = segment;
        self.count += 1;
        Ok(())
    }

    /// Find the `DT_RELA` table the dynamic section describes.
    fn relocation_table(&self, dynamic: &[u8]) -> Result<&'a [u8], Error> {
        let (mut address, mut size, mut entry_size) = (None, 0, None);
        for entry in dynamic.as_chunks::<16>().0 {
            let value = u64_at(entry, 8);
            match u64_at(entry, 0) {
                DT_NULL => break,
                DT_RELA => address = Some(value),
                DT_RELASZ => size = value,
                DT_RELAENT => entry_size = Some(value),
                DT_NEEDED => return Err(Error::DynamicallyLinked),
                DT_PLTRELSZ if value != 0 => return Err(Error::DynamicallyLinked),
                DT_REL | DT_RELR | DT_TEXTREL => return Err(Error::BadDynamicSection),
                _ => {}
            }
        }
        let Some(address) = address else {
            return match size {
                0 => Ok(&[]),
                _ => Err(Error::BadDynamicSection),
            };
        };
        if entry_size.is_some_and(|e| e != RELA_SIZE as u64)
            || !size.is_multiple_of(RELA_SIZE as u64)
        {
            return Err(Error::BadDynamicSection);
        }
        // A fixed executable has nothing to relocate.
        if size != 0 && self.kind == Kind::Fixed {
            return Err(Error::BadDynamicSection);
        }
        // The address is where the table will be in memory. Read it from
        // the file: from the segment that holds all of it.
        for s in &self.segments[..self.count] {
            if let Some(into) = address.checked_sub(s.address)
                && let Ok(table) = bytes(s.data, into, size)
            {
                return Ok(table);
            }
        }
        Err(Error::BadDynamicSection)
    }

    fn check_relocations(&self) -> Result<(), Error> {
        for entry in self.rela.as_chunks::<RELA_SIZE>().0 {
            let (offset, info) = (u64_at(entry, 0), u64_at(entry, 8));
            let (symbol, kind) = ((info >> 32) as u32, info as u32);
            match kind {
                R_X86_64_NONE => continue,
                R_X86_64_RELATIVE if symbol == 0 => {}
                _ => return Err(Error::UnsupportedRelocation(kind)),
            }
            // Eight aligned bytes inside one segment, which isn't code. So a
            // relocation can't straddle two pages, or patch instructions.
            let end = offset.checked_add(8).ok_or(Error::BadRelocation)?;
            let inside = self
                .segments()
                .iter()
                .any(|s| !s.executable && offset >= s.address && end <= s.address + s.memory_size);
            if !offset.is_multiple_of(8) || !inside {
                return Err(Error::BadRelocation);
            }
        }
        Ok(())
    }

    /// The loadable segments, in address order. No two share a page.
    pub fn segments(&self) -> &[Segment<'a>] {
        &self.segments[..self.count]
    }

    /// The pages the program covers: (first address, one past the last).
    pub fn span(&self) -> (u64, u64) {
        let segments = self.segments();
        (
            segments[0].first_page(),
            segments[segments.len() - 1].end_of_pages(),
        )
    }

    /// The relocations to apply, all checked.
    pub fn relocations(&self) -> impl Iterator<Item = Relocation> + 'a {
        self.rela
            .as_chunks::<RELA_SIZE>()
            .0
            .iter()
            .filter(|e| u64_at(&e[..], 8) as u32 == R_X86_64_RELATIVE)
            .map(|e| Relocation {
                offset: u64_at(e, 0),
                addend: u64_at(e, 16),
            })
    }
}
