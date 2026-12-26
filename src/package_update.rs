// SPDX-License-Identifier: GPL-3.0-or-later
//! A newer version of an installed package takes its place (ADR-0232,
//! Warpine's own design): which of two versions is the newer, whether its
//! key may replace the other's, the question to the user, and the file's
//! exchange. The data, grants and key of a package are kept by its ID,
//! outside its file, so nothing of them is touched here.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use crate::loader::package_keys::{may_replace, PackageKeys};
use crate::package_trust::{self, as_shown, Place, MAX_NAME_ASKED};
use crate::wap::manifest::{compare_versions, Manifest};
use crate::wap::sig::{Checked, Status};

/// `warpine --update-package FILE.WAP`.
pub const UPDATE_SWITCH: &str = "--update-package";

/// The installed package of an ID.
pub struct Installed {
    pub file: PathBuf,
    pub version: String,
    /// How it is signed; `None` when its signature does not hold (any
    /// more), and the recorded key alone decides.
    pub signed: Option<Checked>,
}

/// A newer version found, to take the place of `file`.
#[derive(Debug, PartialEq, Eq)]
pub struct Update {
    pub file: PathBuf,
    pub from: String,
    pub to: String,
    /// How the new version is signed, beside the installed one.
    pub signed: &'static str,
}

/// What version `new` of a package, signed as `signed`, is beside the `installed` one of
/// its ID: a newer version, or `None` for the same; an older one, or one of
/// another key, is refused.
pub fn weigh(new: &str, signed: &Checked, installed: &Installed) -> Result<Option<Update>, String> {
    let order = compare_versions(new, &installed.version);
    if order == Ordering::Less {
        return Err(format!("version {} is older than the installed one, {}, whose data it may not understand; \
                            to go back, delete {} first", new, installed.version, installed.file.display()));
    }
    // The same version too: it would run over the installed one's data.
    if let Some(before) = &installed.signed { may_replace(before, signed)?; }
    if order == Ordering::Equal { return Ok(None); }
    Ok(Some(Update { file: installed.file.clone(), from: installed.version.clone(), to: new.to_string(),
                     signed: signed_in_words(signed, installed.signed.as_ref()) }))
}

/// How a new version is signed, for the question, once [`may_replace`]
/// let it take the place of one signed as `before`. Never more than is
/// known: an unsigned package is replaced by one of anybody's key.
fn signed_in_words(signed: &Checked, before: Option<&Checked>) -> &'static str {
    let is_signed = |c: &Checked| c.openpgp.is_some() || c.old != Status::Unsigned;
    match (is_signed(signed), before.is_some_and(is_signed)) {
        (false, _) => "nobody signed it",
        (true, true) => "signed by the installed one's key",
        (true, false) => "signed by a key the installed one does not have",
    }
}

/// Of `packages`, the newest version of each ID, the first of two alike;
/// in the order they came.
pub fn newest_of_each<T>(packages: impl IntoIterator<Item = (T, Manifest)>) -> Vec<(T, Manifest)> {
    let mut out: Vec<(T, Manifest)> = Vec::new();
    for (at, m) in packages {
        match out.iter_mut().find(|(_, o)| o.id == m.id) {
            Some(there) if compare_versions(&m.version, &there.1.version) == Ordering::Greater => *there = (at, m),
            Some(_) => {}
            None => out.push((at, m)),
        }
    }
    out
}

/// Ask the user, at `place`, whether `update` of package `id`, named
/// `name`, is made. The error says why it is not.
pub fn ask(place: Place, services: Option<&Path>, id: &str, name: &str, update: &Update) -> Result<(), String> {
    use crate::loader::pmwp_objects::{ask_shell_about_update, ShellAnswer};
    let not = |why: &str| Err(format!("not started: {why}"));
    let nobody = || Err(format!("not started: version {} is installed, and nobody could be asked whether version {} takes its place; \
                                 `warpine {UPDATE_SWITCH} FILE.WAP` does it", update.from, update.to));
    match place {
        Place::Terminal => {
            let question = format!("\nPackage {id} is installed, version {}. This is version {} ({}).\n\
                                    Its data stays.\n  u = replace the installed version, and run it    n = do not run it\n",
                                   update.from, update.to, update.signed);
            if package_trust::choose_on_terminal(&question, "u").is_some() { Ok(()) } else { not("as you answered") }
        }
        Place::Desktop => {
            let Some(services) = services else { return nobody() };
            let shown = as_shown(name, MAX_NAME_ASKED);
            let why = match ask_shell_about_update(services, id, &shown, &update.from, &update.to, update.signed) {
                ShellAnswer::Said(1) => return Ok(()),
                ShellAnswer::Said(_) => return not("as you answered"),
                ShellAnswer::NoShell => return nobody(),
                ShellAnswer::Refused => "another package's question is on the screen",
                ShellAnswer::Unanswered => "the question about its update was not answered",
            };
            package_trust::refused_on_desktop(services, name, why);
            not(why)
        }
        Place::Nowhere => nobody(),
    }
}

/// The lock every run of package `id` holds shared (`package_run.rs`'s
/// `begin_run`), in `grants`: taken alone, so that it does not run.
pub fn while_not_running(grants: &Path, id: &str) -> Result<std::fs::File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let said = |e: std::io::Error| format!("{}: {e}", grants.display());
    crate::permission_store::make_dir(grants).map_err(said)?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600)
        .open(crate::permission_store::run_lock(grants, id)).map_err(said)?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(std::fs::TryLockError::WouldBlock) => Err("the installed version is running; end it first, then open this one again".into()),
        Err(std::fs::TryLockError::Error(e)) => Err(said(e)),
    }
}

/// Put `data`, the new version, in the place of the installed `file`: beside
/// it first and on the disk, then renamed, so the old one or the new one is
/// there at any moment, under the old name.
pub fn exchange(file: &Path, id: &str, data: &[u8]) -> Result<(), String> {
    let said = |e: std::io::Error| format!("{}: {e}", file.display());
    let beside = file.with_file_name(format!(".{id}.update"));
    let written = std::fs::File::create(&beside)
        .and_then(|mut f| { std::io::Write::write_all(&mut f, data)?; f.set_permissions(std::fs::metadata(file)?.permissions())?; f.sync_all() })
        .and_then(|()| std::fs::rename(&beside, file));
    if written.is_err() { let _ = std::fs::remove_file(&beside); }
    written.map_err(said)
}

/// Make `update` of package `id`: not while it runs, and only when `again`,
/// which weighs and judges it once more, still finds the same: the user may
/// have taken long to answer.
pub fn make(update: &Update, id: &str, data: &[u8], grants: &Path, again: impl FnOnce() -> Result<Option<Update>, String>) -> Result<(), String> {
    let _alone = while_not_running(grants, id)?;
    if again()?.as_ref() != Some(update) { return Err("the installed version changed meanwhile; open this one again".into()); }
    exchange(&update.file, id, data)
}

/// `warpine --update-package FILE`: the exit code.
pub fn run_command(args: &[String]) -> i32 {
    let [_, file] = args else {
        eprintln!("usage: warpine {UPDATE_SWITCH} FILE.WAP");
        return 2;
    };
    match update_from(Path::new(file)) {
        Ok(said) => { println!("{said}"); 0 }
        Err(e) => { eprintln!("warpine: {file}: {e}"); 1 }
    }
}

fn update_from(file: &Path) -> Result<String, String> {
    let data = crate::read_package_file(file)?;
    let (new, signed) = crate::loader::vfs_package::inspect(data.clone())?;
    // What a start would refuse takes no working one's place.
    if new.engine.is_none() { crate::program_of_package(&new, data.clone())?; }
    let id = &new.id;
    let nowhere = "no state directory (set XDG_STATE_HOME or HOME)";
    let keys = PackageKeys::here().ok_or(nowhere)?;
    let grants = crate::package_grants_dir().ok_or(nowhere)?;
    let weighed = || {
        keys.judge(id, &signed)?;
        crate::installed_version(id).map_or(Ok(None), |there| weigh(&new.version, &signed, &there))
    };
    let Some(update) = weighed()? else {
        return if crate::installed_version(id).is_some() { Ok(format!("{id}: version {} is installed already", new.version)) }
               else { Err(format!("{id} is not installed; to install it, copy the file to C:\\WARPINE\\APPS")) };
    };
    make(&update, id, &data, &grants, weighed)?;
    Ok(format!("{id}: version {} replaces {}", update.to, update.from))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::package_keys::tests::{signed, ID};

    fn manifest(version: &str) -> Manifest {
        crate::wap::manifest::parse(&format!("[package]\nid = \"{ID}\"\nname = \"N\"\nversion = \"{version}\"\nprogram = \"P.EXE\"\n")).unwrap()
    }

    fn installed(version: &str, signed: Checked) -> Installed {
        Installed { file: "/c/A.WAP".into(), version: version.into(), signed: Some(signed) }
    }

    #[test]
    fn only_a_newer_version_of_the_same_key_replaces() {
        let good = || signed(Some("good"), None);
        let to = |new: &str, s: &Checked, old: &Installed| weigh(new, s, old);
        assert_eq!(to("1.10", &good(), &installed("1.2", good())), Ok(Some(Update { file: "/c/A.WAP".into(), from: "1.2".into(), to: "1.10".into(), signed: "signed by the installed one's key" })));
        assert_eq!(to("1.2.0", &good(), &installed("1.2", good())), Ok(None));
        assert!(to("1.1", &good(), &installed("1.2", good())).unwrap_err().contains("older than the installed one, 1.2"));
        // A key never recorded, as the installed one never ran.
        assert!(to("2", &signed(Some("never"), None), &installed("1", good())).unwrap_err().contains("was signed by"));
        assert!(to("2", &signed(None, None), &installed("1", good())).unwrap_err().contains("unsigned"));
        // Nor does the same version under another key run over its data.
        assert!(to("1.0", &signed(Some("never"), None), &installed("1", good())).unwrap_err().contains("was signed by"));
        assert!(to("1", &signed(None, None), &installed("1", good())).unwrap_err().contains("unsigned"));
    }

    /// Never said to be the package's own key when nothing shows it.
    #[test]
    fn the_question_says_no_more_of_the_key_than_is_known() {
        let said = |new: Checked, before: Option<Checked>| {
            weigh("2", &new, &Installed { file: "/c/A.WAP".into(), version: "1".into(), signed: before }).unwrap().unwrap().signed
        };
        let good = || signed(Some("good"), None);
        for before in [Some(signed(None, None)), None] {
            assert_eq!(said(good(), before), "signed by a key the installed one does not have");
        }
        assert_eq!(said(signed(None, Some(7)), Some(signed(None, None))), "signed by a key the installed one does not have");
        assert_eq!(said(good(), Some(good())), "signed by the installed one's key");
        assert_eq!(said(signed(None, None), Some(signed(None, None))), "nobody signed it");
    }

    #[test]
    fn the_newest_version_of_an_id_counts() {
        let mut other = manifest("1");
        other.id = "org.example.other".into();
        let list = [("a", manifest("1.9")), ("b", other), ("c", manifest("1.10")), ("d", manifest("1.10.0")), ("e", manifest("1"))];
        assert_eq!(newest_of_each(list).iter().map(|(f, _)| *f).collect::<Vec<_>>(), ["c", "b"]);
    }

    #[test]
    fn an_update_is_whole_and_waits_for_no_run() {
        let dir = tempfile::tempdir().unwrap();
        let (file, grants) = (dir.path().join("A.WAP"), dir.path().join("grants"));
        std::fs::write(&file, "old").unwrap();
        let update = Update { file: file.clone(), from: "1".into(), to: "2".into(), signed: "nobody signed it" };
        let same = || Ok(Some(Update { file: file.clone(), from: "1".into(), to: "2".into(), signed: "nobody signed it" }));
        // Running: another holds the lock shared.
        let run = while_not_running(&grants, ID).unwrap();
        run.unlock().unwrap();
        run.lock_shared().unwrap();
        assert!(make(&update, ID, b"new", &grants, same).unwrap_err().contains("is running"));
        drop(run);
        let newer = Update { file: file.clone(), from: "1.5".into(), to: "2".into(), signed: "nobody signed it" };
        for (now, why) in [(Ok(Some(newer)), "changed meanwhile"), (Ok(None), "changed meanwhile"), (Err("revoked".to_string()), "revoked")] {
            assert!(make(&update, ID, b"new", &grants, || now).unwrap_err().contains(why));
        }
        assert_eq!(std::fs::read(&file).unwrap(), b"old");
        make(&update, ID, b"new", &grants, same).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2, "nothing left beside it");
        assert!(exchange(&dir.path().join("GONE.WAP"), ID, b"new").is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    /// What a start would refuse takes no working one's place.
    #[test]
    fn a_package_whose_program_does_not_run_is_none_to_install() {
        let program = |bytes: Option<&[u8]>| {
            let files: Vec<_> = bytes.map(|b| ("P.EXE".to_string(), b.to_vec())).into_iter().collect();
            crate::program_of_package(&manifest("1"), crate::wap::zip::write(&files).unwrap())
        };
        assert!(program(Some(b"LX")).is_ok() && program(Some(b"WE")).is_ok());
        assert!(program(None).unwrap_err().contains("cannot be read"));
        assert!(program(Some(b"not a program")).unwrap_err().starts_with("P.EXE: "));
    }

    #[test]
    fn nobody_to_ask_replaces_nothing() {
        let update = Update { file: "/c/A.WAP".into(), from: "1".into(), to: "2".into(), signed: "nobody signed it" };
        for place in [Place::Nowhere, Place::Desktop] {
            let e = ask(place, None, ID, "N", &update).unwrap_err();
            assert!(e.contains("not started") && e.contains(UPDATE_SWITCH), "{e}");
        }
    }
}
