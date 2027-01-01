// SPDX-License-Identifier: GPL-3.0-or-later
//! A package's permission store, `$XDG_STATE_HOME/warpine-package-grants/<ID>`
//! (ADR-0211 decision 3): the files a user granted the package through the
//! file portal. Written by Warpine alone, but read at every start of the
//! package, so a damaged one must still read as a store within its bounds.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/kept_format.rs"]
mod kept_format;
#[path = "../../src/permission_store.rs"]
#[allow(dead_code)]
mod permission_store;

use permission_store::{is_file_path, Store, MAX_BYTES, MAX_GRANTS};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let Ok(store) = Store::parse(text) else { return };
    // What a store holds passes its own checks, within its bounds.
    assert!(store.grants.len() <= MAX_GRANTS && store.allowed.len() <= permission_store::MAX_ALLOWED);
    assert!(store.grants.iter().all(|g| is_file_path(&g.path)));
    // Written back and read again, it is the same store.
    let written = store.render();
    assert!(written.len() <= MAX_BYTES);
    assert_eq!(Store::parse(&written).as_ref(), Ok(&store));
    // A new run keeps only the kept grants, under the same signer.
    let mut next = store.clone();
    next.begin_run(&store.signer);
    assert!(next.grants.iter().all(|g| g.kept));
});
