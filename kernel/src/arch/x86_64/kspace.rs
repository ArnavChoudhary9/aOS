//! The kernel's own address space.
//!
//! ```text
//!   0x0000_0000_0000_0000   user half (empty until phase 1.6)
//!   0xffff_8000_0000_0000+  direct map of RAM (base randomized by Limine)  RW  NX
//!                             except the kernel image's frames             R   NX
//!   0xffff_c000_0000_0000   kernel stacks, one guard page below each       RW  NX
//!   0xffff_d000_0000_0000   kernel heap                                    RW  NX
//!   0xffff_e000_0000_0000   device registers, one page each      uncached  RW  NX
//!   0xffff_e800_0000_0000   window for reading firmware tables             R   NX
//!   0xffff_ffff_8xxx_xxxx   kernel image (KASLR)   .text                   R X
//!                                                  .rodata                 R   NX
//!                                                  .data .bss, requests    RW  NX
//! ```
//!
//! The stack, heap, device and window bases are fixed (not randomized).

use core::arch::asm;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use aos_kcore::FRAME_SIZE;
use aos_kcore::directmap::{self, Region};

use super::mmio::Mmio;
use super::paging::{
    CACHE_DISABLE, GLOBAL, MapError, NO_EXECUTE, PageTables, WRITABLE, WRITE_THROUGH,
};
use super::physmem::{DirectMap, MemoryMap, phys_to_virt};
use super::{cpu, msr};
use crate::mem::phys;
use crate::sync::SpinLock;

const STACK_BASE: u64 = 0xffff_c000_0000_0000;
const HEAP_BASE: u64 = 0xffff_d000_0000_0000;
pub const HEAP_SIZE: usize = 4 << 20;
const MMIO_BASE: u64 = 0xffff_e000_0000_0000;
const WINDOW: u64 = 0xffff_e800_0000_0000;
/// No x86_64 CPU aOS runs on has more physical address bits than this uses.
const PHYS_LIMIT: u64 = 1 << 46;

const EFER_NXE: u64 = 1 << 11;
const CR0_WP: u64 = 1 << 16;
const CR4_PGE: u64 = 1 << 7;

const KERNEL_RO: u64 = GLOBAL | NO_EXECUTE;
const KERNEL_RW: u64 = GLOBAL | NO_EXECUTE | WRITABLE;
const KERNEL_RX: u64 = GLOBAL;

static TABLES: SpinLock<Option<PageTables>> = SpinLock::new(None);
/// The first unused address of the stack region.
static NEXT_STACK: AtomicU64 = AtomicU64::new(STACK_BASE);

unsafe extern "C" {
    static __requests_start: u8;
    static __requests_end: u8;
    static __text_start: u8;
    static __text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __data_start: u8;
    static __data_end: u8;
}

/// The kernel image's parts: (name, start, end, page flags).
fn sections() -> [(&'static str, u64, u64, u64); 4] {
    // Only the addresses of these linker symbols are used.
    [
        (
            "requests",
            &raw const __requests_start as u64,
            &raw const __requests_end as u64,
            KERNEL_RW,
        ),
        (
            "text",
            &raw const __text_start as u64,
            &raw const __text_end as u64,
            KERNEL_RX,
        ),
        (
            "rodata",
            &raw const __rodata_start as u64,
            &raw const __rodata_end as u64,
            KERNEL_RO,
        ),
        (
            "data",
            &raw const __data_start as u64,
            &raw const __data_end as u64,
            KERNEL_RW,
        ),
    ]
}

fn must(result: Result<(), MapError>, what: &str, address: u64) {
    if let Err(e) = result {
        panic!("paging: mapping {what} at {address:#x}: {e:?}");
    }
}

fn map_image(tables: &mut PageTables, virtual_base: u64, physical_base: u64) {
    for (name, start, end, flags) in sections() {
        assert!(
            start.is_multiple_of(FRAME_SIZE) && start >= virtual_base && end >= start,
            "paging: bad bounds for .{name}: {start:#x}..{end:#x}"
        );
        for vaddr in (start..end).step_by(FRAME_SIZE as usize) {
            let phys = vaddr - virtual_base + physical_base;
            // SAFETY: these reproduce the image's own mapping, with the
            // permissions the compiler assumes for each section. The tables
            // are not active yet.
            must(unsafe { tables.map_4k(vaddr, phys, flags) }, name, vaddr);
        }
    }
}

/// Map RAM at the same offset the bootloader used, so every existing
/// direct-map pointer stays valid.
fn map_direct(tables: &mut PageTables, map: &MemoryMap) -> (u64, u64) {
    let mut regions = [Region::default(); 64];
    let entries = map.entries().iter().filter_map(|e| match e.direct_map {
        DirectMap::None => None,
        DirectMap::ReadWrite => Some((e.base, e.len, true)),
        DirectMap::ReadOnly => Some((e.base, e.len, false)),
    });
    let count = directmap::normalize(entries, &mut regions).expect("too many RAM regions");
    let (mut large, mut small) = (0, 0);
    for region in &regions[..count] {
        let flags = if region.writable {
            KERNEL_RW
        } else {
            KERNEL_RO
        };
        for (phys, is_large) in directmap::pages(*region) {
            let vaddr = phys_to_virt(phys);
            // SAFETY: the direct map's pointers are only used for memory the
            // kernel owns; the tables are not active yet.
            let result = unsafe {
                if is_large {
                    large += 1;
                    tables.map_2m(vaddr, phys, flags)
                } else {
                    small += 1;
                    tables.map_4k(vaddr, phys, flags)
                }
            };
            must(result, "direct map", vaddr);
        }
    }
    (large, small)
}

/// Turn on no-execute and ring-0 write protection. Both must be on before
/// (NXE) or as soon as (WP) tables that rely on them are loaded.
fn enable_protections() {
    // SAFETY: EFER exists on every x86_64 CPU, and NX support is part of
    // every CPU aOS targets. Setting WP only makes the kernel respect
    // read-only pages.
    unsafe {
        let efer = msr::read(msr::IA32_EFER);
        msr::write(msr::IA32_EFER, efer | EFER_NXE);
        cpu::write_cr0(cpu::read_cr0() | CR0_WP);
    }
}

/// Build the kernel's page tables and switch to them.
///
/// The bootloader's stack stays usable afterwards, because it lies in RAM
/// that the new direct map covers.
///
/// # Panics
/// If called twice, or if the pool runs out of frames.
pub fn init(map: &MemoryMap, virtual_base: u64, physical_base: u64) {
    static CALLED: AtomicBool = AtomicBool::new(false);
    assert!(
        !CALLED.swap(true, Ordering::SeqCst),
        "paging initialized twice"
    );

    let frames_before = phys::free_frame_count();
    let mut tables = PageTables::new().expect("paging: no memory for the PML4");
    tables
        .populate_kernel_half()
        .expect("paging: no memory for the kernel half");
    map_image(&mut tables, virtual_base, physical_base);
    let (large, small) = map_direct(&mut tables, map);

    enable_protections();
    // SAFETY: the new tables map the running code, the current stack (in the
    // direct map), the pool, and all static data at their existing addresses.
    // Clearing CR4.PGE around the switch flushes any global entries the
    // bootloader may have left.
    unsafe {
        let cr4 = cpu::read_cr4();
        cpu::write_cr4(cr4 & !CR4_PGE);
        asm!("mov cr3, {}", in(reg) tables.root(), options(nostack, preserves_flags));
        cpu::write_cr4(cr4 | CR4_PGE);
    }
    *TABLES.lock() = Some(tables);

    kinfo!("paging: kernel mapped text=RX rodata=R data=RW+NX");
    kinfo!("paging: direct map of RAM: {large} large + {small} small pages, NX");
    kinfo!(
        "paging: own tables active, cr3={:#x}, {} pool frames used",
        tables.root(),
        frames_before - phys::free_frame_count()
    );
}

fn with_tables<T>(f: impl FnOnce(&mut PageTables) -> T) -> T {
    f(TABLES.lock().as_mut().expect("paging not initialized"))
}

/// The kernel's page tables.
pub(super) fn tables() -> PageTables {
    with_tables(|t| *t)
}

/// Allocate a pool frame and map it read-write at `at`, which must be in a
/// region reserved for such memory.
fn try_map_new_frame(at: u64) -> Result<(), MapError> {
    let frame = phys::alloc_frames(1).ok_or(MapError::OutOfMemory)?;
    // SAFETY: a fresh frame, mapped in a region reserved for it. (It is also
    // reachable through the direct map, which nothing uses for it while it is
    // mapped here.)
    let mapped = with_tables(|t| unsafe { t.map_4k(at, frame, KERNEL_RW) });
    if mapped.is_err() {
        phys::free_frames(frame, 1);
    }
    mapped
}

/// Allocate `pages` pool frames and map them read-write at `vaddr`.
fn map_new_frames(vaddr: u64, pages: u64) {
    for page in 0..pages {
        let at = vaddr + page * FRAME_SIZE;
        must(try_map_new_frame(at), "kernel memory", at);
    }
}

/// A kernel stack with an unmapped guard page below it. Only [`new_stack`]
/// makes one, so holding it proves the memory is a real stack.
pub struct KernelStack {
    bottom: u64,
    top: u64,
}

impl KernelStack {
    pub fn bottom(&self) -> u64 {
        self.bottom
    }

    /// The initial stack pointer (stacks grow down). 16-byte aligned.
    pub fn top(&self) -> u64 {
        self.top
    }
}

/// Map a new `pages`-page kernel stack. Stacks are never freed yet.
///
/// # Panics
/// If the pool runs out. For boot, which can't go on without.
pub fn new_stack(pages: u64) -> KernelStack {
    try_new_stack(pages).expect("paging: kernel pool exhausted")
}

/// [`new_stack`], or `None` if the pool can't supply it. Then no frame is
/// kept, except any new page table, which later mappings use.
pub fn try_new_stack(pages: u64) -> Option<KernelStack> {
    // The guard page is simply left unmapped. A failed attempt uses up its
    // addresses; there are far more than could ever be needed.
    let guard = NEXT_STACK.fetch_add((pages + 1) * FRAME_SIZE, Ordering::SeqCst);
    let bottom = guard + FRAME_SIZE;
    for page in 0..pages {
        if try_map_new_frame(bottom + page * FRAME_SIZE).is_err() {
            for mapped in 0..page {
                // SAFETY: mapped just above, and no pointer to the stack
                // exists yet.
                let frame = with_tables(|t| unsafe { t.unmap_4k(bottom + mapped * FRAME_SIZE) });
                phys::free_frames(frame.expect("paging: mapped just now"), 1);
            }
            return None;
        }
    }
    Some(KernelStack {
        bottom,
        top: bottom + pages * FRAME_SIZE,
    })
}

/// Whether `address` is in a guard page: inside the stack region handed out
/// so far, but unmapped. For the fault dump, so it never waits for a lock.
pub fn is_stack_guard(address: u64) -> bool {
    (STACK_BASE..NEXT_STACK.load(Ordering::SeqCst)).contains(&address)
        && TABLES
            .try_lock()
            .and_then(|t| t.map(|t| t.translate(address).is_none()))
            .unwrap_or(false)
}

/// Continue on `stack`, abandoning the current one.
pub fn run_on_stack(stack: KernelStack, entry: extern "C" fn() -> !) -> ! {
    // SAFETY: `stack` is a mapped, unused, 16-byte aligned stack, and `entry`
    // never returns. The old stack's memory stays mapped and is not reused
    // while anything could still point into it. RBP = 0 ends backtraces here.
    unsafe {
        asm!(
            "mov rsp, {top}",
            "xor rbp, rbp",
            "call {entry}",
            "ud2",
            top = in(reg) stack.top,
            entry = in(reg) entry,
            options(noreturn),
        )
    }
}

/// Map the kernel heap's memory and hand it out.
///
/// # Panics
/// If called twice: the slice is an exclusive borrow.
pub fn heap_memory() -> &'static mut [MaybeUninit<u8>] {
    static TAKEN: AtomicBool = AtomicBool::new(false);
    assert!(
        !TAKEN.swap(true, Ordering::SeqCst),
        "heap memory taken twice"
    );
    map_new_frames(HEAP_BASE, HEAP_SIZE as u64 / FRAME_SIZE);
    // SAFETY: the range was just mapped read-write to frames nothing else
    // uses, and `TAKEN` makes this the only reference. `MaybeUninit` needs no
    // initialization.
    unsafe { core::slice::from_raw_parts_mut(HEAP_BASE as *mut MaybeUninit<u8>, HEAP_SIZE) }
}

/// Map the page of device registers at physical address `phys`, uncached.
/// Mappings are never removed.
///
/// # Safety
/// `phys` must be the page-aligned address of device registers, not RAM, and
/// the caller becomes responsible for what accessing them does.
pub(super) unsafe fn map_mmio(phys: u64) -> Mmio {
    static NEXT: AtomicU64 = AtomicU64::new(MMIO_BASE);
    assert!(
        phys.is_multiple_of(FRAME_SIZE) && phys < PHYS_LIMIT,
        "paging: bad device address {phys:#x}"
    );
    // Leave an unmapped page between devices.
    let at = NEXT.fetch_add(2 * FRAME_SIZE, Ordering::SeqCst);
    let flags = KERNEL_RW | CACHE_DISABLE | WRITE_THROUGH;
    // SAFETY: an unused address in the device region; the caller vouches for
    // the physical page.
    let result = with_tables(|t| unsafe { t.map_4k(at, phys, flags) });
    must(result, "device registers", at);
    Mmio::new(at)
}

/// Copy `buf.len()` bytes from physical address `phys`, through a temporary
/// read-only mapping. For firmware tables, which may lie outside the direct
/// map. `false` if the range is not a possible physical address.
///
/// # Safety
/// Reading the range must have no side effects: it must not be device
/// registers.
pub(super) unsafe fn copy_from_phys(phys: u64, buf: &mut [u8]) -> bool {
    /// Only one user of the window at a time.
    static IN_USE: SpinLock<()> = SpinLock::new(());
    match phys.checked_add(buf.len() as u64) {
        Some(end) if end <= PHYS_LIMIT => {}
        _ => return false,
    }
    let _window = IN_USE.lock();
    let mut done = 0;
    while done < buf.len() {
        let at = phys + done as u64;
        let (page, offset) = (at - at % FRAME_SIZE, at % FRAME_SIZE);
        let len = (buf.len() - done).min((FRAME_SIZE - offset) as usize);
        // SAFETY: the window is ours while `IN_USE` is held. The mapping is
        // read-only and removed again below.
        let result = with_tables(|t| unsafe { t.map_4k(WINDOW, page, NO_EXECUTE) });
        must(result, "firmware window", page);
        for (i, byte) in buf[done..done + len].iter_mut().enumerate() {
            // SAFETY: inside the page just mapped. No reference to this
            // memory is created, and the caller says reading it is harmless.
            *byte = unsafe { ((WINDOW + offset + i as u64) as *const u8).read_volatile() };
        }
        // SAFETY: nothing keeps a pointer into the window.
        with_tables(|t| unsafe { t.unmap_4k(WINDOW) });
        done += len;
    }
    true
}

/// Boot self-check: the live tables give each part of the kernel the right
/// permissions, stacks have their guards, and map/unmap work.
pub fn selftest(stack: &KernelStack) {
    let tables = with_tables(|t| *t);
    let flags = |vaddr: u64| {
        tables
            .translate(vaddr)
            .unwrap_or_else(|| panic!("paging selftest: {vaddr:#x} is unmapped"))
            .flags
    };
    let writable = |f: u64| f & WRITABLE != 0;
    let executable = |f: u64| f & NO_EXECUTE == 0;

    for (name, start, end, _) in sections() {
        for vaddr in [start, end - 1] {
            let f = flags(vaddr);
            let expected = (matches!(name, "data" | "requests"), name == "text");
            assert_eq!(
                (writable(f), executable(f)),
                expected,
                "paging selftest: (writable, executable) of .{name} at {vaddr:#x}"
            );
        }
    }

    // The image is also visible through the direct map: read-only there.
    let text = &raw const __text_start as u64;
    let alias = phys_to_virt(tables.translate(text).expect("text is mapped").phys);
    let f = flags(alias);
    assert!(
        !writable(f) && !executable(f),
        "paging selftest: kernel text is writable through the direct map"
    );

    assert!(
        is_stack_guard(stack.bottom() - 1),
        "paging selftest: no guard"
    );
    let f = flags(stack.bottom());
    assert!(writable(f) && !executable(f));

    // Map a frame at a scratch address, use it, and unmap it.
    let scratch = HEAP_BASE - FRAME_SIZE;
    let frame = phys::alloc_frames(1).expect("paging selftest: no frame");
    // SAFETY: a fresh frame at an address nothing else uses; both are dropped
    // again before returning.
    unsafe {
        must(
            with_tables(|t| t.map_4k(scratch, frame, KERNEL_RW)),
            "scratch",
            scratch,
        );
        assert_eq!(
            with_tables(|t| t.map_4k(scratch, frame, KERNEL_RW)),
            Err(MapError::AlreadyMapped)
        );
        (scratch as *mut u64).write_volatile(0xA05);
        assert_eq!((phys_to_virt(frame) as *const u64).read_volatile(), 0xA05);
        assert_eq!(with_tables(|t| t.unmap_4k(scratch)), Some(frame));
    }
    assert!(with_tables(|t| t.translate(scratch)).is_none());
    phys::free_frames(frame, 1);
    kinfo!("paging: selftest ok");
}
