// SPDX-License-Identifier: GPL-3.0-or-later
//! Menu entries on the host's desktop (ADR-0196): `warpine
//! --install-desktop-entries` writes a freedesktop `.desktop` entry, with its
//! icon, for each `.WAP` package in drive C's `WARPINE\APPS` folder, one for
//! the built-in `CMD.EXE` and one for the Workplace Shell when it is
//! installed, and the MIME type `application/x-warpine-package` for `.WAP`
//! files, opened by Warpine. No MIME type is claimed for `.exe`: Windows
//! programs share the extension and the `MZ` header (the maintainer's
//! choice, 2026-12-13). `--remove-desktop-entries` removes what it wrote:
//! every file is named `warpine-*`.
//!
//! The text of each file is built by pure functions (unit-tested); a
//! package's name and icon come from its manifest, which another program
//! may have written, so names are kept to one line and file names to safe
//! characters.

use std::path::{Path, PathBuf};

/// The MIME type of a `.WAP` package.
pub const PACKAGE_MIME: &str = "application/x-warpine-package";
/// Every file written starts so, and only those are removed.
const PREFIX: &str = "warpine-";
/// The icons' size, in pixels (the library's large size).
const ICON_PX: u32 = 32;
/// The longest name or comment put in an entry.
const MAX_TEXT: usize = 200;
/// The most packages given entries (a folder of junk stays bounded).
const MAX_PACKAGES: usize = 256;
/// The largest `.WAP` read for its manifest and icon.
const MAX_PACKAGE_BYTES: u64 = 256 << 20;
/// The most plain programs given entries (ADR-0196 addendum).
const MAX_PROGRAMS: usize = 256;
/// The largest program read for its icon.
const MAX_PROGRAM_BYTES: u64 = 64 << 20;

/// One menu entry to write.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The file's stem after `warpine-` (safe characters only).
    pub id: String,
    pub name: String,
    pub comment: String,
    /// The program and its arguments, quoted when written.
    pub exec: Vec<String>,
    /// The icon's name in the hicolor theme (`warpine-<id>`), when it has one.
    pub icon: Option<String>,
    pub terminal: bool,
    /// MIME types it opens (`%f` is added to `exec` for them).
    pub mime: Vec<String>,
}

/// `s` as one line of at most `MAX_TEXT` characters, without control
/// characters (a manifest's name could hold a newline and a key of its own).
fn one_line(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect()
}

/// `s` with only ASCII letters, digits, `.`, `_` and `-` (others as `_`).
pub fn safe_id(s: &str) -> String {
    s.chars().take(MAX_TEXT).map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect()
}

/// One argument of an `Exec` key, quoted as the Desktop Entry
/// Specification asks: in double quotes, `"`, `` ` ``, `$` and `\` escaped
/// with a backslash; `%` doubled (it starts a field code). The file's own
/// escaping then doubles each backslash.
pub fn exec_arg(arg: &str) -> String {
    let mut out = String::from("\"");
    for c in arg.chars() {
        match c {
            '"' | '`' | '$' | '\\' => { out.push('\\'); out.push(c); }
            '%' => out.push_str("%%"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    // The general escape rule for string values: a backslash doubled.
    out.replace('\\', "\\\\")
}

/// The `.desktop` file of `e`.
pub fn desktop_file(e: &Entry) -> String {
    let mut exec: Vec<String> = e.exec.iter().map(|a| exec_arg(a)).collect();
    if !e.mime.is_empty() { exec.push("%f".into()); }
    let mut s = String::from("[Desktop Entry]\nType=Application\n");
    s += &format!("Name={}\n", one_line(&e.name));
    if !e.comment.is_empty() { s += &format!("Comment={}\n", one_line(&e.comment)); }
    s += &format!("Exec={}\n", exec.join(" "));
    if let Some(icon) = &e.icon { s += &format!("Icon={icon}\n"); }
    s += &format!("Terminal={}\n", e.terminal);
    s += "Categories=Utility;\n";
    if !e.mime.is_empty() { s += &format!("MimeType={};\n", e.mime.join(";")); }
    s += "X-Warpine=true\n";
    s
}

/// What a menu entry sets: a text program opens a window even where the
/// session's standard output is a log file (ADR-0221 decision 5).
const WINDOW_SETTING: &str = "WARPINE_VIO=window";

/// The command that runs `program` with `warpine` from a menu.
fn in_a_window(warpine: &str, program: String) -> Vec<String> {
    vec!["env".into(), WINDOW_SETTING.into(), warpine.into(), program]
}

/// The shared-mime-info package naming `.WAP` files.
pub fn mime_xml() -> String {
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <mime-info xmlns=\"http://www.freedesktop.org/standards/shared-mime-info\">\n\
             \x20 <mime-type type=\"{PACKAGE_MIME}\">\n\
             \x20   <comment>Warpine application package</comment>\n\
             \x20   <glob pattern=\"*.wap\"/>\n\
             \x20   <glob pattern=\"*.WAP\"/>\n\
             \x20 </mime-type>\n\
             </mime-info>\n")
}

/// An entry and its icon (RGBA, [`ICON_PX`] square).
type Shown = (Entry, Option<Vec<u8>>);

/// A package's entry and its icon (RGBA, `ICON_PX` square), read from the
/// `.WAP` at `path`; `None` when it is no readable package.
fn package_entry(path: &Path, warpine: &Path) -> Option<(Shown, crate::wap::manifest::Manifest)> {
    use crate::wap::{manifest, zip::Archive};
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_PACKAGE_BYTES { return None; }
    let data = std::fs::read(path).ok()?;
    let archive = Archive::parse(&data).ok()?;
    let text = archive.read(archive.find(manifest::MANIFEST_NAME)?).ok()?;
    let m = manifest::parse(std::str::from_utf8(&text).ok()?).ok()?;
    // The desktop starts an input method engine, not the user.
    if m.engine.is_some() { return None; }
    let id = safe_id(&m.id);
    let icon = match &m.icon {
        Some(manifest::Icon::Library(name)) => crate::gui::icon_library::icon(name, ICON_PX)
            .filter(|i| i.size == ICON_PX).map(|i| i.rgba),
        Some(manifest::Icon::File(name)) => archive.find(name).and_then(|e| archive.read(e).ok())
            .and_then(|bytes| crate::loader::pointer_codec::decode_pointer_resource(&bytes))
            .filter(|p| p.width == ICON_PX && p.height == ICON_PX).map(|p| p.rgba),
        None => None,
    };
    let entry = Entry {
        icon: icon.as_ref().map(|_| format!("{PREFIX}{id}")),
        comment: format!("{} {} (an OS/2 program run by Warpine)", one_line(&m.name), one_line(&m.version)),
        name: m.name.clone(), id,
        exec: in_a_window(&warpine.display().to_string(), path.display().to_string()),
        terminal: false, mime: Vec::new(),
    };
    Some(((entry, icon), m))
}

/// Every entry for drive C at `drive_c`, Warpine being `warpine`.
pub fn entries(drive_c: &Path, warpine: &Path) -> Vec<Shown> {
    let exe = warpine.display().to_string();
    let library = |name: &str| crate::gui::icon_library::icon(name, ICON_PX).filter(|i| i.size == ICON_PX).map(|i| i.rgba);
    let mut out = vec![
        (Entry { id: "cmd".into(), name: "OS/2 Command Prompt".into(), comment: "Warpine's built-in CMD.EXE".into(),
                 exec: in_a_window(&exe, "CMD.EXE".into()), icon: Some(format!("{PREFIX}cmd")), terminal: false,
                 mime: Vec::new() }, library("utilities-terminal")),
        (Entry { id: "package".into(), name: "Warpine Package".into(), comment: "Run an OS/2 application package".into(),
                 exec: vec!["env".into(), WINDOW_SETTING.into(), exe.clone(), crate::settings::start::END_OF_OPTIONS.into()], icon: Some(format!("{PREFIX}package")), terminal: false,
                 mime: vec![PACKAGE_MIME.into()] }, library("package-x-generic")),
    ];
    let shell = drive_c.join("WARPINE/SHELL/WPSHELL.EXE");
    if shell.is_file() {
        out.push((Entry { id: "wpshell".into(), name: "Workplace Shell".into(),
                          comment: "The OS/2 desktop, run by Warpine".into(),
                          exec: vec![exe.clone(), shell.display().to_string(), "/DESKTOP".into()],
                          icon: Some(format!("{PREFIX}wpshell")), terminal: false, mime: Vec::new() },
                  crate::gui::assets::warpine_mark_rgba(ICON_PX)));
    }
    if let Ok(dir) = std::fs::read_dir(drive_c.join("WARPINE/APPS")) {
        let mut wap: Vec<PathBuf> = dir.filter_map(Result::ok).map(|d| d.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wap"))).collect();
        wap.sort();
        let packages = wap.iter().take(MAX_PACKAGES).filter_map(|p| package_entry(p, warpine));
        out.extend(crate::package_update::newest_of_each(packages).into_iter()
            .map(|((mut e, icon), _)| { e.id = format!("pkg-{}", e.id); e.icon = e.icon.map(|_| format!("{PREFIX}{}", e.id)); (e, icon) }));
    }
    out.extend(program_entries(&drive_c.join("WARPINE/APPS"), warpine));
    out
}

/// The plain programs installed in `apps` (`C:\WARPINE\APPS`): each `.EXE`
/// directly inside one of its folders (`make -C apps install` puts the
/// Text Editor in `APPS\TEXTEDIT\`), at most [`MAX_PROGRAMS`], with the
/// program's own icon (ADR-0196 addendum).
fn program_entries(apps: &Path, warpine: &Path) -> Vec<(Entry, Option<Vec<u8>>)> {
    let sorted = |dir: &Path| -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map(|d| d.filter_map(Result::ok).map(|e| e.path()).collect())
            .unwrap_or_default();
        v.sort();
        v
    };
    let programs = sorted(apps).into_iter().filter(|d| d.is_dir()).flat_map(|folder| {
        sorted(&folder).into_iter()
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")))
            .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() <= MAX_PROGRAM_BYTES))
            .map(move |p| (folder.clone(), p))
    });
    programs.take(MAX_PROGRAMS).map(|(folder, path)| {
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let id = format!("exe-{}-{}", safe_id(&folder.file_name().map(|s| s.to_string_lossy()).unwrap_or_default()), safe_id(&stem));
        let icon = program_icon(&path);
        let entry = Entry {
            icon: icon.as_ref().map(|_| format!("{PREFIX}{id}")),
            name: one_line(&stem), comment: "An OS/2 program run by Warpine".into(), id,
            exec: in_a_window(&warpine.display().to_string(), path.display().to_string()),
            terminal: false, mime: Vec::new(),
        };
        (entry, icon)
    }).collect()
}

/// The icon of the LX program at `path` (RGBA, [`ICON_PX`] square): its
/// first `RT_POINTER` resource, as a frame's `FCF_ICON` loads it, at the
/// icon size (the picture shown, else a larger entry of that size); `None`
/// for a program without one, or one that is no LX program.
fn program_icon(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::read(path).ok()?;
    let lx = crate::lx::LxFile::parse(std::io::Cursor::new(&file)).ok()?;
    let res = lx.first_resource(crate::lx::header::RT_POINTER)?;
    let set = crate::loader::pointer_codec::decode_pointer_set(&lx.resource_bytes(&file, res)?)?;
    std::iter::once(set.image).chain(set.larger)
        .find(|i| i.width == ICON_PX && i.height == ICON_PX).map(|i| i.rgba)
}

/// `rgba` (`ICON_PX` square) as a PNG.
fn png(rgba: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, ICON_PX, ICON_PX);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().ok()?;
        w.write_image_data(rgba).ok()?;
    }
    Some(out)
}

/// The data directory entries go under: `$XDG_DATA_HOME`, else
/// `~/.local/share`.
pub fn data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
}

/// Write the entries, icons and MIME package under `data`; the number of
/// entries written.
pub fn install(data: &Path, drive_c: &Path, warpine: &Path) -> std::io::Result<usize> {
    let apps = data.join("applications");
    let icons = data.join(format!("icons/hicolor/{ICON_PX}x{ICON_PX}/apps"));
    let mime = data.join("mime/packages");
    for d in [&apps, &icons, &mime] { std::fs::create_dir_all(d)?; }
    // Entries of packages since removed go first.
    remove_in(&apps, ".desktop")?;
    remove_in(&icons, ".png")?;
    for size in crate::gui::assets::WARPINE_MARK_SIZES {
        remove_in(&data.join(format!("icons/hicolor/{size}x{size}/apps")), ".png")?;
    }
    let list = entries(drive_c, warpine);
    for (e, icon) in &list {
        std::fs::write(apps.join(format!("{PREFIX}{}.desktop", e.id)), desktop_file(e))?;
        if let (Some(name), Some(png)) = (&e.icon, icon.as_deref().and_then(png)) {
            std::fs::write(icons.join(format!("{name}.png")), png)?;
        }
    }
    // The Workplace Shell's entry is Warpine's own: its mark at the larger
    // sizes too, so big menus and launchers show it crisp.
    if list.iter().any(|(e, _)| e.id == "wpshell") {
        for size in crate::gui::assets::WARPINE_MARK_SIZES.into_iter().filter(|&s| s != ICON_PX) {
            let dir = data.join(format!("icons/hicolor/{size}x{size}/apps"));
            std::fs::create_dir_all(&dir)?;
            if let Some(png) = crate::gui::assets::warpine_mark_png(size) {
                std::fs::write(dir.join(format!("{PREFIX}wpshell.png")), png)?;
            }
        }
    }
    std::fs::write(mime.join(format!("{PREFIX}package.xml")), mime_xml())?;
    Ok(list.len())
}

/// Remove every `warpine-*` file with suffix `ext` in `dir`.
fn remove_in(dir: &Path, ext: &str) -> std::io::Result<()> {
    let Ok(list) = std::fs::read_dir(dir) else { return Ok(()) };
    for d in list.filter_map(Result::ok) {
        let name = d.file_name().to_string_lossy().into_owned();
        if name.starts_with(PREFIX) && name.ends_with(ext) && d.file_type().is_ok_and(|t| t.is_file()) {
            std::fs::remove_file(d.path())?;
        }
    }
    Ok(())
}

/// Remove what [`install`] wrote under `data`.
pub fn remove(data: &Path) -> std::io::Result<()> {
    remove_in(&data.join("applications"), ".desktop")?;
    remove_in(&data.join(format!("icons/hicolor/{ICON_PX}x{ICON_PX}/apps")), ".png")?;
    for size in crate::gui::assets::WARPINE_MARK_SIZES {
        remove_in(&data.join(format!("icons/hicolor/{size}x{size}/apps")), ".png")?;
    }
    remove_in(&data.join("mime/packages"), ".xml")
}

/// Ask the desktop to read the new files (best effort: the tools may be
/// missing; the entries are found on the next login anyway).
pub fn refresh_caches(data: &Path) {
    for (tool, arg) in [("update-desktop-database", data.join("applications")), ("update-mime-database", data.join("mime"))] {
        let _ = std::process::Command::new(tool).arg(arg).stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()).status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_arguments_are_quoted_and_escaped() {
        assert_eq!(exec_arg("/usr/bin/warpine"), "\"/usr/bin/warpine\"");
        assert_eq!(exec_arg("a b\"c$d`e"), "\"a b\\\\\"c\\\\$d\\\\`e\"");
        assert_eq!(exec_arg("C:\\X"), "\"C:\\\\\\\\X\"");
        assert_eq!(exec_arg("100%"), "\"100%%\"");
    }

    #[test]
    fn a_menu_entry_asks_for_a_window() {
        use crate::text_screen::{VIO_ENV, VIO_WINDOW};
        assert_eq!(WINDOW_SETTING, format!("{VIO_ENV}={VIO_WINDOW}"));
    }

    #[test]
    fn an_entry_keeps_its_name_on_one_line() {
        let e = Entry { id: "pkg-x".into(), name: "Evil\nExec=rm -rf ~".into(), comment: String::new(),
                        exec: vec!["/w".into(), "/a/X.WAP".into()], icon: Some("warpine-pkg-x".into()),
                        terminal: false, mime: vec![PACKAGE_MIME.into()] };
        let f = desktop_file(&e);
        assert!(f.contains("Name=EvilExec=rm -rf ~\n"), "{f}");
        assert_eq!(f.lines().filter(|l| l.starts_with("Exec=")).count(), 1);
        assert!(f.contains("Exec=\"/w\" \"/a/X.WAP\" %f\n") && f.contains("MimeType=application/x-warpine-package;\n"));
        assert_eq!(safe_id("org.ex/../a b"), "org.ex_.._a_b");
    }

    #[test]
    fn install_writes_entries_and_remove_takes_only_its_own() {
        let data = tempfile::tempdir().unwrap();
        let drive_c = tempfile::tempdir().unwrap();
        let apps = data.path().join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(apps.join("other.desktop"), "[Desktop Entry]\n").unwrap();
        let n = install(data.path(), drive_c.path(), Path::new("/opt/warpine")).unwrap();
        assert_eq!(n, 2, "CMD.EXE and the package runner; no shell, no packages");
        let cmd = std::fs::read_to_string(apps.join("warpine-cmd.desktop")).unwrap();
        assert!(cmd.contains("Exec=\"env\" \"WARPINE_VIO=window\" \"/opt/warpine\" \"CMD.EXE\"\n"), "{cmd}");
        assert!(data.path().join("icons/hicolor/32x32/apps/warpine-cmd.png").is_file());
        assert!(std::fs::read_to_string(data.path().join("mime/packages/warpine-package.xml")).unwrap().contains("*.wap"));
        remove(data.path()).unwrap();
        assert!(!apps.join("warpine-cmd.desktop").exists());
        assert!(apps.join("other.desktop").exists(), "another program's entry stays");
    }

    /// Of two versions of a package the newer one has the entry, whatever
    /// its file's name (ADR-0232).
    #[test]
    fn the_newer_version_of_a_package_has_the_entry() {
        let drive_c = tempfile::tempdir().unwrap();
        let apps = drive_c.path().join("WARPINE/APPS");
        std::fs::create_dir_all(&apps).unwrap();
        for (file, version) in [("A.WAP", "1.10"), ("B.WAP", "1.9")] {
            let manifest = format!("[package]\nid = \"org.example.app\"\nname = \"N\"\nversion = \"{version}\"\nprogram = \"P.EXE\"\n");
            let files = vec![("WAP.TOML".to_string(), manifest.into_bytes()), ("P.EXE".to_string(), b"LX".to_vec())];
            std::fs::write(apps.join(file), crate::wap::zip::write(&files).unwrap()).unwrap();
        }
        let list: Vec<_> = entries(drive_c.path(), Path::new("/opt/warpine")).into_iter().filter(|(e, _)| e.id.starts_with("pkg-")).collect();
        assert_eq!(list.len(), 1);
        assert!(list[0].0.comment.contains("1.10") && list[0].0.exec.iter().any(|a| a.ends_with("A.WAP")), "{:?}", list[0].0);
    }

    /// The Workplace Shell's entry shows Warpine's mark, at 32 pels and the
    /// larger sizes, and they go with `remove`.
    #[test]
    fn the_shells_entry_has_warpines_mark_at_every_size() {
        let data = tempfile::tempdir().unwrap();
        let drive_c = tempfile::tempdir().unwrap();
        let shell = drive_c.path().join("WARPINE/SHELL");
        std::fs::create_dir_all(&shell).unwrap();
        std::fs::write(shell.join("WPSHELL.EXE"), b"MZ").unwrap();
        install(data.path(), drive_c.path(), Path::new("/opt/warpine")).unwrap();
        let icon = |size: u32| data.path().join(format!("icons/hicolor/{size}x{size}/apps/warpine-wpshell.png"));
        for size in crate::gui::assets::WARPINE_MARK_SIZES {
            assert!(icon(size).is_file(), "the mark at {size}");
        }
        assert_eq!(std::fs::read(icon(48)).unwrap(), crate::gui::assets::warpine_mark_png(48).unwrap());
        remove(data.path()).unwrap();
        assert!(crate::gui::assets::WARPINE_MARK_SIZES.iter().all(|&s| !icon(s).exists()));
    }

    /// ADR-0196 addendum: a plain program in a folder of `C:\WARPINE\APPS`
    /// gets an entry, its icon its own first RT_POINTER resource (when the
    /// sample is built); a file that is no program gets one without an
    /// icon; files beside the folders are not looked at.
    #[test]
    fn plain_programs_get_entries_with_their_own_icons() {
        let drive_c = tempfile::tempdir().unwrap();
        let folder = drive_c.path().join("WARPINE/APPS/HIDPI");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("JUNK.EXE"), b"MZ not a program").unwrap();
        std::fs::write(drive_c.path().join("WARPINE/APPS/LOOSE.EXE"), b"MZ").unwrap();
        let sample = Path::new("samples/pm_hidpi_test/pm_hidpi_test.exe");
        let built = std::fs::copy(sample, folder.join("HIDPI.EXE")).is_ok();
        let list = program_entries(&drive_c.path().join("WARPINE/APPS"), Path::new("/opt/warpine"));
        let ids: Vec<&str> = list.iter().map(|(e, _)| e.id.as_str()).collect();
        let junk = list.iter().find(|(e, _)| e.id == "exe-HIDPI-JUNK").expect("the junk file's entry");
        assert!(junk.1.is_none() && junk.0.icon.is_none(), "no icon without a program");
        assert!(!ids.iter().any(|i| i.contains("LOOSE")), "only programs inside a folder: {ids:?}");
        if !built { eprintln!("skipping the icon: {} not built", sample.display()); return; }
        let (e, icon) = list.iter().find(|(e, _)| e.id == "exe-HIDPI-HIDPI").expect("the program's entry");
        assert_eq!(e.name, "HIDPI");
        assert_eq!(e.exec[3], folder.join("HIDPI.EXE").display().to_string());
        assert_eq!(e.icon.as_deref(), Some("warpine-exe-HIDPI-HIDPI"));
        let rgba = icon.as_ref().expect("its own icon");
        assert_eq!(rgba.len(), (ICON_PX * ICON_PX * 4) as usize);
        // The 32-pel picture of make_icons.py: red inside, a green border.
        let px = |x: u32, y: u32| &rgba[((y * ICON_PX + x) * 4) as usize..][..3];
        assert_eq!((px(16, 16), px(0, 0)), (&[0xFF, 0, 0][..], &[0, 0xFF, 0][..]));
    }
}
