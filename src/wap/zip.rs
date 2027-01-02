// SPDX-License-Identifier: GPL-3.0-or-later

//! The ZIP subset of a `.WAP` package (ADR-0165, item 1), read and written.
//!
//! Format: PKWARE's APPNOTE.TXT (the local file header, 4.3.7; the central
//! directory header, 4.3.12; the end of central directory record, 4.3.16;
//! general purpose bit 0 (encryption) and 11 (UTF-8 names), 4.4.4; the
//! methods, 4.4.5; CRC-32, 4.4.7). The subset Warpine reads:
//!
//! - entries stored (method 0) or deflated (method 8), never encrypted;
//! - one disk, no ZIP64 (no field at its "use ZIP64" value, no ZIP64
//!   locator);
//! - names relative, `/`-separated, UTF-8, with no `..`, `.`, empty, drive
//!   or absolute part, no `\` and no control character; a directory entry
//!   ends with `/` and holds nothing;
//! - names unique when compared case-insensitively, as OS/2 compares them;
//! - entries whose local headers and data do not overlap, all before the
//!   central directory, the local header naming the entry as the central
//!   one does;
//! - at most `MAX_ENTRIES` entries, `MAX_TOTAL_SIZE` bytes uncompressed in
//!   all, and an entry at most `MAX_RATIO` times its compressed size, so a
//!   package cannot expand without bound.
//!
//! A package is untrusted input: every offset and length is checked, and
//! nothing is inflated past the size its entry declares (fuzzed by
//! `fuzz/fuzz_targets/wap_zip.rs`, ADR-0112).
//!
//! The writer makes the same subset deterministically: entries in the
//! order given, each stored or deflated (whichever is smaller), with the
//! DOS date 1980-01-01 00:00 and no extra fields, so the same files always
//! give the same bytes (reproducible builds).

use std::collections::HashSet;

/// At most this many entries (ADR-0165).
pub const MAX_ENTRIES: usize = 65_536;
/// At most this many bytes uncompressed in all (ADR-0165: 1 GB).
pub const MAX_TOTAL_SIZE: u64 = 1 << 30;
/// An entry expands to at most this many times its compressed size.
pub const MAX_RATIO: u64 = 100;
/// A name's longest length in bytes.
pub const MAX_NAME: usize = 1024;
/// A name's most parts (`A/B/C` has three), and the most folders the names
/// imply together (Warpine's own): each becomes a folder of the package's
/// volume, which whoever looks at the package builds outside its
/// confinement.
pub const MAX_PARTS: usize = 32;
const MAX_FOLDERS: usize = MAX_ENTRIES;

const LOCAL_SIG: u32 = 0x0403_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const END_SIG: u32 = 0x0605_4b50;
const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;
const LOCAL_LEN: usize = 30;
const CENTRAL_LEN: usize = 46;
const END_LEN: usize = 22;
const ZIP64_LOCATOR_LEN: usize = 20;
/// The end record's comment is at most this long, so it is searched for
/// only this far from the end.
const MAX_COMMENT: usize = 0xFFFF;
const METHOD_STORED: u16 = 0;
const METHOD_DEFLATED: u16 = 8;
const FLAG_ENCRYPTED: u16 = 1 << 0;
const FLAG_STRONG_ENCRYPTION: u16 = 1 << 6;
const FLAG_UTF8: u16 = 1 << 11;
/// "Version needed to extract": 2.0, deflate (APPNOTE 4.4.3.2).
const VERSION_NEEDED: u16 = 20;
/// "Version made by": 2.0 on MS-DOS / OS/2 FAT (host 0, APPNOTE 4.4.2).
const VERSION_MADE_BY: u16 = 20;
/// 1980-01-01, the DOS date's first day (APPNOTE 4.4.6).
const DOS_DATE: u16 = (1 << 5) | 1;
/// The writer's deflate level.
const DEFLATE_LEVEL: u8 = 9;

/// Why a package was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZipError {
    /// No end of central directory record.
    NotZip,
    /// A record or header is cut short or points outside the file.
    Truncated(&'static str),
    /// A feature outside the subset (several disks, ZIP64, encryption, a
    /// method other than stored or deflated).
    Unsupported(String),
    /// An entry's name breaks the rules.
    BadName(String),
    /// Two names equal when compared case-insensitively.
    Duplicate(String),
    /// Past `MAX_ENTRIES`, `MAX_TOTAL_SIZE` or `MAX_RATIO`.
    TooLarge(String),
    /// The headers disagree with each other or with the data.
    Inconsistent(String),
    /// An entry's data does not inflate to its size and CRC.
    BadData(String),
}

impl std::fmt::Display for ZipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ZipError::NotZip => write!(f, "not a ZIP file (no end of central directory record)"),
            ZipError::Truncated(what) => write!(f, "{what} is cut short or outside the file"),
            ZipError::Unsupported(what) => write!(f, "unsupported: {what}"),
            ZipError::BadName(name) => write!(f, "a name outside the rules: {name:?}"),
            ZipError::Duplicate(name) => write!(f, "a name given twice (case-insensitively): {name:?}"),
            ZipError::TooLarge(what) => write!(f, "too large: {what}"),
            ZipError::Inconsistent(what) => write!(f, "inconsistent: {what}"),
            ZipError::BadData(name) => write!(f, "damaged data: {name:?}"),
        }
    }
}

impl std::error::Error for ZipError {}

/// One entry of a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub method: u16,
    pub crc: u32,
    pub compressed: u64,
    pub size: u64,
    /// Where its local header and its data start in the file.
    local_at: usize,
    data_at: usize,
}

impl Entry {
    /// Whether the entry is a directory (its name ends with `/`).
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }

    /// Its method's name.
    pub fn method_name(&self) -> &'static str {
        if self.method == METHOD_DEFLATED { "deflated" } else { "stored" }
    }
}

/// A package read into memory, its directory checked.
pub struct Archive<'a> {
    data: &'a [u8],
    entries: Vec<Entry>,
}

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// The key two names are compared by: OS/2 compares names
/// case-insensitively.
pub fn fold(name: &str) -> String {
    name.to_uppercase()
}

/// Check an entry's name against the subset's rules.
pub fn check_name(name: &str) -> Result<(), ZipError> {
    let bad = || Err(ZipError::BadName(name.to_string()));
    if name.is_empty() || name.len() > MAX_NAME || name.starts_with('/') { return bad(); }
    if name.chars().any(|c| c.is_control() || c == '\\' || c == ':') { return bad(); }
    let body = name.strip_suffix('/').unwrap_or(name);
    if body.split('/').any(|part| part.is_empty() || part == "." || part == "..") || body.split('/').count() > MAX_PARTS { return bad(); }
    Ok(())
}

impl<'a> Archive<'a> {
    /// Read and check the directory of package `data`.
    pub fn parse(data: &'a [u8]) -> Result<Archive<'a>, ZipError> {
        let end = find_end(data)?;
        let disk = u16_at(data, end + 4).ok_or(ZipError::Truncated("the end record"))?;
        let cd_disk = u16_at(data, end + 6).ok_or(ZipError::Truncated("the end record"))?;
        let here = u16_at(data, end + 8).ok_or(ZipError::Truncated("the end record"))?;
        let total = u16_at(data, end + 10).ok_or(ZipError::Truncated("the end record"))?;
        let cd_size = u32_at(data, end + 12).ok_or(ZipError::Truncated("the end record"))?;
        let cd_at = u32_at(data, end + 16).ok_or(ZipError::Truncated("the end record"))?;
        if disk != 0 || cd_disk != 0 || here != total {
            return Err(ZipError::Unsupported("several disks".into()));
        }
        if total == 0xFFFF || cd_size == u32::MAX || cd_at == u32::MAX
            || (end >= ZIP64_LOCATOR_LEN && u32_at(data, end - ZIP64_LOCATOR_LEN) == Some(ZIP64_LOCATOR_SIG)) {
            return Err(ZipError::Unsupported("ZIP64".into()));
        }
        let (cd_at, cd_size) = (cd_at as usize, cd_size as usize);
        let cd_end = cd_at.checked_add(cd_size).ok_or(ZipError::Truncated("the central directory"))?;
        if cd_end != end {
            return Err(ZipError::Inconsistent("the central directory does not end at the end record".into()));
        }
        let count = usize::from(total);
        if count > MAX_ENTRIES {
            return Err(ZipError::TooLarge(format!("{count} entries")));
        }
        let mut entries = Vec::with_capacity(count);
        let mut seen = HashSet::with_capacity(count);
        let mut total_size = 0u64;
        let mut at = cd_at;
        for _ in 0..count {
            let (entry, next) = central_entry(data, at, cd_end)?;
            // A folder `X/` and a file `X` are one name to the package's
            // volume, which would keep only one (code review 2026-12-06:
            // a folder added beside a signed file hid it, signature intact).
            if !seen.insert(fold(entry.name.trim_end_matches('/'))) {
                return Err(ZipError::Duplicate(entry.name));
            }
            total_size = total_size.saturating_add(entry.size);
            if total_size > MAX_TOTAL_SIZE {
                return Err(ZipError::TooLarge(format!("more than {MAX_TOTAL_SIZE} bytes uncompressed")));
            }
            entries.push(entry);
            at = next;
        }
        if at != cd_end {
            return Err(ZipError::Inconsistent("the central directory holds more than its entries".into()));
        }
        // Nor may a file be another entry's folder (`A` and `A/B`).
        let files: HashSet<String> = entries.iter().filter(|e| !e.is_dir()).map(|e| fold(&e.name)).collect();
        let mut folders = HashSet::new();
        for e in &entries {
            let mut name = e.name.trim_end_matches('/');
            // The folders above one that is known are known.
            while let Some((parent, _)) = name.rsplit_once('/') {
                let folded = fold(parent);
                if files.contains(&folded) { return Err(ZipError::Inconsistent(format!("{folded:?} is a file and a folder"))); }
                if !folders.insert(folded) { break; }
                if folders.len() > MAX_FOLDERS { return Err(ZipError::TooLarge(format!("more than {MAX_FOLDERS} folders"))); }
                name = parent;
            }
        }
        // Local headers and data in file order, none overlapping another or
        // the central directory.
        let mut spans: Vec<(usize, usize, &str)> = Vec::with_capacity(entries.len());
        for e in &entries {
            let start = e.data_at;
            let end = usize::try_from(e.compressed).ok().and_then(|c| start.checked_add(c))
                .ok_or(ZipError::Truncated("an entry's data"))?;
            if end > cd_at { return Err(ZipError::Truncated("an entry's data")); }
            spans.push((e.local_at, end, &e.name));
        }
        spans.sort_unstable();
        for pair in spans.windows(2) {
            if pair[1].0 < pair[0].1 {
                return Err(ZipError::Inconsistent(format!("{:?} overlaps {:?}", pair[0].2, pair[1].2)));
            }
        }
        Ok(Archive { data, entries })
    }

    /// The entries, in the central directory's order.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The entry named `name`, compared case-insensitively.
    pub fn find(&self, name: &str) -> Option<&Entry> {
        let key = fold(name);
        self.entries.iter().find(|e| fold(&e.name) == key)
    }

    /// The checked entries, for a reader that keeps the package's bytes
    /// itself (`read_entry`): Warpine's package volume, not `wap`.
    #[allow(dead_code)]
    pub fn into_entries(self) -> Vec<Entry> {
        self.entries
    }

    /// The contents of `entry`, inflated and checked against its size and
    /// CRC-32.
    pub fn read(&self, entry: &Entry) -> Result<Vec<u8>, ZipError> {
        read_entry(self.data, entry)
    }
}

/// The contents of `entry` of the package `data` it was parsed from,
/// inflated and checked against its size and CRC-32.
pub fn read_entry(data: &[u8], entry: &Entry) -> Result<Vec<u8>, ZipError> {
    let bad = || ZipError::BadData(entry.name.clone());
    let start = entry.data_at;
    let raw = usize::try_from(entry.compressed).ok().and_then(|c| data.get(start..start.checked_add(c)?))
        .ok_or(ZipError::Truncated("an entry's data"))?;
    let size = usize::try_from(entry.size).map_err(|_| bad())?;
    let out = match entry.method {
        METHOD_STORED => raw.to_vec(),
        _ => miniz_oxide::inflate::decompress_to_vec_with_limit(raw, size).map_err(|_| bad())?,
    };
    if out.len() != size || crc32(&out) != entry.crc { return Err(bad()); }
    Ok(out)
}

/// Where the end of central directory record starts.
fn find_end(data: &[u8]) -> Result<usize, ZipError> {
    if data.len() < END_LEN { return Err(ZipError::NotZip); }
    let lowest = data.len().saturating_sub(END_LEN + MAX_COMMENT);
    // The last record whose comment reaches exactly to the file's end.
    (lowest..=data.len() - END_LEN).rev().find(|&at| {
        u32_at(data, at) == Some(END_SIG)
            && u16_at(data, at + 20).is_some_and(|c| at + END_LEN + usize::from(c) == data.len())
    }).ok_or(ZipError::NotZip)
}

/// The central directory entry at `at`, and where the next one starts.
fn central_entry(data: &[u8], at: usize, cd_end: usize) -> Result<(Entry, usize), ZipError> {
    let short = ZipError::Truncated("a central directory entry");
    let fixed_end = at.checked_add(CENTRAL_LEN).ok_or(short.clone())?;
    if fixed_end > cd_end || u32_at(data, at) != Some(CENTRAL_SIG) {
        return Err(short);
    }
    let r16 = |o: usize| u16_at(data, at + o).ok_or(short.clone());
    let r32 = |o: usize| u32_at(data, at + o).ok_or(short.clone());
    let flags = r16(8)?;
    let method = r16(10)?;
    let crc = r32(16)?;
    let compressed = r32(20)?;
    let size = r32(24)?;
    let (name_len, extra_len, comment_len) = (usize::from(r16(28)?), usize::from(r16(30)?), usize::from(r16(32)?));
    let disk = r16(34)?;
    let local = r32(42)?;
    let next = fixed_end + name_len + extra_len + comment_len;
    if next > cd_end { return Err(short); }
    let name = std::str::from_utf8(&data[fixed_end..fixed_end + name_len])
        .map_err(|_| ZipError::BadName(String::from_utf8_lossy(&data[fixed_end..fixed_end + name_len]).into_owned()))?
        .to_string();
    if flags & (FLAG_ENCRYPTED | FLAG_STRONG_ENCRYPTION) != 0 {
        return Err(ZipError::Unsupported(format!("encryption ({name:?})")));
    }
    if method != METHOD_STORED && method != METHOD_DEFLATED {
        return Err(ZipError::Unsupported(format!("method {method} ({name:?})")));
    }
    if compressed == u32::MAX || size == u32::MAX || local == u32::MAX || disk == 0xFFFF {
        return Err(ZipError::Unsupported(format!("ZIP64 ({name:?})")));
    }
    if disk != 0 { return Err(ZipError::Unsupported("several disks".into())); }
    check_name(&name)?;
    let (compressed, size) = (u64::from(compressed), u64::from(size));
    if name.ends_with('/') && (size != 0 || compressed > 2) {
        return Err(ZipError::Inconsistent(format!("the directory {name:?} holds data")));
    }
    if method == METHOD_STORED && compressed != size {
        return Err(ZipError::Inconsistent(format!("{name:?} is stored but its sizes differ")));
    }
    if size > compressed.max(1).saturating_mul(MAX_RATIO) {
        return Err(ZipError::TooLarge(format!("{name:?} expands more than {MAX_RATIO} times")));
    }
    let local_at = local as usize;
    let data_at = local_data(data, local_at, &name)?;
    Ok((Entry { name, method, crc, compressed, size, local_at, data_at }, next))
}

/// Check the local header at `at` names `name`; where its data starts.
fn local_data(data: &[u8], at: usize, name: &str) -> Result<usize, ZipError> {
    let short = ZipError::Truncated("a local header");
    let fixed_end = at.checked_add(LOCAL_LEN).ok_or(short.clone())?;
    if fixed_end > data.len() || u32_at(data, at) != Some(LOCAL_SIG) { return Err(short); }
    let name_len = usize::from(u16_at(data, at + 26).ok_or(short.clone())?);
    let extra_len = usize::from(u16_at(data, at + 28).ok_or(short.clone())?);
    let local_name = data.get(fixed_end..fixed_end + name_len).ok_or(short.clone())?;
    if local_name != name.as_bytes() {
        return Err(ZipError::Inconsistent(format!("the local header of {name:?} names another entry")));
    }
    let data_at = fixed_end + name_len + extra_len;
    if data_at > data.len() { return Err(short); }
    Ok(data_at)
}

/// CRC-32 as ZIP computes it (APPNOTE 4.4.7: polynomial 0xEDB88320,
/// reflected, starting and ending inverted).
pub fn crc32(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
                k += 1;
            }
            table[i] = c;
            i += 1;
        }
        table
    };
    !bytes.iter().fold(!0u32, |c, &b| TABLE[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8))
}

/// Write `files` (name, contents) as a package in the subset, in the order
/// given: deterministic, each entry stored or deflated as is smaller.
pub fn write(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, ZipError> {
    if files.len() > MAX_ENTRIES {
        return Err(ZipError::TooLarge(format!("{} entries", files.len())));
    }
    let mut seen = HashSet::new();
    let mut total = 0u64;
    let mut out = Vec::new();
    let mut central = Vec::new();
    let too_large = |what: &str| ZipError::TooLarge(what.to_string());
    for (name, contents) in files {
        check_name(name)?;
        if !seen.insert(fold(name.trim_end_matches('/'))) { return Err(ZipError::Duplicate(name.clone())); }
        if name.ends_with('/') && !contents.is_empty() {
            return Err(ZipError::Inconsistent(format!("the directory {name:?} holds data")));
        }
        total = total.saturating_add(contents.len() as u64);
        if total > MAX_TOTAL_SIZE { return Err(too_large("more than 1 GB uncompressed")); }
        let deflated = if contents.is_empty() { None } else {
            Some(miniz_oxide::deflate::compress_to_vec(contents, DEFLATE_LEVEL)).filter(|d| d.len() < contents.len())
        };
        let (method, body) = match &deflated {
            Some(d) => (METHOD_DEFLATED, d.as_slice()),
            None => (METHOD_STORED, contents.as_slice()),
        };
        let size = u32::try_from(contents.len()).map_err(|_| too_large(name))?;
        let csize = u32::try_from(body.len()).map_err(|_| too_large(name))?;
        if u64::from(size) > u64::from(csize.max(1)) * MAX_RATIO {
            return Err(ZipError::TooLarge(format!("{name:?} expands more than {MAX_RATIO} times")));
        }
        let crc = crc32(contents);
        let offset = u32::try_from(out.len()).map_err(|_| too_large("a package over 4 GB"))?;
        let name_len = u16::try_from(name.len()).map_err(|_| ZipError::BadName(name.clone()))?;
        // Local header (APPNOTE 4.3.7).
        out.extend_from_slice(&LOCAL_SIG.to_le_bytes());
        out.extend_from_slice(&VERSION_NEEDED.to_le_bytes());
        out.extend_from_slice(&FLAG_UTF8.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&DOS_DATE.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&csize.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(body);
        // Central directory header (APPNOTE 4.3.12).
        central.extend_from_slice(&CENTRAL_SIG.to_le_bytes());
        central.extend_from_slice(&VERSION_MADE_BY.to_le_bytes());
        central.extend_from_slice(&VERSION_NEEDED.to_le_bytes());
        central.extend_from_slice(&FLAG_UTF8.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&DOS_DATE.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&csize.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&[0u8; 8]); // extra, comment, disk, internal attributes
        central.extend_from_slice(&0u32.to_le_bytes()); // external attributes
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_at = u32::try_from(out.len()).map_err(|_| too_large("a package over 4 GB"))?;
    let cd_size = u32::try_from(central.len()).map_err(|_| too_large("a central directory over 4 GB"))?;
    let count = u16::try_from(files.len()).map_err(|_| too_large("more than 65,535 entries"))?;
    out.extend_from_slice(&central);
    // End of central directory record (APPNOTE 4.3.16).
    out.extend_from_slice(&END_SIG.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]); // this disk, the directory's disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_at.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // no comment
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
        list.iter().map(|(n, d)| (n.to_string(), d.to_vec())).collect()
    }

    /// What the writer makes, the reader reads back, stored and deflated;
    /// the same files give the same bytes.
    #[test]
    fn a_written_package_reads_back() {
        let text = b"hello hello hello hello hello hello hello hello".repeat(20);
        let list = files(&[("WAP.TOML", b"[package]\n"), ("BIN/", b""), ("BIN/HELLO.EXE", &text), ("tiny", b"x")]);
        let zip = write(&list).unwrap();
        assert_eq!(zip, write(&list).unwrap(), "reproducible");
        let a = Archive::parse(&zip).unwrap();
        assert_eq!(a.entries().len(), 4);
        for (e, (name, data)) in a.entries().iter().zip(&list) {
            assert_eq!(&e.name, name);
            assert_eq!(&a.read(e).unwrap(), data);
        }
        assert_eq!(a.find("bin/hello.exe").unwrap().method_name(), "deflated");
        assert_eq!(a.find("TINY").unwrap().method_name(), "stored");
        assert!(a.find("BIN/").unwrap().is_dir());
        assert!(a.find("missing").is_none());
    }

    /// Folders in folders: a package of a few megabytes took all of the
    /// session's memory when it was looked at.
    #[test]
    fn folders_are_bounded_in_depth_and_number() {
        let deep = |parts: usize| vec!["a"; parts].join("/");
        assert!(check_name(&deep(MAX_PARTS)).is_ok());
        assert_eq!(check_name(&deep(MAX_PARTS + 1)), Err(ZipError::BadName(deep(MAX_PARTS + 1))));
        assert!(check_name(&format!("{}/", deep(MAX_PARTS))).is_ok(), "a folder's own / is no part");
        let nested = |n: usize| -> Vec<(String, Vec<u8>)> { (0..n).map(|i| (format!("{i}/{}", deep(MAX_PARTS - 1)), vec![])).collect() };
        let enough = MAX_FOLDERS / (MAX_PARTS - 1);
        assert!(Archive::parse(&write(&nested(enough)).unwrap()).is_ok());
        assert!(matches!(Archive::parse(&write(&nested(enough + 1)).unwrap()), Err(ZipError::TooLarge(_))));
    }

    /// CRC-32's check value (the CRC of "123456789").
    #[test]
    fn crc32_matches_its_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    /// Names outside the rules are refused, by the writer and the reader.
    #[test]
    fn names_outside_the_rules_are_refused() {
        for bad in ["", "/abs", "a/../b", "..", "./a", "a//b", "C:/x", "a\\b", "a\u{1}b", "a/./b"] {
            assert!(matches!(check_name(bad), Err(ZipError::BadName(_))), "{bad:?}");
            assert!(write(&files(&[(bad, b"")])).is_err(), "{bad:?}");
        }
        for good in ["A", "a/b/c.txt", "dir/", "ünï cödé.TXT"] {
            assert!(check_name(good).is_ok(), "{good:?}");
        }
        // The reader too: a name patched after writing.
        let mut zip = write(&files(&[("aa/bb", b"1")])).unwrap();
        for i in 0..zip.len() - 4 {
            if &zip[i..i + 5] == b"aa/bb" { zip[i..i + 5].copy_from_slice(b"../bb"); }
        }
        assert!(matches!(Archive::parse(&zip), Err(ZipError::BadName(_))));
    }

    /// Names equal case-insensitively are refused.
    #[test]
    fn names_equal_but_for_case_are_refused() {
        assert!(matches!(write(&files(&[("Read.Me", b"1"), ("READ.ME", b"2")])), Err(ZipError::Duplicate(_))));
        let mut zip = write(&files(&[("abc", b"1"), ("ABD", b"2")])).unwrap();
        for i in 0..zip.len() - 3 {
            if &zip[i..i + 3] == b"ABD" { zip[i..i + 3].copy_from_slice(b"ABC"); }
        }
        assert!(matches!(Archive::parse(&zip), Err(ZipError::Duplicate(_))));
    }

    /// Code review 2026-12-06: a folder entry named as a file (`X/` beside
    /// `X`), or a file that is another entry's folder (`A` beside `A/C`),
    /// is refused: the package's volume would keep one and drop the other,
    /// so a signed file could be hidden without breaking the signature.
    #[test]
    fn a_name_that_is_a_file_and_a_folder_is_refused() {
        assert!(matches!(write(&files(&[("x", b"1"), ("X/", b"")])), Err(ZipError::Duplicate(_))));
        let patched = |names: &[(&str, &[u8])], from: &[u8], to: &[u8]| {
            let mut zip = write(&files(names)).unwrap();
            for i in 0..=zip.len() - from.len() {
                if &zip[i..i + from.len()] == from { zip[i..i + to.len()].copy_from_slice(to); }
            }
            Archive::parse(&zip).map(drop)
        };
        assert!(matches!(patched(&[("ABC", b"1"), ("ABD/", b"")], b"ABD/", b"ABC/"), Err(ZipError::Duplicate(_))));
        assert!(matches!(patched(&[("A", b"1"), ("B/C", b"2")], b"B/C", b"A/C"), Err(ZipError::Inconsistent(_))));
        assert!(Archive::parse(&write(&files(&[("A/", b""), ("A/C", b"2")])).unwrap()).is_ok(), "a folder and its file");
        assert!(patched(&[("A/", b""), ("A/C", b"2")], b"A/C", b"A/C").is_ok());
    }

    /// Damaged data, a cut file and garbage are refused, never a panic.
    #[test]
    fn damaged_packages_are_refused() {
        let zip = write(&files(&[("a", &b"abcdef".repeat(100)), ("b", b"plain")])).unwrap();
        assert!(matches!(Archive::parse(b"PK"), Err(ZipError::NotZip)));
        assert!(matches!(Archive::parse(&[0u8; 100]), Err(ZipError::NotZip)));
        for cut in 0..zip.len() {
            let _ = Archive::parse(&zip[..cut]);
        }
        // A flipped data byte: the CRC or the inflater notices.
        let a = Archive::parse(&zip).unwrap();
        let at = a.entries()[1].data_at;
        let mut bad = zip.clone();
        bad[at] ^= 0xFF;
        let b = Archive::parse(&bad).unwrap();
        assert!(matches!(b.read(&b.entries()[1]), Err(ZipError::BadData(_))));
        // Every single byte changed: parse and read, never a panic.
        for i in 0..zip.len() {
            let mut z = zip.clone();
            z[i] = z[i].wrapping_add(0x41);
            if let Ok(a) = Archive::parse(&z) {
                for e in a.entries() { let _ = a.read(e); }
            }
        }
    }

    /// Encryption, other methods, ZIP64 and several disks are refused.
    #[test]
    fn features_outside_the_subset_are_refused() {
        let zip = write(&files(&[("a", b"plain")])).unwrap();
        let cd = zip.len() - END_LEN - (CENTRAL_LEN + 1);
        let patch = |at: usize, v: u16| { let mut z = zip.clone(); z[at..at + 2].copy_from_slice(&v.to_le_bytes()); z };
        assert!(matches!(Archive::parse(&patch(cd + 8, FLAG_ENCRYPTED)), Err(ZipError::Unsupported(_))));
        assert!(matches!(Archive::parse(&patch(cd + 10, 12)), Err(ZipError::Unsupported(_))), "bzip2");
        let end = zip.len() - END_LEN;
        assert!(matches!(Archive::parse(&patch(end + 4, 1)), Err(ZipError::Unsupported(_))), "disk 1");
        assert!(matches!(Archive::parse(&patch(end + 8, 0xFFFF)), Err(ZipError::Unsupported(_))));
    }

    /// An entry that would expand more than 100 times is refused, by the
    /// writer and the reader, and a declared size bounds the inflater.
    #[test]
    fn bombs_are_refused() {
        let zeros = vec![0u8; 1 << 20];
        assert!(matches!(write(&files(&[("z", &zeros)])), Err(ZipError::TooLarge(_))));
        // A deflated entry claiming a smaller size than it inflates to.
        let data = b"0123456789".repeat(50);
        let mut zip = write(&files(&[("d", &data)])).unwrap();
        let cd = zip.len() - END_LEN - (CENTRAL_LEN + 1);
        zip[cd + 24..cd + 28].copy_from_slice(&10u32.to_le_bytes());
        let a = Archive::parse(&zip).unwrap();
        assert!(matches!(a.read(&a.entries()[0]), Err(ZipError::BadData(_))));
    }

    /// A central entry pointing at another entry's local header, or one
    /// whose data runs into the next entry, is refused.
    #[test]
    fn overlapping_entries_are_refused() {
        let zip = write(&files(&[("a", b"first"), ("b", b"other")])).unwrap();
        let end = zip.len() - END_LEN;
        let cd_at = u32_at(&zip, end + 16).unwrap() as usize;
        let second = cd_at + CENTRAL_LEN + 1;
        let mut z = zip.clone();
        z[second + 42..second + 46].copy_from_slice(&0u32.to_le_bytes());
        assert!(matches!(Archive::parse(&z), Err(ZipError::Inconsistent(_))), "b's header is a's");
        // a's data claimed 3 bytes longer (stored: both sizes), into b's header.
        let mut z = zip.clone();
        for at in [cd_at + 20, cd_at + 24] { z[at..at + 4].copy_from_slice(&8u32.to_le_bytes()); }
        assert!(matches!(Archive::parse(&z), Err(ZipError::Inconsistent(_))), "a runs into b");
    }
}
