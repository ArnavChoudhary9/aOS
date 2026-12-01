//! `cargo xtask check`: formatting, lints and host unit tests.

use std::process::Command;

use crate::{Result, cmd, kbuild::TARGET, root, userbuild};

/// Crates built for the host (linted and unit-tested natively).
const HOST_CRATES: &[&str] = &[
    "aos-abi",
    "aos-caps",
    "aos-elf",
    "aos-kcore",
    "aos-loader",
    "xtask",
];
/// Crates built for the bare-metal target (linted for `TARGET`).
const TARGET_CRATES: &[&str] = &[
    "aos-abi",
    "aos-caps",
    "aos-elf",
    "aos-kcore",
    "aos-loader",
    "kernel",
    "libaos",
    "rootsrv",
    "test-user",
];
/// Kernel features gates build with. Each is linted on its own, since code
/// behind a feature is invisible to the default build.
const KERNEL_FEATURES: &[&str] = &[
    "test-panic",
    "test-pf",
    "test-df",
    "test-int",
    "test-wp",
    "test-nx",
    "test-stack-overflow",
    "test-heap",
    "test-timer",
    "test-sched",
    "test-user",
    "test-user-gp",
    "test-isolation",
    "test-badptr",
];

pub fn check() -> Result {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut steps: Vec<(String, Command)> = Vec::new();
    // The kernel's test features embed the test program.
    let test_user = userbuild::build_all()?.test_user;

    let mut fmt = Command::new(&cargo);
    fmt.args(["fmt", "--all", "--check"]);
    steps.push(("fmt".into(), fmt));

    for krate in HOST_CRATES {
        let mut c = Command::new(&cargo);
        c.args([
            "clippy",
            "-q",
            "-p",
            krate,
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ]);
        steps.push((format!("clippy {krate}"), c));
    }
    for krate in TARGET_CRATES {
        let mut c = Command::new(&cargo);
        c.args([
            "clippy", "-q", "-p", krate, "--target", TARGET, "--", "-D", "warnings",
        ]);
        c.env(userbuild::ENV, &test_user);
        steps.push((format!("clippy {krate} ({TARGET})"), c));
    }
    for feature in KERNEL_FEATURES {
        let mut c = Command::new(&cargo);
        c.args(["clippy", "-q", "-p", "kernel", "--target", TARGET])
            .args(["--features", feature, "--", "-D", "warnings"]);
        c.env(userbuild::ENV, &test_user);
        steps.push((format!("clippy kernel +{feature}"), c));
    }
    for krate in HOST_CRATES {
        let mut c = Command::new(&cargo);
        c.args(["test", "-q", "-p", krate]);
        steps.push((format!("test {krate}"), c));
    }

    let mut failed = Vec::new();
    for (name, mut c) in steps {
        eprintln!("check: {name}");
        if let Err(e) = cmd::run(c.current_dir(root())) {
            eprintln!("check: {name} FAILED: {e}");
            failed.push(name);
        }
    }
    if failed.is_empty() {
        eprintln!("check: all passed");
        Ok(())
    } else {
        Err(format!("check failed: {}", failed.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::KERNEL_FEATURES;

    #[test]
    fn every_kernel_feature_is_linted() {
        let manifest = std::fs::read_to_string(crate::root().join("kernel/Cargo.toml")).unwrap();
        let manifest: toml::Table = manifest.parse().unwrap();
        let mut declared: Vec<&str> = manifest["features"]
            .as_table()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let mut linted = KERNEL_FEATURES.to_vec();
        declared.sort_unstable();
        linted.sort_unstable();
        assert_eq!(declared, linted, "update KERNEL_FEATURES in check.rs");
    }
}
