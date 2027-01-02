// SPDX-License-Identifier: GPL-3.0-or-later

//! What a user of an older release has on the disk still opens, and what a
//! newer one wrote is refused and left alone (ADR-0252). The old data is that
//! of `tests/old_data`, which `tools/old_data.sh` made once.

use super::*;
use std::path::PathBuf;

const KEPT: &str = "tests/old_data";
/// The releases whose data is kept.
pub const RELEASES: &[&str] = &["v0.7.0", "v0.8.0", "v0.9.0", "v0.10.0"];
const ID: &str = "org.warpine.tests.kept";
const CHECKS: &str = "samples/kept_data_test/kept_data_test.exe";

/// A user's folders (data, state and configuration), and a runtime folder.
pub struct Home { dir: tempfile::TempDir, /// Whether extended attributes came along.
    attributes: bool }

impl Home {
    /// `release`'s.
    pub fn of(release: &str) -> Home {
        let dir = tempfile::tempdir().expect("tempdir");
        let out = Command::new("tar").args(["--xattrs", "--xattrs-include=user.*", "-xzf"]).arg(Path::new(KEPT).join(format!("{release}.tar.gz")))
            .arg("-C").arg(dir.path()).env("LC_ALL", "C").output().expect("run tar");
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "tar: {said}");
        std::fs::create_dir(dir.path().join("run")).unwrap();
        std::fs::set_permissions(dir.path().join("run"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        Home { attributes: !said.contains("xattr"), dir }
    }

    pub fn path(&self, name: &str) -> PathBuf { self.dir.path().join(name) }

    pub fn drive_c(&self) -> PathBuf { self.path("data/warpine/drive_c") }

    /// `warpine` with `args` in this home: a program of its own, or ended after
    /// 60 seconds.
    pub fn command(&self, args: &[&std::ffi::OsStr]) -> Command {
        let mut cmd = Command::new("timeout");
        cmd.arg("60").arg(warpine()).args(args).envs(PINNED_ENV.iter().copied()).env_remove("WARPINE_SETTINGS_FILE").env_remove("WARPINE_SCALE").env("RUST_LOG", "error").stdin(Stdio::null())
            .env("XDG_DATA_HOME", self.path("data")).env("XDG_STATE_HOME", self.path("state"))
            .env("XDG_CONFIG_HOME", self.path("config")).env("XDG_RUNTIME_DIR", self.path("run"));
        cmd
    }

    /// What it says, and its exit code.
    fn says(&self, args: &[&str]) -> (String, Option<i32>) {
        let out = self.command(&args.iter().map(AsRef::as_ref).collect::<Vec<_>>()).env("WARPINE_HEADLESS", "1").output().expect("run warpine");
        (format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)), out.status.code())
    }

    /// kept_data_test's checks of what the user has.
    pub fn still_opens(&self) {
        let (text, _) = self.says(&[&sample_path(CHECKS), "check"]);
        let failed: Vec<&str> = text.lines().filter(|l| l.starts_with("FAIL") && !(l.contains("extended attribute") && !self.attributes)
            && !(l.contains("the attributes") && !self.attributes)).collect();
        assert!(failed.is_empty() && text.contains("kept_data_test: done "), "{failed:?}\n{text}");
    }

    fn package(&self) -> String { self.drive_c().join("DATA/KEPT.WAP").display().to_string() }
}

/// What the user of an old release has: values in profiles, a window's
/// place, desktop objects, a file's attributes, a metafile and a message
/// file; a package they trust, with the grant they allowed, its profile and
/// its folder; and their settings.
#[test]
fn what_an_old_release_left_still_opens() {
    if !can_run(CHECKS) { return; }
    for release in RELEASES {
        let home = Home::of(release);
        home.still_opens();
        // Headless, a package with a dangerous grant nobody allowed, or held to
        // another key, does not start.
        let (text, code) = home.says(&[&home.package(), "check", "package"]);
        assert!(code == Some(0) && text.contains("kept_data_test: done 4/4") && !text.contains("FAIL"), "{release}:\n{text}");
        let (keys, _) = home.says(&["--list-package-keys"]);
        assert!(keys.starts_with(ID) && keys.contains("trusted: yes"), "{release}:\n{keys}");
        let (settings, _) = home.says(&["--settings"]);
        assert!(settings.contains("desktop.scale = 1 (the file)") && settings.contains(&format!("package {ID}: deny D:\\SECRET")), "{release}:\n{settings}");
    }
}

/// kept_data_test leaves and checks the same by itself.
#[test]
fn a_programs_data_is_read_back() {
    if !can_run(CHECKS) { return; }
    let (out, code) = run_sample(CHECKS, 60);
    assert!(code == 0 && !out.contains("FAIL") && out.contains("kept_data_test: done 30/30"), "{out}");
}

/// A file a newer Warpine wrote: said so by name, and left as it is.
#[test]
fn what_a_newer_warpine_wrote_is_left_alone() {
    if !can_run(CHECKS) { return; }
    let home = Home::of(RELEASES[0]);
    let package = home.package();
    let (ini, sys) = (home.drive_c().join("OS2/OS2.INI"), home.drive_c().join("OS2/OS2SYS.INI"));
    let sample = sample_path(CHECKS);
    for (file, was, newer, args, said) in [
        (home.path("state/warpine-package-grants").join(ID), "warpine-grants 1", "warpine-grants 2", &[&package, "check", "package"][..], "not started: "),
        (home.path("state/warpine-package-keys").join(ID), "warpine-package-key 2", "warpine-package-key 3", &[&package, "check", "package"][..], ""),
        (home.path("config/warpine/settings.toml"), "format = \"1\"", "format = \"2\"", &["--settings", "set", "desktop.scale", "2"][..], ""),
        (home.path("config/warpine/settings.toml"), "format = \"1\"", "format = \"2\"", &[&sample, "check"][..], "settings.toml: "),
        (ini, "; warpine-profile 1", "; warpine-profile 2", &[&sample, "check"][..], "C:\\OS2\\OS2.INI: "),
        (sys, "", "; warpine-profile 2\n", &[&sample, "check"][..], "C:\\OS2\\OS2SYS.INI: "),
    ] {
        let old = std::fs::read_to_string(&file).unwrap_or_default();
        assert!(old.contains(was), "{}: {old}", file.display());
        let changed = old.replacen(was, newer, 1);
        std::fs::write(&file, &changed).unwrap();
        let (text, code) = home.says(args);
        assert!(code == Some(1) && text.contains("needs a newer Warpine") && text.contains(said) && !text.contains("kept_data_test:"), "{}: {code:?}\n{text}", file.display());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), changed, "{}", file.display());
        // As it was, all is there again.
        if old.is_empty() { std::fs::remove_file(&file).unwrap(); } else { std::fs::write(&file, old).unwrap(); }
    }
    home.still_opens();
}

/// Every file of old data is read here.
#[test]
fn every_release_kept_is_read() {
    let mut kept: Vec<String> = std::fs::read_dir(KEPT).unwrap().filter_map(|e| e.unwrap().file_name().into_string().unwrap().strip_suffix(".tar.gz").map(String::from)).collect();
    kept.sort_by_key(|k| super::old_programs::version(k));
    assert_eq!(kept, RELEASES);
}
