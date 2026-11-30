//! Building the user test program that test kernels embed.

use std::path::PathBuf;
use std::process::Command;

use crate::{Result, cmd, kbuild::TARGET, root, target_dir};

/// The environment variable the kernel's `include_bytes!` reads.
pub const ENV: &str = "AOS_TEST_USER";

/// Build `apps/test-user` as a flat binary and return its path. Always
/// optimized, to keep the image small.
pub fn build_test_user() -> Result<PathBuf> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    cmd::run(Command::new(cargo).current_dir(root()).args([
        "build",
        "-p",
        "test-user",
        "--target",
        TARGET,
        "--release",
    ]))?;
    let elf = target_dir().join(TARGET).join("release").join("test-user");
    let flat = target_dir().join("user").join("test-user.bin");
    std::fs::create_dir_all(target_dir().join("user")).map_err(|e| format!("mkdir user: {e}"))?;
    cmd::run(
        Command::new(objcopy()?)
            .args(["-O", "binary"])
            .arg(&elf)
            .arg(&flat),
    )?;
    Ok(flat)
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
