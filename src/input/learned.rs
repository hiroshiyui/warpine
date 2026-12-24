// SPDX-License-Identifier: GPL-3.0-or-later

//! Where an input method engine's package keeps what it learned (ADR-0227):
//! a host folder for each package ID in Warpine's state directory, outside
//! every drive and in no process's sandbox but the engine's own, whose
//! namespace shows it in the place of its data folder.

use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// `warpine --clear-engine-data ID`.
pub const CLEAR_SWITCH: &str = "--clear-engine-data";
/// What a folder being deleted is called until it is gone; no package ID
/// starts so.
const CLEARED: &str = ".cleared-";
/// How often a deletion is tried again: a running engine may make a file in
/// the folder meanwhile.
const TRIES: usize = 5;

/// The engines' folders, beside the crash reports' directory `crash`.
pub fn dir_beside(crash: &Path) -> Option<PathBuf> {
    let mut name = crash.file_name()?.to_os_string();
    name.push("-engine-data");
    Some(crash.with_file_name(name)).filter(|d| d.is_absolute())
}

fn refuse(why: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why)
}

/// Engine `id`'s folder in `base`, made where missing and open to the user
/// alone. Its folder of temporary files is in memory in the engine's
/// namespace, mounted on the one here, which stays empty. An error where a
/// drive (`drives`, their host folders) shows it to programs.
pub fn prepare(base: &Path, id: &str, drives: &[PathBuf]) -> io::Result<PathBuf> {
    crate::wap::manifest::check_id(id).map_err(refuse)?;
    let make = |dir: &Path| {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    };
    make(base)?;
    let real = base.canonicalize()?;
    for drive in drives {
        let drive = drive.canonicalize()?;
        if real.starts_with(&drive) || drive.starts_with(&real) {
            return Err(refuse(format!("{} is seen on a drive ({})", real.display(), drive.display())));
        }
    }
    let own = real.join(id);
    make(&own)?;
    // Anything else of that name would keep the engine from starting.
    let temp = own.join(crate::loader::vfs_package::PACKAGE_TEMP_FOLDER);
    if temp.symlink_metadata().is_ok_and(|m| !m.is_dir()) { std::fs::remove_file(&temp)?; }
    Ok(own)
}

/// Delete what engine `id` kept in `base`: whether there was anything. It
/// is moved aside first, so that an engine starting now has an empty folder
/// and one still running can write into this one no more.
pub fn clear(base: &Path, id: &str) -> io::Result<bool> {
    crate::wap::manifest::check_id(id).map_err(refuse)?;
    let aside = base.join(format!("{CLEARED}{}-{id}", std::process::id()));
    let there = match std::fs::rename(base.join(id), &aside) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    let mut done = if there { delete(&aside) } else { Ok(()) };
    // Those of a deletion that was cut short too, each whatever becomes of
    // the others.
    let entries = match std::fs::read_dir(base) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return done.map(|()| there),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_name().as_encoded_bytes().starts_with(CLEARED.as_bytes()) { done = done.and(delete(&entry.path())); }
    }
    done.map(|()| there)
}

fn delete(dir: &Path) -> io::Result<()> {
    let mut last = Ok(());
    for _ in 0..TRIES {
        last = std::fs::remove_dir_all(dir);
        match &last {
            Ok(()) => return last,
            // Another command deletes it too.
            Err(e) if e.kind() == io::ErrorKind::NotFound && !dir.exists() => return Ok(()),
            Err(_) => {}
        }
    }
    last
}

/// `warpine --clear-engine-data ID`: the exit code.
pub fn run_clear(id: &str) -> i32 {
    let Some(base) = dir_beside(&crate::loader::crash_dump::crash_dir()) else {
        eprintln!("warpine: no state directory (set XDG_STATE_HOME or HOME)");
        return 1;
    };
    match clear(&base, id) {
        Ok(true) => println!("{id}: what it learned is deleted (an engine that is running forgets it when it ends)"),
        Ok(false) => println!("{id}: it has kept nothing"),
        Err(e) => {
            eprintln!("warpine: {e}");
            return 1;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "org.example.engine";

    #[test]
    fn what_an_engine_keeps_stays() {
        let t = tempfile::tempdir().unwrap();
        let base = dir_beside(&t.path().join("state/warpine")).unwrap();
        assert_eq!(base, t.path().join("state/warpine-engine-data"));
        assert_eq!(dir_beside(Path::new("relative/warpine")), None);
        let drive = t.path().join("data/drive_c");
        std::fs::create_dir_all(&drive).unwrap();
        let own = prepare(&base, ID, std::slice::from_ref(&drive)).unwrap();
        for dir in [&base, &own] {
            assert_eq!(std::fs::metadata(dir).unwrap().permissions().mode() & 0o777, 0o700, "{}", dir.display());
        }
        std::fs::write(own.join("WORDS.DAT"), "w").unwrap();
        // In the place of its folder of temporary files, a file, then a link.
        std::fs::write(own.join("TMP"), "").unwrap();
        prepare(&base, ID, std::slice::from_ref(&drive)).unwrap();
        assert!(!own.join("TMP").exists());
        std::os::unix::fs::symlink(&drive, own.join("TMP")).unwrap();
        assert_eq!(prepare(&base, ID, std::slice::from_ref(&drive)).unwrap(), own);
        assert!(own.join("WORDS.DAT").exists() && own.join("TMP").symlink_metadata().is_err() && drive.exists());
        for bad in ["", "..", "engine", "../x.y", "org/example.x"] { assert!(prepare(&base, bad, &[]).is_err() && clear(&base, bad).is_err(), "{bad:?}"); }
    }

    #[test]
    fn it_is_not_used_where_a_drive_shows_it() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().join("home/state/warpine-engine-data");
        std::fs::create_dir_all(t.path().join("home")).unwrap();
        // By another name of the folder, too.
        std::os::unix::fs::symlink(t.path().join("home"), t.path().join("link")).unwrap();
        for drive in ["home", "link", "home/state/warpine-engine-data"] {
            assert!(prepare(&base, ID, &[t.path().join(drive)]).is_err(), "{drive}");
            assert!(!base.join(ID).exists());
        }
    }

    #[test]
    fn clearing_deletes_one_engines_folder_and_what_was_left_of_others() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().join("d");
        assert!(!clear(&base, ID).unwrap(), "nothing there");
        let own = prepare(&base, ID, &[]).unwrap();
        let other = prepare(&base, "org.example.engine2", &[]).unwrap();
        std::fs::write(own.join("WORDS.DAT"), "w").unwrap();
        std::fs::create_dir(base.join(".cleared-1-org.example.old")).unwrap();
        // One that cannot be deleted: not a folder.
        std::fs::write(base.join(".cleared-0-org.example.odd"), "").unwrap();
        assert!(clear(&base, "org.example.none").is_err() && !base.join(".cleared-1-org.example.old").exists());
        std::fs::remove_file(base.join(".cleared-0-org.example.odd")).unwrap();
        // A running engine has the folder open.
        let held = std::fs::File::open(&own).unwrap();
        assert!(clear(&base, ID).unwrap());
        assert!(!own.exists() && other.exists());
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 1);
        drop(held);
        assert!(!clear(&base, ID).unwrap());
    }
}
