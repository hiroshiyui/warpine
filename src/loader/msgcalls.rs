// SPDX-License-Identifier: GPL-3.0-or-later
//
// MSG.DLL message helpers, after the IBM Control Program Programming
// Reference: `DosGetMessage` (MSG.6), `DosInsertMessage` (MSG.4),
// `DosPutMessage` (MSG.5) and `DosQueryMessageCP` (MSG.8).
//
// `DosGetMessage` reads Warpine's own message files (`msgfile.rs`,
// ADR-0105), from the program's bound message segment or from a file.
//
// The 32-bit ordinals are those of the Open Watcom import library
// `os2386.lib` (ADR-0006): MSG.4 `DosInsertMessage`, MSG.5
// `DosPutMessage`, MSG.6 `DOS32TRUEGETMESSAGE`, MSG.8
// `DOS32IQUERYMESSAGECP`; MSG.1–3 and MSG.7 are the 16-bit entry points.
// The library's own `DosGetMessage` (object `msgseg32`) calls MSG.6 with
// the address of the program's message segment as an extra first argument,
// which Warpine skips and removes from the stack on return (its caller
// removes only DosGetMessage's seven arguments; `msg_callee_pop`). The library has no `DosQueryMessageCP` import; a
// program reaches MSG.8 with the four arguments of `<bsedos.h>`'s
// `DosQueryMessageCP` (anything after them is ignored).
//
// `DosInsertMessage` replaces `%1` … `%9` in a message by the strings of
// the insertion table. `DosQueryMessageCP` reports the one codepage of a
// message file. `DosPutMessage` moves a word that would go past column 78
// to a new line.
//
// Unverified (the Reference is silent): a `%n` without a table string, and
// `%0` / `%%`, are left as they are; a message too long for the buffer is
// cut to it with `ERROR_MR_MSG_TOO_LONG`; a list that does not fit
// `DosQueryMessageCP`'s buffer is `ERROR_BUFFER_OVERFLOW`; a missing file
// is `ERROR_FILE_NOT_FOUND`, one that is there and cannot be read
// `ERROR_MR_UN_ACC_MSGF`; a word longer than a line stays whole, and one of
// double-byte characters may break between any two of them.

use super::mutex_ext::MutexExt;
use super::codepage::{cp_decode, cp_encode};
use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::translations::text_with;
use crate::texts;

/// `ERROR_MR_MSG_TOO_LONG` (`<bseerr.h>`).
pub const ERROR_MR_MSG_TOO_LONG: u32 = 316;
/// `ERROR_MR_MID_NOT_FOUND` (`<bseerr.h>`).
pub const ERROR_MR_MID_NOT_FOUND: u32 = 317;
/// `ERROR_MR_UN_ACC_MSGF` (`<bseerr.h>`).
pub const ERROR_MR_UN_ACC_MSGF: u32 = 318;
/// `ERROR_MR_INV_MSGF_FORMAT` (`<bseerr.h>`).
pub const ERROR_MR_INV_MSGF_FORMAT: u32 = 319;
/// `ERROR_MR_INV_IVCOUNT` (`<bseerr.h>`).
pub const ERROR_MR_INV_IVCOUNT: u32 = 320;
/// `ERROR_MR_UN_PERFORM` (`<bseerr.h>`).
pub const ERROR_MR_UN_PERFORM: u32 = 321;

/// Most insertion strings (`%1` … `%9`).
pub const MAX_INSERTIONS: u32 = 9;
/// Longest insertion string taken.
const MAX_INSERTION: usize = 4096;
/// Longest message taken.
pub const MAX_MESSAGE: usize = 64 * 1024;
/// Longest message-file name, as `DosOpen`'s.
const MAX_MSG_FILE_NAME: usize = 259;
/// The column no word of `DosPutMessage`'s goes past.
const LAST_COLUMN: usize = 78;
/// Language family and dialect reported by `DosQueryMessageCP`.
const LANGUAGE_UNKNOWN: u16 = 0;

/// MSG ordinal of `DOS32TRUEGETMESSAGE` (the library's `DosGetMessage`).
pub const MSG_TRUE_GET_MESSAGE: u32 = 6;
/// Bytes of the message-segment argument `DosGetMessage`'s stub adds.
const MSG_SEGMENT_ARG_BYTES: u64 = 4;

/// Argument bytes MSG ordinal `ord` removes from the stack on return
/// (beyond the `_System` caller's own cleanup): the stub of Open Watcom's
/// `os2386.lib` (`msgseg32`) pushes the message segment under the return
/// address and its caller removes only `DosGetMessage`'s seven arguments,
/// so MSG.6 removes the segment itself (deduced from the stub's code;
/// unverified against OS/2).
pub fn msg_callee_pop(ord: u32) -> u64 {
    if ord == MSG_TRUE_GET_MESSAGE { MSG_SEGMENT_ARG_BYTES } else { 0 }
}

/// `msg` with `%1` … `%9` replaced by `table[n - 1]`.
pub fn insert_strings(msg: &[u8], table: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::with_capacity(msg.len());
    let mut i = 0;
    while i < msg.len() {
        if msg[i] == b'%'
            && let Some(&d) = msg.get(i + 1)
            && (b'1'..=b'9').contains(&d)
            && let Some(s) = table.get(usize::from(d - b'1'))
        {
            out.extend_from_slice(s);
            i += 2;
            continue;
        }
        out.push(msg[i]);
        i += 1;
    }
    out
}

/// The `DosQueryMessageCP` buffer for `codepages`.
pub fn message_cp_list(codepages: &[u16]) -> Vec<u8> {
    let mut words = vec![codepages.len() as u16];
    words.extend_from_slice(codepages);
    words.extend_from_slice(&[LANGUAGE_UNKNOWN, LANGUAGE_UNKNOWN]);
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// The lines `DosPutMessage` makes of a message, from column 1 on, taken
/// in pieces of whole characters.
struct MessageLines {
    cp: u32,
    /// Where the next character goes.
    column: usize,
    /// The word being read, and the columns it takes.
    word: Vec<u8>,
    columns: usize,
    /// It is longer than a line, and goes out as it comes.
    long: bool,
}

/// What a character is to a line.
enum InLine { Blank, LineEnd, Of { columns: usize, alone: bool } }

impl MessageLines {
    fn new(cp: u32) -> Self { Self { cp, column: 1, word: Vec::new(), columns: 0, long: false } }

    /// The bytes of the character `data` begins with, and what it is.
    fn character(&self, data: &[u8]) -> (usize, InLine) {
        let one = |of| (1, of);
        match data[0] {
            b'\r' | b'\n' => return one(InLine::LineEnd),
            b' ' | b'\t' => return one(InLine::Blank),
            // An ANSI sequence, which moves nothing but the cursor.
            0x1B if data.get(1) == Some(&b'[') => {
                const LONGEST: usize = 32;
                let end = data.iter().take(LONGEST).skip(2).position(|b| (0x40..=0x7E).contains(b));
                return (end.map_or(1, |n| n + 3), InLine::Of { columns: 0, alone: false });
            }
            0..0x20 | 0x7F => return one(InLine::Of { columns: 0, alone: false }),
            0x20..0x80 => return one(InLine::Of { columns: 1, alone: false }),
            _ => {}
        }
        if self.cp == super::codepage::CP_UTF8 {
            let bytes = match data[0] { 0xC2..=0xDF => 2, 0xE0..=0xEF => 3, 0xF0..=0xF4 => 4, _ => 1 };
            let c = data.get(..bytes).and_then(|b| std::str::from_utf8(b).ok()).and_then(|s| s.chars().next());
            return c.map_or(one(InLine::Of { columns: 1, alone: false }), |c| (bytes, Self::wide(c)));
        }
        if super::locale::is_dbcs_lead_byte(data[0], self.cp) && data.len() > 1 { return (2, InLine::Of { columns: 2, alone: true }) }
        one(InLine::Of { columns: 1, alone: false })
    }

    /// A character past ASCII: the East Asian ones take two columns and
    /// are words of their own, as the double-byte code pages have them.
    fn wide(c: char) -> InLine {
        let wide = matches!(c, '\u{1100}'..='\u{115F}' | '\u{2E80}'..='\u{A4CF}' | '\u{AC00}'..='\u{D7A3}' | '\u{F900}'..='\u{FAFF}'
                               | '\u{FE30}'..='\u{FE6F}' | '\u{FF00}'..='\u{FF60}' | '\u{FFE0}'..='\u{FFE6}' | '\u{20000}'..='\u{3FFFD}');
        InLine::Of { columns: if wide { 2 } else { 1 }, alone: wide }
    }

    /// Put the word read so far, on a new line if it does not fit.
    fn place(&mut self, out: &mut Vec<u8>) {
        if self.column > 1 && self.column - 1 + self.columns > LAST_COLUMN {
            out.extend_from_slice(b"\r\n");
            self.column = 1;
        }
        self.put(out);
    }

    /// Put what was read of the word where the line is.
    fn put(&mut self, out: &mut Vec<u8>) {
        out.append(&mut self.word);
        self.column += std::mem::take(&mut self.columns);
    }

    /// The end of a word.
    fn end_word(&mut self, out: &mut Vec<u8>) {
        if !self.word.is_empty() { self.place(out); }
        self.long = false;
    }

    /// `data`, the next of the message, in its lines. Its last word waits
    /// for what follows, or for [`Self::end_word`].
    fn add(&mut self, data: &[u8], out: &mut Vec<u8>) {
        const TAB: usize = 8;
        /// Bytes of a word kept back: enough for a line of any code page.
        const MOST_KEPT: usize = 4 * LAST_COLUMN;
        let mut at = 0;
        while at < data.len() {
            let (bytes, what) = self.character(&data[at..]);
            let character = &data[at..at + bytes];
            at += bytes;
            if !matches!(what, InLine::Of { alone: false, .. }) { self.end_word(out); }
            match what {
                InLine::LineEnd => {
                    out.extend_from_slice(character);
                    self.column = 1;
                }
                InLine::Blank => {
                    out.extend_from_slice(character);
                    self.column = if character == b"\t" { (self.column - 1) / TAB * TAB + TAB + 1 } else { self.column + 1 };
                }
                InLine::Of { columns, alone } => {
                    self.word.extend_from_slice(character);
                    self.columns += columns;
                    if self.long {
                        self.put(out);
                    } else if self.columns > LAST_COLUMN || self.word.len() > MOST_KEPT {
                        self.place(out);
                        self.long = true;
                    }
                    if alone { self.end_word(out); }
                }
            }
        }
    }
}

/// Why there is no message file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoFile {
    /// It is not where it was looked for.
    Missing,
    /// It is there, and cannot be read: a folder, somebody's who shares it
    /// with nobody, or larger than any message file.
    Unreadable,
}

/// Where `DosGetMessage` found a message, or why it did not.
#[derive(Debug, PartialEq, Eq)]
enum Lookup {
    Found { prefix: Vec<u8>, text: Vec<u8> },
    NoFile(NoFile),
    BadFile,
    /// Made by a newer Warpine's tools (ADR-0252).
    NewerFile,
    NoMessage,
}

/// The text `DosGetMessage` gives instead of a message, with the error it
/// returns (Warpine's wording; ADR-0105).
fn failure_text(lookup: &Lookup, file: &[u8], number: u32, cp: u32) -> Option<(u32, Vec<u8>)> {
    let say = |text| format!("{}\r\n", text_with(text, cp, &[("file", &cp_decode(file, cp)), ("number", &format_args!("{number:04}"))]));
    let (rc, text) = match lookup {
        Lookup::Found { .. } => return None,
        Lookup::NoFile(NoFile::Missing) => (ERROR_FILE_NOT_FOUND, say(texts::MSG_NO_FILE)),
        Lookup::NoFile(NoFile::Unreadable) => (ERROR_MR_UN_ACC_MSGF, say(texts::MSG_UNREADABLE)),
        Lookup::BadFile => (ERROR_MR_INV_MSGF_FORMAT, say(texts::MSG_BAD_FILE)),
        Lookup::NewerFile => (ERROR_MR_INV_MSGF_FORMAT, say(texts::MSG_NEWER_FILE)),
        Lookup::NoMessage => (ERROR_MR_MID_NOT_FOUND, say(texts::MSG_NO_MESSAGE)),
    };
    Some((rc, cp_encode(&text, cp)))
}

/// Message `number` of a parsed file, with its id prefix when it shows one.
fn lookup_in(file: Result<super::msgfile::MsgFile, super::msgfile::FormatError>, number: u32) -> Lookup {
    let Ok(file) = file else { return Lookup::BadFile };
    match file.get(number) {
        Some(m) if m.kind != super::msgfile::MsgType::Unused => Lookup::Found {
            prefix: if m.kind.shows_id() { file.id_prefix(number) } else { Vec::new() },
            text: m.text.clone(),
        },
        _ => Lookup::NoMessage,
    }
}

/// A message file's bytes from the drives: `name` as it is when it names
/// a drive or directory, else in the root directory of the system's drive,
/// in the current directory, then in each of `dpath`'s directories
/// (Control Program Reference).
pub(crate) fn message_file_on_drives(drives: &super::mutex_ext::Ordered<super::vfs::DriveManager>, name: &str, dpath: &str) -> Result<Vec<u8>, NoFile> {
    if name.is_empty() || name.chars().any(char::is_control) { return Err(NoFile::Missing); }
    let plain = !name.contains(['\\', '/', ':']);
    let mut candidates = Vec::new();
    if plain { candidates.push(format!("C:\\{name}")); }
    candidates.push(name.to_string());
    if plain {
        candidates.extend(dpath.split(';').map(str::trim).filter(|d| !d.is_empty())
            .map(|d| format!("{}\\{name}", d.trim_end_matches(['\\', '/']))));
    }
    let mut why = NoFile::Missing;
    for c in candidates {
        // Through the drive: a host folder, or a package's (ADR-0165).
        match crate::loader::vfs::read_whole_file_unlocked(drives, &c, super::msgfile::MAX_FILE) {
            Ok(bytes) => return Ok(bytes),
            // Not there, or on a drive that is not.
            Err(e) if [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_INVALID_DRIVE, ERROR_INVALID_NAME, ERROR_FILENAME_EXCED_RANGE].contains(&e.0) => {}
            Err(_) => why = NoFile::Unreadable,
        }
    }
    Err(why)
}

/// Message `number` of message file `bytes` (or why there is none) named
/// `file`, as DosGetMessage gives it: its id prefix and text with `table`
/// put in for `%1` … `%9`, or the text saying why there is none; with
/// `NO_ERROR` or the error. `translated` may have the text of a message
/// the file has in the user's language (ADR-0236); `cp`: the code page Warpine's
/// own are written in.
pub(crate) fn compose_message(bytes: Result<&[u8], NoFile>, file: &[u8], number: u32, table: &[Vec<u8>],
                              translated: &dyn Fn() -> Option<Vec<u8>>, cp: u32) -> (u32, Vec<u8>) {
    let lookup = match bytes {
        Ok(bytes) if super::msgfile::is_newer(bytes) => Lookup::NewerFile,
        Ok(bytes) => lookup_in(super::msgfile::parse(bytes), number),
        Err(why) => Lookup::NoFile(why),
    };
    log::debug!("  message {number} of {:?}: {lookup:?}", String::from_utf8_lossy(file));
    match failure_text(&lookup, file, number, cp) {
        Some((rc, text)) => (rc, text),
        None => {
            let Lookup::Found { prefix, text } = lookup else { unreachable!("failure_text covers the rest") };
            let mut out = prefix;
            out.extend_from_slice(&insert_strings(&translated().unwrap_or(text), table));
            (NO_ERROR, out)
        }
    }
}

impl super::Loader {
    /// DosGetMessage(pTable, cTable, pBuf, cbBuf, msgNumber, pszFile,
    /// pcbMsg), with the program's bound message segment (0: none) the
    /// library stub passes first (ADR-0105).
    ///
    /// The message comes from the segment's file of that name, else from
    /// the file: a name with a drive or directory as it is; a plain name
    /// in the root directory, the current one, then along `DPATH`. Its text is that of
    /// the file of the same name in the program's `LANG` folder, for the
    /// first of the user's languages that has it (ADR-0236). Errors and warnings
    /// get their id (`ABC0001: `); `%1` … `%9` take the table's strings.
    /// When there is no such file or message, the buffer gets a text
    /// saying so and the call returns the error.
    #[allow(clippy::too_many_arguments)] // the segment and the API's seven arguments
    pub fn dos_get_message(&self, segment: u32, p_table: u32, c_table: u32, p_buf: u32, cb_buf: u32,
                           msg_num: u32, psz_file: u32, pcb_msg: u32) -> u32 {
        if c_table > MAX_INSERTIONS { return ERROR_MR_INV_IVCOUNT; }
        if pcb_msg == 0 || (cb_buf != 0 && p_buf == 0) { return ERROR_INVALID_PARAMETER; }
        let file = match self.message_file_name(psz_file) { Ok(f) => f, Err(rc) => return rc };
        let mut table = Vec::new();
        for n in 0..c_table {
            let Some(s) = p_table.checked_add(4 * n).and_then(|p| self.guest_read::<u32>(p))
                .and_then(|p| self.guest_cstr(p, MAX_INSERTION))
                else { return ERROR_INVALID_PARAMETER };
            table.push(s);
        }
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let bytes = self.bound_message_file(segment, &file).map_or_else(|| self.message_file(&file, cp), Ok);
        let (mut rc, mut out) = compose_message(bytes.as_deref().map_err(|&why| why), &file, msg_num, &table, &|| {
            self.shared.program_translations.get()?.message(&super::codepage::cp_decode(&file, cp), msg_num, cp)
        }, cp);
        if out.len() > cb_buf as usize {
            out.truncate(cb_buf as usize);
            if rc == NO_ERROR { rc = ERROR_MR_MSG_TOO_LONG; }
        }
        if !out.is_empty() && self.guest_write_bytes(p_buf, &out).is_none() { return ERROR_INVALID_PARAMETER; }
        if self.guest_write::<u32>(pcb_msg, out.len() as u32).is_none() { return ERROR_INVALID_PARAMETER; }
        rc
    }

    /// The name of the message file at `psz`: `ERROR_FILENAME_EXCED_RANGE`
    /// for one longer than any file's.
    fn message_file_name(&self, psz: u32) -> Result<Vec<u8>, u32> {
        const LOOKED_AT: usize = 64 * 1024;
        match self.guest_cstr(psz, LOOKED_AT) {
            Some(name) if name.len() <= MAX_MSG_FILE_NAME => Ok(name),
            Some(_) => Err(ERROR_FILENAME_EXCED_RANGE),
            None => Err(ERROR_INVALID_PARAMETER),
        }
    }

    /// The bytes of message file `file`, a name in code page `cp`, from the
    /// drives ([`message_file_on_drives`]).
    fn message_file(&self, file: &[u8], cp: u32) -> Result<Vec<u8>, NoFile> {
        let dpath = self.environment_value("DPATH").unwrap_or_default();
        message_file_on_drives(&self.shared.drive_mgr, &cp_decode(file, cp), &dpath)
    }

    /// DosPutMessage (MSG ordinal 5): write a message to a file or device,
    /// in lines that end between its words ([`MessageLines`]).
    pub(crate) fn dos_put_message(&self, hf: u32, cb_msg: u32, p_msg: GuestPtr) -> u32 {
        log::debug!("  DosPutMessage(hf={hf}, cb={cb_msg})");
        self.plain(hf, || {
            if cb_msg == 0 { return if self.handle_target(hf).is_some() { NO_ERROR } else { ERROR_INVALID_HANDLE }; }
            if p_msg.is_null() || !self.input_there(p_msg, cb_msg) { return ERROR_INVALID_PARAMETER; }
            // In pieces of whole characters: the length is the program's. A
            // message pipe takes each of them, line ends added.
            const PIECE: u32 = 1 << 19;
            let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
            let mut lines = MessageLines::new(cp);
            // A file gets all of it or nothing, as from one DosWrite.
            let file = if cb_msg > PIECE { self.shared.drive_mgr.lock_or_recover().io_target(hf).ok() } else { None };
            let before = file.as_ref().and_then(|f| f.mark());
            let (mut done, mut written) = (0, 0u64);
            while done < cb_msg {
                let want = (cb_msg - done).min(PIECE);
                let Some(mut piece) = p_msg.checked_add(u64::from(done)).and_then(|p| self.read_bytes_at(p, want as usize)) else { return ERROR_INVALID_PARAMETER };
                let last = done + want == cb_msg;
                if !last { piece.truncate(super::codepage::whole_characters(&piece, cp)); }
                done += piece.len() as u32;
                let mut out = Vec::with_capacity(piece.len());
                lines.add(&piece, &mut out);
                if last { lines.end_word(&mut out); }
                match self.write_handle(hf, &out) {
                    Ok(n) if n as usize == out.len() => written += u64::from(n),
                    // A pipe that is not to be waited for took less.
                    Ok(_) => return ERROR_MR_UN_PERFORM,
                    Err(rc) => {
                        // What went before is not written a second time.
                        if written > 0 { super::interrupt::keep_result(); }
                        if let (Some(file), Some(before)) = (&file, before) { file.take_back(before, written); }
                        return rc;
                    }
                }
            }
            NO_ERROR
        })
    }

    /// The file named like `file` in the program's bound message segment
    /// at `segment` (bounded reads; anything that is not Warpine's segment
    /// is ignored).
    fn bound_message_file(&self, segment: u32, file: &[u8]) -> Option<Vec<u8>> {
        use super::msgfile::{segment_entries, segment_head_size, segment_name, MAX_FILE, MAX_NAME};
        if segment == 0 { return None; }
        let count = self.guest_read::<u32>(segment.checked_add(8)?)?;
        let head = self.guest_read_bytes(segment, segment_head_size(count))?;
        let want = segment_name(&String::from_utf8_lossy(file));
        segment_entries(&head)?.into_iter().find_map(|(name_off, off, len)| {
            let name = self.guest_cstr(segment.checked_add(name_off)?, MAX_NAME + 1)?;
            if !name.eq_ignore_ascii_case(want.as_bytes()) || len as usize > MAX_FILE { return None; }
            self.guest_read_bytes(segment.checked_add(off)?, len as usize)
        })
    }


    /// The value of `name` (case-insensitive) in the process environment
    /// (`pib_pchenv`), decoded in the process codepage (code review
    /// 2026-12-03: `ETC` and `DPATH` were read as UTF-8).
    pub(crate) fn environment_value(&self, name: &str) -> Option<String> {
        let name = super::codepage::cp_encode(name, self.process_codepage());
        let (_, value) = self.environment_entry(&name)?;
        Some(super::codepage::cp_decode(&value, self.process_codepage()))
    }

    /// Variable `name` (bytes in the process codepage, matched without
    /// regard to ASCII case) in the process's environment: the guest
    /// address of its value and the value's bytes. The one walk of the
    /// environment block, in bytes (code review 2026-12-04: DosScanEnv
    /// stepped by decoded lengths and lost its place after a non-ASCII
    /// value).
    pub(crate) fn environment_entry(&self, name: &[u8]) -> Option<(u32, Vec<u8>)> {
        /// Bound on the environment walked.
        const MAX_ENVIRONMENT: u32 = 64 * 1024;
        let start = self.guest_read::<u32>(PIB_BASE + PIB_PCHENV_OFFSET)?;
        let mut prefix = name.to_vec();
        prefix.push(b'=');
        let mut at = start;
        while at.checked_sub(start)? < MAX_ENVIRONMENT {
            let entry = self.guest_cstr(at, MAX_ENVIRONMENT as usize)?;
            if entry.is_empty() { return None; }
            if entry.len() >= prefix.len() && entry[..prefix.len()].eq_ignore_ascii_case(&prefix) {
                let value_at = at.checked_add(prefix.len() as u32)?;
                return Some((value_at, entry[prefix.len()..].to_vec()));
            }
            at = at.checked_add(entry.len() as u32 + 1)?;
        }
        None
    }

    /// DosInsertMessage(pTable, cTable, pszMsg, cbMsg, pBuf, cbBuf, pcbMsg).
    #[allow(clippy::too_many_arguments)] // the API's seven arguments
    pub fn dos_insert_message(&self, p_table: u32, c_table: u32, p_msg: u32, cb_msg: u32,
                              p_buf: u32, cb_buf: u32, pcb_msg: u32) -> u32 {
        if c_table > MAX_INSERTIONS { return ERROR_MR_INV_IVCOUNT; }
        if cb_msg as usize > MAX_MESSAGE { return ERROR_MR_MSG_TOO_LONG; }
        if pcb_msg == 0 || (cb_buf != 0 && p_buf == 0) { return ERROR_INVALID_PARAMETER; }
        let Some(msg) = (if cb_msg == 0 { Some(Vec::new()) } else { self.guest_read_bytes(p_msg, cb_msg as usize) })
            else { return ERROR_INVALID_PARAMETER };
        let mut table = Vec::new();
        for n in 0..c_table {
            let Some(s) = p_table.checked_add(4 * n).and_then(|p| self.guest_read::<u32>(p))
                .and_then(|p| self.guest_cstr(p, MAX_INSERTION))
                else { return ERROR_INVALID_PARAMETER };
            table.push(s);
        }
        let mut out = insert_strings(&msg, &table);
        // Both outputs are looked at before either is written (ADR-0193 rule 6).
        if !self.guest_output_ok(pcb_msg, 4) { return ERROR_INVALID_PARAMETER; }
        let rc = if out.len() > cb_buf as usize {
            out.truncate(cb_buf as usize);
            ERROR_MR_MSG_TOO_LONG
        } else {
            NO_ERROR
        };
        if !out.is_empty() && self.guest_write_bytes(p_buf, &out).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        if self.guest_write::<u32>(pcb_msg, out.len() as u32).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        rc
    }

    /// DosQueryMessageCP(pb, cb, pszFilename, pcbBuf): the code page of a
    /// message file's texts, the process's where it names none, and no
    /// language. The file is looked for as `DosGetMessage` does.
    pub fn dos_query_message_cp(&self, pb: u32, cb: u32, psz_file: u32, pcb_buf: u32) -> u32 {
        let file = match self.message_file_name(psz_file) { Ok(f) => f, Err(rc) => return rc };
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let codepage = match self.message_file(&file, cp).map(|bytes| super::msgfile::parse(&bytes)) {
            Ok(Ok(f)) if f.codepage != 0 => f.codepage,
            Ok(Ok(_)) => u16::try_from(cp).unwrap_or(0),
            Ok(Err(_)) => return ERROR_MR_INV_MSGF_FORMAT,
            Err(NoFile::Missing) => return ERROR_FILE_NOT_FOUND,
            Err(NoFile::Unreadable) => return ERROR_MR_UN_ACC_MSGF,
        };
        let list = message_cp_list(&[codepage]);
        if list.len() > cb as usize { return ERROR_BUFFER_OVERFLOW; }
        if pb == 0 || pcb_buf == 0 || !self.guest_output_ok(pb, list.len()) || !self.guest_output_ok(pcb_buf, 4) { return ERROR_INVALID_PARAMETER; }
        self.write_out_bytes(pb, &list);
        self.write_out::<u32>(pcb_buf, list.len() as u32);
        NO_ERROR
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::Loader;

    fn v(s: &str) -> Vec<u8> { s.as_bytes().to_vec() }

    /// Code review 2026-12-03: environment values are in the process
    /// codepage, names case-insensitive.
    #[test]
    fn environment_values_are_decoded_in_the_process_codepage() {
        let l = Loader::new_mock();
        l.shared.active_codepage.store(437, std::sync::atomic::Ordering::Relaxed);
        let env = l.shared.mem_mgr.lock_or_recover().alloc(64).unwrap();
        l.guest_write_bytes(env, b"PATH=C:\\\0etc=C:\\\x84\0\0").unwrap();
        l.guest_write::<u32>(PIB_BASE + PIB_PCHENV_OFFSET, env).unwrap();
        assert_eq!(l.environment_value("ETC").as_deref(), Some("C:\\\u{e4}"));
        assert_eq!(l.environment_value("path").as_deref(), Some("C:\\"));
        assert_eq!(l.environment_value("DPATH"), None);
    }

    /// Code review 2026-12-04: DosScanEnv finds a variable after one whose
    /// value is not ASCII, and points at its value's bytes.
    #[test]
    fn scan_env_walks_the_environment_in_bytes() {
        let l = Loader::new_mock();
        l.shared.active_codepage.store(437, std::sync::atomic::Ordering::Relaxed);
        let env = l.shared.mem_mgr.lock_or_recover().alloc(64).unwrap();
        l.guest_write_bytes(env, b"A=\x84\x94\x81\0PATH=C:\\BIN\0\0").unwrap();
        l.guest_write::<u32>(PIB_BASE + PIB_PCHENV_OFFSET, env).unwrap();
        let name = env + 40;
        l.guest_write_bytes(name, b"path\0").unwrap();
        assert_eq!(l.dos_scan_env(name, name + 8), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(name.wrapping_add(8)), Some(env + 6 + 5), "PATH's value");
        l.guest_write_bytes(name, b"NONE\0").unwrap();
        assert_eq!(l.dos_scan_env(name, name + 8), ERROR_ENVVAR_NOT_FOUND);
    }

    #[test]
    fn insertion_replaces_numbered_markers() {
        let t = [v("one"), v("two")];
        assert_eq!(insert_strings(b"a %1 b %2 c %1", &t), v("a one b two c one"));
        assert_eq!(insert_strings(b"%3 %0 %% %", &t), v("%3 %0 %% %"));
        assert_eq!(insert_strings(b"%2%1", &t), v("twoone"));
        assert_eq!(insert_strings(b"", &t), v(""));
    }

    #[test]
    fn only_get_message_removes_its_segment_argument() {
        assert_eq!(msg_callee_pop(MSG_TRUE_GET_MESSAGE), 4);
        for ord in [4, 5, 8] { assert_eq!(msg_callee_pop(ord), 0); }
    }

    #[test]
    fn codepage_lists_are_words() {
        assert_eq!(message_cp_list(&[850]), vec![1, 0, 0x52, 0x03, 0, 0, 0, 0]);
    }

    const TABLE: u32 = 0x0010_0000;
    const S1: u32 = 0x0010_0100;
    const MSG: u32 = 0x0010_0200;
    const BUF: u32 = 0x0010_0300;
    const PCB: u32 = 0x0010_0400;

    #[test]
    fn dos_insert_message_fills_the_buffer() {
        let l = Loader::new_mock();
        l.guest_write_bytes(S1, b"World\0").unwrap();
        l.guest_write::<u32>(TABLE, S1).unwrap();
        l.guest_write_bytes(MSG, b"Hello %1!").unwrap();
        assert_eq!(l.dos_insert_message(TABLE, 1, MSG, 9, BUF, 64, PCB), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(PCB), Some(12));
        assert_eq!(l.guest_read_bytes(BUF, 12).unwrap(), b"Hello World!");
        assert_eq!(l.dos_insert_message(TABLE, 1, MSG, 9, BUF, 5, PCB), ERROR_MR_MSG_TOO_LONG);
        assert_eq!(l.guest_read::<u32>(PCB), Some(5));
        assert_eq!(l.dos_insert_message(TABLE, 10, MSG, 9, BUF, 64, PCB), ERROR_MR_INV_IVCOUNT);
        assert_eq!(l.dos_insert_message(TABLE, 1, MSG, 9, BUF, 64, 0), ERROR_INVALID_PARAMETER);
        // A table entry pointing outside guest memory.
        l.guest_write::<u32>(TABLE + 4, 0xFFFF_FFF0).unwrap();
        assert_eq!(l.dos_insert_message(TABLE, 2, MSG, 9, BUF, 64, PCB), ERROR_INVALID_PARAMETER);
        let end = l.shared.guest_mem.size() as u32 - 4;
        assert_eq!(l.dos_insert_message(TABLE, 0, end, 64, BUF, 64, PCB), ERROR_INVALID_PARAMETER);
    }

    const SEG: u32 = 0x0011_0000;
    const NAME: u32 = 0x0010_0500;

    /// A loader with a bound segment holding APP.MSG at `SEG`.
    fn with_segment() -> Loader {
        use crate::loader::msgfile::{build_segment, compile, write};
        let l = Loader::new_mock();
        let app = write(&compile(b"APP\nAPP0001E: File %1 is missing.\nAPP0002P: Go?\nAPP0003?: \n", 0).unwrap()).unwrap();
        l.guest_write_bytes(SEG, &build_segment(&[("app.msg".into(), app)]).unwrap()).unwrap();
        l.guest_write_bytes(S1, b"a.txt\0").unwrap();
        l.guest_write::<u32>(TABLE, S1).unwrap();
        l
    }

    fn get(l: &Loader, count: u32, size: u32, number: u32, file: &[u8]) -> (u32, Vec<u8>) {
        l.guest_write_bytes(NAME, file).unwrap();
        l.guest_write_bytes(NAME + file.len() as u32, b"\0").unwrap();
        let rc = l.dos_get_message(SEG, TABLE, count, BUF, size, number, NAME, PCB);
        let n = l.guest_read::<u32>(PCB).unwrap();
        (rc, l.guest_read_bytes(BUF, n as usize).unwrap_or_default())
    }

    #[test]
    fn dos_get_message_reads_the_bound_segment() {
        let l = with_segment();
        assert_eq!(get(&l, 1, 64, 1, b"APP.MSG"), (NO_ERROR, v("APP0001: File a.txt is missing.\r\n")));
        assert_eq!(get(&l, 0, 64, 2, b"C:\\X\\app.msg"), (NO_ERROR, v("Go?")), "found by its name, in any case");
        assert_eq!(get(&l, 1, 12, 1, b"APP.MSG"), (ERROR_MR_MSG_TOO_LONG, v("APP0001: Fil")));
        let (rc, text) = get(&l, 0, 128, 3, b"APP.MSG");
        assert_eq!(rc, ERROR_MR_MID_NOT_FOUND, "an unused number");
        assert!(String::from_utf8_lossy(&text).contains("0003"));
        assert_eq!(get(&l, 0, 128, 9, b"APP.MSG").0, ERROR_MR_MID_NOT_FOUND);
        let (rc, text) = get(&l, 0, 128, 1, b"OTHER.MSG");
        assert_eq!(rc, ERROR_FILE_NOT_FOUND);
        assert!(String::from_utf8_lossy(&text).contains("OTHER.MSG"));
    }

    /// A message file of a later version (ADR-0252) says that, with the
    /// error of a file that is none.
    #[test]
    fn a_newer_message_file_is_named() {
        use crate::loader::msgfile::{compile, is_newer, parse, write};
        let mut file = write(&compile(b"APP\nAPP0001E: text\n", 437).unwrap()).unwrap();
        assert!(!is_newer(&file));
        file[8] = 2;
        assert!(is_newer(&file) && parse(&file).unwrap_err().to_string().contains("version 2 needs a newer Warpine"));
        file[8] = 0;
        assert!(!is_newer(&file) && parse(&file).is_err());
        let (rc, text) = failure_text(&Lookup::NewerFile, b"X.MSG", 7, 437).unwrap();
        assert_eq!((rc, text), (ERROR_MR_INV_MSGF_FORMAT, b"SYS0319: The message file X.MSG needs a newer Warpine.\r\n".to_vec()));
    }

    /// ADR-0236: each message in the first of the user's languages that has
    /// it, and only messages the program has.
    #[test]
    fn dos_get_message_gives_each_message_in_the_user_s_language() {
        use crate::loader::msgfile::{compile, write};
        let dir = tempfile::tempdir().unwrap();
        for (locale, source, cp) in [("zh_TW", "APP\nAPP0001E: 找不到檔案 %1。\nAPP0003I: 多\n".as_bytes().to_vec(), 1208),
                                     ("ja_JP", crate::loader::codepage::cp_encode("APP\nAPP0001E: %1がありません。\nAPP0002P: いいですか\n", 932), 932)] {
            std::fs::create_dir_all(dir.path().join("LANG").join(locale)).unwrap();
            std::fs::write(dir.path().join("LANG").join(locale).join("app.msg"), write(&compile(&source, cp).unwrap()).unwrap()).unwrap();
        }
        let l = with_segment();
        *l.shared.locale.lock_or_recover() = super::super::locale::Os2Locale::default().of_program(&[b"LANGUAGE=zh_TW:ja_JP".to_vec()]);
        l.load_translations(0, &super::super::lx_loader::ModuleFile::Host(dir.path().join("APP.EXE").to_string_lossy().into_owned()));
        let text = |cp: u32, number| {
            l.shared.active_codepage.store(cp, std::sync::atomic::Ordering::Relaxed);
            let (rc, t) = get(&l, 1, 128, number, b"C:\\X\\APP.MSG");
            (rc, crate::loader::codepage::cp_decode(&t, cp))
        };
        assert_eq!(text(950, 1), (NO_ERROR, "APP0001: 找不到檔案 a.txt。\r\n".into()), "the id and its place are the program's");
        assert_eq!(text(950, 2), (NO_ERROR, "いいですか".into()));
        assert_eq!(text(932, 1).1, "APP0001: a.txtがありません。\r\n", "what the code page can write");
        assert_eq!(text(437, 1).1, "APP0001: File a.txt is missing.\r\n");
        assert_eq!(text(950, 3).0, ERROR_MR_MID_NOT_FOUND, "a translation adds no message");
    }

    #[test]
    fn dos_get_message_checks_its_arguments() {
        let l = with_segment();
        l.guest_write_bytes(NAME, b"APP.MSG\0").unwrap();
        assert_eq!(l.dos_get_message(SEG, TABLE, 10, BUF, 64, 1, NAME, PCB), ERROR_MR_INV_IVCOUNT);
        assert_eq!(l.dos_get_message(SEG, TABLE, 1, BUF, 64, 1, NAME, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_get_message(SEG, TABLE, 1, 0, 64, 1, NAME, PCB), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_get_message(SEG, TABLE, 1, BUF, 64, 1, 0, PCB), ERROR_INVALID_PARAMETER);
        l.guest_write::<u32>(TABLE, 0xFFFF_FFF0).unwrap();
        assert_eq!(l.dos_get_message(SEG, TABLE, 1, BUF, 64, 1, NAME, PCB), ERROR_INVALID_PARAMETER);
    }

    #[test]
    fn foreign_or_damaged_segments_are_ignored() {
        let l = with_segment();
        // Another compiler's segment: not Warpine's magic.
        l.guest_write_bytes(SEG, b"\xFFMSGSEG").unwrap();
        assert_eq!(get(&l, 1, 64, 1, b"APP.MSG").0, ERROR_FILE_NOT_FOUND);
        // Warpine's magic with entries pointing outside guest memory.
        let l = with_segment();
        l.guest_write::<u32>(SEG + 16, 0xFFFF_FF00).unwrap();
        assert_eq!(get(&l, 1, 64, 1, b"APP.MSG").0, ERROR_FILE_NOT_FOUND);
        let l = with_segment();
        l.guest_write::<u32>(SEG + 20, u32::MAX).unwrap();
        assert_eq!(get(&l, 1, 64, 1, b"APP.MSG").0, ERROR_FILE_NOT_FOUND, "a size past 16 MB is not read");
        // A segment at the very end of guest memory.
        let end = l.shared.guest_mem.size() as u32 - 4;
        l.guest_write_bytes(NAME, b"APP.MSG\0").unwrap();
        assert_eq!(l.dos_get_message(end, TABLE, 1, BUF, 64, 1, NAME, PCB), ERROR_FILE_NOT_FOUND);
    }

    /// ADR-0247: a word that would go past column 78 begins a new line, in
    /// whatever pieces the message comes.
    #[test]
    fn a_message_is_put_in_lines_of_whole_words() {
        let lines = |cp: u32, message: &[u8]| {
            let put = |pieces: &[&[u8]]| {
                let (mut l, mut out) = (MessageLines::new(cp), Vec::new());
                for p in pieces { l.add(p, &mut out); }
                l.end_word(&mut out);
                out
            };
            let whole = put(&[message]);
            // But for an ANSI sequence, which only a message of pieces' size cuts.
            for at in (0..message.len()).filter(|&at| !message.contains(&0x1B) && crate::loader::codepage::whole_characters(&message[..at], cp) == at) {
                assert_eq!(put(&[&message[..at], &message[at..]]), whole, "in two pieces at {at}");
            }
            whole
        };
        let s = |n: usize| "x".repeat(n);
        let is = |cp, message: String, want: String| assert_eq!(String::from_utf8(lines(cp, message.as_bytes())).unwrap(), want);
        is(437, "Short, and\r\ntwo lines.\r\n".into(), "Short, and\r\ntwo lines.\r\n".into());
        is(437, format!("{} {}", s(70), s(7)), format!("{} {}", s(70), s(7)));
        is(437, format!("{} {}", s(70), s(8)), format!("{} \r\n{}", s(70), s(8)));
        is(437, format!("{}\r\n{} b", s(70), s(76)), format!("{}\r\n{} b", s(70), s(76)));
        is(437, format!("{} y\tz", s(68)), format!("{} y\tz", s(68)));
        is(437, format!("{}\tz", s(73)), format!("{}\t\r\nz", s(73)));
        // Longer than a line: whole, on a line of its own.
        is(437, format!("a {} b", s(100)), format!("a \r\n{} \r\nb", s(100)));
        is(437, s(200), s(200));
        // Bytes a screen shows nothing of take no column.
        is(437, format!("{}\u{7} {}", s(70), s(7)), format!("{}\u{7} {}", s(70), s(7)));
        is(437, format!("{} \u{1b}[1;33m{}\u{1b}[0m", s(70), s(7)), format!("{} \u{1b}[1;33m{}\u{1b}[0m", s(70), s(7)));
        // Double-byte text has no blanks, and breaks between characters.
        let han = "漢".repeat(40);
        let broken = format!("{}\r\n漢", "漢".repeat(39));
        assert_eq!(lines(932, &cp_encode(&han, 932)), cp_encode(&broken, 932));
        is(1208, han.clone(), broken.clone());
        is(1208, format!("a{han}"), format!("a{}\r\n漢漢", "漢".repeat(38)));
        is(1208, format!("{} don\u{2019}t", s(73)), format!("{} \r\ndon\u{2019}t", s(73)));
        assert_eq!(lines(1208, &[0xE6, 0x61, 0xFF]), [0xE6, 0x61, 0xFF], "what is no UTF-8 stays");
    }

    /// REXXUTIL's SysGetMessage (round seven K7): a plain name looked for
    /// in C:\ first, then the current directory and DPATH; a message
    /// composed with its inserts, the failure's text without a file.
    #[test]
    fn messages_from_the_drives_for_sys_get_message() {
        use crate::loader::msgfile::{compile, write};
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("MSG")).unwrap();
        let root = write(&compile(b"APP\nAPP0001I: In the root, %1.\n", 0).unwrap()).unwrap();
        let deep = write(&compile(b"APP\nAPP0001I: Along DPATH.\nAPP0002I: Only here.\n", 0).unwrap()).unwrap();
        std::fs::write(dir.path().join("APP.MSG"), root).unwrap();
        std::fs::write(dir.path().join("MSG").join("DEEP.MSG"), deep).unwrap();
        let l = Loader::new_mock();
        l.shared.drive_mgr.lock_or_recover()
            .mount(2, Box::new(crate::loader::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let found = |name: &str| message_file_on_drives(&l.shared.drive_mgr, name, "C:\\MSG");
        let compose = |bytes: Result<Vec<u8>, NoFile>, number| compose_message(bytes.as_deref().map_err(|&why| why), b"X.MSG", number, &[b"here".to_vec()], &|| None, 437);
        assert_eq!(compose(found("APP.MSG"), 1), (NO_ERROR, v("In the root, here.\r\n")));
        assert_eq!(compose(found("DEEP.MSG"), 2), (NO_ERROR, v("Only here.\r\n")), "along DPATH");
        assert!(found("C:\\MSG\\DEEP.MSG").is_ok(), "a path as it is");
        assert_eq!((found("NONE.MSG"), found("Z:\\NONE.MSG"), found("C:\\NO\\X.MSG")), (Err(NoFile::Missing), Err(NoFile::Missing), Err(NoFile::Missing)));
        assert_eq!(found("C:\\MSG"), Err(NoFile::Unreadable), "a folder");
        assert_eq!((compose(Err(NoFile::Missing), 3).0, compose(Err(NoFile::Unreadable), 3).0), (ERROR_FILE_NOT_FOUND, ERROR_MR_UN_ACC_MSGF));
        assert!(String::from_utf8_lossy(&compose(Err(NoFile::Missing), 3).1).contains("X.MSG"));
    }

    #[test]
    fn failure_texts_name_the_file_and_the_number() {
        let (rc, t) = failure_text(&Lookup::NoMessage, b"X.MSG", 7, 437).unwrap();
        assert_eq!((rc, String::from_utf8(t).unwrap()), (ERROR_MR_MID_NOT_FOUND, "SYS0317: Message 0007 was not found in X.MSG.\r\n".into()));
        assert_eq!(failure_text(&Lookup::BadFile, b"X.MSG", 7, 437).unwrap().0, ERROR_MR_INV_MSGF_FORMAT);
        assert_eq!(failure_text(&Lookup::NoFile(NoFile::Unreadable), b"X.MSG", 7, 437).unwrap(), (ERROR_MR_UN_ACC_MSGF, v("SYS0318: The message file X.MSG cannot be read.\r\n")));
        assert!(failure_text(&Lookup::Found { prefix: vec![], text: vec![] }, b"X.MSG", 7, 437).is_none());
    }

    #[test]
    fn dos_query_message_cp_reads_the_file() {
        use crate::loader::msgfile::{compile, write};
        let dir = tempfile::tempdir().unwrap();
        for (name, cp) in [("A.MSG", 850), ("B.MSG", 0)] { std::fs::write(dir.path().join(name), write(&compile(b"APP\nAPP0001I: x\n", cp).unwrap()).unwrap()).unwrap(); }
        std::fs::write(dir.path().join("C.MSG"), b"no messages").unwrap();
        std::fs::create_dir(dir.path().join("D.MSG")).unwrap();
        let l = Loader::new_mock();
        l.shared.drive_mgr.lock_or_recover()
            .mount(2, Box::new(crate::loader::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let ask = |name: &str, cb| {
            l.guest_write_bytes(NAME, name.as_bytes()).unwrap();
            l.guest_write_bytes(NAME + name.len() as u32, b"\0").unwrap();
            l.dos_query_message_cp(BUF, cb, NAME, PCB)
        };
        assert_eq!((ask("A.MSG", 64), l.guest_read::<u32>(PCB)), (NO_ERROR, Some(8)));
        assert_eq!(l.guest_read_bytes(BUF, 8).unwrap(), message_cp_list(&[850]));
        assert_eq!((ask("B.MSG", 64), l.guest_read_bytes(BUF, 8).unwrap()), (NO_ERROR, message_cp_list(&[437])), "the program's");
        assert_eq!((ask("C.MSG", 64), ask("D.MSG", 64)), (ERROR_MR_INV_MSGF_FORMAT, ERROR_MR_UN_ACC_MSGF));
        assert_eq!((ask("E.MSG", 64), ask("Z:\\NO\\SUCH.MSG", 64)), (ERROR_FILE_NOT_FOUND, ERROR_FILE_NOT_FOUND));
        assert_eq!((ask(&"n".repeat(260), 64), ask("A.MSG", 7)), (ERROR_FILENAME_EXCED_RANGE, ERROR_BUFFER_OVERFLOW));
        assert_eq!(l.dos_query_message_cp(BUF, 64, 0, PCB), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_query_message_cp(BUF, 64, NAME, 0), ERROR_INVALID_PARAMETER);
    }
}
