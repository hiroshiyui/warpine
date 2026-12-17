// SPDX-License-Identifier: GPL-3.0-or-later
//! fontconfig's configuration files, read for the font directories they
//! name (round nine D1, ADR-0205 addendum): `<dir>` and `<include>`
//! elements only, as fontconfig's `fonts-conf(5)` documents them, and
//! nothing else of the file (no `<match>`, `<alias>` or `<selectfont>`).
//! A file is a bounded XML subset: elements, attributes, comments,
//! processing instructions, a DOCTYPE and the five predefined entities;
//! anything else ends the file's reading where it stands, keeping what
//! was found before it. Fuzzed as `fontconfig_conf`.

use std::path::{Path, PathBuf};

/// The largest configuration file read.
pub const MAX_FILE: u64 = 256 * 1024;
/// The most files read through `<include>`s, and how deep they nest.
pub const MAX_FILES: usize = 128;
pub const MAX_DEPTH: usize = 8;
/// The most directories kept, and the longest element text.
pub const MAX_DIRS: usize = 64;
const MAX_TEXT: usize = 4096;

/// What a `prefix` attribute makes a relative path relative to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prefix {
    /// No prefix: `~` is the home directory; else an `<include>` is
    /// relative to the file's directory, and a `<dir>` to the current one
    /// as fontconfig takes it (it warns), which means nothing here, so
    /// such a `<dir>` is left out.
    None,
    /// `prefix="xdg"`: `XDG_DATA_HOME` for `<dir>`, `XDG_CONFIG_HOME` for
    /// `<include>`.
    Xdg,
    /// `prefix="relative"`: the configuration file's directory.
    Relative,
    /// `prefix="default"` or `"cwd"`: as no prefix (fontconfig's default).
    Default,
}

/// Whether a configured font directory is one Warpine may read: absolute,
/// without `..`, not `/`, not the home directory or one holding it, and
/// not in the kernel's or the session's trees. Each becomes a read grant
/// of the sandbox (`sandbox::policy`), so a configuration naming too much
/// does not open it all.
pub fn acceptable_dir(dir: &Path, home: Option<&Path>) -> bool {
    use std::path::Component;
    if !dir.is_absolute() || dir.components().any(|c| matches!(c, Component::ParentDir)) { return false; }
    if dir.components().filter(|c| matches!(c, Component::Normal(_))).count() == 0 { return false; }
    if home.is_some_and(|h| h.starts_with(dir)) { return false; }
    !["/proc", "/sys", "/dev", "/run", "/etc"].iter().any(|t| dir.starts_with(t))
}

/// One element the reader keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Dir { path: String, prefix: Prefix },
    Include { path: String, prefix: Prefix, ignore_missing: bool },
}

/// The `<dir>` and `<include>` elements of a configuration file's text,
/// in order (at most [`MAX_DIRS`] + [`MAX_FILES`] of them).
pub fn parse(text: &[u8]) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() && out.len() < MAX_DIRS + MAX_FILES {
        let Some(lt) = text[at..].iter().position(|&b| b == b'<') else { break };
        at += lt;
        let rest = &text[at..];
        if rest.starts_with(b"<!--") {
            match find(rest, b"-->") { Some(end) => { at += end + 3; continue } None => break }
        }
        if rest.starts_with(b"<?") || rest.starts_with(b"<!") {
            match rest.iter().position(|&b| b == b'>') { Some(end) => { at += end + 1; continue } None => break }
        }
        let Some(gt) = rest.iter().position(|&b| b == b'>') else { break };
        let tag = &rest[1..gt];
        at += gt + 1;
        if tag.first() == Some(&b'/') || tag.last() == Some(&b'/') { continue; }
        let (name, attrs) = split_name(tag);
        let kind = match name {
            b"dir" => 0,
            b"include" => 1,
            _ => continue,
        };
        // The element's text up to its end tag.
        let close: &[u8] = if kind == 0 { b"</dir>" } else { b"</include>" };
        let Some(end) = find(&text[at..], close) else { break };
        let body = &text[at..at + end];
        at += end + close.len();
        let Some(path) = unescape(trim(body)) else { continue };
        if path.is_empty() { continue; }
        let prefix = match attr(attrs, b"prefix").as_deref() {
            Some(b"xdg") => Prefix::Xdg,
            Some(b"relative") => Prefix::Relative,
            Some(b"default") | Some(b"cwd") => Prefix::Default,
            _ => Prefix::None,
        };
        out.push(if kind == 0 {
            Entry::Dir { path, prefix }
        } else {
            let ignore_missing = attr(attrs, b"ignore_missing").as_deref() == Some(b"yes");
            Entry::Include { path, prefix, ignore_missing }
        });
    }
    out
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn trim(b: &[u8]) -> &[u8] {
    let start = b.iter().position(|c| !c.is_ascii_whitespace()).unwrap_or(b.len());
    let end = b.iter().rposition(|c| !c.is_ascii_whitespace()).map_or(start, |e| e + 1);
    &b[start..end]
}

/// A start tag's name and the rest (its attributes).
fn split_name(tag: &[u8]) -> (&[u8], &[u8]) {
    let n = tag.iter().position(|c| c.is_ascii_whitespace()).unwrap_or(tag.len());
    (&tag[..n], &tag[n..])
}

/// Attribute `name`'s value in `attrs` (`name="v"` or `name='v'`).
fn attr(attrs: &[u8], name: &[u8]) -> Option<Vec<u8>> {
    let mut at = 0;
    while at < attrs.len() {
        while at < attrs.len() && attrs[at].is_ascii_whitespace() { at += 1; }
        let key_end = at + attrs[at..].iter().position(|&c| c == b'=' || c.is_ascii_whitespace()).unwrap_or(attrs.len() - at);
        let key = &attrs[at..key_end];
        at = key_end;
        while at < attrs.len() && attrs[at].is_ascii_whitespace() { at += 1; }
        if attrs.get(at) != Some(&b'=') { return None; }
        at += 1;
        while at < attrs.len() && attrs[at].is_ascii_whitespace() { at += 1; }
        let quote = *attrs.get(at)?;
        if quote != b'"' && quote != b'\'' { return None; }
        let len = attrs[at + 1..].iter().position(|&c| c == quote)?;
        let value = &attrs[at + 1..at + 1 + len];
        at += len + 2;
        if key == name { return unescape(value).map(String::into_bytes); }
    }
    None
}

/// Text with the five predefined entities and numeric references decoded;
/// `None` past [`MAX_TEXT`], for an unknown entity or text not UTF-8.
fn unescape(b: &[u8]) -> Option<String> {
    if b.len() > MAX_TEXT { return None; }
    let s = std::str::from_utf8(b).ok()?;
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let semi = after.find(';').filter(|&n| n <= 8)?;
        let entity = &after[..semi];
        let c = match entity {
            "amp" => '&', "lt" => '<', "gt" => '>', "quot" => '"', "apos" => '\'',
            _ => {
                let code = if let Some(hex) = entity.strip_prefix("#x") { u32::from_str_radix(hex, 16).ok()? }
                           else { entity.strip_prefix('#')?.parse().ok()? };
                char::from_u32(code)?
            }
        };
        out.push(c);
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    // A path holds no NUL.
    (!out.contains('\0')).then_some(out)
}

/// Where the reader finds the user's directories.
pub struct Homes {
    pub home: Option<PathBuf>,
    pub data_home: Option<PathBuf>,
    pub config_home: Option<PathBuf>,
}

/// Entry path `path` with `prefix` made absolute for a file in `base`
/// (`config` for an include, so `xdg` means the configuration home);
/// `None` when it cannot be.
pub fn resolve(path: &str, prefix: Prefix, base: &Path, homes: &Homes, config: bool) -> Option<PathBuf> {
    if let Some(rest) = path.strip_prefix('~') {
        let home = homes.home.as_ref()?;
        return Some(home.join(rest.trim_start_matches('/')));
    }
    let p = Path::new(path);
    if p.is_absolute() { return Some(p.to_path_buf()); }
    let root = match prefix {
        Prefix::Xdg => if config { homes.config_home.clone()? } else { homes.data_home.clone()? },
        Prefix::Relative => base.to_path_buf(),
        // fontconfig: an include relative to the file, a directory to the
        // current directory (none here).
        Prefix::None | Prefix::Default => if config { base.to_path_buf() } else { return None },
    };
    Some(root.join(p))
}

/// The font directories the configuration rooted at `root` names, reading
/// files through `read` (a file's bytes, at most [`MAX_FILE`], `None` when
/// it is missing) and a directory's `.conf` files through `list` (sorted).
pub fn directories(root: &Path, homes: &Homes, read: &dyn Fn(&Path) -> Option<Vec<u8>>,
                   list: &dyn Fn(&Path) -> Option<Vec<PathBuf>>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut files = 0usize;
    let mut seen = Vec::new();
    walk(root, homes, read, list, 0, &mut files, &mut seen, &mut dirs);
    dirs
}

#[allow(clippy::too_many_arguments)]
fn walk(file: &Path, homes: &Homes, read: &dyn Fn(&Path) -> Option<Vec<u8>>, list: &dyn Fn(&Path) -> Option<Vec<PathBuf>>,
        depth: usize, files: &mut usize, seen: &mut Vec<PathBuf>, dirs: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || *files >= MAX_FILES || seen.iter().any(|s| s == file) { return; }
    *files += 1;
    seen.push(file.to_path_buf());
    let Some(text) = read(file) else { return };
    let base = file.parent().unwrap_or(Path::new("/")).to_path_buf();
    for entry in parse(&text) {
        match entry {
            Entry::Dir { path, prefix } => {
                if dirs.len() >= MAX_DIRS { continue; }
                if let Some(d) = resolve(&path, prefix, &base, homes, false) && !dirs.contains(&d) { dirs.push(d); }
            }
            Entry::Include { path, prefix, .. } => {
                let Some(target) = resolve(&path, prefix, &base, homes, true) else { continue };
                match list(&target) {
                    Some(confs) => for c in confs { walk(&c, homes, read, list, depth + 1, files, seen, dirs); },
                    None => walk(&target, homes, read, list, depth + 1, files, seen, dirs),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn homes() -> Homes {
        Homes { home: Some("/home/u".into()), data_home: Some("/home/u/.local/share".into()),
                config_home: Some("/home/u/.config".into()) }
    }

    #[test]
    fn dir_and_include_elements_are_read_with_their_prefixes() {
        let text = br#"<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<fontconfig>
  <!-- <dir>/commented/out</dir> -->
  <dir>/usr/share/fonts</dir>
  <dir prefix="xdg">fonts</dir>
  <dir> ~/.fonts </dir>
  <dir>/a&amp;b</dir>
  <include ignore_missing="yes">conf.d</include>
  <include prefix='xdg' ignore_missing="yes">fontconfig/fonts.conf</include>
  <match><edit name="dir"><string>/not/a/dir</string></edit></match>
  <cachedir>/var/cache/fontconfig</cachedir>
  <dir/>
</fontconfig>"#;
        assert_eq!(parse(text), [
            Entry::Dir { path: "/usr/share/fonts".into(), prefix: Prefix::None },
            Entry::Dir { path: "fonts".into(), prefix: Prefix::Xdg },
            Entry::Dir { path: "~/.fonts".into(), prefix: Prefix::None },
            Entry::Dir { path: "/a&b".into(), prefix: Prefix::None },
            Entry::Include { path: "conf.d".into(), prefix: Prefix::None, ignore_missing: true },
            Entry::Include { path: "fontconfig/fonts.conf".into(), prefix: Prefix::Xdg, ignore_missing: true },
        ]);
    }

    #[test]
    fn broken_text_keeps_what_came_before_it() {
        assert_eq!(parse(b"<dir>/one</dir><dir>/two"), [Entry::Dir { path: "/one".into(), prefix: Prefix::None }]);
        assert!(parse(b"<dir>/bad&entity;</dir>").is_empty());
        assert!(parse(b"<dir>\xFF</dir>").is_empty(), "not UTF-8");
        assert!(parse(b"<dir>/a&#0;b</dir>").is_empty(), "a NUL");
        assert!(parse(b"<!-- never closed <dir>/x</dir>").is_empty());
        assert!(parse(&[b'<'; 10000]).is_empty());
    }

    #[test]
    fn paths_resolve_against_home_xdg_and_the_file() {
        let h = homes();
        let base = Path::new("/etc/fonts");
        assert_eq!(resolve("~/.fonts", Prefix::None, base, &h, false), Some("/home/u/.fonts".into()));
        assert_eq!(resolve("fonts", Prefix::Xdg, base, &h, false), Some("/home/u/.local/share/fonts".into()));
        assert_eq!(resolve("fontconfig/fonts.conf", Prefix::Xdg, base, &h, true), Some("/home/u/.config/fontconfig/fonts.conf".into()));
        assert_eq!(resolve("conf.d", Prefix::None, base, &h, true), Some("/etc/fonts/conf.d".into()));
        assert_eq!(resolve("/opt/f", Prefix::Xdg, base, &h, false), Some("/opt/f".into()));
        let none = Homes { home: None, data_home: None, config_home: None };
        assert_eq!(resolve("~/x", Prefix::None, base, &none, false), None);
        assert_eq!(resolve("fonts", Prefix::Relative, base, &h, false), Some("/etc/fonts/fonts".into()));
        assert_eq!(resolve("fonts", Prefix::None, base, &h, false), None, "a directory relative to no current one");
        assert_eq!(resolve("fonts", Prefix::Default, base, &h, false), None);
    }

    #[test]
    fn directories_too_wide_to_grant_are_refused() {
        let home = Path::new("/home/u");
        for ok in ["/usr/share/fonts", "/opt/fonts", "/home/u/.fonts", "/home/u/.local/share/fonts"] {
            assert!(acceptable_dir(Path::new(ok), Some(home)), "{ok}");
        }
        for bad in ["/", "/home", "/home/u", "/proc/self", "/sys", "/dev/shm", "/run/user/1000", "/etc",
                    "/usr/../home/u", "fonts"] {
            assert!(!acceptable_dir(Path::new(bad), Some(home)), "{bad}");
        }
    }

    #[test]
    fn includes_are_followed_once_within_their_bounds() {
        let files: HashMap<PathBuf, Vec<u8>> = [
            ("/etc/fonts/fonts.conf", &b"<dir>/usr/share/fonts</dir><include>conf.d</include><include>fonts.conf</include>"[..]),
            ("/etc/fonts/conf.d/10-a.conf", b"<dir>/opt/a</dir><include prefix=\"xdg\">fontconfig/fonts.conf</include>"),
            ("/etc/fonts/conf.d/20-b.conf", b"<dir>/opt/a</dir><dir>/opt/b</dir><include>/etc/fonts/fonts.conf</include>"),
            ("/home/u/.config/fontconfig/fonts.conf", b"<dir prefix=\"xdg\">fonts</dir>"),
        ].into_iter().map(|(p, t)| (PathBuf::from(p), t.to_vec())).collect();
        let read = |p: &Path| files.get(p).cloned();
        let list = |p: &Path| (p == Path::new("/etc/fonts/conf.d"))
            .then(|| vec![PathBuf::from("/etc/fonts/conf.d/10-a.conf"), PathBuf::from("/etc/fonts/conf.d/20-b.conf")]);
        let dirs = directories(Path::new("/etc/fonts/fonts.conf"), &homes(), &read, &list);
        let want: Vec<PathBuf> = ["/usr/share/fonts", "/opt/a", "/home/u/.local/share/fonts", "/opt/b"].map(PathBuf::from).into();
        assert_eq!(dirs, want, "in order, each once, the loops followed once");
        // A self-including chain stops at the depth bound, not the stack.
        let deep = |p: &Path| Some(format!("<dir>{}</dir><include>{}x</include>", p.display(), p.display()).into_bytes());
        let none = |_: &Path| None;
        let dirs = directories(Path::new("/c"), &homes(), &deep, &none);
        assert_eq!(dirs.len(), MAX_DEPTH + 1);
    }
}
