// SPDX-License-Identifier: GPL-3.0-or-later
//! A fontconfig configuration file's `<dir>` and `<include>` elements
//! (round nine D1, `src/gui/fontconfig_conf.rs`), from any text: at most
//! the bounds' entries, each path non-empty, short and without a NUL; and
//! an include of the file itself, followed through the resolver, stops at
//! the depth bound with at most the bound's directories.
#![no_main]

use libfuzzer_sys::fuzz_target;
use std::path::{Path, PathBuf};

#[path = "../../src/gui/fontconfig_conf.rs"]
mod fontconfig_conf;
use fontconfig_conf::*;

fuzz_target!(|data: &[u8]| {
    let entries = parse(data);
    assert!(entries.len() <= MAX_DIRS + MAX_FILES);
    for e in &entries {
        let path = match e { Entry::Dir { path, .. } | Entry::Include { path, .. } => path };
        assert!(!path.is_empty() && path.len() <= 4 * 4096 && !path.contains('\0'));
    }
    let homes = Homes { home: Some("/h".into()), data_home: Some("/h/d".into()), config_home: Some("/h/c".into()) };
    let read = |_: &Path| Some(data.to_vec());
    let list = |p: &Path| (p.extension().is_none()).then(|| vec![PathBuf::from(p).join("x.conf")]);
    let dirs = directories(Path::new("/etc/fonts/fonts.conf"), &homes, &read, &list);
    assert!(dirs.len() <= MAX_DIRS);
});
