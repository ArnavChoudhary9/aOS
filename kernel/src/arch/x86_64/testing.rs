//! Deliberate faults for the exception gates. Each exists only under its
//! cargo feature.

#[allow(unused_imports)]
use core::arch::asm;
#[cfg(feature = "test-timer")]
use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

#[cfg(feature = "test-timer")]
use aos_kcore::acpi::Madt;

#[cfg(feature = "test-timer")]
use super::{interrupts, ioapic, lapic, pit};
#[cfg(feature = "test-timer")]
use crate::time;

/// `test-pf`: write to an address nothing maps.
#[cfg(feature = "test-pf")]
#[inline(never)]
pub fn page_fault() {
    // SAFETY: intentionally faulting; 0xdead0000 is unmapped, so nothing is
    // modified, and the #PF handler never returns.
    unsafe { asm!("mov qword ptr [{}], 1", in(reg) 0xdead_0000u64, options(nostack)) };
}

/// `test-df`: fault with an unusable stack. The #PF cannot push its frame,
/// which makes it a double fault, and only the IST stack lets that one be
/// delivered. (A real stack overflow needs the guard page from phase 1.2.)
#[cfg(feature = "test-df")]
#[inline(never)]
pub fn double_fault() -> ! {
    // SAFETY: intentionally destroying the stack; control never comes back
    // because the #DF handler never returns.
    unsafe { asm!("mov rsp, {}", "push rax", in(reg) 0xdead_0000u64, options(noreturn)) };
}

/// `test-int`: raise a harmless vector and check that `trap_common` restores
/// the registers and returns. Returns true if they survived.
#[cfg(feature = "test-int")]
#[inline(never)]
pub fn interrupt_returns() -> bool {
    const PATTERN: u64 = 0x1111_1111_1111_1111;
    let (rax, rcx, rdx, rsi, rdi, r8, r9, r10, r11): (u64, u64, u64, u64, u64, u64, u64, u64, u64);
    let (r12, r13, r14, r15): (u64, u64, u64, u64);
    // SAFETY: vector 0x40 has a handler that logs and returns; every
    // register the asm changes is declared.
    unsafe {
        asm!(
            "int 0x40",
            inout("rax") PATTERN => rax,
            inout("rcx") PATTERN * 2 => rcx,
            inout("rdx") PATTERN * 3 => rdx,
            inout("rsi") PATTERN * 4 => rsi,
            inout("rdi") PATTERN * 5 => rdi,
            inout("r8") PATTERN * 6 => r8,
            inout("r9") PATTERN * 7 => r9,
            inout("r10") PATTERN * 8 => r10,
            inout("r11") PATTERN * 9 => r11,
            inout("r12") PATTERN * 10 => r12,
            inout("r13") PATTERN * 11 => r13,
            inout("r14") PATTERN * 12 => r14,
            inout("r15") PATTERN * 13 => r15,
        );
    }
    [
        rax, rcx, rdx, rsi, rdi, r8, r9, r10, r11, r12, r13, r14, r15,
    ]
    .iter()
    .zip(1u64..)
    .all(|(&value, k)| value == PATTERN * k)
}

/// `test-wp`: write to kernel code. The byte written is the one already
/// there, so a missing protection would go unnoticed here and fail the gate.
#[cfg(feature = "test-wp")]
#[inline(never)]
pub fn write_to_text() {
    let target = write_to_text as extern "Rust" fn() as usize;
    // SAFETY: intentionally faulting; even if the write succeeded it would
    // leave the code unchanged.
    unsafe {
        asm!("mov {byte}, [{target}]", "mov [{target}], {byte}",
             target = in(reg) target, byte = out(reg_byte) _, options(nostack))
    };
}

/// `test-nx`: jump into data. The data is a `ret` instruction, so without
/// no-execute this would simply return and fail the gate.
#[cfg(feature = "test-nx")]
#[inline(never)]
pub fn execute_data() {
    static RET: u8 = 0xC3;
    // SAFETY: intentionally faulting; if it executed, `ret` returns at once.
    unsafe { asm!("call {}", in(reg) &raw const RET) };
}

/// `test-stack-overflow`: recurse until the stack reaches its guard page.
#[cfg(feature = "test-stack-overflow")]
#[inline(never)]
#[allow(unconditional_recursion)]
pub fn overflow_stack(depth: u64) -> u64 {
    let local = core::hint::black_box([depth; 32]);
    // Using `local` after the call keeps this from becoming a loop.
    overflow_stack(depth + 1) + core::hint::black_box(local)[0]
}

/// The vector the routing test uses: set before its line is unmasked.
#[cfg(feature = "test-timer")]
static PIT_VECTOR: AtomicU8 = AtomicU8::new(0);
#[cfg(feature = "test-timer")]
static PIT_INTERRUPTS: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "test-timer")]
pub(super) fn pit_vector() -> u8 {
    PIT_VECTOR.load(Ordering::SeqCst)
}

#[cfg(feature = "test-timer")]
pub(super) fn on_pit_interrupt() {
    PIT_INTERRUPTS.fetch_add(1, Ordering::SeqCst);
    lapic::end_of_interrupt();
}

/// `test-timer`: route the PIT's interrupt (ISA IRQ 0) through the I/O APIC
/// the way the MADT's overrides say, and receive ten of them.
///
/// # Panics
/// If they don't arrive within a second.
#[cfg(feature = "test-timer")]
pub fn route_pit(madt: &Madt) {
    const WANTED: u64 = 10;
    let route = madt.isa_route(0);
    let vector = u8::try_from(u32::from(interrupts::IRQ_VECTOR_BASE) + route.gsi)
        .expect("GSI too large for a vector");
    PIT_VECTOR.store(vector, Ordering::SeqCst);
    pit::start_periodic_irq0();
    ioapic::route(route, vector, lapic::id(), false);
    let deadline = time::now_ns() + 1_000_000_000;
    while PIT_INTERRUPTS.load(Ordering::SeqCst) < WANTED {
        assert!(
            time::now_ns() < deadline,
            "ioapic: PIT interrupts on GSI {} never arrived",
            route.gsi
        );
        core::hint::spin_loop();
    }
    ioapic::set_masked(route.gsi, true);
    kinfo!(
        "ioapic: isa irq 0 -> gsi {} -> vector {vector:#x}, {WANTED} interrupts received",
        route.gsi
    );
}

/// `test-sched`: the floating-point and SSE state one thread can see.
#[cfg(feature = "test-sched")]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(C)]
pub struct FpState {
    /// XMM0–XMM15, two words each.
    pub xmm: [u64; 32],
    pub mxcsr: u32,
    pub x87_control: u16,
}

/// Put `state` in the registers. The kernel is built without floating point,
/// so no compiled code touches them: they change only if a context switch
/// fails to keep them per thread.
#[cfg(feature = "test-sched")]
pub fn load_fp(state: &FpState) {
    // SAFETY: reads `state` into registers that this soft-float kernel never
    // uses, with valid control words (reserved bits as `state` has them).
    unsafe {
        asm!(
            concat!(
                "movdqu xmm0, [{p} + 0]\n",
                "movdqu xmm1, [{p} + 16]\n",
                "movdqu xmm2, [{p} + 32]\n",
                "movdqu xmm3, [{p} + 48]\n",
                "movdqu xmm4, [{p} + 64]\n",
                "movdqu xmm5, [{p} + 80]\n",
                "movdqu xmm6, [{p} + 96]\n",
                "movdqu xmm7, [{p} + 112]\n",
                "movdqu xmm8, [{p} + 128]\n",
                "movdqu xmm9, [{p} + 144]\n",
                "movdqu xmm10, [{p} + 160]\n",
                "movdqu xmm11, [{p} + 176]\n",
                "movdqu xmm12, [{p} + 192]\n",
                "movdqu xmm13, [{p} + 208]\n",
                "movdqu xmm14, [{p} + 224]\n",
                "movdqu xmm15, [{p} + 240]\n",
            ),
            "ldmxcsr [{p} + 256]",
            "fldcw [{p} + 260]",
            p = in(reg) state,
            options(nostack, readonly),
        )
    };
}

/// What is in the registers now.
#[cfg(feature = "test-sched")]
pub fn read_fp() -> FpState {
    let mut state = FpState {
        xmm: [0; 32],
        mxcsr: 0,
        x87_control: 0,
    };
    // SAFETY: stores the registers into `state`, which has room for them at
    // these offsets.
    unsafe {
        asm!(
            concat!(
                "movdqu [{p} + 0], xmm0\n", "movdqu [{p} + 16], xmm1\n",
                "movdqu [{p} + 32], xmm2\n", "movdqu [{p} + 48], xmm3\n",
                "movdqu [{p} + 64], xmm4\n", "movdqu [{p} + 80], xmm5\n",
                "movdqu [{p} + 96], xmm6\n", "movdqu [{p} + 112], xmm7\n",
                "movdqu [{p} + 128], xmm8\n", "movdqu [{p} + 144], xmm9\n",
                "movdqu [{p} + 160], xmm10\n", "movdqu [{p} + 176], xmm11\n",
                "movdqu [{p} + 192], xmm12\n", "movdqu [{p} + 208], xmm13\n",
                "movdqu [{p} + 224], xmm14\n", "movdqu [{p} + 240], xmm15\n",
            ),
            "stmxcsr [{p} + 256]",
            "fnstcw [{p} + 260]",
            p = in(reg) &mut state,
            options(nostack),
        )
    };
    state
}
