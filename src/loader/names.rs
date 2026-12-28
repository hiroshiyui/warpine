// SPDX-License-Identifier: GPL-3.0-or-later
//
// The rules of file names (ADR-0247 decision 4): how long a name and a path
// may be, what a new name may hold, how wildcards match and edit a name
// (`DosEditName`'s page of the Control Program Reference), and the stand-in
// under which a program sees a host name that it cannot write.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use super::codepage::{cp_encode, cp_encode_counted};
use super::constants::MAX_PATH_BYTES;
use super::vfs::{DriveManager, Os2Error, VfsResult};

/// The longest name, in bytes of the program's codepage (HPFS).
const MAX_NAME_BYTES: usize = 254;
/// The longest name the host stores (`NAME_MAX`), in UTF-8.
const MAX_HOST_NAME_BYTES: usize = 255;

/// Devices OS/2 has and Warpine does not; the others are
/// [`DriveManager::check_device_name`]'s.
const DEVICES_NOT_HERE: [&str; 9] = ["PRN", "AUX", "COM1", "COM2", "COM3", "COM4", "LPT1", "LPT2", "LPT3"];

/// What no name can hold, as a path or a pattern means something else by it.
fn is_forbidden(c: char) -> bool {
    c.is_ascii_control() || matches!(c, '*' | '?' | '<' | '>' | '|' | '"' | ':' | '\\' | '/')
}

/// Whether some part of `path` (`/` between parts) holds what no name can.
pub fn has_forbidden(path: &str) -> bool {
    path.split('/').any(|part| part.chars().any(is_forbidden))
}

/// `ERROR_FILENAME_EXCED_RANGE` when `full` (`X:\DIR\FILE`) or a part of it
/// is longer than a path or a name can be in codepage `cp`.
pub fn check_length(full: &str, cp: u32) -> VfsResult<()> {
    // No codepage makes a character longer than UTF-8 does by more than
    // nothing: most paths need no second look.
    if full.len() < MAX_PATH_BYTES && full.len() <= MAX_NAME_BYTES { return Ok(()); }
    let too_long = |part: &str| part.len() > MAX_HOST_NAME_BYTES || cp_encode(part, cp).len() > MAX_NAME_BYTES;
    if cp_encode(full, cp).len() >= MAX_PATH_BYTES || full.split('\\').any(too_long) { return Err(Os2Error::FILENAME_EXCED_RANGE); }
    Ok(())
}

/// `name` without the dots and spaces at its end, which no name has.
pub fn without_end(name: &str) -> &str { name.trim_end_matches(['.', ' ']) }

/// The name an entry made as `name` gets, or why it cannot be made: a
/// device has a name already, so it is refused as an entry that exists is.
pub fn new_name(name: &str) -> VfsResult<&str> {
    let name = without_end(name);
    if name.is_empty() || name.chars().any(is_forbidden) { return Err(Os2Error::INVALID_NAME); }
    let device = DriveManager::check_device_name(name).is_some() || DEVICES_NOT_HERE.iter().any(|d| d.eq_ignore_ascii_case(name));
    if device { Err(Os2Error::ACCESS_DENIED) } else { Ok(name) }
}

// ── Wildcards ──

/// Whether `name` matches `pattern`, case ignored: `*` any run of
/// characters, dots too; `?` one character, but none where it would match a
/// dot or the end. A name without a dot counts as one with a dot at its end,
/// so `*.*` matches every name.
pub fn wildcard_match(pattern: &str, name: &str) -> bool {
    let fold = |s: &str| s.chars().flat_map(char::to_lowercase).collect::<Vec<char>>();
    let (pattern, mut name) = (fold(pattern), fold(name));
    if matches(&pattern, &name) { return true; }
    if name.contains(&'.') { return false; }
    name.push('.');
    matches(&pattern, &name)
}

fn matches(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    // The last `*`, and the name's first character after what it took.
    let mut star: Option<(usize, usize)> = None;
    loop {
        match (pattern.get(p), name.get(n)) {
            (None, None) => return true,
            (Some('*'), _) => { star = Some((p, n)); p += 1; continue; }
            (Some('?'), None | Some('.')) => { p += 1; continue; }
            (Some('?'), Some(_)) => { p += 1; n += 1; continue; }
            (Some(a), Some(b)) if a == b => { p += 1; n += 1; continue; }
            _ => {}
        }
        // The last `*` takes one character more.
        match star {
            Some((at, taken)) if taken < name.len() => {
                star = Some((at, taken + 1));
                p = at + 1;
                n = taken + 1;
            }
            _ => return false,
        }
    }
}

/// `source` changed as `edit` says (`DosEditName`): `*` copies up to the
/// character that follows it in `edit`, or all that is left; `?` copies one
/// character, but none at a dot or the end; a dot goes to the source's dot
/// of the same count; any other character stands for one of the source's.
pub fn edit_name(source: &str, edit: &str) -> String {
    let source: Vec<char> = source.chars().collect();
    let edit: Vec<char> = edit.chars().collect();
    let same = |a: char, b: char| a.to_lowercase().eq(b.to_lowercase());
    let (mut out, mut at, mut dots) = (String::new(), 0, 0);
    for (i, &c) in edit.iter().enumerate() {
        let here = source.get(at).copied();
        match c {
            '*' => {
                let until = edit.get(i + 1).filter(|c| !matches!(c, '*' | '?'));
                while let Some(&s) = source.get(at).filter(|&&s| !until.is_some_and(|&u| same(s, u))) {
                    out.push(s);
                    at += 1;
                }
            }
            '?' => if let Some(s) = here.filter(|&s| s != '.') { out.push(s); at += 1; },
            '.' => {
                out.push('.');
                dots += 1;
                at = source.iter().enumerate().filter(|&(_, &s)| s == '.').nth(dots - 1).map_or(source.len(), |(i, _)| i + 1);
            }
            _ => { out.push(c); if here.is_some_and(|s| s != '.') { at += 1; } }
        }
    }
    out
}

// ── Stand-ins ──

/// What marks a stand-in, before its four characters.
const MARK: char = '~';
const MARK_LEN: usize = 4;
/// What stands for a character that cannot be written.
const BLANK: char = '_';
/// The characters of a mark: no I, L, O and U, which are read as others.
const MARK_CHARS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// The longest extension a stand-in keeps apart; a longer one is part of
/// the name.
const MAX_EXTENSION: usize = 16;

/// The mark of host name `raw`: 20 bits of its bytes' FNV-1a hash. Programs
/// keep such names in their files, so it never changes.
fn mark(raw: &[u8]) -> String {
    let hash = raw.iter().fold(0xCBF2_9CE4_8422_2325_u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3));
    let bits = hash ^ hash >> 20 ^ hash >> 40;
    (0..MARK_LEN).rev().map(|i| char::from(MARK_CHARS[(bits >> (5 * i)) as usize & 31])).collect()
}

/// The characters of host name `raw`, `None` for each byte that is no UTF-8.
fn characters(raw: &OsStr) -> Vec<Option<char>> {
    let mut out = Vec::new();
    for chunk in raw.as_bytes().utf8_chunks() {
        out.extend(chunk.valid().chars().map(Some));
        out.extend(chunk.invalid().iter().map(|_| None));
    }
    out
}

/// Where the extension of `name` begins (its dot), if it has one.
fn extension(name: &[Option<char>]) -> usize {
    let dot = name.iter().rposition(|&c| c == Some('.')).filter(|&at| at > 0 && name.len() - at <= MAX_EXTENSION);
    dot.unwrap_or(name.len())
}

/// Host name `raw` as a program in codepage `cp` sees it: itself, or a
/// stand-in when the program could not write it.
pub fn shown(raw: &OsStr, cp: u32) -> Cow<'_, str> {
    if let Some(name) = raw.to_str() && can_write(name, cp) { return Cow::Borrowed(name); }
    let name = characters(raw);
    let blanked = |part: &[Option<char>]| part.iter().map(|&c| c.filter(|&c| !is_forbidden(c) && in_codepage(c, cp)).unwrap_or(BLANK)).collect::<String>();
    let (base, end) = name.split_at(extension(&name));
    let (mut base, end) = (blanked(base), format!("{MARK}{}{}", mark(raw.as_bytes()), blanked(end)));
    while cp_encode(&base, cp).len() + cp_encode(&end, cp).len() > MAX_NAME_BYTES && base.pop().is_some() {}
    Cow::Owned(base + &end)
}

fn in_codepage(c: char, cp: u32) -> bool { c.is_ascii() || cp_encode_counted(c.encode_utf8(&mut [0; 4]), cp).1 == 0 }

/// Whether a program in codepage `cp` can name an entry `name`.
fn can_write(name: &str, cp: u32) -> bool {
    (name.is_ascii() || name.chars().all(|c| in_codepage(c, cp))) && !name.chars().any(is_forbidden)
        && (name.len() <= MAX_NAME_BYTES || cp_encode(name, cp).len() <= MAX_NAME_BYTES)
        && DriveManager::check_device_name(name).is_none()
}

/// Whether `name` has the form of a stand-in.
pub fn is_stand_in(name: &str) -> bool { split_stand_in(name).is_some() }

/// The parts of stand-in `name`: before the mark, the mark, the extension.
fn split_stand_in(name: &str) -> Option<(&str, &str, &str)> {
    let (base, rest) = name.rsplit_once(MARK)?;
    let (mark, end) = rest.split_at_checked(MARK_LEN)?;
    (mark.is_ascii() && (end.is_empty() || end.starts_with('.'))).then_some((base, mark, end))
}

/// Whether some program could need a stand-in for `raw`: the others are
/// opened by their own names alone.
pub fn may_need_stand_in(raw: &OsStr) -> bool {
    raw.to_str().is_none_or(|name| !name.is_ascii() || !can_write(name, super::codepage::CP_UTF8))
}

/// Whether `name` is a stand-in for host name `raw`, whichever codepage the
/// program had that saw it.
pub fn stands_for(name: &str, raw: &OsStr) -> bool {
    let Some((base, its_mark, end)) = split_stand_in(name) else { return false };
    if !may_need_stand_in(raw) || !its_mark.eq_ignore_ascii_case(&mark(raw.as_bytes())) { return false; }
    let real = characters(raw);
    let (real_base, real_end) = real.split_at(extension(&real));
    let like = |part: &str, real: &[Option<char>]| part.chars().zip(real).all(|(a, &b)| a == BLANK || b.is_some_and(|b| a.eq_ignore_ascii_case(&b)));
    let (count, whole) = (base.chars().count(), real_base.len());
    // Only a name too long is shown cut.
    (count == whole || (count < whole && name.len() + 4 > MAX_NAME_BYTES)) && end.chars().count() == real_end.len()
        && like(base, real_base) && like(end, real_end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::codepage::CP_UTF8;

    #[test]
    fn names_and_paths_have_their_longest() {
        let name = |n: usize| format!("C:\\{}", "x".repeat(n));
        assert_eq!(check_length(&name(254), 437), Ok(()));
        assert_eq!(check_length(&name(255), 437), Err(Os2Error::FILENAME_EXCED_RANGE));
        // 259 bytes and the end.
        let path = |n: usize| format!("C:\\{}\\{}", "d".repeat(200), "x".repeat(n - 204));
        assert_eq!(check_length(&path(259), 437), Ok(()));
        assert_eq!(check_length(&path(260), 437), Err(Os2Error::FILENAME_EXCED_RANGE));
        // In the program's bytes, but no longer than the host stores.
        let umlauts = |n: usize| format!("C:\\{}", "ü".repeat(n));
        assert_eq!(check_length(&umlauts(127), 850), Ok(()));
        assert_eq!(check_length(&umlauts(127), CP_UTF8), Ok(()));
        for cp in [850, CP_UTF8] { assert_eq!(check_length(&umlauts(128), cp), Err(Os2Error::FILENAME_EXCED_RANGE)); }
    }

    #[test]
    fn a_new_name_holds_what_a_name_can() {
        assert_eq!(new_name("Read me.txt"), Ok("Read me.txt"));
        assert_eq!(new_name("end. . "), Ok("end"));
        assert_eq!(new_name(".profile"), Ok(".profile"));
        for bad in ["a*b", "a?", "<", "a|b", "\"q\"", "a:b", "a\\b", "a\x07", "...", " "] {
            assert_eq!(new_name(bad), Err(Os2Error::INVALID_NAME), "{bad:?}");
        }
        for device in ["NUL", "con", "Clock$", "kbd$", "SCREEN$", "prn", "AUX", "com1", "LPT3", "nul.txt", "PRN. "] {
            assert_eq!(new_name(device), Err(Os2Error::ACCESS_DENIED), "{device}");
        }
        // Devices Warpine has not take no more than their name.
        for free in ["COM5", "aux.c", "LPT", "conx"] { assert_eq!(new_name(free), Ok(free)); }
    }

    #[test]
    fn wildcards_match_as_the_reference_says() {
        for (pattern, name) in [("*", "a"), ("*.*", "Makefile"), ("*.*", ".x"), ("foo.", "FOO"), ("foo.*", "foo"), ("fo?", "fo"), ("????.txt", "a.TXT"),
                                ("a?.b", "a.b"), ("*b*d", "abcd"), ("*.tar.gz", "x.tar.gz"), ("ä*", "Äpfel"), ("*a*b", "aabab"), ("a???", "ab"), ("*?", "a")] {
            assert!(wildcard_match(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [("", "a"), ("a", "ab"), ("?", "ab"), ("*.txt", "txt"), ("foo.", "foo.x"), ("a?b", "a.b"), ("*a", "ab"), ("*.b.", "a.b")] {
            assert!(!wildcard_match(pattern, name), "{pattern} {name}");
        }
        // As long for a pattern made to be slow.
        assert!(!wildcard_match(&"*a".repeat(100), &format!("{}b", "a".repeat(200))));
    }

    /// Every pattern of up to six signs on every name of up to five answers
    /// as the plain recursive rule does.
    #[test]
    fn the_matcher_answers_as_the_plain_rule() {
        fn plain(pattern: &[char], name: &[char]) -> bool {
            match (pattern.split_first(), name.split_first()) {
                (None, _) => name.is_empty(),
                (Some(('*', rest)), _) => (0..=name.len()).any(|n| plain(rest, &name[n..])),
                (Some(('?', rest)), None | Some(('.', _))) => plain(rest, name),
                (Some((p, rest)), Some((n, left))) => (*p == '?' || p == n) && plain(rest, left),
                (Some(_), None) => false,
            }
        }
        fn words(signs: &[char], longest: usize) -> Vec<Vec<char>> {
            let mut all = vec![vec![]];
            let mut from = 0;
            for _ in 0..longest {
                let end = all.len();
                for i in from..end { for &c in signs { all.push([all[i].as_slice(), &[c]].concat()); } }
                from = end;
            }
            all
        }
        let names = words(&['a', 'b', '.'], 5);
        for pattern in words(&['a', '.', '*', '?'], 6) {
            for name in &names { assert_eq!(matches(&pattern, name), plain(&pattern, name), "{pattern:?} {name:?}"); }
        }
    }

    #[test]
    fn a_name_is_edited_as_the_reference_says() {
        for (source, edit, want) in [
            ("foo.bar", "*.baz", "foo.baz"), ("file.txt", "*E.TMP", "filE.TMP"), ("file.txt", "*.*", "file.txt"), ("a.b.c", "*.*", "a.b.c"),
            ("a.b.c", "*.x", "a.x"), ("abc.txt", "?x*", "axc.txt"), ("ab.txt", "????.t?", "ab.tx"), ("name", "*.bak", "name.bak"),
            ("name.old", "new", "new"), ("a.b", "*", "a.b"), ("a.b.c", "x.y.?", "x.y.c"), ("Read.Me", "*m*", "Read.me"),
            ("anything.c", "output.o", "output.o"), ("日本語.txt", "?x*.*", "日x語.txt"),
        ] {
            assert_eq!(edit_name(source, edit), want, "{source} {edit}");
        }
    }

    #[test]
    fn a_name_the_program_cannot_write_has_a_stand_in() {
        let name = OsStr::new("報告2026.TXT");
        let seen = shown(name, 437).into_owned();
        assert_eq!(seen, format!("__2026~{}.TXT", mark(name.as_bytes())));
        assert_eq!(seen, "__2026~Z17S.TXT", "programs keep it: never another");
        for cp in [932, 950, CP_UTF8] { assert_eq!(shown(name, cp), "報告2026.TXT"); }
        assert!(stands_for(&seen, name) && stands_for(&seen.to_lowercase(), name));
        assert!(!stands_for(&seen, OsStr::new("報告2027.TXT")));
        // The part a codepage has stays, and any program opens it.
        let mixed = OsStr::new("Größe報.x");
        assert!(shown(mixed, 850).starts_with("Größe_~"));
        for cp in [437, 852, 932, 866] { assert!(stands_for(&shown(mixed, cp), mixed), "{cp}"); }
    }

    #[test]
    fn bytes_and_signs_no_name_can_hold_have_stand_ins_everywhere() {
        for raw in [&b"caf\xE9.txt"[..], b"a:b", b"what?", b"tab\there.c", b"back\\slash", b"con.log"] {
            let raw = OsStr::from_bytes(raw);
            let seen = shown(raw, CP_UTF8).into_owned();
            assert!(is_stand_in(&seen) && !has_forbidden(&seen) && stands_for(&seen, raw), "{seen}");
        }
        assert!(shown(OsStr::from_bytes(b"caf\xE9.txt"), 850).ends_with(".txt"));
        for plain in ["a.txt", "A~1234.TXT", "aux.c", "x.", "Ärger"] { assert_eq!(shown(OsStr::new(plain), 850), plain); }
        // A plain name is no stand-in's, whatever its mark would be.
        let plain = OsStr::new("REPORT.TXT");
        assert!(!stands_for(&format!("REPORT~{}.TXT", mark(plain.as_bytes())), plain));
    }

    #[test]
    fn a_stand_in_is_no_longer_than_a_name() {
        // 84 characters of 3 bytes: fits the host, blanked it is short.
        let long = "報".repeat(84);
        assert_eq!(shown(OsStr::new(&long), 437).len(), 84 + 5);
        // 255 bytes, one more than a name has.
        for long in ["x".repeat(255), format!("{}.html", "x".repeat(250))] {
            let seen = shown(OsStr::new(&long), CP_UTF8).into_owned();
            assert_eq!(seen.len(), MAX_NAME_BYTES);
            assert!(stands_for(&seen, OsStr::new(&long)), "{seen}");
        }
    }
}
