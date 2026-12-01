# aOS

aOS is a learning-first x86_64 operating system written in Rust, built on its own microkernel. Every driver and system service runs as a separate userspace process. When one crashes, its supervisor restarts it, writes a crash report, and its clients retry without noticing.

The near-term goal is a QEMU virtual machine that boots to a shell, runs C programs, and compiles C programs inside aOS. Every process gets its own address space, holds only the capabilities it was given, and is loaded at a randomized address. Networking, a GUI and live updates come after that.

- **Design:** [docs/design.md](docs/design.md) (see its **Decision log** for every settled choice)
- **Roadmap:** [docs/roadmap/README.md](docs/roadmap/README.md), with 66 small phases and a status table
- **Per-phase notes:** [docs/phases/](docs/phases/) explain what each phase built and how to read the code

## Current status

**Latest phase: [2.2 — Capability tables](docs/roadmap/phase-2.2-captables.md)** · Milestones M0 (It boots) and M1 (Threads and ring 3) are complete; M2 (IPC and capabilities) has started

- **Boot:** the kernel boots under Limine at a random address on each boot (KASLR), sets itself up, starts the first userspace program, `rootsrv`, and idles.
- **The first program:** `rootsrv` is loaded from an ELF file at a random address (ASLR), with its code, data and stack in separate random places. It gets a read-only description of the machine, checks it, and exits.
- **Logging:** it logs to two serial ports. The console (your terminal) shows the boot line and any warnings; the full timestamped log goes to `target/aos-log.txt`.
- **CPU setup:** the kernel installs its own segment table (GDT), task state segment with separate stacks for critical faults (TSS), and per-CPU data, and checks each one at boot.
- **Memory:** the kernel reads the machine's memory map, reserves a pool for itself (16–64 MiB), and records the rest as free RAM for userspace later.
- **Memory protection:** the kernel runs on its own page tables. Its code can't be written, its data can't be executed, and its stacks have guard pages that catch overflows. It also has a heap.
- **Kernel objects:** each type has a fixed-size table, and every object, with any memory it takes, counts against its process's quota, so one process can't use up kernel memory.
- **Interrupts and time:** the kernel finds the interrupt controllers through ACPI and sets them up, then takes a timer interrupt every 10 ms. It measures the CPU clock at boot, so log timestamps are real milliseconds.
- **Threads:** the kernel can run several threads, switching between them by priority and every 50 ms. Each has its own stack and floating-point registers. In a normal boot only the idle thread exists; `cargo xtask gate sched` shows two threads taking turns.
- **User mode:** programs run in ring 3, each in its own address space, and talk to the kernel through system calls. They can't read or write kernel memory or use hardware; one that tries is killed and the rest carry on. On CPUs with UMIP they also can't ask where the kernel's tables are, which would give away its randomized address.
- **System call interface:** the numbers, registers, error codes and message layouts are fixed as kernel interface (kabi) 1.0, with userspace wrappers in `libaos`. So far the debug, thread and capability calls work; the rest, IPC among them, are refused until later M2 phases build them.
- **Capabilities:** each process has a table of capabilities, the only way it can name a kernel object. Programs create objects, pass on weaker copies, and revoke every copy at once. An object is freed when its last capability is deleted, and running out of memory or quota is an error, not a crash. rootsrv is the only process with a table so far.
- **CPU exceptions:** a fault such as a page fault or double fault prints a decoded register dump and a backtrace, instead of silently resetting the machine.
- **Panics:** a kernel panic prints its location and a backtrace, and `cargo xtask symbolize` turns that backtrace into function names and source lines.
- **Debugging:** `cargo xtask gdb` attaches GDB with the kernel's symbols already loaded.
- **Automated checks:** `cargo xtask gate --all` boots every test scenario and reports PASS or FAIL.
- **Not yet:** there is no shell. That arrives in milestone M5.

## Prerequisites

Developed on Fedora (x86_64). You need:

| Tool | Used for | Fedora package |
| --- | --- | --- |
| `rustup` | Installs the pinned Rust toolchain automatically on first build | `rustup` (then `rustup-init`) |
| `qemu-system-x86_64` | Running aOS | `qemu-system-x86` |
| `xorriso` | Building the boot ISO | `xorriso` |
| `curl`, `tar`, `sha256sum`, `make`, `cc` | Fetching and preparing the pinned Limine bootloader | usually preinstalled; `gcc` or `clang` for `cc` |
| `addr2line` | Turning backtrace addresses into function names (`xtask symbolize`, gates) | `binutils` |
| `gdb` | Kernel debugging (`xtask gdb`), optional | `gdb` |

For KVM acceleration your user needs access to `/dev/kvm`. Without it, use `--tcg`, described below.

Later milestones need more tools, and each phase lists them. For example, M7 needs `sudo dnf install meson llvm`.

## Build and run

```sh
git clone https://github.com/ArnavChoudhary9/aOS.git
cd aOS
cargo xtask run
```

The first run takes longer. It installs the pinned Rust toolchain (from `rust-toolchain.toml`) and downloads the Limine bootloader into `target/limine/`, checking its SHA-256.

### What you should see (phase 2.2)

In your terminal (COM1, the console):

```text
xtask: booting .../target/aos.iso (Ctrl-C to quit)
xtask: full kernel log: .../target/aos-log.txt (`tail -f` it)
aOS kernel 0.1.0 base=0xffffffffc14b0000 phys=0x1fa9b000
```

The kernel then has nothing left to do and idles. **Press Ctrl-C to quit QEMU.** Run it again and the `base=` address changes: that's KASLR. In the full log, rootsrv's `base=` and `stack=` change too: that's ASLR.

In `target/aos-log.txt` (COM2, the full log; watch it live with `tail -f target/aos-log.txt` in another terminal):

```text
[    50] INFO  kernel: aOS kernel 0.1.0 base=0xffffffffc14b0000 phys=0x1fa9b000
[    52] INFO  kernel: slide=0x414b0000
[    53] INFO  kernel: limine: rev=3 hhdm=yes memmap=yes modules=1 framebuffer=yes rsdp=yes cmdline=""
[    55] INFO  kernel: time: tsc 3795 MHz, measured against the PIT; invariant=no
[    56] INFO  kernel: gdt: loaded cs=0x8 ss=0x10 tr=0x28 user_cs=0x23 user_ds=0x1b
[    58] INFO  kernel: tss: loaded ist1=0xffffffffc151b950 ist2=0xffffffffc151f950 ist3=0xffffffffc1523950
[    60] INFO  kernel: percpu: cpu0 self=0xffffffffc152bf70 ok
[    61] INFO  kernel: idt: loaded 256 vectors, ist: #DF=1 NMI=2 #MC=3
[    63] INFO  kernel: syscall: enabled, umip on
[    64] INFO  kernel: mem: map 0x0000001000..0x000007e000      500 KiB bootloader-reclaimable
...
[    92] INFO  kernel: mem: map ram=523764 KiB hhdm=0xffff8b0800000000
[    93] INFO  kernel: mem: pool at 0x100000..0x208f000, 8079 frames, 1 used by its bitmap
[    95] INFO  kernel: mem: usable=517076 KiB pool=32316 KiB free_ram=484760 KiB
[    97] INFO  kernel: mem: selftest ok (8078 frames free)
[    99] INFO  kernel: paging: kernel mapped text=RX rodata=R data=RW+NX
[   101] INFO  kernel: paging: direct map of RAM: 253 large + 1405 small pages, NX
[   102] INFO  kernel: paging: own tables active, cr3=0x101000, 263 pool frames used
[   104] INFO  kernel: tss: guarded ist stacks ist1=0xffffc00000005000 ist2=0xffffc0000000a000 ist3=0xffffc0000000f000
[   106] INFO  kernel: paging: selftest ok
[   107] INFO  kernel: stack: boot stack 0xffffc00000010000..0xffffc00000020000, guard page below
[   110] INFO  kernel: stack: early boot used 19 KiB of the bootloader's 256 KiB
[   111] INFO  kernel: mem: reclaimed 5444 KiB from the bootloader, free_ram=490204 KiB
[   114] INFO  kernel: heap: 4096 KiB ready
[   115] INFO  kernel: kobj: slabs thread=1024 aspace=512 endpoint=4096 notification=4096 captable=512 reply=4096 irqhandler=64 ioportrange=128 quota=512 size=916 KiB pool_used=20%
[   121] INFO  kernel: kobj: selftest ok (4096 endpoints filled twice, quota enforced)
[   123] INFO  kernel: acpi: rsdp=0xf5320 revision=0 root=RSDT
[   124] INFO  kernel: acpi: madt lapic=0xfee00000 cpus=1 ioapics=1 overrides=5
[   126] INFO  kernel: apic: lapic id=0 enabled, ioapic id=0 gsi 0..24 masked, 8259 off
[   178] INFO  kernel: timer: tsc_hz=3795029349 lapic_10ms=625392
[   199] INFO  kernel: timer: ticking every 10 ms, interrupts on
[   201] INFO  kernel: sched: ready, 50 ms turns; this is the idle thread
[   202] INFO  kernel: entropy: rdrand
[   203] INFO  kernel: boot: starting rootsrv.elf (38 KiB, aslr=on)
[   209] INFO  kernel: user: rootsrv: base=0x2f227a600000 stack=0x20fad9c11000
[   211] INFO  kernel: user: rootsrv: abi ok kabi=1.0
[   212] INFO  kernel: user: rootsrv: bootinfo ok magic=0x31746f6f62534f61 kabi=1.0
[   214] INFO  kernel: user: rootsrv: 505 MiB usable, 1 modules, tsc 3795 MHz, aslr=on
```

The number in brackets is milliseconds since the kernel started. Expect your own addresses and clock speed to differ. To see a panic with a symbolized backtrace, run `cargo xtask gate panic`. To see a CPU exception dump, run `cargo xtask gate m0` (page fault), `m0-df` (double fault), `m0-overflow` (stack overflow), `wp` (writing to kernel code) or `nx` (executing data). For `m0`:

```text
ERROR kernel: EXCEPTION #PF (14) page fault: err=0x2 [not-present write kernel] cr2=0xdead0000
ERROR kernel: rip=0xffffffff9cbf6229 cs=0x8 rflags=0x10282
ERROR kernel: rsp=0xffffc0000001f8e0 ss=0x10
ERROR kernel: rax=0x00000000dead0000 rbx=0x0000000000000000 rcx=0xffffffff9cc6f801 rdx=0x0000000000000000
...
kernel backtrace (symbolized):
  #0  0xffffffff9cbf6229 kernel::arch::x86_64::testing::page_fault (kernel/src/arch/x86_64/testing.rs:23)
  #1  0xffffffff9cc10cda kernel::kernel_main_on_own_stack (kernel/src/main.rs:148)
  #2  0xffffffff9cbf343b kernel::arch::x86_64::kspace::run_on_stack (kernel/src/arch/x86_64/kspace.rs:279)
```

### Check the latest phase automatically

```sh
cargo xtask gate --all   # boot every gate in tests/gates/ and check its output
cargo xtask check        # formatting, clippy and host unit tests
```

Expected output:

```text
...
summary:
  PASS abi (2.2s)
  PASS aslr (2.1s)
  PASS aslr-off (1.3s)
  PASS caps (0.8s)
  PASS caps-self (0.8s)
  PASS console (0.7s)
  PASS heap (1.3s)
  PASS kobj (0.6s)
  PASS loglevel (0.5s)
  PASS m0 (0.6s)
  PASS m0-df (0.7s)
  PASS m0-overflow (0.8s)
  PASS m1 (2.4s)
  PASS m1-badptr (1.0s)
  PASS m1-gp (1.3s)
  PASS m1-isolation (1.1s)
  PASS mem (0.5s)
  PASS nx (0.7s)
  PASS panic (0.7s)
  PASS percpu (0.5s)
  PASS rootsrv-ro (0.8s)
  PASS sched (1.4s)
  PASS smoke (0.7s)
  PASS timer (3.0s)
  PASS trap-return (0.6s)
  PASS wp (0.7s)

check: all passed          # from cargo xtask check
```

A failing gate prints the expectation it was waiting for, why QEMU stopped, and the last 40 log lines. Full logs stay in `target/gates/<name>/`.

### Commands

| Command | What it does |
| --- | --- |
| `cargo xtask build` | Build the kernel (`target/x86_64-unknown-none/debug/kernel`) |
| `cargo xtask image` | Build the kernel and pack `target/aos.iso` |
| `cargo xtask run` | Build the image and boot it in QEMU with KVM: console in your terminal, full log in `target/aos-log.txt` |
| `cargo xtask run --release` | Same, with an optimized build |
| `cargo xtask run --features test-pf` | Run with a kernel test feature (`test-pf`, `test-df`, `test-wp`, `test-nx`, `test-stack-overflow`, `test-heap`, `test-timer`, `test-sched`, `test-user`, `test-user-gp`, `test-isolation`, `test-badptr`, `test-int`, `test-panic`) |
| `cargo xtask run --tcg` | Software emulation, logging every interrupt to `target/qemu-int.log` (for triple faults). The timer makes that file grow about 150 KB a second, so quit once you have what you need |
| `cargo xtask run --gdb` | Start paused with a GDB stub on `localhost:1234`, with KASLR and ASLR off |
| `cargo xtask run -- <args>` | Pass extra arguments to QEMU, e.g. `-- -m 128M` |
| `cargo xtask gate <name>` | Boot under `tests/gates/<name>.toml` and check its expected output (add `--tcg` without KVM) |
| `cargo xtask gate --all` | Run every gate. A phase is only done when all of them pass |
| `cargo xtask check` | `cargo fmt --check`, clippy with `-D warnings`, and host unit tests |
| `cargo xtask symbolize [LOG]` | Resolve the `bt:` addresses in a kernel log (default `target/aos-log.txt`) to functions and lines; `--elf PATH` picks the kernel build |
| `cargo xtask gdb` | Attach GDB to a running `cargo xtask run --gdb`, with symbols loaded and a breakpoint on `kernel_main`; rootsrv's symbols are loaded too |

### Debugging with GDB

```sh
cargo xtask run --gdb    # terminal 1: QEMU waits for a debugger, KASLR off
cargo xtask gdb          # terminal 2: type `continue` to stop at kernel_main
```

`run --gdb` turns KASLR and ASLR off, so the symbols of the kernel and rootsrv match exactly. To step through rootsrv, type `hbreak _start`, then `continue`. (To run with ASLR off without GDB, put `aslr=off` after `cmdline:` in `boot/limine.conf`.)

To debug a normal randomized boot instead, run `cargo xtask run -- -s` (a GDB stub without pausing), wait for the boot line, then run `cargo xtask gdb`. It reads the KASLR slide from `target/aos-log.txt` and loads the symbols at that offset.

## Repository layout

```text
kernel/        the microkernel (Rust, no_std, x86_64-unknown-none, PIE)
apps/          userspace programs; so far only the kernel's test program
services/      system services; so far rootsrv, the first program
libs/          shared crates: kernel logic, capability rules, the ELF loader and layouts
               (all tested on the host), the kernel interface (aos-abi), and the
               userspace runtime (libaos) with its linker script
xtask/         build and test tooling: cargo xtask build | image | run | gate | check | symbolize | gdb
boot/          limine.conf (later: services.toml)
tests/gates/   automated phase checks, one TOML spec per gate
docs/          design, roadmap, per-phase explainer notes
```

Later phases add drivers and more services in `services/`, the shell and other programs in `apps/`, and `c/` (C runtime and TinyCC). The [roadmap](docs/roadmap/README.md#status) tracks progress.

## How development works

Each roadmap phase is built on its own branch `phase/<id>-<slug>` and opened as a pull request. A phase includes an automated gate (`cargo xtask gate`), a manual checklist, and an explainer note. It merges into `main` once it has been verified by hand. This README's **Current status** and **What you should see** sections are updated by every phase.
