# aOS

aOS is a learning-first x86_64 operating system written in Rust, built on its own microkernel. Every driver and system service runs as a separate userspace process. When one crashes, its supervisor restarts it, writes a crash report, and its clients retry without noticing.

The near-term goal is a QEMU virtual machine that boots to a shell, runs C programs, and compiles C programs inside aOS. Every process gets its own address space, holds only the capabilities it was given, and is loaded at a randomized address. Networking, a GUI and live updates come after that.

- **Design:** [docs/design.md](docs/design.md) (see its **Decision log** for every settled choice)
- **Roadmap:** [docs/roadmap/README.md](docs/roadmap/README.md), with 66 small phases and a status table
- **Per-phase notes:** [docs/phases/](docs/phases/) explain what each phase built and how to read the code

## Current status

**Latest phase: [1.5 — Threads and scheduler](docs/roadmap/phase-1.5-threads-scheduler.md)** · Milestone M1 (Threads and ring 3); M0 (It boots) is complete

- **Boot:** the kernel boots under Limine at a random address on each boot (KASLR), sets itself up, and idles.
- **Logging:** it logs to two serial ports. The console (your terminal) shows the boot line and any warnings; the full timestamped log goes to `target/aos-log.txt`.
- **CPU setup:** the kernel installs its own segment table (GDT), task state segment with separate stacks for critical faults (TSS), and per-CPU data, and checks each one at boot.
- **Memory:** the kernel reads the machine's memory map, reserves a pool for itself (16–64 MiB), and records the rest as free RAM for userspace later.
- **Memory protection:** the kernel runs on its own page tables. Its code can't be written, its data can't be executed, and its stacks have guard pages that catch overflows. It also has a heap.
- **Kernel objects:** each type has a fixed-size table, and every object counts against its process's quota, so one process can't use up kernel memory. No process exists yet; a boot self-check exercises both.
- **Interrupts and time:** the kernel finds the interrupt controllers through ACPI and sets them up, then takes a timer interrupt every 10 ms. It measures the CPU clock at boot, so log timestamps are real milliseconds.
- **Threads:** the kernel can run several threads, switching between them by priority and every 50 ms. Each has its own stack and floating-point registers. In a normal boot only the idle thread exists; `cargo xtask gate sched` shows two threads taking turns.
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

### What you should see (phase 1.5)

In your terminal (COM1, the console):

```text
xtask: booting .../target/aos.iso (Ctrl-C to quit)
xtask: full kernel log: .../target/aos-log.txt (`tail -f` it)
aOS kernel 0.1.0 base=0xfffffffff259f000 phys=0x1fb4d000
```

The kernel then has nothing left to do and idles. **Press Ctrl-C to quit QEMU.** Run it again and the `base=` address changes: that's KASLR.

In `target/aos-log.txt` (COM2, the full log; watch it live with `tail -f target/aos-log.txt` in another terminal):

```text
[    52] INFO  kernel: aOS kernel 0.1.0 base=0xfffffffff259f000 phys=0x1fb4d000
[    55] INFO  kernel: slide=0x7259f000
[    57] INFO  kernel: limine: rev=3 hhdm=yes memmap=yes modules=no framebuffer=yes rsdp=yes cmdline=""
[    62] INFO  kernel: time: tsc 3796 MHz, measured against the PIT; invariant=no
[    65] INFO  kernel: gdt: loaded cs=0x8 ss=0x10 tr=0x28 user_cs=0x23 user_ds=0x1b
[    69] INFO  kernel: tss: loaded ist1=0xfffffffff25f9aa0 ist2=0xfffffffff25fdaa0 ist3=0xfffffffff2601aa0
[    73] INFO  kernel: percpu: cpu0 self=0xfffffffff2604c98 ok
[    76] INFO  kernel: idt: loaded 256 vectors, ist: #DF=1 NMI=2 #MC=3
[    79] INFO  kernel: mem: map 0x0000001000..0x000007e000      500 KiB bootloader-reclaimable
...
[   145] INFO  kernel: mem: map ram=523764 KiB hhdm=0xffff813600000000
[   149] INFO  kernel: mem: pool at 0x100000..0x20a6000, 8102 frames, 1 used by its bitmap
[   153] INFO  kernel: mem: usable=518540 KiB pool=32408 KiB free_ram=486132 KiB
[   158] INFO  kernel: mem: selftest ok (8101 frames free)
[   164] INFO  kernel: paging: kernel mapped text=RX rodata=R data=RW+NX
[   167] INFO  kernel: paging: direct map of RAM: 253 large + 1405 small pages, NX
[   171] INFO  kernel: paging: own tables active, cr3=0x101000, 264 pool frames used
[   175] INFO  kernel: tss: guarded ist stacks ist1=0xffffc00000005000 ist2=0xffffc0000000a000 ist3=0xffffc0000000f000
[   181] INFO  kernel: paging: selftest ok
[   183] INFO  kernel: stack: boot stack 0xffffc00000010000..0xffffc00000020000, guard page below
[   188] INFO  kernel: mem: reclaimed 4184 KiB from the bootloader, free_ram=490316 KiB
[   194] INFO  kernel: heap: 4096 KiB ready
[   197] INFO  kernel: kobj: slabs thread=1024 aspace=512 endpoint=4096 notification=4096 captable=512 reply=4096 irqhandler=64 ioportrange=128 quota=512 size=300 KiB pool_used=18%
[   210] INFO  kernel: kobj: selftest ok (4096 endpoints filled twice, quota enforced)
[   213] INFO  kernel: acpi: rsdp=0xf5320 revision=0 root=RSDT
[   215] INFO  kernel: acpi: madt lapic=0xfee00000 cpus=1 ioapics=1 overrides=5
[   219] INFO  kernel: apic: lapic id=0 enabled, ioapic id=0 gsi 0..24 masked, 8259 off
[   274] INFO  kernel: timer: tsc_hz=3796724123 lapic_10ms=625648
[   296] INFO  kernel: timer: ticking every 10 ms, interrupts on
[   297] INFO  kernel: sched: ready, 50 ms turns; this is the idle thread
```

The number in brackets is milliseconds since the kernel started. Expect your own addresses and clock speed to differ. To see a panic with a symbolized backtrace, run `cargo xtask gate panic`. To see a CPU exception dump, run `cargo xtask gate m0` (page fault), `m0-df` (double fault), `m0-overflow` (stack overflow), `wp` (writing to kernel code) or `nx` (executing data). For `m0`:

```text
ERROR kernel: EXCEPTION #PF (14) page fault: err=0x2 [not-present write kernel] cr2=0xdead0000
ERROR kernel: rip=0xffffffffa49a44d9 cs=0x8 rflags=0x10286
ERROR kernel: rsp=0xffffc0000001fe30 ss=0x10
ERROR kernel: rax=0x00000000dead0000 rbx=0xffffffffa4986000 rcx=0xffffffffa49ea401 rdx=0x0000000000000000
...
kernel backtrace (symbolized):
  #0  0xffffffffa49a44d9 kernel::arch::x86_64::testing::page_fault (kernel/src/arch/x86_64/testing.rs:23)
  #1  0xffffffffa498be3e kernel::kernel_main_on_own_stack (kernel/src/main.rs:132)
  #2  0xffffffffa499092b kernel::arch::x86_64::kspace::run_on_stack (kernel/src/arch/x86_64/kspace.rs:274)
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
  PASS console (0.7s)
  PASS heap (1.3s)
  PASS kobj (0.6s)
  PASS loglevel (0.5s)
  PASS m0 (0.6s)
  PASS m0-df (0.7s)
  PASS m0-overflow (0.8s)
  PASS mem (0.5s)
  PASS nx (0.7s)
  PASS panic (0.7s)
  PASS percpu (0.5s)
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
| `cargo xtask run --features test-pf` | Run with a kernel test feature (`test-pf`, `test-df`, `test-wp`, `test-nx`, `test-stack-overflow`, `test-heap`, `test-timer`, `test-sched`, `test-int`, `test-panic`) |
| `cargo xtask run --tcg` | Software emulation, logging every interrupt to `target/qemu-int.log` (for triple faults). The timer makes that file grow about 150 KB a second, so quit once you have what you need |
| `cargo xtask run --gdb` | Start paused with a GDB stub on `localhost:1234`, with KASLR off |
| `cargo xtask run -- <args>` | Pass extra arguments to QEMU, e.g. `-- -m 128M` |
| `cargo xtask gate <name>` | Boot under `tests/gates/<name>.toml` and check its expected output (add `--tcg` without KVM) |
| `cargo xtask gate --all` | Run every gate. A phase is only done when all of them pass |
| `cargo xtask check` | `cargo fmt --check`, clippy with `-D warnings`, and host unit tests |
| `cargo xtask symbolize [LOG]` | Resolve the `bt:` addresses in a kernel log (default `target/aos-log.txt`) to functions and lines; `--elf PATH` picks the kernel build |
| `cargo xtask gdb` | Attach GDB to a running `cargo xtask run --gdb`, with symbols loaded and a breakpoint on `kernel_main` |

### Debugging with GDB

```sh
cargo xtask run --gdb    # terminal 1: QEMU waits for a debugger, KASLR off
cargo xtask gdb          # terminal 2: type `continue` to stop at kernel_main
```

`run --gdb` turns KASLR off, so the ELF's symbols match exactly.

To debug a normal randomized boot instead, run `cargo xtask run -- -s` (a GDB stub without pausing), wait for the boot line, then run `cargo xtask gdb`. It reads the KASLR slide from `target/aos-log.txt` and loads the symbols at that offset.

## Repository layout

```text
kernel/        the microkernel (Rust, no_std, x86_64-unknown-none, PIE)
libs/          shared crates; aos-kcore is kernel logic tested on the host
xtask/         build and test tooling: cargo xtask build | image | run | gate | check | symbolize | gdb
boot/          limine.conf (later: services.toml)
tests/gates/   automated phase checks, one TOML spec per gate
docs/          design, roadmap, per-phase explainer notes
```

Later phases add `services/` (drivers and system services), `apps/` (shell and programs), and `c/` (C runtime and TinyCC). The [roadmap](docs/roadmap/README.md#status) tracks progress.

## How development works

Each roadmap phase is built on its own branch `phase/<id>-<slug>` and opened as a pull request. A phase includes an automated gate (`cargo xtask gate`), a manual checklist, and an explainer note. It merges into `main` once it has been verified by hand. This README's **Current status** and **What you should see** sections are updated by every phase.
