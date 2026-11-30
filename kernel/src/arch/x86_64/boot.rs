//! Limine boot protocol: requests and the kernel entry point.
//!
//! Limine scans the image for these statics between the start and end
//! markers, fills in their responses, then jumps to [`kmain`] in 64-bit long
//! mode with interrupts disabled and its own page tables and stack.

use core::cell::UnsafeCell;

use limine::BaseRevision;
use limine::request::{
    ExecutableAddressRequest, ExecutableCmdlineRequest, FramebufferRequest, HhdmRequest,
    MemoryMapRequest, ModuleRequest, RequestsEndMarker, RequestsStartMarker, RsdpRequest,
};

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
    pub has_modules: bool,
    pub has_framebuffer: bool,
    /// Physical address of the ACPI root pointer.
    pub rsdp: Option<u64>,
    pub cmdline: &'static str,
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
    let (virtual_base, physical_base) = EXECUTABLE_ADDRESS
        .get_response()
        .map_or((0, 0), |r| (r.virtual_base(), r.physical_base()));

    let info = BootInfo {
        base_revision_supported: BASE_REVISION.is_supported(),
        loaded_revision: BASE_REVISION.loaded_revision().unwrap_or(0),
        virtual_base,
        physical_base,
        has_hhdm: HHDM.get_response().is_some(),
        has_memmap: MEMMAP.get_response().is_some(),
        has_modules: MODULES.get_response().is_some(),
        has_framebuffer: FRAMEBUFFER.get_response().is_some(),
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
