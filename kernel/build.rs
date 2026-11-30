//! Links the kernel with its own linker script. Only applies when building
//! for the bare-metal target, so host tooling (e.g. rust-analyzer) is unaffected.

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    println!("cargo:rerun-if-changed=linker.ld");

    // `user_tests`: some feature needs the user test program, which xtask
    // builds first and names in AOS_TEST_USER.
    println!("cargo::rustc-check-cfg=cfg(user_tests)");
    println!("cargo:rerun-if-env-changed=AOS_TEST_USER");
    let user_features = [
        "CARGO_FEATURE_TEST_USER",
        "CARGO_FEATURE_TEST_USER_GP",
        "CARGO_FEATURE_TEST_ISOLATION",
        "CARGO_FEATURE_TEST_BADPTR",
    ];
    if user_features.iter().any(|f| std::env::var_os(f).is_some()) {
        println!("cargo:rustc-cfg=user_tests");
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("none") {
        println!("cargo:rustc-link-arg-bins=-T{dir}/linker.ld");
    }
}
