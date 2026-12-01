//! The `syscall` / `sysret` path, and the first entry into user mode.
//!
//! `syscall` switches to ring 0 but **not** to a kernel stack: it only puts
//! the user's RIP in RCX and RFLAGS in R11, clears the flags named in
//! `SFMASK`, and jumps to `LSTAR`. Everything else is up to the entry code,
//! which runs for a few instructions with the user's stack pointer and GS
//! base.

use core::arch::{asm, naked_asm};

use aos_kcore::user::USER_TOP;

use super::percpu::{KERNEL_RSP_OFFSET, USER_RSP_OFFSET};
use super::{cpu, gdt, msr};
use crate::syscall::Args;

const EFER_SYSCALL: u64 = 1 << 0;

// RFLAGS bits the CPU clears on entry.
/// Trap flag: no single-stepping into the kernel.
const RFLAGS_TF: u64 = 1 << 8;
/// No interrupts until the kernel stack is in place.
const RFLAGS_IF: u64 = cpu::RFLAGS_IF;
/// The SysV ABI requires string instructions to run forwards.
const RFLAGS_DF: u64 = 1 << 10;
/// I/O privilege level.
const RFLAGS_IOPL: u64 = 3 << 12;
/// Nested task. In long mode an `iretq` with NT set faults, so a user could
/// otherwise crash the kernel at its next interrupt return.
const RFLAGS_NT: u64 = 1 << 14;
/// Alignment check (and, with SMAP, access to user pages).
const RFLAGS_AC: u64 = 1 << 18;

const SFMASK: u64 = RFLAGS_TF | RFLAGS_IF | RFLAGS_DF | RFLAGS_IOPL | RFLAGS_NT | RFLAGS_AC;

/// The selector bases in `STAR`. `syscall` loads CS = kernel base, SS = +8.
/// `sysretq` loads SS = user base + 8 and CS = user base + 16. The user base
/// carries RPL 3 because AMD CPUs don't set it on SS themselves: without it,
/// the first `iretq` back to user mode faults.
const STAR: u64 = ((gdt::KERNEL_DS as u64 | 3) << 48) | ((gdt::KERNEL_CS as u64) << 32);

const _: () = {
    assert!((gdt::KERNEL_DS | 3) + 8 == gdt::USER_DS);
    assert!((gdt::KERNEL_DS | 3) + 16 == gdt::USER_CS);
};

const CR4_PCE: u64 = 1 << 8;
/// User-Mode Instruction Prevention: `sgdt`, `sidt`, `sldt`, `str` and
/// `smsw` fault in user mode. The first two would otherwise hand out kernel
/// addresses, undoing KASLR.
const CR4_UMIP: u64 = 1 << 11;
const CR4_FSGSBASE: u64 = 1 << 16;

/// The user's registers, as the entry stub pushes them (lowest address
/// first). RCX and R11 are missing: `syscall` overwrote them with RIP and
/// RFLAGS.
#[repr(C)]
pub struct SyscallFrame {
    r15: u64,
    r14: u64,
    r13: u64,
    r12: u64,
    r10: u64,
    r9: u64,
    r8: u64,
    rbp: u64,
    rdi: u64,
    rsi: u64,
    rdx: u64,
    rbx: u64,
    rax: u64,
    rip: u64,
    rflags: u64,
    rsp: u64,
}

// An even number of words, so RSP is 16-byte aligned at the call.
const _: () = assert!(size_of::<SyscallFrame>() == 16 * 8);

/// Enable `syscall` on this CPU and lock down what user mode may do. Returns
/// whether UMIP is on: older CPUs don't have it.
///
/// # Safety
/// Call once per CPU, after its GDT and per-CPU data are set up.
pub(super) unsafe fn init() -> bool {
    let umip = cpu::has_umip();
    // SAFETY: these MSRs exist on every x86_64 CPU. LSTAR points at the
    // entry stub, which expects exactly this STAR and SFMASK. Clearing PCE
    // and FSGSBASE keeps `rdpmc` and `wrgsbase` away from user mode.
    unsafe {
        msr::write(msr::IA32_STAR, STAR);
        msr::write(
            msr::IA32_LSTAR,
            syscall_entry as extern "C" fn() as usize as u64,
        );
        msr::write(msr::IA32_SFMASK, SFMASK);
        let efer = msr::read(msr::IA32_EFER);
        msr::write(msr::IA32_EFER, efer | EFER_SYSCALL);
        let cr4 = cpu::read_cr4() & !(CR4_PCE | CR4_FSGSBASE);
        // Setting the bit on a CPU without the feature would fault.
        cpu::write_cr4(if umip { cr4 | CR4_UMIP } else { cr4 });
    }
    umip
}

/// Where `syscall` lands. See the explainer for the step-by-step.
#[unsafe(naked)]
extern "C" fn syscall_entry() {
    naked_asm!(
        // Still on the user's stack and GS base. Interrupts are off.
        "swapgs",
        "mov gs:[{user_rsp}], rsp",
        "mov rsp, gs:[{kernel_rsp}]",
        "push qword ptr gs:[{user_rsp}]",
        "push r11",
        "push rcx",
        "push rax",
        "push rbx",
        "push rdx",
        "push rsi",
        "push rdi",
        "push rbp",
        "push r8",
        "push r9",
        "push r10",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "mov rdi, rsp",
        // Ends the frame-pointer chain: the user's frames aren't ours.
        "xor ebp, ebp",
        "call {handler}",
        // The handler returns with interrupts off.
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rbp",
        "pop rdi",
        "pop rsi",
        "pop rdx",
        "pop rbx",
        "pop rax",
        "pop rcx",
        "pop r11",
        "pop rsp",
        "swapgs",
        "sysretq",
        user_rsp = const USER_RSP_OFFSET,
        kernel_rsp = const KERNEL_RSP_OFFSET,
        handler = sym handle,
    )
}

extern "C" fn handle(frame: &mut SyscallFrame) {
    // SAFETY: we are on the thread's kernel stack with kernel GS, holding no
    // locks. A system call can be preempted like any other code.
    unsafe { cpu::enable_interrupts() };
    let mut args = Args {
        rdi: frame.rdi,
        rsi: frame.rsi,
        rdx: frame.rdx,
        r10: frame.r10,
        r8: frame.r8,
    };
    frame.rax = crate::syscall::dispatch(frame.rax, &mut args) as u64;
    // Unchanged unless the call returns something in them.
    Args {
        rdi: frame.rdi,
        rsi: frame.rsi,
        rdx: frame.rdx,
        r10: frame.r10,
        r8: frame.r8,
    } = args;
    // `sysretq` to a non-canonical address faults in ring 0, on the user's
    // stack. Nothing the kernel does changes RIP today, and no user mapping
    // reaches that far, so this is a second line of defence.
    if frame.rip >= USER_TOP {
        crate::syscall::bad_return(frame.rip);
    }
    // The way out must not be interrupted: it runs with the user's RSP and,
    // after `swapgs`, GS.
    cpu::disable_interrupts();
    // The stub now reloads every register from `frame`, which holds the
    // user's own values, so nothing the kernel computed can leak: only RAX
    // and a call's results were changed above. (RCX and R11 get RIP and
    // RFLAGS.) This is the convention in `aos-abi`: a register that carries
    // no result is preserved.
}

/// Leave the kernel for the first time in this thread: run user code at `rip`
/// with the stack at `rsp` and `args` in RDI and RSI. Every other register
/// is zero.
///
/// Safe for the kernel whatever the arguments are: in ring 3, code can touch
/// only what its address space lets it, and a bad address just faults.
/// Whatever is on this kernel stack is abandoned.
pub fn enter_user(rip: u64, rsp: u64, args: [u64; 2]) -> ! {
    // SAFETY: an `iretq` frame for ring 3 with interrupts on. They are off
    // from `cli` until then, so nothing can arrive between `swapgs`, which
    // gives GS to the user, and the privilege change.
    unsafe {
        asm!(
            "cli",
            "push {ss}",
            "push {rsp}",
            "push {rflags}",
            "push {cs}",
            "push {rip}",
            "xor eax, eax",
            "xor ebx, ebx",
            "xor ecx, ecx",
            "xor edx, edx",
            "xor ebp, ebp",
            "xor r8d, r8d",
            "xor r9d, r9d",
            "xor r10d, r10d",
            "xor r11d, r11d",
            "xor r12d, r12d",
            "xor r13d, r13d",
            "xor r14d, r14d",
            "xor r15d, r15d",
            "swapgs",
            "iretq",
            ss = const gdt::USER_DS as u64,
            rsp = in(reg) rsp,
            // IF, plus the bit that is always 1.
            rflags = const (RFLAGS_IF | 2),
            cs = const gdt::USER_CS as u64,
            rip = in(reg) rip,
            in("rdi") args[0],
            in("rsi") args[1],
            options(noreturn),
        )
    }
}
