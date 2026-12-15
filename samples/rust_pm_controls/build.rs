// SPDX-License-Identifier: GPL-3.0-or-later
//! Compile `controls.rc` with Warpine's `os2rc` (on PATH, or named by
//! `OS2RC`: `cargo build --bin os2rc` in the repository) and hand the
//! `.res` to `lx-link`, which binds it into the program.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("controls.res");
    let rc = std::env::var("OS2RC").unwrap_or_else(|_| "os2rc".into());
    let status = Command::new(&rc)
        .arg("-I").arg(manifest.join("../../sdk/include"))
        .arg(manifest.join("controls.rc"))
        .arg("-o").arg(&out)
        .status()
        .unwrap_or_else(|e| panic!("{rc}: {e} (build it with `cargo build --bin os2rc`; put it on PATH or name it in OS2RC)"));
    assert!(status.success(), "{rc} failed on controls.rc");
    println!("cargo:rustc-link-arg={}", out.display());
    println!("cargo:rerun-if-changed=controls.rc");
    println!("cargo:rerun-if-env-changed=OS2RC");
}
