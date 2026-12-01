//! Limine boot protocol: requests and the kernel entry point.
//!
//! Limine scans the image for these statics between the start and end
//! markers, fills in their responses, then jumps to [`kmain`] in 64-bit long
//! mode with interrupts disabled and its own page tables and stack.

use core::cell::UnsafeCell;

use aos_abi::bootinfo::{self as abi, Framebuffer, MODULE_NAME_LEN, Module};

use limine::BaseRevision;
use limine::request::{
    ExecutableAddressRequest, ExecutableCmdlineRequest, FramebufferRequest, HhdmRequest,
    MemoryMapRequest, ModuleRequest, RequestsEndMarker, RequestsStartMarker, RsdpRequest,
};

use super::bootstack;
use super::physmem::phys_to_virt;

#[used]
#[unsafe(link_section = ".requests_start_marker")]
static REQUESTS_START: RequestsStartMarker = RequestsStartMarker::new();

/// Base revision 3: the newest the stable-compatible `limine` 0.5.0 crate speaks.
#[used]
#[unsafe(link_section = ".requests")]
static BASE_REVISION: BaseRevision = BaseRevision::with_revision(3);

#[used]
#[unsafe(link_section = ".requests")]
/// Responses (here and below) live in bootloader memory: read them only
/// before it is reclaimed.
pub(super) static HHDM: HhdmRequest = HhdmRequest::new();

#[used]
#[unsafe(link_section = ".requests")]
pub(super) static MEMMAP: MemoryMapRequest = MemoryMapRequest::new();

#[used]
#[unsafe(link_section = ".requests")]
static EXECUTABLE_ADDRESS: ExecutableAddressRequest = ExecutableAddressRequest::new();

#[used]
#[unsafe(link_section = ".requests")]
static MODULES: ModuleRequest = ModuleRequest::new();

#[used]
#[unsafe(link_section = ".requests")]
static FRAMEBUFFER: FramebufferRequest = FramebufferRequest::new();

#[used]
#[unsafe(link_section = ".requests")]
static RSDP: RsdpRequest = RsdpRequest::new();

#[used]
#[unsafe(link_section = ".requests")]
static CMDLINE: ExecutableCmdlineRequest = ExecutableCmdlineRequest::new();

#[used]
#[unsafe(link_section = ".requests_end_marker")]
static REQUESTS_END: RequestsEndMarker = RequestsEndMarker::new();

const CMDLINE_MAX: usize = 256;

struct CmdlineCopy(UnsafeCell<[u8; CMDLINE_MAX]>);

// SAFETY: written once by `copy_cmdline`, from `kmain`, before any other
// access.
unsafe impl Sync for CmdlineCopy {}

static CMDLINE_COPY: CmdlineCopy = CmdlineCopy(UnsafeCell::new([0; CMDLINE_MAX]));

/// Copy the command line into the kernel image, cut at a character boundary
/// if it is too long. Called once, by `kmain`.
fn copy_cmdline(from: &str) -> &'static str {
    let mut len = from.len().min(CMDLINE_MAX);
    while !from.is_char_boundary(len) {
        len -= 1;
    }
    // SAFETY: the only access so far: `kmain` runs once, on one CPU.
    let buffer = unsafe { &mut *CMDLINE_COPY.0.get() };
    buffer[..len].copy_from_slice(&from.as_bytes()[..len]);
    core::str::from_utf8(&buffer[..len]).unwrap_or("")
}

/// What the kernel learned from Limine, **copied** out of the responses: the
/// kernel reclaims the memory they live in, so nothing may point into it.
#[derive(Clone, Copy)]
pub struct BootInfo {
    pub base_revision_supported: bool,
    pub loaded_revision: u64,
    pub virtual_base: u64,
    pub physical_base: u64,
    pub has_hhdm: bool,
    pub has_memmap: bool,
    pub framebuffer: Option<Framebuffer>,
    modules: [BootModule; abi::MAX_MODULES],
    module_count: usize,
    /// Physical address of the ACPI root pointer.
    pub rsdp: Option<u64>,
    pub cmdline: &'static str,
}

/// A file the bootloader loaded beside the kernel. Only [`kmain`] makes
/// these, so one always describes real module memory.
#[derive(Clone, Copy)]
pub struct BootModule(Module);

impl BootModule {
    /// Its name, physical address and length.
    pub fn info(&self) -> Module {
        self.0
    }
}

impl BootInfo {
    pub fn modules(&self) -> &[BootModule] {
        &self.modules[..self.module_count]
    }
}

/// A module's contents.
pub fn module_bytes(module: &BootModule) -> &'static [u8] {
    let Module { base, len, .. } = module.0;
    // SAFETY: `base` and `len` describe a module the bootloader loaded, in
    // memory of its "kernel and modules" type. The kernel never reclaims or
    // writes that memory, and its direct map has it read-only.
    unsafe { core::slice::from_raw_parts(phys_to_virt(base) as *const u8, len as usize) }
}

/// The boot information as bytes, to copy into a process.
pub fn bootinfo_bytes(info: &abi::BootInfo) -> &[u8] {
    // SAFETY: `abi::BootInfo` is `repr(C)` with every gap spelled out as a
    // field (a compile-time check there), so all its bytes are initialized.
    unsafe {
        core::slice::from_raw_parts(
            core::ptr::from_ref(info).cast::<u8>(),
            size_of::<abi::BootInfo>(),
        )
    }
}

/// Copy the module list out of the bootloader's memory.
fn copy_modules(into: &mut [BootModule; abi::MAX_MODULES]) -> usize {
    let hhdm = HHDM.get_response().map_or(0, |r| r.offset());
    let files = MODULES.get_response().map_or(&[][..], |r| r.modules());
    let mut count = 0;
    for (slot, file) in into.iter_mut().zip(files) {
        let path = file.path().to_bytes();
        let name = path.rsplit(|&b| b == b'/').next().unwrap_or(path);
        let len = name.len().min(MODULE_NAME_LEN);
        let mut module = Module::EMPTY;
        module.name[..len].copy_from_slice(&name[..len]);
        // The address is in the bootloader's direct map.
        module.base = (file.addr() as u64).wrapping_sub(hhdm);
        module.len = file.size();
        *slot = BootModule(module);
        count += 1;
    }
    count
}

/// Copy the first framebuffer's description.
fn framebuffer() -> Option<Framebuffer> {
    let hhdm = HHDM.get_response()?.offset();
    let fb = FRAMEBUFFER.get_response()?.framebuffers().next()?;
    Some(Framebuffer {
        base: (fb.addr() as u64).checked_sub(hhdm)?,
        width: fb.width() as u32,
        height: fb.height() as u32,
        pitch: fb.pitch() as u32,
        bits_per_pixel: u32::from(fb.bpp()),
    })
}

/// The RSDP's physical address. Base revision 3 reports it that way; an
/// address in the direct map is converted, in case a bootloader differs.
fn rsdp_address() -> Option<u64> {
    let address = RSDP.get_response()?.address() as u64;
    let hhdm = HHDM.get_response().map_or(u64::MAX, |r| r.offset());
    Some(address.checked_sub(hhdm).unwrap_or(address))
}

/// Kernel entry point, named by `ENTRY(kmain)` in `linker.ld`.
#[unsafe(no_mangle)]
extern "C" fn kmain() -> ! {
    bootstack::paint();

    let (virtual_base, physical_base) = EXECUTABLE_ADDRESS
        .get_response()
        .map_or((0, 0), |r| (r.virtual_base(), r.physical_base()));

    let mut modules = [BootModule(Module::EMPTY); abi::MAX_MODULES];
    let module_count = copy_modules(&mut modules);

    let info = BootInfo {
        base_revision_supported: BASE_REVISION.is_supported(),
        loaded_revision: BASE_REVISION.loaded_revision().unwrap_or(0),
        virtual_base,
        physical_base,
        has_hhdm: HHDM.get_response().is_some(),
        has_memmap: MEMMAP.get_response().is_some(),
        framebuffer: framebuffer(),
        modules,
        module_count,
        rsdp: rsdp_address(),
        cmdline: copy_cmdline(
            CMDLINE
                .get_response()
                .and_then(|r| r.cmdline().to_str().ok())
                .unwrap_or(""),
        ),
    };

    crate::kernel_main(info)
}
