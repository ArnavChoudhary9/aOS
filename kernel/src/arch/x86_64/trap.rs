//! What happens after an entry stub: the trap frame and its dispatcher.
//!
//! An exception in **user** mode kills the thread that caused it, and nothing
//! else. (Phase 2.7 turns it into a message to a handler.) In the kernel an
//! exception is a bug, except a fault while reading user memory: dump the
//! state and stop. The timer is handled; see
//! [`interrupts`](super::interrupts) for the vector map. Other vectors are
//! logged and ignored. (No device interrupt is routed yet, so none of those
//! needs an end-of-interrupt.)

use core::fmt;
use core::mem::{offset_of, size_of};
use core::sync::atomic::{AtomicBool, Ordering};

use super::qemu::{self, QemuExit};
use super::{backtrace, cpu, idt, init, interrupts, kspace, tss, usercopy};
use crate::log;

/// The CPU state at the moment of the trap, as it sits on the stack. Field
/// order is the reverse of the push order in `entry`.
#[repr(C)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    /// Pushed by the stub.
    pub vector: u64,
    /// Pushed by the CPU, or a dummy 0 from the stub.
    pub error_code: u64,
    // Pushed by the CPU.
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

const _: () = {
    assert!(size_of::<TrapFrame>() == 22 * 8);
    assert!(offset_of!(TrapFrame, rax) == 14 * 8);
    // `entry` reads CS at 24 bytes above the vector.
    assert!(offset_of!(TrapFrame, cs) == offset_of!(TrapFrame, vector) + 24);
};

const PAGE_FAULT: u64 = 14;
const NMI: u64 = idt::NMI as u64;
const DOUBLE_FAULT: u64 = idt::DOUBLE_FAULT as u64;
const MACHINE_CHECK: u64 = idt::MACHINE_CHECK as u64;

/// (mnemonic, name) for exception vectors 0..32.
fn exception_name(vector: u64) -> (&'static str, &'static str) {
    match vector {
        0 => ("#DE", "divide error"),
        1 => ("#DB", "debug"),
        2 => ("NMI", "non-maskable interrupt"),
        3 => ("#BP", "breakpoint"),
        4 => ("#OF", "overflow"),
        5 => ("#BR", "bound range"),
        6 => ("#UD", "invalid opcode"),
        7 => ("#NM", "device not available"),
        8 => ("#DF", "double fault"),
        10 => ("#TS", "invalid TSS"),
        11 => ("#NP", "segment not present"),
        12 => ("#SS", "stack segment"),
        13 => ("#GP", "general protection"),
        14 => ("#PF", "page fault"),
        16 => ("#MF", "x87 floating point"),
        17 => ("#AC", "alignment check"),
        18 => ("#MC", "machine check"),
        19 => ("#XM", "SIMD floating point"),
        20 => ("#VE", "virtualization"),
        21 => ("#CP", "control protection"),
        28 => ("#HV", "hypervisor injection"),
        29 => ("#VC", "VMM communication"),
        30 => ("#SX", "security"),
        _ => ("#??", "reserved"),
    }
}

/// The page-fault error code, in words.
struct PageFaultError(u64);

impl fmt::Display for PageFaultError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let bit = |n: u32| self.0 & (1 << n) != 0;
        write!(
            f,
            "[{} {} {}",
            if bit(0) { "protection" } else { "not-present" },
            if bit(1) { "write" } else { "read" },
            if bit(2) { "user" } else { "kernel" },
        )?;
        if bit(3) {
            f.write_str(" reserved-bit")?;
        }
        if bit(4) {
            f.write_str(" instruction-fetch")?;
        }
        f.write_str("]")
    }
}

/// Called by `trap_common` for every vector.
pub extern "C" fn trap_dispatch(frame: &mut TrapFrame) {
    const TIMER: u64 = interrupts::TIMER_VECTOR as u64;
    const SPURIOUS: u64 = interrupts::SPURIOUS_VECTOR as u64;
    match frame.vector {
        // These report trouble with the machine or the kernel, whatever was
        // running.
        NMI | DOUBLE_FAULT | MACHINE_CHECK => fatal_exception(frame),
        0..32 if frame.cs & 3 == 3 => user_fault(frame),
        0..32 => match usercopy::fixup_for(frame.rip) {
            // A user passed memory it can't read: the copy reports failure.
            Some(fixup) if frame.vector == PAGE_FAULT => {
                frame.rip = fixup;
                return;
            }
            _ => fatal_exception(frame),
        },
        TIMER => interrupts::on_timer(),
        // The LAPIC withdrew an interrupt. It expects no end-of-interrupt.
        SPURIOUS => {}
        #[cfg(feature = "test-timer")]
        v if v == u64::from(super::testing::pit_vector()) => super::testing::on_pit_interrupt(),
        vector => kwarn!(
            "unhandled interrupt vector {vector} at rip={:#x}",
            frame.rip
        ),
    }
    // A thread switch that is due happens here, leaving this thread's frame on
    // its own stack until it resumes. Only if the interrupted code had
    // interrupts on: otherwise (an `int` instruction) it may hold a lock.
    if frame.rflags & cpu::RFLAGS_IF != 0 {
        crate::sched::preempt_point();
    }
}

/// A user thread broke a rule. Report it and end the thread. Interrupts are
/// off, and since the thread was in user mode, no locks are held.
fn user_fault(frame: &TrapFrame) -> ! {
    // CR2 first: any later page fault would overwrite it.
    let cr2 = cpu::read_cr2();
    let (mnemonic, _) = exception_name(frame.vector);
    let thread = crate::sched::current_description();
    let (rip, error) = (frame.rip, frame.error_code);
    if frame.vector == PAGE_FAULT {
        kwarn!(
            "user fault {mnemonic} rip={rip:#x} err={error:#x} {} cr2={cr2:#x} thread={thread}",
            PageFaultError(error)
        );
    } else {
        kwarn!("user fault {mnemonic} rip={rip:#x} err={error:#x} thread={thread}");
    }
    crate::sched::exit()
}

static IN_EXCEPTION: AtomicBool = AtomicBool::new(false);

macro_rules! emit {
    ($($arg:tt)*) => { log::emergency(format_args!($($arg)*)) };
}

fn fatal_exception(frame: &TrapFrame) -> ! {
    let (mnemonic, name) = exception_name(frame.vector);
    // CR2 first: any further page fault would overwrite it.
    let cr2 = cpu::read_cr2();

    if IN_EXCEPTION.swap(true, Ordering::SeqCst) {
        // The dump itself faulted: say what we can and stop.
        emit!(
            "nested exception {mnemonic} rip={:#x} cr2={cr2:#x}",
            frame.rip
        );
        qemu::exit(QemuExit::Failure);
    }

    let vector = frame.vector;
    let err = frame.error_code;
    if vector == PAGE_FAULT {
        emit!(
            "EXCEPTION {mnemonic} ({vector}) {name}: err={err:#x} {} cr2={cr2:#x}",
            PageFaultError(err)
        );
    } else {
        emit!("EXCEPTION {mnemonic} ({vector}) {name}: err={err:#x}");
    }
    emit!(
        "rip={:#018x} cs={:#x} rflags={:#x}",
        frame.rip,
        frame.cs,
        frame.rflags
    );
    emit!("rsp={:#018x} ss={:#x}", frame.rsp, frame.ss);
    let registers = [
        [
            ("rax", frame.rax),
            ("rbx", frame.rbx),
            ("rcx", frame.rcx),
            ("rdx", frame.rdx),
        ],
        [
            ("rsi", frame.rsi),
            ("rdi", frame.rdi),
            ("rbp", frame.rbp),
            ("r8 ", frame.r8),
        ],
        [
            ("r9 ", frame.r9),
            ("r10", frame.r10),
            ("r11", frame.r11),
            ("r12", frame.r12),
        ],
    ];
    for [a, b, c, d] in registers {
        emit!(
            "{}={:#018x} {}={:#018x} {}={:#018x} {}={:#018x}",
            a.0,
            a.1,
            b.0,
            b.1,
            c.0,
            c.1,
            d.0,
            d.1
        );
    }
    emit!(
        "r13={:#018x} r14={:#018x} r15={:#018x}",
        frame.r13,
        frame.r14,
        frame.r15
    );
    if vector == u64::from(idt::DOUBLE_FAULT) {
        // Prove the CPU switched stacks: where is this frame?
        let top = init::ist_stack_top(tss::IST_DOUBLE_FAULT);
        let address = core::ptr::from_ref(frame) as u64;
        let on_ist1 = address >= top - tss::IST_STACK_SIZE as u64 && address < top;
        // A stack overflow shows up here: the page fault it caused set CR2.
        let guard = if kspace::is_stack_guard(cr2) {
            " (kernel stack guard page: stack overflow)"
        } else {
            ""
        };
        emit!("last page fault: cr2={cr2:#x}{guard}");
        emit!(
            "handler stack: frame={address:#x} {}",
            if on_ist1 { "on ist1" } else { "NOT on ist1" }
        );
    }

    // Frame 0 is the faulting instruction itself; the rest follow the
    // interrupted code's frame pointers.
    emit!("bt: #0 {:#x}", frame.rip);
    let frames = backtrace::walk_from(frame.rbp, |i, addr| emit!("bt: #{} {addr:#x}", i + 1));
    emit!("bt: end ({} frames)", frames + 1);

    qemu::exit(QemuExit::Failure)
}
