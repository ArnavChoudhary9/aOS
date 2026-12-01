//! rootsrv: the first userspace process, loaded by the kernel at a random
//! address. For now it checks that it was loaded correctly and that the boot
//! information makes sense. From phase 3.4 it starts the rest of the system.

#![no_std]
#![no_main]
// `unsafe` lives only in `sys`: the compiler enforces it.
#![deny(unsafe_code)]

#[allow(unsafe_code)]
mod sys;

use core::fmt::Write;
use core::hint::black_box;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicU64, Ordering};

use aos_abi::bootinfo::{self, BootInfo};
use aos_abi::{Error, KABI_VERSION, Syscall};
use libaos::sys::{debug_putc, debug_puts, debug_shutdown, thread_exit, yield_now};

/// Pointers in constants only work if the loader applied the relocations.
static WORDS: [&str; 3] = ["relocations", "data", "bss"];
/// In `.data`: its value comes from the file.
static INITIALIZED: AtomicU64 = AtomicU64::new(0x1234_5678);
/// In `.bss`: the loader must have zeroed it.
static ZEROED: [AtomicU64; 1024] = [const { AtomicU64::new(0) }; 1024];

/// One line of output, built without allocation.
struct Line {
    bytes: [u8; 96],
    len: usize,
}

impl Write for Line {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let room = self.bytes.len() - 1 - self.len;
        let part = &s.as_bytes()[..s.len().min(room)];
        self.bytes[self.len..self.len + part.len()].copy_from_slice(part);
        self.len += part.len();
        Ok(())
    }
}

impl Line {
    /// The formatted text with its newline.
    fn new(text: core::fmt::Arguments) -> Line {
        let mut line = Line {
            bytes: [0; 96],
            len: 0,
        };
        // Writing to a `Line` can't fail; long text is cut.
        let _ = line.write_fmt(text);
        line.bytes[line.len] = b'\n';
        line.len += 1;
        line
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

macro_rules! say {
    ($($arg:tt)*) => {{
        // If printing fails there is no way to say so.
        let _ = libaos::sys::debug_puts(Line::new(format_args!($($arg)*)).as_bytes());
    }};
}

macro_rules! check {
    ($ok:expr, $what:literal) => {
        if !$ok {
            say!("rootsrv: FAILED: {}", $what);
            fail();
        }
    };
}

// After the macros it uses.
mod caps_test;

/// Report failure to the test harness and stop.
fn fail() -> ! {
    // Nothing to do if it fails: the thread ends either way.
    let _ = debug_shutdown(1);
    thread_exit()
}

fn check_image() {
    for (i, expected) in ["relocations", "data", "bss"].iter().enumerate() {
        check!(WORDS[black_box(i)] == *expected, "relocations");
    }
    check!(INITIALIZED.load(Ordering::Relaxed) == 0x1234_5678, ".data");
    check!(
        black_box(&ZEROED)
            .iter()
            .all(|w| w.load(Ordering::Relaxed) == 0),
        ".bss"
    );
    // And both are writable.
    INITIALIZED.store(1, Ordering::Relaxed);
    ZEROED[black_box(1023)].store(2, Ordering::Relaxed);
}

fn check_bootinfo(info: &BootInfo) {
    check!(info.magic == bootinfo::MAGIC, "bootinfo magic");
    check!(
        (info.kabi_major, info.kabi_minor) >= KABI_VERSION && info.kabi_major == KABI_VERSION.0,
        "kernel interface version"
    );
    check!(info.tsc_hz > 1_000_000, "TSC frequency");
    check!(!info.memory().is_empty(), "memory map");
    check!(
        info.modules().iter().any(|m| m.name() == "rootsrv.elf"),
        "module list"
    );
    // Nothing here may lead to the kernel: every address is physical.
    let in_kernel_half = |&a: &u64| a >= 0xffff_8000_0000_0000;
    let addresses = info
        .memory()
        .iter()
        .map(|r| r.base)
        .chain(info.modules().iter().map(|m| m.base))
        .chain([info.rsdp, info.framebuffer.base, info.tsc_hz]);
    check!(
        !addresses.into_iter().any(|a| in_kernel_half(&a)),
        "a kernel address"
    );
}

/// The system calls behave as kabi says. The result is printed a byte at a
/// time, so that `debug_putc` has to work for anyone to see it.
fn check_abi(info: &BootInfo) {
    check!(yield_now() == Ok(()), "yield");
    // The first number past the table, and the last one there is.
    for number in [Syscall::ALL.len() as u64, u64::MAX] {
        check!(
            sys::unknown_syscall(number) == Some(Err(Error::BadArg)),
            "an unknown system call"
        );
    }
    let line = Line::new(format_args!(
        "rootsrv: abi ok kabi={}.{}",
        info.kabi_major, info.kabi_minor
    ));
    for &byte in line.as_bytes() {
        check!(debug_putc(byte) == Ok(()), "debug_putc");
    }
}

/// The program proper. [`sys`] holds the entry point that calls it.
fn main(info: &BootInfo) -> ! {
    // A local is in the top page of the stack.
    let on_stack = 0u8;
    let stack_top = (black_box(&raw const on_stack) as u64).next_multiple_of(4096);
    say!(
        "rootsrv: base={:#x} stack={stack_top:#x}",
        sys::image_base()
    );

    check_image();
    check_bootinfo(info);
    check_abi(info);
    say!(
        "rootsrv: bootinfo ok magic={:#x} kabi={}.{}",
        info.magic,
        info.kabi_major,
        info.kabi_minor
    );
    let usable: u64 = info
        .memory()
        .iter()
        .filter(|r| r.kind == bootinfo::memory::USABLE)
        .map(|r| r.len)
        .sum();
    say!(
        "rootsrv: {} MiB usable, {} modules, tsc {} MHz, aslr={}",
        usable >> 20,
        info.modules().len(),
        info.tsc_hz / 1_000_000,
        if info.aslr == 1 { "on" } else { "off" }
    );

    let asked = |test| info.cmdline().split_whitespace().any(|w| w == test);
    if asked("rootsrv=caps") {
        caps_test::run();
    }
    if asked("rootsrv=delete-self") {
        caps_test::delete_self();
        fail();
    }
    if asked("rootsrv=scribble") {
        say!("rootsrv: writing to the bootinfo");
        sys::scribble(info);
        say!("rootsrv: FAILED: the bootinfo is writable");
        fail();
    }

    check!(debug_shutdown(0) == Ok(()), "debug_shutdown");
    thread_exit()
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    let _ = debug_puts(b"rootsrv: panicked\n");
    fail()
}
