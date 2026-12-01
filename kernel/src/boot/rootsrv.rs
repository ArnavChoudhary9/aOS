//! Loading and starting rootsrv, the first userspace process, from the boot
//! module the bootloader loaded beside the kernel.

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering};

use aos_abi::bootinfo::{self, BootInfo, Framebuffer, MemoryRegion, Module};
use aos_abi::{KABI_VERSION, ObjType, Rights, rootsrv_slots};
use aos_caps::{Cap, Object, SlotId};
use aos_kcore::FRAME_SIZE;
use aos_kcore::quota::Quota;
use aos_kcore::slab::ObjRef;

use crate::arch::x86_64::boot::{self, BootInfo as BootloaderInfo};
use crate::arch::x86_64::physmem::MemoryMap;
use crate::arch::x86_64::qemu::{self, QemuExit};
use crate::arch::x86_64::uspace::Access;
use crate::loader;
use crate::mem::phys;
use crate::obj::{self, AddrSpace, Thread, UserStart};
use crate::random::KernelRng;
use crate::sync::InterruptsOff;
use crate::{sched, time};

const MODULE: &str = "rootsrv.elf";
/// Above every ordinary thread: phase 3.4 gives it 250.
const PRIORITY: u8 = 200;
/// How long a test boot waits for rootsrv to finish.
const LIMIT_NS: u64 = 10_000_000_000;

/// The rootsrv thread, as `ObjRef::to_bits`; 0 before [`start`].
static THREAD: AtomicU64 = AtomicU64::new(0);
/// Whether this is a test boot, which rootsrv ends.
static GATE: AtomicU64 = AtomicU64::new(0);

/// Gather what rootsrv is told about the machine.
fn describe(info: &BootloaderInfo, map: &MemoryMap, aslr: bool) -> Box<BootInfo> {
    let mut memory = [MemoryRegion::EMPTY; bootinfo::MAX_MEMORY_REGIONS];
    for (to, from) in memory.iter_mut().zip(map.entries()) {
        *to = MemoryRegion {
            base: from.base,
            len: from.len,
            kind: from.abi_kind,
            reserved: 0,
        };
    }
    let mut modules = [Module::EMPTY; bootinfo::MAX_MODULES];
    for (to, from) in modules.iter_mut().zip(info.modules()) {
        *to = from.info();
    }
    let mut boot_seed = [0; 32];
    let mut rng = KernelRng;
    for word in boot_seed.as_chunks_mut::<8>().0 {
        word.copy_from_slice(&aos_loader::Rng::next_u64(&mut rng).to_le_bytes());
    }
    let mut cmdline = [0; bootinfo::CMDLINE_LEN];
    let cmdline_len = info.cmdline.len().min(cmdline.len());
    cmdline[..cmdline_len].copy_from_slice(&info.cmdline.as_bytes()[..cmdline_len]);

    Box::new(BootInfo {
        magic: bootinfo::MAGIC,
        kabi_major: KABI_VERSION.0,
        kabi_minor: KABI_VERSION.1,
        aslr: u32::from(aslr),
        tsc_hz: time::tsc_hz(),
        rsdp: info.rsdp.unwrap_or(0),
        boot_seed,
        cmdline,
        cmdline_len: cmdline_len as u32,
        memory_count: map.entries().len().min(memory.len()) as u32,
        module_count: info.modules().len() as u32,
        reserved: 0,
        framebuffer: info.framebuffer.unwrap_or(Framebuffer::NONE),
        memory,
        modules,
    })
}

/// Load rootsrv, give it the boot information read-only, and start it. It
/// runs before this returns.
///
/// # Panics
/// If the module is missing or can't be loaded: without rootsrv there is no
/// system.
pub fn start(info: &BootloaderInfo, map: &MemoryMap) {
    let module = info
        .modules()
        .iter()
        .find(|m| m.info().name() == MODULE)
        .unwrap_or_else(|| panic!("boot: no {MODULE} module (see boot/limine.conf)"));
    let file = boot::module_bytes(module);
    let aslr = loader::aslr_enabled(info.cmdline);
    let mut process = loader::load(file, aslr).unwrap_or_else(|e| panic!("boot: {MODULE}: {e}"));
    let (layout, entry, rsp) = (process.layout, process.entry, process.initial_rsp());

    let described = describe(info, map, aslr);
    let bytes = boot::bootinfo_bytes(&described);
    for (i, page) in bytes.chunks(FRAME_SIZE as usize).enumerate() {
        process
            .space
            .map_new_page(
                layout.startup_page + i as u64 * FRAME_SIZE,
                Access::Read,
                0,
                page,
            )
            .unwrap_or_else(|e| panic!("boot: mapping the bootinfo: {e:?}"));
    }
    kinfo!(
        "boot: starting {MODULE} ({} KiB, aslr={})",
        file.len() / 1024,
        if aslr { "on" } else { "off" }
    );

    GATE.store(
        u64::from(info.cmdline.split_whitespace().any(|w| w == "gate")),
        Ordering::SeqCst,
    );
    let object = obj::create(
        obj::kernel_quota(),
        AddrSpace {
            space: Arc::new(process.space),
        },
    )
    .expect("boot: no address space object");
    let at = UserStart {
        rip: entry,
        rsp,
        args: [layout.startup_page, 0],
    };
    // rootsrv outranks this thread: don't let it run before it is ready.
    let _interrupts = InterruptsOff::new();
    let thread =
        sched::spawn_user("rootsrv", PRIORITY, object, at).expect("boot: cannot start rootsrv");
    THREAD.store(thread.to_bits(), Ordering::SeqCst);
    give_capabilities(thread, object);
}

/// Create rootsrv's capability table, laid out as [`rootsrv_slots`] says, and
/// give it to `thread`.
///
/// The table is charged to the kernel, and so are the objects it starts with.
/// What rootsrv creates is charged to a quota of its own. No capability ever
/// counts for the table, so it lasts as long as the system.
fn give_capabilities(thread: ObjRef, space: ObjRef) {
    let quota = obj::create_quota(quota()).expect("boot: no quota slot");
    let table = obj::new_cap_table(obj::kernel_quota(), quota, rootsrv_slots::SIZE as usize)
        .expect("boot: no capability table for rootsrv");
    for (slot, ty, id) in [
        (rootsrv_slots::CAPTABLE, ObjType::CapTable, table),
        (rootsrv_slots::ADDRSPACE, ObjType::AddrSpace, space),
        (rootsrv_slots::THREAD, ObjType::Thread, thread),
    ] {
        let at = SlotId {
            table: table.index() as u16,
            index: slot as u16,
        };
        let cap = Cap {
            object: Object { ty, id },
            rights: Rights::ALL,
            badge: 0,
        };
        obj::with_caps(|c| aos_caps::insert(c, at, cap))
            .unwrap_or_else(|e| panic!("boot: rootsrv slot {slot}: {e:?}"));
    }
    obj::with(thread, |t: &mut Thread| t.captable = Some(table)).expect("boot: rootsrv is gone");
}

/// What rootsrv may create. Generous, and well inside what the kernel pool
/// can hold; manifests set each process's own from phase 3.
fn quota() -> Quota {
    let mut limits = [0; ObjType::COUNT];
    for (ty, limit) in [
        (ObjType::Thread, 256),
        (ObjType::AddrSpace, 128),
        (ObjType::Endpoint, 1024),
        (ObjType::Notification, 1024),
        (ObjType::CapTable, 128),
    ] {
        limits[ty as usize] = limit;
    }
    // Half of what is free, for stacks and capability slots.
    let pages = (phys::free_frame_count() / 2) as u32;
    Quota::new(limits, 1024).with_pages(pages)
}

/// In a test boot, wait for rootsrv to end it.
///
/// # Panics
/// If rootsrv ends without doing so, or takes too long.
pub fn wait_for_shutdown() -> ! {
    let deadline = time::now_ns() + LIMIT_NS;
    loop {
        assert!(
            sched::thread_count() > 1,
            "boot: rootsrv ended without finishing the boot"
        );
        assert!(time::now_ns() < deadline, "boot: rootsrv never finished");
        sched::yield_now();
    }
}

/// The debug system call with which rootsrv reports that the boot is over.
/// `false` if the caller isn't rootsrv. In a test boot it ends QEMU with
/// success if `status` is 0; otherwise it does nothing.
pub fn debug_shutdown(status: u64) -> bool {
    if sched::current_bits() != THREAD.load(Ordering::SeqCst) {
        return false;
    }
    if GATE.load(Ordering::SeqCst) != 0 {
        if status != 0 {
            kerror!("boot: rootsrv reported failure");
            qemu::exit(QemuExit::Failure);
        }
        kinfo!("gate: boot finished");
        qemu::exit(QemuExit::Success);
    }
    true
}
