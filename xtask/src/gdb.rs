//! `cargo xtask gdb`: attach GDB to a QEMU started with `cargo xtask run --gdb`.
//!
//! `run --gdb` boots with KASLR off, so the kernel sits at its link address
//! and the ELF's symbols are right as they are. To debug a KASLR boot
//! instead (QEMU started with `cargo xtask run -- -s`), attach after the
//! kernel has printed its `slide=` line: this command reads it from
//! `target/aos-log.txt` and loads the symbols at that offset.
//!
//! rootsrv's symbols are loaded too: at the base it printed, if the log has
//! one, or at its fixed `aslr=off` address for `run --gdb`.

use std::process::Command;

use crate::{Opts, Result, cmd, kbuild, symbolize, target_dir, userbuild};

pub fn gdb(opts: &Opts) -> Result {
    cmd::require_tool("gdb", "sudo dnf install gdb")?;
    let profile = if opts.release { "release" } else { "debug" };
    let elf = target_dir()
        .join(kbuild::TARGET)
        .join(profile)
        .join("kernel");
    if !elf.is_file() {
        return Err(format!(
            "{} not found; run `cargo xtask run --gdb` first",
            elf.display()
        ));
    }

    let log = std::fs::read_to_string(run_log()).unwrap_or_default();
    let slide = symbolize::find_slide(&log).unwrap_or(0);

    let mut g = Command::new("gdb");
    g.args(["-q", "-ex", "set pagination off", "-ex", "set confirm off"]);
    if slide == 0 {
        g.arg("-ex").arg(format!("file {}", elf.display()));
    } else {
        eprintln!("xtask: loading kernel symbols with KASLR slide {slide:#x}");
        g.arg("-ex")
            .arg(format!("symbol-file -o {slide:#x} {}", elf.display()));
    }
    // Without a log to go by, this is a paused `run --gdb`, which has ASLR
    // off. rootsrv is linked at 0, so its base is the offset to load it at.
    let rootsrv_base =
        find_user_base(&log, "rootsrv").or_else(|| (slide == 0).then_some(aos_loader::FIXED_IMAGE));
    let rootsrv = userbuild::unstripped("rootsrv");
    match rootsrv_base {
        Some(base) if rootsrv.is_file() => {
            g.arg("-ex").arg(format!(
                "add-symbol-file {} -o {base:#x}",
                rootsrv.display()
            ));
        }
        _ => eprintln!("xtask: no rootsrv base in the log; its symbols are not loaded"),
    }

    // A hardware breakpoint: at reset the kernel isn't mapped yet, so GDB
    // can't write a software breakpoint (int3) into its code.
    g.args([
        "-ex",
        "target remote localhost:1234",
        "-ex",
        "hbreak kernel::kernel_main",
    ]);
    if slide == 0 {
        eprintln!("xtask: type `continue` to boot to kernel_main");
    }
    cmd::run(&mut g)
}

/// The base a program printed at start-up (`<name>: base=0x…`), from the
/// latest boot in `log`.
fn find_user_base(log: &str, name: &str) -> Option<u64> {
    let last_boot = log.rfind("kernel: slide=0x").unwrap_or(0);
    let marker = format!("user: {name}: base=0x");
    log[last_boot..]
        .lines()
        .find_map(|line| line.split_once(&marker))
        .and_then(|(_, rest)| {
            let hex = rest.split_whitespace().next()?;
            u64::from_str_radix(hex, 16).ok()
        })
}

/// Where `cargo xtask run` writes COM2.
pub fn run_log() -> std::path::PathBuf {
    target_dir().join("aos-log.txt")
}

#[cfg(test)]
mod tests {
    use super::find_user_base;

    #[test]
    fn reads_the_latest_boots_base() {
        let log = "[1] INFO  kernel: slide=0x0\n\
                   [2] INFO  kernel: user: rootsrv: base=0x111000 stack=0x2\n\
                   [1] INFO  kernel: slide=0x0\n\
                   [2] INFO  kernel: user: rootsrv: base=0x7f0000200000 stack=0x2\n";
        assert_eq!(find_user_base(log, "rootsrv"), Some(0x7f00_0020_0000));
        assert_eq!(find_user_base(log, "memsrv"), None);
        assert_eq!(
            find_user_base("[1] INFO  kernel: slide=0x0\n", "rootsrv"),
            None
        );
    }
}
