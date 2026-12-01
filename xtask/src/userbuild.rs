//! Building userspace programs: rootsrv, which goes on the boot image, and
//! the test program that test kernels embed.

use std::path::PathBuf;
use std::process::Command;

use crate::{Result, cmd, kbuild::TARGET, root, target_dir};

/// The environment variable the kernel's `include_bytes!` of the test program
/// reads.
pub const ENV: &str = "AOS_TEST_USER";

/// The two programs, as the loader gets them.
pub struct Programs {
    pub rootsrv: PathBuf,
    pub test_user: PathBuf,
}

pub fn build_all() -> Result<Programs> {
    Ok(Programs {
        rootsrv: build("rootsrv")?,
        test_user: build("test-user")?,
    })
}

/// Where cargo leaves `package`'s ELF, with its debug information: what GDB
/// reads.
pub fn unstripped(package: &str) -> PathBuf {
    target_dir().join(TARGET).join("release").join(package)
}

/// Build a userspace program, and return a copy without debug information
/// but with its symbol table, which crash reports will need (phase 4.4).
/// Always optimized: `--release` is about the kernel.
fn build(package: &str) -> Result<PathBuf> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    cmd::run(Command::new(cargo).current_dir(root()).args([
        "build",
        "-p",
        package,
        "--target",
        TARGET,
        "--release",
    ]))?;
    let dir = target_dir().join("user");
    std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let stripped = dir.join(format!("{package}.elf"));
    cmd::run(
        Command::new(objcopy()?)
            .arg("--strip-debug")
            .arg(unstripped(package))
            .arg(&stripped),
    )?;
    Ok(stripped)
}

/// `llvm-objcopy` from the toolchain's `llvm-tools` component.
fn objcopy() -> Result<PathBuf> {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let libdir = cmd::output(
        Command::new(rustc)
            .current_dir(root())
            .args(["--print", "target-libdir"]),
    )?;
    // <sysroot>/lib/rustlib/<host>/lib; the tools are in the sibling `bin`.
    let tool = PathBuf::from(libdir.trim())
        .with_file_name("bin")
        .join("llvm-objcopy");
    if tool.is_file() {
        Ok(tool)
    } else {
        Err(format!(
            "{} not found; the `llvm-tools` component is missing",
            tool.display()
        ))
    }
}
