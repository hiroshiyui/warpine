// SPDX-License-Identifier: GPL-3.0-or-later
//! The host's fonts, offered to PM programs beside the embedded IBM Plex
//! faces (ADR-0205): the font files of fontconfig's default directories,
//! indexed the first time a program names a face Warpine does not know or
//! lists the fonts, from their table directories alone (`sfnt_names`);
//! a face's file is read whole only when text is drawn in it.
//!
//! Warpine walks the directories itself, as fontconfig's default
//! configuration names them (`/usr/share/fonts`, `/usr/local/share/fonts`,
//! `$XDG_DATA_HOME/fonts`, `~/.fonts`), and those the host's fontconfig
//! configuration adds with `<dir>`, through its `<include>`s
//! (`fontconfig_conf`, round nine D1; `FONTCONFIG_FILE` or
//! `/etc/fonts/fonts.conf`, read once, before the sandbox closes): it
//! links no libfontconfig and reads nothing else of the configuration.
//! `WARPINE_HOST_FONTS=off` offers none (the tests pin it);
//! `WARPINE_HOST_FONT_DIRS` names other directories, `:` between them (a
//! test aid, granted read by the sandbox's policy), and no configuration
//! is read then.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use super::face::Face;
use super::fontconfig_conf;
use super::sfnt_names::{self, FaceInfo};

/// `off` keeps the host's fonts from programs.
pub const HOST_FONTS_ENV: &str = "WARPINE_HOST_FONTS";
/// Directories to index in place of fontconfig's defaults, `:` between.
pub const HOST_FONT_DIRS_ENV: &str = "WARPINE_HOST_FONT_DIRS";
/// fontconfig's default system directories.
const SYSTEM_DIRS: [&str; 2] = ["/usr/share/fonts", "/usr/local/share/fonts"];
/// fontconfig's configuration file, and the variable naming another.
const CONFIG_FILE: &str = "/etc/fonts/fonts.conf";
const CONFIG_FILE_ENV: &str = "FONTCONFIG_FILE";
/// The most `.conf` files an included directory gives.
const MAX_CONFS: usize = 256;

/// The directories the configuration names, read at the first call
/// ([`directories`] from the sandbox's policy, before it closes).
static CONFIGURED: OnceLock<Vec<PathBuf>> = OnceLock::new();

/// Bounds of the walk: directory depth, entries looked at, faces kept.
const MAX_DEPTH: usize = 8;
const MAX_ENTRIES: usize = 16384;
const MAX_FACES: usize = 4096;
/// The largest font file read whole, and all of them together: a face
/// past either is not drawn (its text falls back to IBM Plex Sans).
const MAX_FILE: u64 = 64 * 1024 * 1024;
const MAX_LOADED: u64 = 512 * 1024 * 1024;
/// The file name extensions of OpenType fonts and collections.
const EXTENSIONS: [&str; 4] = ["ttf", "otf", "ttc", "otc"];

/// One face of a host file.
pub struct HostFace {
    path: PathBuf,
    info: FaceInfo,
    loaded: OnceLock<Option<Face>>,
}

/// A family: its name and faces (indices into [`Index::faces`]).
pub struct HostFamily {
    pub name: String,
    /// Fixed pitch, as its regular (or first) face says.
    pub fixed: bool,
    faces: Vec<usize>,
}

/// The host's faces and families, families sorted by name.
#[derive(Default)]
pub struct Index {
    faces: Vec<HostFace>,
    families: Vec<HostFamily>,
}

static INDEX: OnceLock<Index> = OnceLock::new();
static LOADED_BYTES: AtomicU64 = AtomicU64::new(0);

/// The directories to index: `WARPINE_HOST_FONT_DIRS`, else fontconfig's
/// defaults; none with `WARPINE_HOST_FONTS=off`. Shared with the sandbox's
/// policy, which grants them read.
pub fn directories(env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Vec<PathBuf> {
    if env(HOST_FONTS_ENV).is_some_and(|v| v == "off") { return Vec::new(); }
    if let Some(dirs) = env(HOST_FONT_DIRS_ENV) {
        return std::env::split_paths(&dirs).filter(|d| d.is_absolute()).collect();
    }
    // The user's own first: past the walk's bounds the system's are left
    // out, not theirs (code review of group D).
    let mut dirs = Vec::new();
    let home = env("HOME").map(PathBuf::from).filter(|h| h.is_absolute());
    let data = env("XDG_DATA_HOME").map(PathBuf::from).filter(|d| d.is_absolute())
        .or_else(|| home.as_ref().map(|h| h.join(".local/share")));
    let homes = fontconfig_conf::Homes {
        home: home.clone(),
        data_home: data.clone(),
        config_home: env("XDG_CONFIG_HOME").map(PathBuf::from).filter(|d| d.is_absolute())
            .or_else(|| home.as_ref().map(|h| h.join(".config"))),
    };
    dirs.extend(data.map(|d| d.join("fonts")));
    dirs.extend(home.map(|h| h.join(".fonts")));
    // Unit tests never read the host's configuration.
    if !cfg!(test) {
        let root = env(CONFIG_FILE_ENV).map(PathBuf::from).filter(|f| f.is_absolute())
            .unwrap_or_else(|| PathBuf::from(CONFIG_FILE));
        for d in CONFIGURED.get_or_init(|| configured(&root, &homes)) {
            if !fontconfig_conf::acceptable_dir(d, homes.home.as_deref()) { continue; }
            if !dirs.contains(d) { dirs.push(d.clone()); }
        }
    }
    for d in SYSTEM_DIRS.iter().map(PathBuf::from) {
        if !dirs.contains(&d) { dirs.push(d); }
    }
    dirs
}

/// The directories the configuration rooted at `root` names, absolute
/// ones only ([`directories`] then keeps those
/// `fontconfig_conf::acceptable_dir` allows).
fn configured(root: &Path, homes: &fontconfig_conf::Homes) -> Vec<PathBuf> {
    fontconfig_conf::directories(root, homes, &read_config, &list_confs).into_iter()
        .filter(|d| d.is_absolute()).collect()
}

/// A configuration file whole, `None` when it is missing, no regular file
/// or past [`fontconfig_conf::MAX_FILE`] (read through a bound, not after
/// a size check alone).
fn read_config(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() { return None; }
    let mut data = Vec::new();
    file.take(fontconfig_conf::MAX_FILE + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= fontconfig_conf::MAX_FILE).then_some(data)
}

/// An included directory's files, as fontconfig takes them: names that
/// start with a digit and end in `.conf`, sorted; `None` for no directory.
fn list_confs(path: &Path) -> Option<Vec<PathBuf>> {
    let entries = std::fs::read_dir(path).ok()?;
    let mut confs: Vec<PathBuf> = entries.flatten().take(MAX_ENTRIES).map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()) && n.ends_with(".conf")))
        .collect();
    confs.sort();
    confs.truncate(MAX_CONFS);
    Some(confs)
}

/// The index, made on first use from this process's [`directories`].
pub fn index() -> &'static Index {
    // Unit tests never draw with the fonts of whoever runs them.
    INDEX.get_or_init(|| if cfg!(test) { Index::default() } else { Index::of(&directories(&|n| std::env::var_os(n))) })
}

impl Index {
    /// The faces of the font files under `dirs`.
    pub fn of(dirs: &[PathBuf]) -> Index {
        let mut files = Vec::new();
        let mut seen = 0usize;
        for dir in dirs { walk(dir, 0, &mut seen, &mut files); }
        files.sort();
        files.dedup();
        let mut faces = Vec::new();
        for path in files {
            let Ok(file) = std::fs::File::open(&path) else { continue };
            let mut read = |at: u64, len: usize| read_at(&file, at, len);
            for info in sfnt_names::faces(&mut read) {
                if faces.len() >= MAX_FACES { break; }
                faces.push(HostFace { path: path.clone(), info, loaded: OnceLock::new() });
            }
        }
        let mut families: Vec<HostFamily> = Vec::new();
        for (i, f) in faces.iter().enumerate() {
            match families.iter_mut().find(|fam| fam.name.eq_ignore_ascii_case(&f.info.family)) {
                Some(fam) => fam.faces.push(i),
                None => families.push(HostFamily { name: f.info.family.clone(), fixed: f.info.fixed, faces: vec![i] }),
            }
        }
        for fam in &mut families {
            if let Some(&r) = fam.faces.iter().find(|&&i| !faces[i].info.bold && !faces[i].info.italic) {
                fam.fixed = faces[r].info.fixed;
            }
        }
        families.sort_by_key(|f| f.name.to_ascii_lowercase());
        Index { faces, families }
    }

    pub fn families(&self) -> &[HostFamily] {
        &self.families
    }

    /// The family named `name`, case ignored.
    pub fn family(&self, name: &str) -> Option<usize> {
        self.families.iter().position(|f| f.name.eq_ignore_ascii_case(name))
    }

    /// The face of family `family` nearest the style: the same weight and
    /// slant, else the same slant, else the same weight, else its first;
    /// of several of that style, the one of the normal width nearest a
    /// regular (or bold) weight (code review of group D: a typographic
    /// family's Condensed and Black faces came first).
    pub fn face_of(&self, family: usize, bold: bool, italic: bool) -> Option<usize> {
        let fam = self.families.get(family)?;
        let style = |b: bool, i: bool| fam.faces.iter().copied()
            .filter(|&f| self.faces[f].info.bold == b && self.faces[f].info.italic == i)
            .min_by_key(|&f| {
                let info = &self.faces[f].info;
                let target = if b { sfnt_names::WEIGHT_BOLD_FACE } else { sfnt_names::WEIGHT_REGULAR };
                (info.width.abs_diff(sfnt_names::WIDTH_NORMAL), info.weight.abs_diff(target))
            });
        style(bold, italic).or_else(|| style(!bold, italic)).or_else(|| style(bold, !italic))
            .or_else(|| fam.faces.first().copied())
    }

    /// The styles family `family` has faces of, each once, as `(bold,
    /// italic)`: regular, italic, bold, bold italic, those it has (round
    /// nine D1: `GpiQueryFonts` lists each).
    pub fn styles(&self, family: usize) -> Vec<(bool, bool)> {
        let Some(fam) = self.families.get(family) else { return Vec::new() };
        [(false, false), (false, true), (true, false), (true, true)].into_iter()
            .filter(|&(b, i)| fam.faces.iter().any(|&f| self.faces[f].info.bold == b && self.faces[f].info.italic == i))
            .collect()
    }

    /// Whether face `id`'s file was read and parsed already.
    pub fn is_read(&self, id: usize) -> bool {
        self.faces.get(id).is_some_and(|f| f.loaded.get().is_some_and(Option::is_some))
    }

    /// Face `id` parsed, its file read whole the first time (`None` when
    /// it cannot be read, is too large, or no longer parses).
    pub fn face(&'static self, id: usize) -> Option<&'static Face> {
        let f = self.faces.get(id)?;
        f.loaded.get_or_init(|| load(&f.path, f.info.index)).as_ref()
    }
}

/// Face `index` of the file at `path`, read whole and kept for the
/// process's life (faces are `'static`, as the embedded ones are).
/// The file is opened once and read no further than the size it had then
/// (code review of group D: a file grown or swapped since, or a link to a
/// device, was read without bound); the budget taken for a file that does
/// not load is given back.
fn load(path: &Path, index: u32) -> Option<Face> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let len = meta.len();
    if !meta.is_file() || len > MAX_FILE { return None; }
    if LOADED_BYTES.fetch_add(len, Ordering::Relaxed).saturating_add(len) > MAX_LOADED {
        LOADED_BYTES.fetch_sub(len, Ordering::Relaxed);
        log::warn!("[fonts] {}: past the {} MB of host fonts read; not drawn", path.display(), MAX_LOADED >> 20);
        return None;
    }
    let mut data = Vec::new();
    let read = file.take(len.saturating_add(1)).read_to_end(&mut data).is_ok() && data.len() as u64 == len;
    let face = read.then(|| Face::from_index(Box::leak(data.into_boxed_slice()), index)).flatten();
    if face.is_none() { LOADED_BYTES.fetch_sub(len, Ordering::Relaxed); }
    face
}

/// Up to `len` bytes at `at` (fewer at the end, none on an error).
fn read_at(file: &std::fs::File, at: u64, len: usize) -> Vec<u8> {
    use std::os::unix::fs::FileExt;
    let mut buf = vec![0u8; len];
    let mut got = 0;
    while got < len {
        match file.read_at(&mut buf[got..], at.saturating_add(got as u64)) {
            Ok(0) | Err(_) => break,
            Ok(n) => got += n,
        }
    }
    buf.truncate(got);
    buf
}

/// The font files under `dir`, `depth` deep, at most [`MAX_ENTRIES`]
/// entries looked at in all (links followed, the depth bounding loops).
fn walk(dir: &Path, depth: usize, seen: &mut usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH { return; }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        *seen += 1;
        if *seen > MAX_ENTRIES { return; }
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if meta.is_dir() {
            walk(&path, depth + 1, seen, out);
        } else if meta.is_file() && meta.len() <= MAX_FILE
            && path.extension().and_then(|e| e.to_str())
                .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e))) {
            out.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// IBM Plex Mono with its family renamed (same length, so its `name`
    /// table stays whole): a host font the embedded faces do not have.
    pub(crate) fn renamed_plex(to: &str) -> Vec<u8> {
        assert_eq!(to.len(), "IBM Plex Mono".len());
        let mut data = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/vendor/ibm-plex/IBMPlexMono-Regular.ttf")).to_vec();
        for (from, to) in [("IBM Plex Mono".as_bytes().to_vec(), to.as_bytes().to_vec()),
                           ("IBM Plex Mono".encode_utf16().flat_map(u16::to_be_bytes).collect(),
                            to.encode_utf16().flat_map(u16::to_be_bytes).collect())] {
            let mut i = 0;
            while i + from.len() <= data.len() {
                if data[i..i + from.len()] == from[..] { data[i..i + from.len()].copy_from_slice(&to); i += from.len(); } else { i += 1; }
            }
        }
        data
    }

    #[test]
    fn directories_follow_the_variables() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |n: &str| {
            pairs.iter().find(|(k, _)| *k == n).map(|(_, v)| std::ffi::OsString::from(v))
        };
        assert!(directories(&env(&[(HOST_FONTS_ENV, "off"), ("HOME", "/h")])).is_empty());
        assert_eq!(directories(&env(&[(HOST_FONT_DIRS_ENV, "/a:rel:/b")])), [PathBuf::from("/a"), PathBuf::from("/b")]);
        assert_eq!(directories(&env(&[("HOME", "/h")])),
                   ["/h/.local/share/fonts", "/h/.fonts", "/usr/share/fonts", "/usr/local/share/fonts"].map(PathBuf::from));
        assert_eq!(directories(&env(&[("HOME", "/h"), ("XDG_DATA_HOME", "/d")]))[0], PathBuf::from("/d/fonts"));
    }

    #[test]
    fn a_directory_s_fonts_are_indexed_and_drawn() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/test.TTF"), renamed_plex("WRP Test Mono")).unwrap();
        std::fs::write(dir.path().join("junk.ttf"), b"not a font").unwrap();
        std::fs::write(dir.path().join("readme.txt"), b"x").unwrap();
        let index = Box::leak(Box::new(Index::of(&[dir.path().to_path_buf()])));
        assert_eq!(index.families().len(), 1, "the junk file left out");
        let fam = index.family("wrp test mono").expect("found, case ignored");
        assert!(index.families()[fam].fixed);
        let face = index.face_of(fam, true, false).expect("its one face for a bold request");
        let f = index.face(face).expect("read and parsed");
        assert_ne!(f.glyph_id('A').0, 0);
        assert!(index.family("IBM Plex Mono").is_none());
    }

    #[test]
    fn styles_are_matched_nearest_first() {
        let info = |bold, italic, weight, width| FaceInfo { index: 0, family: "F".into(), bold, italic, fixed: false, weight, width };
        // In path order, as a typographic family's files sort: Black and
        // Condensed before the regular faces.
        let faces = [(true, false, 900, 5), (false, false, 400, 3), (false, false, 400, 5), (true, false, 700, 5),
                     (false, true, 400, 5)]
            .map(|(b, i, w, wd)| HostFace { path: PathBuf::new(), info: info(b, i, w, wd), loaded: OnceLock::new() });
        let index = Index { faces: faces.into(), families: vec![HostFamily { name: "F".into(), fixed: false, faces: vec![0, 1, 2, 3, 4] }] };
        assert_eq!(index.face_of(0, true, true), Some(4), "bold italic: the italic (same slant)");
        assert_eq!(index.face_of(0, true, false), Some(3), "the 700 bold, not the Black");
        assert_eq!(index.face_of(0, false, false), Some(2), "the normal width, not the Condensed");
        assert_eq!(index.face_of(1, false, false), None);
    }
}
