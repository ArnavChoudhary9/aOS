//! Links the program at a fixed address, so that it can be turned into a flat
//! binary and copied into memory as is.

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    println!("cargo:rerun-if-changed=user.ld");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("none") {
        println!("cargo:rustc-link-arg-bins=-T{dir}/user.ld");
        // The target's code is position-independent. Linking it as a fixed
        // executable resolves every address now: nothing relocates a flat
        // binary later.
        println!("cargo:rustc-link-arg-bins=--no-pie");
    }
}
