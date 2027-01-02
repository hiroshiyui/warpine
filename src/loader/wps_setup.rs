// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Workplace Shell setup strings and the user-profile names of the SDK's
//! `WPAbstract` (ADR-0129, ADR-0130), as the host's PMWP calls need them:
//! no `Loader`, so the fuzz target (`fuzz/fuzz_targets/wps_setup.rs`)
//! reads this file alone.
//!
//! - A setup string is `KEY=value;KEY2=value;…`; `^;` is a semicolon in a
//!   value; keys match without regard to case; a key's last occurrence
//!   wins (the rules of `libwps`'s `wpScanSetupString`,
//!   `sdk/wps/wpobject.c`).
//! - The profile names and the record header are those of
//!   `sdk/wps/wpsint.h`: records by handle (eight hex digits) in
//!   [`APP_OBJECTS`], object IDs mapped to handles (four bytes,
//!   little-endian) in [`APP_OBJECT_IDS`], setup strings queued for an
//!   object until a process awakens it in [`APP_PENDING`], the next handle
//!   in [`APP_HANDLES`] / [`KEY_NEXT`].

/// Records by handle.
pub const APP_OBJECTS: &[u8] = b"WrpWPS:Objects";
/// Object IDs mapped to handles.
pub const APP_OBJECT_IDS: &[u8] = b"WrpWPS:ObjectIDs";
/// Setup strings queued for an object, by handle.
pub const APP_PENDING: &[u8] = b"WrpWPS:Pending";
/// The next handle to give.
pub const APP_HANDLES: &[u8] = b"WrpWPS:Handles";
pub const KEY_NEXT: &[u8] = b"Next";
/// File objects' handles (`WinQueryObject` of a path): the path, upper
/// case, to its handle, and the handle to the path as given.
pub const APP_FILE_HANDLES: &[u8] = b"WrpWPS:FileHandles";
pub const APP_FILE_PATHS: &[u8] = b"WrpWPS:FilePaths";
/// Workplace classes registered with `WinRegisterObjectClass`: the class
/// name to the module (DLL) holding it, a NUL-terminated string.
pub const APP_CLASSES: &[u8] = b"WrpWPS:Classes";
/// Classes replaced with `WinReplaceObjectClass`: the old class name to
/// the new one, a NUL-terminated string; libwps makes the new class's
/// objects wherever the old one is asked for.
pub const APP_REPLACEMENTS: &[u8] = b"WrpWPS:Replacements";
/// The folder each abstract object is in (ADR-0130 addendum 2026-12-05):
/// the object's handle key to the folder's handle (four bytes,
/// little-endian), a file handle.
pub const APP_LOCATIONS: &[u8] = b"WrpWPS:Locations";
/// The next file handle to give (in `APP_HANDLES`).
pub const KEY_NEXT_FILE: &[u8] = b"NextFile";
/// File objects' handles are `0x0003xxxx`, beside the abstract objects'
/// `0x0002xxxx` (TODO(unverified): Warpine's own ranges).
pub const FIRST_FILE_HANDLE: u32 = 0x0003_0001;
pub const FILE_HANDLE_CLASS: u32 = 0x0003;
/// The first handle.
pub const FIRST_HANDLE: u32 = 0x0002_0001;
/// A record's magic ("WWPO") and version.
pub const RECORD_MAGIC: u32 = 0x4F50_5757;
pub const RECORD_VERSION: u32 = 1;
/// The longest class name a record keeps.
pub const MAX_CLASS_NAME: usize = 255;

/// The profile key of handle `h`.
pub fn handle_key(h: u32) -> String {
    format!("{h:08X}")
}

/// Whether a byte begins a double-byte character of the codepage the text
/// is in. The second byte of one may be the caret that escapes a semicolon.
pub type IsLead<'a> = &'a dyn Fn(u8) -> bool;

/// The lowest second byte of a double-byte character: above `;` and `=`.
const FIRST_TRAIL: u8 = 0x40;

/// How many bytes the character at `s[i]` has.
fn step(s: &[u8], i: usize, is_lead: IsLead) -> usize {
    if is_lead(s[i]) && s.get(i + 1).is_some_and(|&b| b >= FIRST_TRAIL) { 2 } else { 1 }
}

/// Whether an escaped semicolon is at `s[i]`, a character's first byte.
fn is_escaped(s: &[u8], i: usize) -> bool {
    s[i] == b'^' && s.get(i + 1) == Some(&b';')
}

/// The value of `key` in setup string `setup` (unescaped; its last
/// occurrence); `None` when it is not there.
pub fn scan(setup: &[u8], key: &[u8], is_lead: IsLead) -> Option<Vec<u8>> {
    let mut found = None;
    let mut i = 0;
    while i < setup.len() {
        // One "NAME=value" item, up to an unescaped ';'.
        let start = i;
        let mut eq = None;
        let mut value = Vec::new();
        while i < setup.len() && setup[i] != b';' {
            if setup[i] == b'=' && eq.is_none() { eq = Some(i); i += 1; continue; }
            if is_escaped(setup, i) { i += 1; }
            let n = step(setup, i, is_lead);
            if eq.is_some() { value.extend_from_slice(&setup[i..i + n]); }
            i += n;
        }
        if let Some(eq) = eq && setup[start..eq].eq_ignore_ascii_case(key) { found = Some(value); }
        i += 1;
    }
    found
}

/// `text` without a first byte of a double-byte character whose second is
/// missing: it would take the byte that follows it.
pub fn whole_characters(text: &[u8], is_lead: IsLead) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let n = step(text, i, is_lead);
        if n == 2 || !is_lead(text[i]) { out.extend_from_slice(&text[i..i + n]); }
        i += n;
    }
    out
}

/// `value` written for a setup string: each `;` as `^;`. A value that
/// ends in `^` cannot be followed by another item (the `;` after it would
/// read as `^;`): [`title_value`] drops such carets from a title.
pub fn escape(value: &[u8], is_lead: IsLead) -> Vec<u8> {
    let value = whole_characters(value, is_lead);
    let mut out = Vec::with_capacity(value.len());
    // (No second byte is a semicolon.)
    for b in value {
        if b == b';' { out.push(b'^'); }
        out.push(b);
    }
    out
}

/// A title as `WinCreateObject` queues it: escaped, without carets at its
/// end, which would join it to the next item.
pub fn title_value(title: &[u8], is_lead: IsLead) -> Vec<u8> {
    let (mut i, mut end) = (0, 0);
    while i < title.len() {
        let caret = title[i] == b'^';
        i += step(title, i, is_lead);
        if !caret { end = i; }
    }
    escape(&title[..end], is_lead)
}

/// `more` queued after the setup string `queued`, a `;` between them
/// unless `queued` already ends an item (an escaped `^;` does not).
pub fn append(queued: &[u8], more: &[u8], is_lead: IsLead) -> Vec<u8> {
    let mut out = queued.to_vec();
    let (mut i, mut ends_item) = (0, false);
    while i < out.len() {
        ends_item = out[i] == b';';
        i += if is_escaped(&out, i) { 2 } else { step(&out, i, is_lead) };
    }
    if !out.is_empty() && !ends_item && !more.is_empty() { out.push(b';'); }
    out.extend_from_slice(more);
    out
}

/// The record of an object a process has not made yet: class `class`, no
/// saved values (so `libwps` makes it with `wpSetupOnce` when it awakens
/// it); `None` for a class name that is empty or too long.
pub fn new_record(class: &[u8]) -> Option<Vec<u8>> {
    if class.is_empty() || class.len() > MAX_CLASS_NAME || class.contains(&0) { return None; }
    let mut r = Vec::with_capacity(16 + class.len());
    for word in [RECORD_MAGIC, RECORD_VERSION, class.len() as u32] { r.extend(word.to_le_bytes()); }
    r.extend_from_slice(class);
    r.extend(0u32.to_le_bytes());
    Some(r)
}

/// The kinds of a record's saved values (`sdk/wps/wpobject.c`).
const SAVED_STRING: u32 = 1;
const SAVED_LONG: u32 = 2;
const SAVED_DATA: u32 = 3;
/// The most saved values read from one record.
const MAX_SAVED_VALUES: usize = 4096;
/// The longest record read (libwps's `WRP_WPS_MAX_RECORD`).
pub const MAX_RECORD: usize = 1024 * 1024;

/// One saved value of a record: the class that saved it, its key, its kind
/// and its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedValue {
    pub class: Vec<u8>,
    pub key: u32,
    pub kind: u32,
    pub data: Vec<u8>,
}

/// A record's class and saved values, read as libwps's
/// `wrp_wps_record_parse` and `wrp_wps_store_read` read them: the header,
/// the class name, then a count and the values, each a class name, key,
/// kind, size and its bytes (a string's ending in a NUL). A record without
/// saved values yet (only its header, class and a zero count, or nothing
/// after the class) has none. `None` for a record they would refuse.
pub fn record_values(record: &[u8]) -> Option<(Vec<u8>, Vec<SavedValue>)> {
    if record.len() > MAX_RECORD { return None; }
    let word = |at: usize| -> Option<u32> { Some(u32::from_le_bytes(record.get(at..at.checked_add(4)?)?.try_into().ok()?)) };
    if word(0)? != RECORD_MAGIC || word(4)? != RECORD_VERSION { return None; }
    let name = word(8)? as usize;
    if name > MAX_CLASS_NAME { return None; }
    let class = record.get(12..12 + name)?.to_vec();
    let mut at = 12 + name;
    if at == record.len() { return Some((class, Vec::new())); }
    let count = word(at)? as usize;
    at += 4;
    if count > MAX_SAVED_VALUES { return None; }
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        let n = word(at)? as usize;
        if n > MAX_CLASS_NAME { return None; }
        let cls = record.get(at + 4..(at + 4).checked_add(n)?)?.to_vec();
        at += 4 + n;
        let (key, kind, size) = (word(at)?, word(at + 4)?, word(at + 8)? as usize);
        at += 12;
        if !(SAVED_STRING..=SAVED_DATA).contains(&kind) { return None; }
        let data = record.get(at..at.checked_add(size)?)?.to_vec();
        if kind == SAVED_STRING && data.last() != Some(&0) { return None; }
        at += size;
        values.push(SavedValue { class: cls, key, kind, data });
    }
    (at == record.len()).then_some((class, values))
}

/// What OS/2 1.x's program list reads back of a `WPProgram` (round nine
/// K5): its title, executable, parameters and start-up directory, and its
/// program type, a `PROG_*` value or a `PROGTYPE=` name.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ProgramFields {
    pub title: Vec<u8>,
    pub exe: Vec<u8>,
    pub params: Vec<u8>,
    pub dir: Vec<u8>,
    pub progc: Option<u32>,
    pub progtype: Option<Vec<u8>>,
}

/// The saved keys of `WPObject`'s title and `WPProgram`'s fields
/// (`sdk/wps/wpobject.c`, `wppgm.c`).
const WPOBJECT_CLASS: &[u8] = b"WPObject";
const WPOBJ_KEY_TITLE: u32 = 1;
pub const WPPROGRAM_CLASS: &[u8] = b"WPProgram";
const PGM_KEY_TYPE: u32 = 1;
const PGM_KEY_EXE: u32 = 3;
const PGM_KEY_PARAMS: u32 = 4;
const PGM_KEY_DIR: u32 = 5;

/// A `WPProgram`'s fields from its record and the setup strings still
/// queued for it (`pending`, applied after the saved values, as libwps
/// applies them when it awakens the object). `None` when the record is
/// not a `WPProgram`'s or is unreadable.
pub fn program_fields(record: &[u8], pending: &[u8], is_lead: IsLead) -> Option<ProgramFields> {
    let (class, values) = record_values(record)?;
    if class != WPPROGRAM_CLASS { return None; }
    let mut f = ProgramFields::default();
    for v in &values {
        let text = || v.data.strip_suffix(&[0]).unwrap_or(&v.data).to_vec();
        match (v.class.as_slice(), v.key, v.kind) {
            (WPOBJECT_CLASS, WPOBJ_KEY_TITLE, SAVED_STRING) => f.title = text(),
            (WPPROGRAM_CLASS, PGM_KEY_EXE, SAVED_STRING) => f.exe = text(),
            (WPPROGRAM_CLASS, PGM_KEY_PARAMS, SAVED_STRING) => f.params = text(),
            (WPPROGRAM_CLASS, PGM_KEY_DIR, SAVED_STRING) => f.dir = text(),
            (WPPROGRAM_CLASS, PGM_KEY_TYPE, SAVED_LONG) if v.data.len() == 4 =>
                f.progc = Some(u32::from_le_bytes(v.data[..4].try_into().ok()?)),
            _ => {}
        }
    }
    if let Some(t) = scan(pending, b"TITLE", is_lead) { f.title = t; }
    if let Some(e) = scan(pending, b"EXENAME", is_lead) { f.exe = e; }
    if let Some(p) = scan(pending, b"PARAMETERS", is_lead) { f.params = p; }
    if let Some(d) = scan(pending, b"STARTUPDIR", is_lead) { f.dir = d; }
    if let Some(t) = scan(pending, b"PROGTYPE", is_lead) { f.progtype = Some(t); f.progc = None; }
    Some(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: u8) -> bool { false }
    fn sjis(b: u8) -> bool { matches!(b, 0x81..=0x9F | 0xE0..=0xFC) }
    fn scan(s: &[u8], k: &[u8]) -> Option<Vec<u8>> { super::scan(s, k, &none) }
    fn append(q: &[u8], m: &[u8]) -> Vec<u8> { super::append(q, m, &none) }
    fn title_value(t: &[u8]) -> Vec<u8> { super::title_value(t, &none) }
    fn escape(t: &[u8]) -> Vec<u8> { super::escape(t, &none) }
    fn program_fields(r: &[u8], p: &[u8]) -> Option<ProgramFields> { super::program_fields(r, p, &none) }

    /// Codepage 932's KATAKANA TA ends in a caret (0x5E): it
    /// escapes nothing, and is not dropped from a title's end.
    #[test]
    fn a_double_byte_character_ending_in_a_caret_stays_whole() {
        const BAR: &[u8] = b"\x83\x5E";
        let mut queued = b"TITLE=".to_vec();
        queued.extend(super::title_value(BAR, &sjis));
        assert_eq!(queued, b"TITLE=\x83\x5E");
        let queued = super::append(&queued, b"OBJECTID=<A>", &sjis);
        assert_eq!(super::scan(&queued, b"TITLE", &sjis).as_deref(), Some(BAR));
        assert_eq!(super::scan(&queued, b"OBJECTID", &sjis).as_deref(), Some(&b"<A>"[..]));
        assert_eq!(super::append(b"K=\x83\x5E;", b"Z=1", &sjis), b"K=\x83\x5E;Z=1", "the item has ended");
        assert_eq!(super::scan(b"T=\x83\x5E^;a;B=2", b"T", &sjis).as_deref(), Some(&b"\x83\x5E;a"[..]));
        // Half a character would take what follows it.
        assert_eq!(super::title_value(b"a\x83", &sjis), b"a");
        assert_eq!(super::escape(b"\x83;", &sjis), b"^;");
    }

    #[test]
    fn setup_strings_scan_as_libwps_does() {
        let s = b"TITLE=Lunch;text=a^;b;OBJECTID=<WP_X>;EMPTY=;BROKEN";
        assert_eq!(scan(s, b"title").as_deref(), Some(&b"Lunch"[..]), "any case");
        assert_eq!(scan(s, b"TEXT").as_deref(), Some(&b"a;b"[..]), "^; a semicolon");
        assert_eq!(scan(s, b"OBJECTID").as_deref(), Some(&b"<WP_X>"[..]));
        assert_eq!(scan(s, b"EMPTY").as_deref(), Some(&b""[..]));
        assert_eq!(scan(s, b"BROKEN"), None, "no '='");
        assert_eq!(scan(s, b"TIT"), None, "a whole key only");
        assert_eq!(scan(b"", b"X"), None);
        assert_eq!(scan(b"A=x^", b"A").as_deref(), Some(&b"x^"[..]), "a '^' at the end stays");
        assert_eq!(scan(b"A=1;B=2;a=3", b"A").as_deref(), Some(&b"3"[..]), "the last occurrence wins");
    }

    /// A record as libwps writes it: header, class, then the saved values.
    fn record(class: &[u8], values: &[(&[u8], u32, u32, &[u8])]) -> Vec<u8> {
        let mut r = Vec::new();
        for w in [RECORD_MAGIC, RECORD_VERSION, class.len() as u32] { r.extend(w.to_le_bytes()); }
        r.extend(class);
        r.extend((values.len() as u32).to_le_bytes());
        for (cls, key, kind, data) in values {
            r.extend((cls.len() as u32).to_le_bytes());
            r.extend(*cls);
            for w in [*key, *kind, data.len() as u32] { r.extend(w.to_le_bytes()); }
            r.extend(*data);
        }
        r
    }

    #[test]
    fn a_program_objects_fields_come_from_its_record_and_queue() {
        let r = record(b"WPProgram", &[(b"WPObject", 1, SAVED_STRING, b"Editor\0"), (b"WPProgram", 1, SAVED_LONG, &3u32.to_le_bytes()),
                                     (b"WPProgram", 3, SAVED_STRING, b"C:\\E.EXE\0"), (b"WPProgram", 6, SAVED_DATA, b"A=1\0\0")]);
        let f = program_fields(&r, b"").unwrap();
        assert_eq!((f.title.as_slice(), f.exe.as_slice(), f.progc, f.params.as_slice()), (&b"Editor"[..], &b"C:\\E.EXE"[..], Some(3), &b""[..]));
        let f = program_fields(&r, b"TITLE=New^;one;PARAMETERS=-x;PROGTYPE=FULLSCREEN;").unwrap();
        assert_eq!((f.title.as_slice(), f.params.as_slice(), f.progc, f.progtype.as_deref()),
                   (&b"New;one"[..], &b"-x"[..], None, Some(&b"FULLSCREEN"[..])), "the queue wins");
        let fresh = new_record(b"WPProgram").unwrap();
        assert_eq!(program_fields(&fresh, b"EXENAME=C:\\A.EXE").unwrap().exe, b"C:\\A.EXE", "a record without values yet");
        let header_only = &fresh[..fresh.len() - 4];
        assert_eq!(program_fields(header_only, b"").unwrap(), ProgramFields::default());
        assert!(program_fields(&new_record(b"WPFolder").unwrap(), b"").is_none(), "not a program");
        let mut cut = r.clone();
        cut.pop();
        assert!(record_values(&cut).is_none(), "cut short");
        let bad = record(b"WPProgram", &[(b"WPObject", 1, SAVED_STRING, b"no nul")]);
        assert!(record_values(&bad).is_none(), "a string without its NUL");
        let kind = record(b"WPProgram", &[(b"WPObject", 1, 9, b"x")]);
        assert!(record_values(&kind).is_none(), "an unknown kind");
    }

    #[test]
    fn escaped_values_scan_back() {
        for v in [&b"plain"[..], b"semi;colon", b"^;", b"^", b";;", b"a=b"] {
            let mut setup = b"K=".to_vec();
            setup.extend(escape(v));
            assert_eq!(scan(&setup, b"K").as_deref(), Some(v), "{:?}", String::from_utf8_lossy(v));
        }
    }

    #[test]
    fn queued_setups_append_and_records_start_empty() {
        assert_eq!(append(b"", b"A=1"), b"A=1");
        assert_eq!(append(b"A=1", b"B=2"), b"A=1;B=2");
        assert_eq!(append(b"A=1;", b"B=2"), b"A=1;B=2");
        assert_eq!(append(b"A=1", b""), b"A=1");
        // A value ending in an escaped semicolon is not an item's end
        // (found by the wps_setup fuzz target).
        assert_eq!(append(b"K=^;", b"Z=1"), b"K=^;;Z=1");
        assert_eq!(scan(&append(b"K=^;", b"Z=1"), b"Z").as_deref(), Some(&b"1"[..]));
        let r = new_record(b"Card").unwrap();
        assert_eq!(&r[..4], &RECORD_MAGIC.to_le_bytes());
        assert_eq!(&r[12..16], b"Card");
        assert_eq!(&r[16..], &0u32.to_le_bytes(), "no saved values");
        assert!(new_record(b"").is_none() && new_record(&[b'x'; 256]).is_none() && new_record(b"a\0b").is_none());
        assert_eq!(handle_key(0x0002_0001), "00020001");
        // A title's carets at its end are dropped, or the next item would
        // join it (found by the fuzz target).
        assert_eq!(title_value(b"a;b^^"), b"a^;b");
        let mut queued = b"TITLE=".to_vec();
        queued.extend(title_value(b"x^"));
        assert_eq!(scan(&append(&queued, b"Z=1"), b"Z").as_deref(), Some(&b"1"[..]));
    }
}
