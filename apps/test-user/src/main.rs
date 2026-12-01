//! The user-mode test program. The kernel starts a thread in it with a
//! **mode** saying what to try (the modes match `kernel/src/user_test.rs`)
//! and the address of something in the kernel for it to try to reach.
//!
//! The printing modes check, from user mode, that the kernel keeps its side
//! of the bargain: registers survive system calls and preemption, nothing
//! the kernel computed comes back in other registers, and each address space
//! has its own memory.

#![no_std]
#![no_main]

mod sys;

use core::arch::asm;
use core::hint::black_box;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicU64, Ordering};

/// Writable memory, in `.bss`. With `aslr=off` every address space has it at
/// the same address, each with its own page.
static MARK: AtomicU64 = AtomicU64::new(0);
/// The address of something in the kernel, from the kernel. It is mapped, in
/// every address space: refusing it means something.
static KERNEL_ADDRESS: AtomicU64 = AtomicU64::new(0);
/// In read-only memory.
static READ_ONLY: [u8; 9] = *b"read only";

/// `u1`: prints with `debug_putc`, one system call per byte.
const PRINT_BY_BYTE: u64 = 1;
/// `u2`: prints with `debug_puts`.
const PRINT_BY_LINE: u64 = 2;
/// Run `cli`, which only the kernel may.
const CLI: u64 = 3;
/// Hand the kernel pointers it must refuse.
const BAD_POINTERS: u64 = 4;
const READ_KERNEL: u64 = 5;
const WRITE_CODE: u64 = 6;
const EXECUTE_STACK: u64 = 7;
const READ_NULL: u64 = 8;
const FAKE_TIMER_INTERRUPT: u64 = 9;
const PORT_OUTPUT: u64 = 10;
/// Make system calls with every troublesome flag set.
const HOSTILE_FLAGS: u64 = 11;
const WRITE_READ_ONLY: u64 = 12;
/// `sidt` and `sgdt` would reveal where the kernel's tables are.
const STORE_IDT: u64 = 13;
const STORE_GDT: u64 = 14;

const LINES: u64 = 10;
/// Between lines, without a system call: about 30 ms, less than a turn.
const PAUSE_CYCLES: u64 = 100_000_000;

fn kernel_address() -> u64 {
    KERNEL_ADDRESS.load(Ordering::Relaxed)
}

/// `MARK`, to read and write past the optimizer: the point is what memory
/// holds, not what the compiler remembers.
fn mark() -> *mut u64 {
    black_box(MARK.as_ptr())
}

/// One past the last page of the program. Nothing is mapped there.
fn image_end() -> u64 {
    unsafe extern "C" {
        static __image_end: u8;
    }
    // Only the symbol's address is used.
    &raw const __image_end as u64
}

#[unsafe(no_mangle)]
extern "C" fn _start(mode: u64, kernel_address_: u64) -> ! {
    KERNEL_ADDRESS.store(kernel_address_, Ordering::Relaxed);
    match mode {
        PRINT_BY_BYTE => printer(1),
        PRINT_BY_LINE => printer(2),
        CLI => {
            say("gp: running cli");
            // SAFETY: meant to fault.
            unsafe { asm!("cli") };
        }
        BAD_POINTERS => bad_pointers(),
        READ_KERNEL => {
            say("isolation: reading kernel memory");
            // SAFETY: meant to fault.
            unsafe { (kernel_address() as *const u8).read_volatile() };
        }
        WRITE_CODE => {
            say("isolation: writing to code");
            // SAFETY: meant to fault.
            unsafe { (_start as extern "C" fn(u64, u64) -> ! as *mut u8).write_volatile(0xC3) };
        }
        EXECUTE_STACK => {
            say("isolation: running the stack");
            let code = [0xC3u8; 16];
            // SAFETY: meant to fault. Were it to run, `ret` returns at once.
            unsafe { asm!("call {}", in(reg) code.as_ptr(), clobber_abi("C")) };
        }
        READ_NULL => {
            say("isolation: reading address 0");
            // SAFETY: meant to fault.
            unsafe { asm!("mov rax, qword ptr [0]", out("rax") _) };
        }
        FAKE_TIMER_INTERRUPT => {
            say("isolation: raising the timer vector");
            // SAFETY: meant to fault.
            unsafe { asm!("int 0x20") };
        }
        PORT_OUTPUT => {
            say("isolation: writing to the debug-exit port");
            // SAFETY: meant to fault. Were it to work, QEMU would exit.
            unsafe { asm!("out 0xf4, eax", in("eax") 0x10u32) };
        }
        HOSTILE_FLAGS => hostile_flags(),
        STORE_IDT => {
            say("isolation: asking where the IDT is");
            let mut table = [0u8; 10];
            // SAFETY: meant to fault. Were it to run, it writes 10 bytes.
            unsafe { asm!("sidt [{}]", in(reg) &mut table) };
        }
        STORE_GDT => {
            say("isolation: asking where the GDT is");
            let mut table = [0u8; 10];
            // SAFETY: as for `sidt`.
            unsafe { asm!("sgdt [{}]", in(reg) &mut table) };
        }
        WRITE_READ_ONLY => {
            say("isolation: writing to read-only data");
            let first = black_box(READ_ONLY.as_ptr()) as *mut u8;
            // SAFETY: reading it is fine; the write is meant to fault.
            unsafe {
                check(first.read_volatile() == b'r', "read-only contents");
                first.write_volatile(b'w');
            }
        }
        _ => fail("unknown mode"),
    }
    // The isolation modes must never get here.
    match mode {
        PRINT_BY_BYTE | PRINT_BY_LINE | BAD_POINTERS | HOSTILE_FLAGS => sys::thread_exit(),
        _ => fail("a forbidden instruction was allowed"),
    }
}

/// Print a line with `debug_puts`.
fn say(text: &str) {
    let mut line = Line::new();
    line.push(text);
    line.send();
}

/// Report a broken promise, then fault so the failure is unmissable.
fn fail(what: &str) -> ! {
    let mut line = Line::new();
    line.push("BAD ");
    line.push(what);
    line.send();
    // SAFETY: meant to fault.
    unsafe { asm!("ud2", options(noreturn)) }
}

fn check(ok: bool, what: &str) {
    if !ok {
        fail(what);
    }
}

/// A line of text built without allocation or formatting.
struct Line {
    bytes: [u8; 80],
    len: usize,
}

impl Line {
    fn new() -> Self {
        Line {
            bytes: [0; 80],
            len: 0,
        }
    }

    fn push(&mut self, text: &str) {
        for &b in text.as_bytes() {
            if self.len < self.bytes.len() - 1 {
                self.bytes[self.len] = b;
                self.len += 1;
            }
        }
    }

    fn push_digit(&mut self, n: u64) {
        let digit = [b'0' + (n % 10) as u8];
        self.push(core::str::from_utf8(&digit).unwrap_or("?"));
    }

    fn finish(&mut self) -> &[u8] {
        self.bytes[self.len] = b'\n';
        &self.bytes[..=self.len]
    }

    fn send(mut self) {
        check_ok(sys::puts(self.finish()));
    }
}

fn check_ok(result: u64) {
    if result != sys::OK {
        // `fail` prints through here, so don't recurse.
        // SAFETY: meant to fault.
        unsafe { asm!("ud2", options(noreturn)) }
    }
}

fn rdtsc() -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: reads a counter.
    unsafe { asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack)) };
    (u64::from(hi) << 32) | u64::from(lo)
}

/// Load a value into an SSE register this soft-float program never uses.
fn set_xmm(value: u64) {
    // SAFETY: no compiled code uses XMM registers.
    unsafe { asm!("movq xmm7, {}", in(reg) value, options(nomem, nostack)) };
}

fn get_xmm() -> u64 {
    let value;
    // SAFETY: as in `set_xmm`.
    unsafe { asm!("movq {}, xmm7", out(reg) value, options(nomem, nostack)) };
    value
}

/// Print ten lines, never yielding, so only preemption lets others run.
fn printer(id: u64) {
    let mut hello = Line::new();
    hello.push("thread ");
    hello.push_digit(id);
    hello.push(" started");
    hello.send();

    let mark = 0xa05_0000 + id;
    // SAFETY: `MARK` is ours and writable.
    unsafe { self::mark().write_volatile(mark) };
    set_xmm(mark);
    for n in 0..LINES {
        let mut line = Line::new();
        line.push("u");
        line.push_digit(id);
        line.push(": ");
        line.push_digit(n);
        if id == 1 {
            for &b in line.finish() {
                check_ok(sys::putc(b));
            }
        } else {
            line.send();
        }
        let start = rdtsc();
        while rdtsc().wrapping_sub(start) < PAUSE_CYCLES {
            core::hint::spin_loop();
        }
        // SAFETY: as above.
        let data = unsafe { self::mark().read_volatile() };
        // Another address space has the same address, with its own page.
        check(data == mark, "data page changed");
        check(get_xmm() == mark, "XMM register changed");
    }
}

fn bad_pointers() {
    // (address, length, why the kernel must refuse it)
    let cases: [(u64, u64); 5] = [
        (kernel_address(), 8),       // kernel memory
        (0x1000_0000, 8),            // nothing mapped there
        (0x0000_7fff_ffff_effc, 8),  // runs past the top of user memory
        (0xffff_ffff_ffff_fff8, 16), // address + length overflows
        (image_end() - 4, 8),        // starts mapped, ends unmapped
    ];
    for (address, len) in cases {
        check(
            sys::puts_raw(address, len) == sys::FAULT,
            "a bad pointer was accepted",
        );
    }
    check(
        sys::puts_raw(mark() as u64, 257) == sys::BAD_ARG,
        "too long",
    );
    check(
        sys::puts_raw(mark() as u64, u64::MAX) == sys::BAD_ARG,
        "huge",
    );
    check(sys::unknown() == sys::BAD_ARG, "an unknown system call");
    say("badptr: all refused");
}

/// Make system calls with the direction, nested-task and alignment-check
/// flags set. Run beside a thread that gets preempted: a `yield` then resumes
/// that thread inside the kernel's interrupt path, which is where a flag the
/// kernel failed to clear on entry would crash it.
fn hostile_flags() {
    const FLAGS: u64 = (1 << 10) | (1 << 14) | (1 << 18);
    const ROUNDS: u64 = 40;
    // One line of dots in all; the copy would run backwards if DF got through.
    let dot = *b"..";
    for _ in 0..ROUNDS {
        for (number, a0, a1) in [
            (sys::YIELD, 0, 0),
            (sys::UNKNOWN, 0, 0),
            (sys::PUTS, dot.as_ptr() as u64, 2),
        ] {
            let after: u64;
            // SAFETY: sets flags, makes a system call, reads the flags back
            // and restores normal ones before any other code runs.
            unsafe {
                asm!(
                    "pushfq",
                    "or qword ptr [rsp], {flags}",
                    "popfq",
                    "syscall",
                    "pushfq",
                    "pop {after}",
                    "pushfq",
                    "and qword ptr [rsp], {clear}",
                    "popfq",
                    flags = const FLAGS,
                    clear = const !FLAGS as i32,
                    after = out(reg) after,
                    inlateout("rax") number => _,
                    lateout("rcx") _, lateout("r11") _,
                    inlateout("rdi") a0 => _, inlateout("rsi") a1 => _,
                    lateout("rdx") _, lateout("r8") _, lateout("r9") _, lateout("r10") _,
                )
            };
            check(after & FLAGS == FLAGS, "flags not given back");
        }
        let start = rdtsc();
        while rdtsc().wrapping_sub(start) < PAUSE_CYCLES / 6 {
            core::hint::spin_loop();
        }
    }
    say("");
    say("flags: the kernel survived DF, NT and AC");
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    // SAFETY: meant to fault.
    unsafe { asm!("ud2", options(noreturn)) }
}
