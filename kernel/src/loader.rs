//! Building a process from an ELF file: the program at a randomized place,
//! its relocations applied, and a stack.
//!
//! The parsing is `aos-elf` and the placement `aos-loader`, both pure and
//! tested on the host; this puts the result in memory.

use core::fmt;

use aos_elf::{Elf, Kind, Segment};
use aos_kcore::FRAME_SIZE;
use aos_loader::{Image, Layout, LayoutError};

use crate::arch::x86_64::paging::MapError;
use crate::arch::x86_64::uspace::{Access, UserSpace};
use crate::random::KernelRng;

#[derive(Debug)]
pub enum LoadError {
    Elf(aos_elf::Error),
    Layout(LayoutError),
    Map(MapError),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            LoadError::Elf(e) => write!(f, "bad program: {e}"),
            LoadError::Layout(e) => write!(f, "no layout: {e:?}"),
            LoadError::Map(e) => write!(f, "mapping failed: {e:?}"),
        }
    }
}

impl From<MapError> for LoadError {
    fn from(e: MapError) -> Self {
        LoadError::Map(e)
    }
}

/// A program in memory, ready to start.
pub struct Process {
    pub space: UserSpace,
    pub layout: Layout,
    pub entry: u64,
}

impl Process {
    /// The first thread's stack pointer: as after a `call`, which is the
    /// alignment the ABI promises a function.
    pub fn initial_rsp(&self) -> u64 {
        self.layout.stack_top - 8
    }
}

/// Whether to randomize layouts: yes unless the cmdline says `aslr=off`.
pub fn aslr_enabled(cmdline: &str) -> bool {
    !cmdline.split_whitespace().any(|word| word == "aslr=off")
}

/// Load `file` into a new address space. On failure, everything already
/// allocated is freed.
pub fn load(file: &[u8], aslr: bool) -> Result<Process, LoadError> {
    let elf = Elf::parse(file).map_err(LoadError::Elf)?;
    let (start, end) = elf.span();
    let image = Image {
        start,
        end,
        fixed: elf.kind == Kind::Fixed,
    };
    let mut rng = KernelRng;
    let layout = Layout::new(image, aslr.then_some(&mut rng)).map_err(LoadError::Layout)?;

    let mut space = UserSpace::new()?;
    for segment in elf.segments() {
        map_segment(&mut space, segment, layout.bias)?;
    }
    for relocation in elf.relocations() {
        space.write_u64(
            layout.bias.wrapping_add(relocation.offset),
            layout.bias.wrapping_add(relocation.addend),
        )?;
    }
    for page in (layout.stack_bottom..layout.stack_top).step_by(FRAME_SIZE as usize) {
        space.map_new_page(page, Access::ReadWrite, 0, &[])?;
    }
    Ok(Process {
        entry: layout.bias.wrapping_add(elf.entry),
        space,
        layout,
    })
}

/// Map one segment's pages with its permissions, holding its file data. The
/// rest of each page, `.bss` included, is zero.
fn map_segment(space: &mut UserSpace, segment: &Segment, bias: u64) -> Result<(), MapError> {
    let access = match (segment.writable, segment.executable) {
        (false, false) => Access::Read,
        (true, false) => Access::ReadWrite,
        (false, true) => Access::ReadExecute,
        (true, true) => {
            // Allowed until W^X (a stretch goal).
            kwarn!(
                "loader: a segment at {:#x} is writable and executable",
                segment.address
            );
            Access::ReadWriteExecute
        }
    };
    let data_end = segment.address + segment.data.len() as u64;
    for page in (segment.first_page()..segment.end_of_pages()).step_by(FRAME_SIZE as usize) {
        // The part of the file data that falls in this page.
        let from = page.max(segment.address);
        let to = (page + FRAME_SIZE).min(data_end).max(from);
        let data = &segment.data
            [(from - segment.address).min(segment.data.len() as u64) as usize..]
            [..(to - from) as usize];
        space.map_new_page(
            bias.wrapping_add(page),
            access,
            (from - page) as usize,
            data,
        )?;
    }
    Ok(())
}
