// SPDX-License-Identifier: GPL-3.0-or-later
//
//! INF / HLP help files (ADR-0132): the header, the table of contents, the
//! index and the panels' text.
//!
//! The layout is the one Open Watcom's IPF compiler `wipfc` writes (its
//! `header.hpp`, `toc.hpp`, `page.cpp`), the public specification ADR-0132
//! takes; all values are little-endian and packed.
//!
//! - The header (155 bytes): `"HSP"`, flags (`0x01` an INF book, `0x10` an
//!   HLP library), its size, the version, then the counts and file offsets
//!   of the tables (TOC, panel numbers and names, index, full-text search,
//!   cells, dictionary, images, NLS, extended header) and a 48-byte title.
//! - The TOC: `tocCount` entries, each found through the `u32` file offset
//!   at `tocOffsetOffset + 4 * i`. An entry is its size, flags (nesting
//!   level in the low four bits, then extended, hidden, has-children), the
//!   number of cells its text occupies, then — when extended — a flags word
//!   and the optional origin (5 bytes), size (5), style (2), group (2) and
//!   control (2) it announces, then a `u16` cell index per cell, then the
//!   title, to the end of the entry.
//! - The global dictionary (`gdict.cpp`, `gdword.cpp`): `dictCount` words
//!   from `dictOffset`, `dictSize` bytes in all, each a length byte that
//!   counts itself, then the word.
//! - The index (`index.cpp`): `indexCount` entries from `indexOffset`,
//!   back to back: the text's size (a sort key's length byte and bytes
//!   included), flags (bit 0 `:i1.`, bit 1 `:i2.`, bit 6 global, bit 7 a
//!   sort key), the synonym count, the panel's TOC index (`u16`), the sort
//!   key, the text, then a `u32` per synonym. wipfc writes it sorted.
//! - A cell (`cell.hpp`, `cell.cpp`), found through the `u32` file offset at
//!   `cellOffsetOffset + 4 * i`: a zero byte, the `u32` file offset of its
//!   local dictionary, that dictionary's entry count (a byte), the length of
//!   its encoded text (`u16`), the text, then the local dictionary: a `u16`
//!   global word index per entry. A panel's text is its cells' in order.
//! - The NLS table (`nls.cpp`, `cntrydef.hpp`): at `nlsOffset`, its
//!   country record gives the codepage the text is written in
//!   ([`nls_codepage`]).
//! - Formatted panels (ADR-0146): [`panel_lines`] follows the escape
//!   sequences `cell.hpp` lists — margins, styles, examples, links, hidden
//!   text — into [`Line`]s of styled [`Span`]s; a bitmap (`:artwork.`,
//!   escape `0x0E`, or `0x0F` defining a hypergraphic) is a line of its own
//!   ([`ImageRef`]: its offset from the header's image offset, made
//!   absolute, read by `ipf_bitmap.rs`).
//! - Encoded text (`cell.hpp`, `text.cpp`, `link.cpp`): a byte below `0xFA`
//!   is a word (its local dictionary entry); `0xFA` ends a paragraph, `0xFB`
//!   centres, `0xFC` toggles automatic spacing (on at each cell's start: a
//!   space follows each word), `0xFD` breaks the line, `0xFE` is a space,
//!   and `0xFF` starts an escape sequence: a size byte counting itself and
//!   the type byte, the type, its arguments (formatting, links, images).
//!   [`panel_lines`] gives the formatted lines, [`lines_text`] their text.
//!
//! No `Loader`: the fuzz target (`fuzz/fuzz_targets/ipf_file.rs`) reads this
//! file alone. Every offset and size comes from the file and is checked
//! against it; nothing is read past the data.

/// The header's size.
pub const HEADER_SIZE: usize = 155;
const MAGIC: &[u8; 3] = b"HSP";
const TITLE_AT: usize = HEADER_SIZE - TITLE_SIZE;
const TITLE_SIZE: usize = 48;
/// The header's flags.
const FLAG_INF: u8 = 0x01;
const FLAG_HLP: u8 = 0x10;
/// A TOC entry's fixed part, and its flags.
const TOC_FIXED: usize = 3;
const TOC_LEVEL: u8 = 0x0F;
const TOC_EXTENDED: u8 = 0x20;
const TOC_HIDDEN: u8 = 0x40;
const TOC_HAS_CHILDREN: u8 = 0x80;
/// An extended entry's flags word, and the parts it announces with their
/// sizes, in the order they follow it.
const EXT_SET_POS: u16 = 0x0001;
const EXT_SET_SIZE: u16 = 0x0002;
const EXT_SET_STYLE: u16 = 0x0008;
const EXT_SET_CTRL: u16 = 0x0040;
const EXT_SET_GROUP: u16 = 0x0400;
const EXT_PARTS: [(u16, usize); 5] = [(EXT_SET_POS, 5), (EXT_SET_SIZE, 5), (EXT_SET_STYLE, 2),
                                      (EXT_SET_GROUP, 2), (EXT_SET_CTRL, 2)];

/// A cell's fixed part: a zero byte, the local dictionary's offset, its
/// count, the text's length.
const CELL_FIXED: usize = 8;
/// Encoded text's codes (`cell.hpp`); smaller bytes are words.
const INDEX_FIXED: usize = 5;
const INDEX_PRIMARY: u8 = 0x01;
const INDEX_SECONDARY: u8 = 0x02;
const INDEX_GLOBAL: u8 = 0x40;
const INDEX_SORT_KEY: u8 = 0x80;

const TEXT_PARAGRAPH: u8 = 0xFA;
const TEXT_CENTER: u8 = 0xFB;
const TEXT_TOGGLE_SPACING: u8 = 0xFC;
const TEXT_LINE_BREAK: u8 = 0xFD;
const TEXT_SPACE: u8 = 0xFE;
const TEXT_ESCAPE: u8 = 0xFF;

/// Why a file is not one this reader takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpfError {
    /// Shorter than its header, or without `"HSP"`.
    NotIpf,
    /// A table or entry lies outside the file, or does not fit its size.
    Malformed(&'static str),
}

/// What the header says (the parts read so far).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpfHeader {
    /// An HLP help library (else an INF book).
    pub help_library: bool,
    pub version: (u8, u8),
    pub toc_count: u16,
    pub toc_offset_offset: u32,
    /// The panel-number table (`res=`): its entry count and file offset.
    pub panel_count: u16,
    pub panel_offset: u32,
    /// The panel-name table (`name=`, `id=`): its entry count and offset.
    pub name_count: u16,
    pub name_offset: u32,
    pub cell_count: u16,
    /// The file offset of the cells' offset table (`u32` each).
    pub cell_offset_offset: u32,
    pub dict_count: u16,
    /// The global dictionary: its file offset and size in bytes.
    pub dict_offset: u32,
    pub dict_size: u32,
    /// The index (`:i1.` / `:i2.`): its entry count and file offset.
    pub index_count: u16,
    pub index_offset: u32,
    /// Where the bitmaps start (`:artwork.`: offsets in panels count from
    /// here, `ipf_bitmap.rs`).
    pub image_offset: u32,
    /// The database title, its bytes up to the first NUL (codepage text).
    pub title: Vec<u8>,
}

/// One table-of-contents entry: a panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocEntry {
    /// Its heading level, 1 for `:h1.`.
    pub level: u8,
    pub hidden: bool,
    pub has_children: bool,
    pub extended: bool,
    /// The cells holding its text.
    pub cells: Vec<u16>,
    /// Its title (codepage text).
    pub title: Vec<u8>,
    pub window: PanelWindow,
}

/// What a heading says of the window its panel is shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PanelWindow {
    /// Its group number (`group=`).
    pub group: Option<u16>,
    /// The control area of its own (`ctrlarea=page`): [`DEFAULT_CONTROLS`],
    /// [`NO_CONTROLS`], else a group of [`Controls`] counted from 1.
    pub control: Option<u16>,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|x| u16::from_le_bytes([x[0], x[1]]))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

/// The header of the INF / HLP file in `data`.
pub fn parse_header(data: &[u8]) -> Result<IpfHeader, IpfError> {
    if data.len() < HEADER_SIZE || &data[..3] != MAGIC {
        return Err(IpfError::NotIpf);
    }
    let flags = data[3];
    if flags & (FLAG_INF | FLAG_HLP) == 0 {
        return Err(IpfError::NotIpf);
    }
    let hdrsize = u16_at(data, 4).unwrap_or(0) as usize;
    if hdrsize < HEADER_SIZE {
        return Err(IpfError::Malformed("header size"));
    }
    let title = &data[TITLE_AT..TITLE_AT + TITLE_SIZE];
    let title = title[..title.iter().position(|&c| c == 0).unwrap_or(TITLE_SIZE)].to_vec();
    // Offsets of the header's fields (header.hpp's order).
    Ok(IpfHeader {
        help_library: flags & FLAG_HLP != 0,
        version: (data[6], data[7]),
        toc_count: u16_at(data, 8).unwrap_or(0),
        toc_offset_offset: u32_at(data, 18).unwrap_or(0),
        panel_count: u16_at(data, 22).unwrap_or(0),
        panel_offset: u32_at(data, 24).unwrap_or(0),
        name_count: u16_at(data, 28).unwrap_or(0),
        name_offset: u32_at(data, 30).unwrap_or(0),
        index_count: u16_at(data, 34).unwrap_or(0),
        index_offset: u32_at(data, 36).unwrap_or(0),
        cell_count: u16_at(data, 62).unwrap_or(0),
        cell_offset_offset: u32_at(data, 64).unwrap_or(0),
        dict_size: u32_at(data, 68).unwrap_or(0),
        dict_count: u16_at(data, 72).unwrap_or(0),
        dict_offset: u32_at(data, 74).unwrap_or(0),
        image_offset: u32_at(data, IMAGE_OFFSET_AT).unwrap_or(0),
        title,
    })
}

/// The header's image offset (wipfc's `header.hpp`: after the dictionary's).
const IMAGE_OFFSET_AT: usize = 78;
/// The header's NLS table offset and size (wipfc's `header.hpp`: after the
/// image offset and the highest local index).
const NLS_OFFSET_AT: usize = 83;
const NLS_SIZE_AT: usize = 87;
/// The NLS table's first record, the country record (`cntrydef.hpp`): its
/// size, type, format, value, country, then the codepage; 10 bytes at
/// least (wipfc writes 12, IBM's compiler 10 or 12).
const NLS_COUNTRY_MIN: usize = 10;
const NLS_CODEPAGE_AT: usize = 8;
/// The codepage of a file without one (IPF's default).
pub const DEFAULT_CODEPAGE: u32 = 850;

/// The codepage the file in `data` is written in, from its NLS table's
/// country record; `None` when it has none (or names codepage 0).
pub fn nls_codepage(data: &[u8]) -> Option<u32> {
    let at = u32_at(data, NLS_OFFSET_AT)? as usize;
    let size = u32_at(data, NLS_SIZE_AT)? as usize;
    if size < NLS_COUNTRY_MIN { return None; }
    let rec = data.get(at..at.checked_add(NLS_COUNTRY_MIN)?)?;
    if (u16_at(rec, 0)? as usize) < NLS_COUNTRY_MIN { return None; }
    let cp = u16_at(rec, NLS_CODEPAGE_AT)?;
    (cp != 0).then_some(cp as u32)
}

/// The codepage to read the file in `data` in: its NLS table's, else
/// [`DEFAULT_CODEPAGE`].
pub fn text_codepage(data: &[u8]) -> u32 {
    nls_codepage(data).unwrap_or(DEFAULT_CODEPAGE)
}

// ── The extended header: fonts and other databases (ADR-0146 addendum) ──

/// Where the header keeps the extended header's file offset (as wipfc
/// writes it, checked by compiling `:font.` and `database=` sources).
const EXT_OFFSET_AT: usize = 0x5B;
/// The extended header's fields: the font table's entry count and offset,
/// the database table's entry count, offset and size.
const EXT_FONT_COUNT: usize = 0;
const EXT_FONT_OFFSET: usize = 2;
const EXT_DB_COUNT: usize = 6;
const EXT_DB_OFFSET: usize = 8;
const EXT_DB_SIZE: usize = 12;
const EXT_FIXED: usize = 16;
/// Where it has the control areas' table: its offset and size (wipfc's
/// output for `:ctrldef.`).
const EXT_CTRL_OFFSET: usize = 40;
const EXT_CTRL_SIZE: usize = 44;
/// A font entry: a NUL-padded face name, then height, width and codepage.
const FONT_FACE_SIZE: usize = 33;
const FONT_ENTRY_SIZE: usize = FONT_FACE_SIZE + 6;

/// A font of the file's font table (`:font facename= size=HxW`); index 0
/// is the default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpfFont {
    /// Its face name (codepage text).
    pub face: Vec<u8>,
    /// Its size in points (0: the default).
    pub height: u16,
    pub width: u16,
    pub codepage: u16,
}

/// The extended header of the file in `data`, if it has one.
fn extended_header(data: &[u8]) -> Option<&[u8]> {
    let at = u32_at(data, EXT_OFFSET_AT)? as usize;
    if at == 0 { return None; }
    data.get(at..at.checked_add(EXT_FIXED)?)
}

/// The font table of the file in `data`: empty when it has none.
pub fn parse_fonts(data: &[u8]) -> Result<Vec<IpfFont>, IpfError> {
    let Some(ext) = extended_header(data) else { return Ok(Vec::new()) };
    let count = u16_at(ext, EXT_FONT_COUNT).unwrap_or(0) as usize;
    let at = u32_at(ext, EXT_FONT_OFFSET).unwrap_or(0) as usize;
    let table = at.checked_add(count * FONT_ENTRY_SIZE).and_then(|end| data.get(at..end))
        .ok_or(IpfError::Malformed("font table"))?;
    Ok(table.as_chunks::<FONT_ENTRY_SIZE>().0.iter().map(|e| {
        let face = &e[..FONT_FACE_SIZE];
        IpfFont {
            face: face[..face.iter().position(|&c| c == 0).unwrap_or(FONT_FACE_SIZE)].to_vec(),
            height: u16_at(e, FONT_FACE_SIZE).unwrap_or(0),
            width: u16_at(e, FONT_FACE_SIZE + 2).unwrap_or(0),
            codepage: u16_at(e, FONT_FACE_SIZE + 4).unwrap_or(0),
        }
    }).collect())
}

/// The other help libraries the file's links name (`database=`), by
/// index: empty when it names none. Each entry is a size byte counting
/// itself, then the name.
pub fn parse_databases(data: &[u8]) -> Result<Vec<Vec<u8>>, IpfError> {
    let Some(ext) = extended_header(data) else { return Ok(Vec::new()) };
    let count = u16_at(ext, EXT_DB_COUNT).unwrap_or(0) as usize;
    if count == 0 { return Ok(Vec::new()); }
    let at = u32_at(ext, EXT_DB_OFFSET).unwrap_or(0) as usize;
    let size = u32_at(ext, EXT_DB_SIZE).unwrap_or(0) as usize;
    let mut table = at.checked_add(size).and_then(|end| data.get(at..end)).ok_or(IpfError::Malformed("database table"))?;
    let mut names = Vec::with_capacity(count.min(table.len()));
    for _ in 0..count {
        let n = *table.first().ok_or(IpfError::Malformed("database entry"))? as usize;
        let entry = table.get(1..n).filter(|_| n >= 1).ok_or(IpfError::Malformed("database entry"))?;
        names.push(entry.to_vec());
        table = &table[n.max(1)..];
    }
    Ok(names)
}

/// A push button the author defined (`:pbutton.`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorButton {
    pub res: u16,
    /// Its text, `~` before the mnemonic (codepage text).
    pub text: Vec<u8>,
}

/// A file's control areas (`:ctrldef.`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Controls {
    /// The author's push buttons.
    pub buttons: Vec<AuthorButton>,
    /// The groups (`:ctrl.`): numbers of buttons, those of Warpine's first
    /// (see [`OWN_BUTTONS`]).
    pub groups: Vec<Vec<u16>>,
    /// The cover page's group, as [`PanelWindow::control`] counts them.
    pub cover: u16,
}

/// A control area with no push buttons, and the default one.
pub const NO_CONTROLS: u16 = 0xFFFF;
pub const DEFAULT_CONTROLS: u16 = 0;
/// How many of a group's numbers stand for the predefined push buttons:
/// ESC, SEARCH, PRINT, INDEX, CONTENTS, BACK, FORWARD. The author's follow.
pub const OWN_BUTTONS: u16 = 7;

/// A button's fixed part: its type (1), number and text's length.
const BUTTON_FIXED: usize = 5;
const CONTROLS_FIXED: usize = 8;

/// The control areas of the file in `data`; the default for one without.
pub fn parse_controls(data: &[u8]) -> Result<Controls, IpfError> {
    let bad = IpfError::Malformed("control area table");
    let none = Ok(Controls::default());
    if extended_header(data).is_none() { return none; }
    let ext = u32_at(data, EXT_OFFSET_AT).unwrap_or(0) as usize;
    let (Some(at), Some(size)) = (u32_at(data, ext.saturating_add(EXT_CTRL_OFFSET)), u32_at(data, ext.saturating_add(EXT_CTRL_SIZE))) else { return none };
    if at == 0 || size == 0 { return none; }
    // The size does not count the fixed part in every file: the table is
    // read as far as its counts say, inside the file.
    let table = data.get(at as usize..).ok_or(bad.clone())?;
    let word = |o: usize| u16_at(table, o).ok_or(bad.clone());
    let (buttons, groups, cover) = (word(0)?, word(2)?, word(4)?);
    let mut pos = CONTROLS_FIXED;
    let mut out = Controls { cover, ..Controls::default() };
    for _ in 0..buttons {
        let res = word(pos + 2)?;
        let len = *table.get(pos + BUTTON_FIXED - 1).ok_or(bad.clone())? as usize;
        let text = table.get(pos + BUTTON_FIXED..pos + BUTTON_FIXED + len).ok_or(bad.clone())?.to_vec();
        out.buttons.push(AuthorButton { res, text });
        pos += BUTTON_FIXED + len;
    }
    for _ in 0..groups {
        let n = word(pos)? as usize;
        let items = table.get(pos + 2..pos + 2 + 2 * n).ok_or(bad.clone())?;
        out.groups.push(items.as_chunks::<2>().0.iter().map(|&w| u16::from_le_bytes(w)).collect());
        pos += 2 + 2 * n;
    }
    Ok(out)
}

/// The table of contents of the file in `data`, whose header is `header`.
pub fn parse_toc(data: &[u8], header: &IpfHeader) -> Result<Vec<TocEntry>, IpfError> {
    let count = header.toc_count as usize;
    let table = header.toc_offset_offset as usize;
    if table.checked_add(4 * count).is_none_or(|end| end > data.len()) {
        return Err(IpfError::Malformed("TOC offset table"));
    }
    (0..count).map(|i| {
        let at = u32_at(data, table + 4 * i).ok_or(IpfError::Malformed("TOC offset"))? as usize;
        parse_toc_entry(data, at)
    }).collect()
}

/// The TOC entry at file offset `at`.
fn parse_toc_entry(data: &[u8], at: usize) -> Result<TocEntry, IpfError> {
    let fixed = data.get(at..at + TOC_FIXED).ok_or(IpfError::Malformed("TOC entry"))?;
    let (size, flags, cell_count) = (fixed[0] as usize, fixed[1], fixed[2] as usize);
    let entry = data.get(at..at + size).filter(|_| size >= TOC_FIXED).ok_or(IpfError::Malformed("TOC entry size"))?;
    let mut pos = TOC_FIXED;
    let mut window = PanelWindow::default();
    if flags & TOC_EXTENDED != 0 {
        let ext = u16_at(entry, pos).ok_or(IpfError::Malformed("extended TOC entry"))?;
        pos += 2;
        for (bit, n) in EXT_PARTS.into_iter().filter(|(bit, _)| ext & bit != 0) {
            match bit {
                EXT_SET_GROUP => window.group = u16_at(entry, pos),
                EXT_SET_CTRL => window.control = u16_at(entry, pos),
                _ => {}
            }
            pos += n;
        }
    }
    let cells_end = pos + 2 * cell_count;
    if cells_end > entry.len() {
        return Err(IpfError::Malformed("TOC entry cells"));
    }
    let cells = (0..cell_count).map(|k| u16_at(entry, pos + 2 * k).unwrap_or(0)).collect();
    Ok(TocEntry {
        level: flags & TOC_LEVEL,
        hidden: flags & TOC_HIDDEN != 0,
        has_children: flags & TOC_HAS_CHILDREN != 0,
        extended: flags & TOC_EXTENDED != 0,
        cells,
        title: entry[cells_end..].to_vec(),
        window,
    })
}

/// One index entry (`:i1.`, `:i2.`, or an `:icmd.` when neither level
/// flag is set).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    /// An `:i1.` entry.
    pub primary: bool,
    /// An `:i2.` entry: it belongs to the `:i1.` before it.
    pub secondary: bool,
    pub global: bool,
    /// The TOC index of its panel.
    pub toc: u16,
    /// Its sort key (`sortkey=`), if any (codepage text).
    pub sort_key: Option<Vec<u8>>,
    /// Its text (codepage text).
    pub text: Vec<u8>,
    /// Its synonyms' `u32` references.
    pub synonyms: Vec<u32>,
}

/// The index of the file in `data`: `index_count` entries from
/// `index_offset`, back to back (wipfc's `index.cpp`): the text's size
/// (with the sort key's), flags (bit 0 `:i1.`, bit 1 `:i2.`, bit 6 global,
/// bit 7 a sort key), the synonym count, the TOC index (`u16`), then the
/// sort key (its length byte and bytes), the text, the synonyms (`u32`).
pub fn parse_index(data: &[u8], header: &IpfHeader) -> Result<Vec<IndexEntry>, IpfError> {
    let mut at = header.index_offset as usize;
    let mut out = Vec::with_capacity((header.index_count as usize).min(data.len() / INDEX_FIXED));
    for _ in 0..header.index_count {
        let fixed = data.get(at..at + INDEX_FIXED).ok_or(IpfError::Malformed("index entry"))?;
        let (size, flags, synonyms) = (fixed[0] as usize, fixed[1], fixed[2] as usize);
        let toc = u16::from_le_bytes([fixed[3], fixed[4]]);
        at += INDEX_FIXED;
        let body = data.get(at..at + size).ok_or(IpfError::Malformed("index entry size"))?;
        at += size;
        let (sort_key, text) = if flags & INDEX_SORT_KEY != 0 {
            let len = *body.first().ok_or(IpfError::Malformed("index sort key"))? as usize;
            let key = body.get(1..1 + len).ok_or(IpfError::Malformed("index sort key"))?;
            (Some(key.to_vec()), &body[1 + len..])
        } else {
            (None, body)
        };
        let syn = data.get(at..at + 4 * synonyms).ok_or(IpfError::Malformed("index synonyms"))?;
        at += 4 * synonyms;
        out.push(IndexEntry {
            primary: flags & INDEX_PRIMARY != 0,
            secondary: flags & INDEX_SECONDARY != 0,
            global: flags & INDEX_GLOBAL != 0,
            toc,
            sort_key,
            text: text.to_vec(),
            synonyms: syn.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect(),
        });
    }
    Ok(out)
}

/// The global dictionary of the file in `data`: its words, in order
/// (codepage text).
pub fn parse_dictionary<'a>(data: &'a [u8], header: &IpfHeader) -> Result<Vec<&'a [u8]>, IpfError> {
    let start = header.dict_offset as usize;
    let dict = start.checked_add(header.dict_size as usize).and_then(|end| data.get(start..end))
        .ok_or(IpfError::Malformed("dictionary"))?;
    let mut pos = 0;
    (0..header.dict_count).map(|_| {
        let len = *dict.get(pos).ok_or(IpfError::Malformed("dictionary word"))? as usize;
        let word = dict.get(pos + 1..pos + len).filter(|_| len >= 1).ok_or(IpfError::Malformed("dictionary word"))?;
        pos += len;
        Ok(word)
    }).collect()
}

/// `count` pairs of `u16`s at `offset`, stored as two runs: every first,
/// then every second.
fn paired_table(data: &[u8], offset: u32, count: u16, what: &'static str) -> Result<Vec<(u16, u16)>, IpfError> {
    let (at, n) = (offset as usize, count as usize);
    let table = at.checked_add(4 * n).and_then(|end| data.get(at..end)).ok_or(IpfError::Malformed(what))?;
    Ok((0..n).map(|i| (u16_at(table, 2 * i).unwrap_or(0), u16_at(table, 2 * (n + i)).unwrap_or(0))).collect())
}

/// The panel-number table: each `res=` number with its TOC index.
pub fn parse_panel_numbers(data: &[u8], header: &IpfHeader) -> Result<Vec<(u16, u16)>, IpfError> {
    paired_table(data, header.panel_offset, header.panel_count, "panel-number table")
}

/// The panel-name table: each name's global dictionary index with its TOC
/// index (wipfc puts `name=` and `id=` names there, in capitals).
pub fn parse_panel_names(data: &[u8], header: &IpfHeader) -> Result<Vec<(u16, u16)>, IpfError> {
    paired_table(data, header.name_offset, header.name_count, "panel-name table")
}

/// The TOC index of the panel numbered `res`, if any.
pub fn find_panel_number(data: &[u8], header: &IpfHeader, res: u16) -> Result<Option<u16>, IpfError> {
    Ok(parse_panel_numbers(data, header)?.into_iter().find(|&(r, _)| r == res).map(|(_, toc)| toc))
}

/// The TOC index of the panel named `name` (compared without case), if any.
pub fn find_panel_name(data: &[u8], header: &IpfHeader, dict: &[&[u8]], name: &[u8]) -> Result<Option<u16>, IpfError> {
    Ok(parse_panel_names(data, header)?.into_iter()
        .find(|&(w, _)| dict.get(w as usize).is_some_and(|word| word.eq_ignore_ascii_case(name)))
        .map(|(_, toc)| toc))
}

/// A cell: its local dictionary (global word indices) and encoded text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell<'a> {
    pub local: Vec<u16>,
    pub text: &'a [u8],
}

/// Cell `index` of the file in `data`.
pub fn parse_cell<'a>(data: &'a [u8], header: &IpfHeader, index: u16) -> Result<Cell<'a>, IpfError> {
    if index >= header.cell_count {
        return Err(IpfError::Malformed("cell index"));
    }
    let at = (header.cell_offset_offset as usize).checked_add(4 * index as usize)
        .and_then(|o| u32_at(data, o)).ok_or(IpfError::Malformed("cell offset"))? as usize;
    let fixed = at.checked_add(CELL_FIXED).and_then(|end| data.get(at..end)).ok_or(IpfError::Malformed("cell"))?;
    let (dict_at, dict_count, text_len) = (u32_at(fixed, 1).unwrap_or(0) as usize, fixed[5] as usize,
                                           u16_at(fixed, 6).unwrap_or(0) as usize);
    let text = data.get(at + CELL_FIXED..at + CELL_FIXED + text_len).ok_or(IpfError::Malformed("cell text"))?;
    let local = dict_at.checked_add(2 * dict_count).and_then(|end| data.get(dict_at..end))
        .ok_or(IpfError::Malformed("cell dictionary"))?
        .as_chunks::<2>().0.iter().map(|w| u16::from_le_bytes(*w)).collect();
    Ok(Cell { local, text })
}

// ── Formatted panels (ADR-0146) ─────────────────────────────────────────

/// Escape sequence types (wipfc's `cell.hpp`).
const ESC_LEFT_MARGIN: u8 = 0x02;
const ESC_RIGHT_MARGIN: u8 = 0x03;
const ESC_STYLE: u8 = 0x04;
const ESC_LINK: u8 = 0x05;
const ESC_FOOTNOTE: u8 = 0x07;
const ESC_END_LINK: u8 = 0x08;
const ESC_BEGIN_MONO: u8 = 0x0B;
const ESC_END_MONO: u8 = 0x0C;
const ESC_LAUNCH: u8 = 0x10;
const ESC_MARGIN_NEW_LINE: u8 = 0x11;
const ESC_MARGIN_FIT: u8 = 0x12;
const ESC_INFORM: u8 = 0x16;
const ESC_HIDE: u8 = 0x17;
const ESC_END_HIDE: u8 = 0x18;
const ESC_BEGIN_LINES: u8 = 0x1A;
const ESC_END_LINES: u8 = 0x1B;
const ESC_NOTE_MARGIN: u8 = 0x1C;
/// A bitmap (`:artwork.`): flags, then its `u32` offset from the image
/// table; a hypergraphic's (`0x0F`) has a subcode before them, 0 defining it.
const ESC_BITMAP: u8 = 0x0E;
const ESC_HYPERGRAPHIC: u8 = 0x0F;
/// `:font.`: an index into the font table (0: the default).
const ESC_FONT: u8 = 0x19;
/// A link into another library (`database=`): the database's index, the
/// target's `refid=` length and text.
const ESC_EXTERNAL: u8 = 0x1F;
/// A text of the program's (`:ddf res=`): its number, a word (wipfc's
/// `ddf.cpp`, checked against its output).
const ESC_DDF: u8 = 0x20;
/// `:color fc=` / `bc=`: a colour index (wipfc writes PM's `CLR_*`
/// indices, 0 for `default`).
const ESC_FOREGROUND: u8 = 0x13;
const ESC_BACKGROUND: u8 = 0x14;
/// The highest colour index (`CLR_PALEGRAY`); larger ones are read as the
/// default.
pub const MAX_COLOR_INDEX: u8 = 15;
/// Black, which has no such index of its own: a program's own text can ask
/// for it (`DdfSetColor`).
pub const COLOR_BLACK: u8 = 16;

/// Style bits of a [`Span`]: `ESC_STYLE`'s argument is italic (1), bold
/// (2) and underscored (4) combined; monospace is Warpine's own bit.
pub const STYLE_ITALIC: u8 = 0x01;
pub const STYLE_BOLD: u8 = 0x02;
pub const STYLE_UNDERLINE: u8 = 0x04;
pub const STYLE_MONO: u8 = 0x08;
const STYLE_HP_MASK: u8 = 0x07;

/// Where a link leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// A panel of this file, by TOC index (`:link reftype=hd`).
    Panel(u16),
    /// A footnote panel, by TOC index (`reftype=fn`).
    Footnote(u16),
    /// A program to start (`reftype=launch`): its command.
    Launch(Vec<u8>),
    /// A message to the application (`reftype=inform`): its number.
    Inform(u16),
    /// A panel of another library: the database table's entry and the
    /// panel's name (`refid=`).
    External { database: u8, id: Vec<u8> },
    /// A panel of this file by its number, or by its name: of a text the
    /// program made, which knows of no TOC index (`DdfHyperText`).
    Number(u16),
    Name(Vec<u8>),
}

/// Where a line's text stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

impl Link {
    /// The bytes it holds besides itself.
    fn payload_len(&self) -> usize {
        match self {
            Link::Launch(c) => c.len(),
            Link::External { id, .. } | Link::Name(id) => id.len(),
            _ => 0,
        }
    }
}

/// A run of text in one style, maybe a link.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Span {
    pub text: Vec<u8>,
    pub style: u8,
    pub link: Option<Link>,
    /// `:color.`'s foreground and background: PM colour indices, 0 the
    /// default.
    pub fg: u8,
    pub bg: u8,
    /// `:font.`'s font table index, 0 the default.
    pub font: u8,
    /// It begins at the line's `tab`.
    pub is_tabbed: bool,
}

/// One line of a formatted panel: its left margin (in character cells)
/// and its spans.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Line {
    pub indent: u8,
    pub spans: Vec<Span>,
    /// A bitmap shown on a line of its own (`:artwork.`), instead of text.
    pub image: Option<ImageRef>,
    /// A hypergraphic bitmap's links (`:artlink.`), in file order.
    pub art_links: Vec<ArtLink>,
    pub align: Align,
    /// The margin cell a tabbed span begins at (a term is before it), and
    /// every further row of the line.
    pub tab: u8,
    /// The place of a text the program makes when the panel is shown
    /// (`:ddf.`): its `res=` number. The line has nothing else.
    pub ddf: Option<u16>,
}

/// A link on a hypergraphic bitmap (`:link.` in `:artlink.`): its hot
/// spot `(x, y, cx, cy)` in the bitmap's pels from its lower-left corner,
/// or `None` for the whole bitmap, and its target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtLink {
    pub area: Option<HotSpot>,
    pub link: Link,
}

/// A hot spot: x, y, cx and cy in a bitmap's pels.
pub type HotSpot = (u16, u16, u16, u16);

/// The most links read for one hypergraphic bitmap.
pub const MAX_ART_LINKS: usize = 256;

/// A panel's bitmap (`:artwork.`): its file offset (the header's image
/// offset plus the panel's) and its `ART_*` flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageRef {
    pub offset: u32,
    pub flags: u8,
}

/// `:artwork.`'s flags (wipfc's `artwork.hpp`).
pub const ART_LEFT: u8 = 0x01;
pub const ART_RIGHT: u8 = 0x02;
pub const ART_CENTER: u8 = 0x04;
pub const ART_FIT: u8 = 0x08;
pub const ART_RUNIN: u8 = 0x10;

/// The most lines decoded of one panel (a bound on hostile files).
pub const MAX_PANEL_LINES: usize = 65_536;
/// The most bytes one panel's text is decoded into, each span counted
/// with [`SPAN_COST`] more (a bound on hostile files: a panel's cells,
/// each word of them up to 254 bytes, could expand to about 2 GB; code
/// review 2026-12-08). The rest of the panel is left out.
pub const MAX_PANEL_TEXT: usize = 4 << 20;
/// What a span costs besides its text, against [`MAX_PANEL_TEXT`].
const SPAN_COST: usize = 64;

/// The most `:ddf.` places read of one panel.
pub const MAX_PANEL_DDFS: usize = 64;

/// How the text of spans is encoded, which says how many character cells
/// it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextKind {
    /// A file's codepage: a byte takes a cell, a double-byte character two.
    #[default]
    Codepage,
    /// What the program made.
    Utf8,
}

impl TextKind {
    pub fn columns(self, text: &[u8]) -> usize {
        match self {
            TextKind::Codepage => text.len(),
            TextKind::Utf8 => String::from_utf8_lossy(text).chars().map(|c| if is_double_width(c) { 2 } else { 1 }).sum(),
        }
    }
}

/// Whether `c` is as wide as two others, as the double-byte codepages have
/// it: the blocks of East Asian Width W and F (UAX #11), as a whole.
fn is_double_width(c: char) -> bool {
    matches!(u32::from(c), 0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F | 0xFF01..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1_F300..=0x1_F64F | 0x1_F900..=0x1_F9FF | 0x2_0000..=0x3_FFFD)
}

/// Builds a panel's lines while its cells are decoded, or those of a text
/// the program makes (`ddf_text.rs`).
#[derive(Debug, Default)]
pub struct LineBuilder {
    /// What the text pushed is encoded in.
    kind: TextKind,
    lines: Vec<Line>,
    cur: Line,
    /// The header's image offset, which bitmaps' offsets count from.
    image_base: u32,
    margin: u8,
    /// `:nt.`'s margin, until the paragraph ends.
    note_margin: Option<u8>,
    style: u8,
    link: Option<Link>,
    fg: u8,
    bg: u8,
    font: u8,
    /// Just after a hypergraphic bitmap: the link escapes that follow are
    /// its `:artlink.` links.
    art: bool,
    /// Bytes of text and spans made so far, up to [`MAX_PANEL_TEXT`].
    used: usize,
    align: Align,
    /// The next span begins at the line's tab.
    is_tabbed: bool,
    /// The spaces at a line's end stay (a line that is not formatted).
    keeps_spaces: bool,
    /// `:ddf.` places so far.
    ddfs: usize,
}

/// What `ddf_text.rs` builds with, besides what the cells of a file use.
impl LineBuilder {
    pub fn new(kind: TextKind) -> LineBuilder { LineBuilder { kind, ..LineBuilder::default() } }

    pub fn used(&self) -> usize { self.used }

    /// Whether `text` more bytes, in `lines` more lines at most, fit.
    pub fn fits(&self, text: usize, lines: usize) -> bool {
        // A span for each line, and one for the term of a list.
        let spans = lines.saturating_add(1).saturating_mul(SPAN_COST);
        self.used.saturating_add(text).saturating_add(spans) <= MAX_PANEL_TEXT
            && self.lines.len().saturating_add(lines) < MAX_PANEL_LINES
    }

    /// A line that has text ends.
    pub fn begin_line(&mut self) {
        if !self.cur.spans.is_empty() { self.end_line(); }
    }

    /// The line ends, an empty one too.
    pub fn break_line(&mut self) { self.end_line(); }

    pub fn set_link(&mut self, link: Option<Link>) { self.link = link; }

    /// The style's bits of `mask` are `style`'s from here on.
    pub fn set_style(&mut self, mask: u8, style: u8) {
        self.style = (self.style & !mask) | style;
        self.keeps_spaces = self.style & STYLE_MONO != 0;
    }

    /// Lines stand there, the one begun too.
    pub fn set_align(&mut self, align: Align) { (self.align, self.cur.align) = (align, align); }

    /// `None`: the colour as it is.
    pub fn set_colors(&mut self, fg: Option<u8>, bg: Option<u8>) {
        (self.fg, self.bg) = (fg.unwrap_or(self.fg), bg.unwrap_or(self.bg));
    }

    pub fn set_font(&mut self, font: u8) { self.font = font; }

    /// What comes next in this line begins at margin cell `at`.
    pub fn tab(&mut self, at: u8) { (self.cur.tab, self.is_tabbed) = (at, true); }

    /// The lines made.
    pub fn finish(mut self) -> Vec<Line> {
        self.end_line();
        while self.lines.last().is_some_and(Line::is_blank) { self.lines.pop(); }
        self.lines
    }
}

impl Line {
    /// What it takes of [`MAX_PANEL_TEXT`].
    pub fn cost(&self) -> usize {
        self.spans.iter().map(|s| s.text.len() + SPAN_COST + s.link.as_ref().map_or(0, Link::payload_len)).sum()
    }

    /// Nothing is shown in it, nor ever will be.
    fn is_blank(&self) -> bool { self.spans.is_empty() && self.image.is_none() && self.ddf.is_none() }
}

impl LineBuilder {
    /// The character cell the line has reached.
    pub fn column(&self) -> usize {
        self.cur.indent as usize + self.cur.spans.iter().map(|s| self.kind.columns(&s.text)).sum::<usize>()
    }

    /// Give the hypergraphic bitmap just pushed the link `link`.
    fn push_art_link(&mut self, link: ArtLink) {
        let cost = SPAN_COST + link.link.payload_len();
        if self.used.saturating_add(cost) > MAX_PANEL_TEXT { return; }
        if let Some(line) = self.lines.last_mut().filter(|l| l.image.is_some())
            && line.art_links.len() < MAX_ART_LINKS {
            line.art_links.push(link);
            self.used += cost;
        }
    }

    /// The panel's text reached [`MAX_PANEL_TEXT`]: the rest is left out.
    fn full(&self) -> bool {
        self.used >= MAX_PANEL_TEXT
    }

    pub fn push_text(&mut self, text: &[u8]) {
        self.art = false;
        let same = !self.is_tabbed && self.cur.spans.last()
            .is_some_and(|s| s.style == self.style && s.link == self.link && s.fg == self.fg && s.bg == self.bg
                && s.font == self.font);
        let cost = text.len() + if same { 0 } else { SPAN_COST + self.link.as_ref().map_or(0, Link::payload_len) };
        if self.used.saturating_add(cost) > MAX_PANEL_TEXT {
            self.used = MAX_PANEL_TEXT;
            return;
        }
        self.used += cost;
        if !same {
            self.cur.spans.push(Span { text: Vec::new(), style: self.style, link: self.link.clone(), fg: self.fg,
                                       bg: self.bg, font: self.font, is_tabbed: std::mem::take(&mut self.is_tabbed) });
        }
        if let Some(s) = self.cur.spans.last_mut() { s.text.extend_from_slice(text); }
    }

    fn end_line(&mut self) {
        self.is_tabbed = false;
        if let Some(s) = self.cur.spans.last_mut().filter(|_| !self.keeps_spaces) {
            while s.text.last() == Some(&b' ') { s.text.pop(); }
        }
        self.cur.spans.retain(|s| !s.text.is_empty());
        let next = Line { indent: self.note_margin.unwrap_or(self.margin), align: self.align, ..Line::default() };
        let done = std::mem::replace(&mut self.cur, next);
        let shown = |l: &Line| !l.is_blank();
        if (shown(&done) || self.lines.last().is_some_and(shown)) && self.lines.len() < MAX_PANEL_LINES {
            self.lines.push(done);
        }
    }

    pub fn end_paragraph(&mut self) {
        let had = !self.cur.spans.is_empty();
        self.end_line();
        self.note_margin = None;
        self.cur.indent = self.margin;
        if had && self.lines.len() < MAX_PANEL_LINES { self.lines.push(Line::default()); }
    }

    /// The place of the program's text `res`, a line of its own.
    fn push_ddf(&mut self, res: u16) {
        self.begin_line();
        if self.ddfs == MAX_PANEL_DDFS || self.lines.len() >= MAX_PANEL_LINES { return; }
        self.ddfs += 1;
        self.lines.push(Line { ddf: Some(res), ..Line::default() });
    }

    /// A bitmap on a line of its own.
    pub fn push_image(&mut self, image: ImageRef) {
        if !self.cur.spans.is_empty() { self.end_line(); }
        if self.lines.len() < MAX_PANEL_LINES {
            self.lines.push(Line { indent: self.cur.indent, image: Some(image), ..Line::default() });
        }
    }

    pub fn set_margin(&mut self, m: u8, new_line: bool) {
        if new_line && !self.cur.spans.is_empty() { self.end_line(); }
        self.margin = m;
        if self.cur.spans.is_empty() { self.cur.indent = m; }
    }
}

/// The formatted lines of TOC entry `entry`'s panel (ADR-0146): margins
/// (`:lm.`, list items, `:nt.`), styles (`:hp#.`), monospaced examples and
/// `:lines.` blocks, links and their targets, bitmaps; hidden text
/// (`:hide.`) is left out. A word index outside a dictionary is
/// malformed.
pub fn panel_lines(data: &[u8], header: &IpfHeader, dict: &[&[u8]], entry: &TocEntry) -> Result<Vec<Line>, IpfError> {
    let mut b = LineBuilder { image_base: header.image_offset, ..Default::default() };
    for &index in &entry.cells {
        if b.full() { break; }
        let cell = parse_cell(data, header, index)?;
        format_cell(&cell, dict, &mut b)?;
    }
    Ok(b.finish())
}

/// The text of `lines`: each line's margin as spaces, its spans' text (a
/// tabbed one's after spaces up to its tab, one at least), CR LF after
/// each.
pub fn lines_text(lines: &[Line], kind: TextKind) -> Vec<u8> {
    let mut out = Vec::new();
    for l in lines {
        let mut column = l.indent as usize;
        out.extend(std::iter::repeat_n(b' ', column));
        for s in &l.spans {
            if s.is_tabbed && column > 0 {
                let gap = (l.tab as usize).saturating_sub(column).max(1);
                out.extend(std::iter::repeat_n(b' ', gap));
                column += gap;
            }
            out.extend_from_slice(&s.text);
            column += kind.columns(&s.text);
        }
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// Decode cell `cell` into `b`.
fn format_cell(cell: &Cell, dict: &[&[u8]], b: &mut LineBuilder) -> Result<(), IpfError> {
    let mut spacing = true;
    let mut hidden = false;
    let mut i = 0;
    while let Some(&c) = cell.text.get(i) {
        if b.full() { return Ok(()); }
        i += 1;
        if c == TEXT_ESCAPE {
            let size = *cell.text.get(i).ok_or(IpfError::Malformed("escape sequence"))? as usize;
            if size < 2 { return Err(IpfError::Malformed("escape sequence")); }
            let ty = cell.text.get(i + 1).copied().unwrap_or(0);
            let args = cell.text.get(i + 2..i + size).unwrap_or(&[]);
            i += size;
            if hidden { if ty == ESC_END_HIDE { hidden = false; } continue; }
            escape(b, ty, args, &mut hidden);
            continue;
        }
        if hidden { continue; }
        match c {
            TEXT_PARAGRAPH => b.end_paragraph(),
            TEXT_LINE_BREAK => b.end_line(),
            TEXT_CENTER => {}
            TEXT_TOGGLE_SPACING => spacing = !spacing,
            TEXT_SPACE => b.push_text(b" "),
            w => {
                let word = cell.local.get(w as usize).and_then(|&g| dict.get(g as usize))
                    .ok_or(IpfError::Malformed("word index"))?;
                b.push_text(word);
                if spacing && b.style & STYLE_MONO == 0 { b.push_text(b" "); }
            }
        }
    }
    Ok(())
}

/// A hypergraphic bitmap's link escapes, as wipfc writes them right after
/// the bitmap (its `link.cpp`, checked against its output): a panel
/// (`0x01` with a hot spot, `0x04` the whole bitmap) or a footnote (`0x02`
/// / `0x05`) by TOC index; under `0x0F`, a program to start (`0x08` /
/// `0x07`: a reserved byte, then the command), a message (`0x10` / `0x09`:
/// its number) or a panel of another library (`0x17` / `0x16`: the
/// database's index word, the name's length, then the name). A hot spot is
/// four words, x, y, cx and cy, before the rest.
const ART_PANEL_AREA: u8 = 0x01;
const ART_FOOTNOTE_AREA: u8 = 0x02;
const ART_PANEL: u8 = 0x04;
const ART_FOOTNOTE: u8 = 0x05;
const ART_LAUNCH: u8 = 0x07;
const ART_LAUNCH_AREA: u8 = 0x08;
const ART_INFORM: u8 = 0x09;
const ART_INFORM_AREA: u8 = 0x10;
const ART_EXTERNAL: u8 = 0x16;
const ART_EXTERNAL_AREA: u8 = 0x17;
const HOT_SPOT_LEN: usize = 8;

/// The `:artlink.` link escape `ty` with `args` names, if it is one.
fn art_link(ty: u8, args: &[u8]) -> Option<ArtLink> {
    let area_at = |at: usize| Some((u16_at(args, at)?, u16_at(args, at + 2)?, u16_at(args, at + 4)?, u16_at(args, at + 6)?));
    let word = || u16_at(args, 0);
    match ty {
        ART_PANEL_AREA => Some(ArtLink { area: Some(area_at(2)?), link: Link::Panel(word()?) }),
        ART_FOOTNOTE_AREA => Some(ArtLink { area: Some(area_at(2)?), link: Link::Footnote(word()?) }),
        // A whole-bitmap link is a word alone (a style escape is one byte).
        ART_PANEL if args.len() == 2 => Some(ArtLink { area: None, link: Link::Panel(word()?) }),
        ART_FOOTNOTE if args.len() == 2 => Some(ArtLink { area: None, link: Link::Footnote(word()?) }),
        ESC_HYPERGRAPHIC => {
            let (&sub, rest) = args.split_first()?;
            let r16 = |at: usize| u16_at(rest, at);
            let spot = |at: usize| Some((r16(at)?, r16(at + 2)?, r16(at + 4)?, r16(at + 6)?));
            match sub {
                ART_LAUNCH => Some(ArtLink { area: None, link: Link::Launch(rest.get(1..)?.to_vec()) }),
                ART_LAUNCH_AREA => Some(ArtLink { area: Some(spot(1)?),
                                                  link: Link::Launch(rest.get(1 + HOT_SPOT_LEN..)?.to_vec()) }),
                ART_INFORM => Some(ArtLink { area: None, link: Link::Inform(r16(0)?) }),
                ART_INFORM_AREA => Some(ArtLink { area: Some(spot(2)?), link: Link::Inform(r16(0)?) }),
                ART_EXTERNAL | ART_EXTERNAL_AREA => {
                    let database = *rest.first()?;
                    let len = *rest.get(2)? as usize;
                    let (area, id_at) = if sub == ART_EXTERNAL_AREA { (Some(spot(3)?), 3 + HOT_SPOT_LEN) } else { (None, 3) };
                    Some(ArtLink { area, link: Link::External { database, id: rest.get(id_at..id_at + len)?.to_vec() } })
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Apply escape sequence `ty` with `args` to `b`.
fn escape(b: &mut LineBuilder, ty: u8, args: &[u8], hidden: &mut bool) {
    let byte = args.first().copied().unwrap_or(0);
    let word = u16_at(args, 0).unwrap_or(0);
    if b.art {
        if let Some(link) = art_link(ty, args) {
            b.push_art_link(link);
            return;
        }
        b.art = false;
    }
    match ty {
        ESC_BITMAP | ESC_HYPERGRAPHIC => {
            // A hypergraphic's definition (subcode 0) carries the same.
            let args = if ty == ESC_HYPERGRAPHIC {
                match args.split_first() { Some((0, rest)) => rest, _ => return }
            } else { args };
            if let (Some(&flags), Some(offset)) = (args.first(), u32_at(args, 1)) {
                b.push_image(ImageRef { offset: b.image_base.saturating_add(offset), flags });
                b.art = ty == ESC_HYPERGRAPHIC;
            }
        }
        // The margin counts columns from 1 (`:lm margin=1` is none; wipfc
        // writes 0 for a list's none too).
        ESC_LEFT_MARGIN | ESC_MARGIN_FIT => b.set_margin(byte.saturating_sub(1), false),
        ESC_MARGIN_NEW_LINE => b.set_margin(byte.saturating_sub(1), true),
        ESC_NOTE_MARGIN => {
            let col = b.column().min(u8::MAX as usize) as u8;
            b.note_margin = Some(col);
        }
        ESC_STYLE => b.style = (b.style & !STYLE_HP_MASK) | (byte & STYLE_HP_MASK),
        // An example or a :lines. block starts a line of its own; in it the
        // text's own spaces count (no automatic spacing).
        ESC_BEGIN_MONO | ESC_BEGIN_LINES => {
            if !b.cur.spans.is_empty() { b.end_line(); }
            b.style |= STYLE_MONO;
        }
        ESC_END_MONO | ESC_END_LINES => {
            if !b.cur.spans.is_empty() { b.end_line(); }
            b.style &= !STYLE_MONO;
        }
        ESC_LINK => b.link = Some(Link::Panel(word)),
        ESC_FOOTNOTE => b.link = Some(Link::Footnote(word)),
        ESC_LAUNCH => b.link = Some(Link::Launch(args.get(1..).unwrap_or(&[]).to_vec())),
        ESC_INFORM => b.link = Some(Link::Inform(word)),
        ESC_EXTERNAL => {
            let len = args.get(1).copied().unwrap_or(0) as usize;
            let id = args.get(2..2 + len).unwrap_or(&[]).to_vec();
            b.link = Some(Link::External { database: byte, id });
        }
        ESC_FONT => b.font = byte,
        ESC_END_LINK => b.link = None,
        ESC_HIDE => *hidden = true,
        ESC_FOREGROUND => b.fg = if byte <= MAX_COLOR_INDEX { byte } else { 0 },
        ESC_BACKGROUND => b.bg = if byte <= MAX_COLOR_INDEX { byte } else { 0 },
        ESC_DDF if args.len() >= 2 => b.push_ddf(word),
        ESC_RIGHT_MARGIN => {}
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal file: a header naming `entries` (raw TOC entries) through
    /// an offset table placed after them.
    fn file(flags: u8, title: &[u8], entries: &[Vec<u8>]) -> Vec<u8> {
        let mut f = vec![0u8; HEADER_SIZE];
        f[..3].copy_from_slice(MAGIC);
        f[3] = flags;
        f[4..6].copy_from_slice(&(HEADER_SIZE as u16).to_le_bytes());
        f[6] = 2;
        f[7] = 2;
        f[8..10].copy_from_slice(&(entries.len() as u16).to_le_bytes());
        f[TITLE_AT..TITLE_AT + title.len()].copy_from_slice(title);
        let offsets: Vec<u32> = entries.iter().map(|e| {
            let at = f.len() as u32;
            f.extend_from_slice(e);
            at
        }).collect();
        let table = f.len() as u32;
        f[18..22].copy_from_slice(&table.to_le_bytes());
        for o in offsets { f.extend_from_slice(&o.to_le_bytes()); }
        f
    }

    fn entry(flags: u8, cells: &[u16], ext: Option<(u16, usize)>, title: &[u8]) -> Vec<u8> {
        let mut e = vec![0, flags, cells.len() as u8];
        if let Some((word, extra)) = ext {
            e.extend_from_slice(&word.to_le_bytes());
            e.extend(std::iter::repeat_n(0xEE, extra));
        }
        for c in cells { e.extend_from_slice(&c.to_le_bytes()); }
        e.extend_from_slice(title);
        e[0] = e.len() as u8;
        e
    }

    /// `:ddf.`, `:pbutton.` and `:ctrl.` of `samples/pm_ddf_test`'s library,
    /// compiled by wipfc.
    #[test]
    fn places_and_control_areas_come_from_the_file() {
        let data = include_bytes!("../../samples/pm_ddf_test/pm_ddf_test.hlp");
        let header = parse_header(data).unwrap();
        let (toc, dict) = (parse_toc(data, &header).unwrap(), parse_dictionary(data, &header).unwrap());
        let lines = panel_lines(data, &header, &dict, &toc[0]).unwrap();
        let places: Vec<(usize, u16)> = lines.iter().enumerate().filter_map(|(i, l)| l.ddf.map(|r| (i, r))).collect();
        let between = lines.iter().position(|l| l.spans.iter().any(|s| s.text.starts_with(b"Between"))).unwrap();
        assert_eq!(places.iter().map(|p| p.1).collect::<Vec<_>>(), [101, 102]);
        assert!(places[0].0 < between && between < places[1].0, "{lines:?}");
        assert!(places.iter().all(|&(i, _)| lines[i].spans.is_empty()), "a line of its own");
        let controls = parse_controls(data).unwrap();
        assert_eq!(controls, Controls {
            buttons: vec![AuthorButton { res: 300, text: b"~More".to_vec() }], groups: vec![vec![0, 1, 2, 5, 6, 7]], cover: 1,
        });
        // A table that ends early, and a file without an extended header.
        let ext = u32_at(data, EXT_OFFSET_AT).unwrap() as usize;
        let at = u32_at(data, ext + EXT_CTRL_OFFSET).unwrap() as usize;
        for (word, value) in [(0, 0xFFFFu16), (2, 0xFFFF)] {
            let mut bad = data.to_vec();
            bad[at + word..at + word + 2].copy_from_slice(&value.to_le_bytes());
            assert!(parse_controls(&bad).is_err(), "{word}");
        }
        assert_eq!(parse_controls(&file(FLAG_HLP, b"", &[])), Ok(Controls::default()));
    }

    #[test]
    fn a_heading_names_its_group_and_control_area() {
        let words = EXT_SET_GROUP | EXT_SET_CTRL;
        let mut e = entry(TOC_EXTENDED | 1, &[5], Some((words, 4)), b"Own");
        let at = TOC_FIXED + 2;
        e[at..at + 4].copy_from_slice(&[7, 0, 2, 0]);
        let f = file(FLAG_HLP, b"", &[e, entry(1, &[], None, b"Plain")]);
        let toc = parse_toc(&f, &parse_header(&f).unwrap()).unwrap();
        assert_eq!(toc[0].window, PanelWindow { group: Some(7), control: Some(2) });
        assert_eq!((toc[0].cells.as_slice(), toc[0].title.as_slice()), (&[5][..], &b"Own"[..]));
        assert_eq!(toc[1].window, PanelWindow::default());
    }

    /// `:artwork name='quadrants.bmp' align=center.` between two paragraphs
    /// (`tests/ipf/artwork.ipf`, compiled by wipfc): a line of its own with
    /// the bitmap's file offset (the image offset plus the panel's 0) and
    /// its centring.
    #[test]
    fn a_hypergraphic_bitmap_carries_its_artlink_links() {
        // tests/ipf/artlink.hlp: a fitted picture, then one with links on
        // two corners and one on the whole picture.
        let data = include_bytes!("../../tests/ipf/artlink.hlp");
        let header = parse_header(data).unwrap();
        let (toc, dict) = (parse_toc(data, &header).unwrap(), parse_dictionary(data, &header).unwrap());
        let lines = panel_lines(data, &header, &dict, &toc[0]).unwrap();
        let images: Vec<&Line> = lines.iter().filter(|l| l.image.is_some()).collect();
        assert_eq!(images.len(), 2, "{lines:?}");
        assert_eq!(images[0].image.unwrap().flags, ART_RIGHT | ART_FIT);
        assert!(images[0].art_links.is_empty());
        let two = toc.iter().position(|t| t.title == b"Two").unwrap() as u16;
        let links = &images[1].art_links;
        assert_eq!(links.len(), 3, "{links:?}");
        assert_eq!(links[0], ArtLink { area: Some((0, 0, 4, 4)), link: Link::Panel(two) });
        assert_eq!(links[1].area, Some((4, 4, 4, 4)));
        assert!(matches!(links[1].link, Link::Footnote(_)));
        assert_eq!(links[2], ArtLink { area: None, link: Link::Panel(two) });
        // The text after the links is read as text again.
        assert!(String::from_utf8(lines_text(&lines, TextKind::Codepage)).unwrap().contains("After."));
    }

    #[test]
    fn art_link_escapes_are_bounded() {
        assert_eq!(art_link(ART_PANEL_AREA, &[2, 0, 1, 0]), None, "a hot spot cut short");
        assert_eq!(art_link(ART_PANEL, &[3]), None, "a style escape");
        assert_eq!(art_link(ESC_HYPERGRAPHIC, &[ART_INFORM, 9, 0]), Some(ArtLink { area: None, link: Link::Inform(9) }));
        assert_eq!(art_link(ESC_HYPERGRAPHIC, &[ART_EXTERNAL, 1, 0, 9, b'A']), None, "a name past the escape");
        assert_eq!(art_link(ESC_HYPERGRAPHIC, &[ART_EXTERNAL, 1, 0, 1, b'A']),
                   Some(ArtLink { area: None, link: Link::External { database: 1, id: b"A".to_vec() } }));
        assert_eq!(art_link(ESC_HYPERGRAPHIC, &[ART_LAUNCH_AREA, 0, 1, 0, 2, 0, 3, 0, 4, 0, b'x']),
                   Some(ArtLink { area: Some((1, 2, 3, 4)), link: Link::Launch(b"x".to_vec()) }));
    }

    #[test]
    fn an_artwork_is_a_line_of_its_own() {
        let data = include_bytes!("../../tests/ipf/artwork.hlp");
        let header = parse_header(data).unwrap();
        let (toc, dict) = (parse_toc(data, &header).unwrap(), parse_dictionary(data, &header).unwrap());
        let lines = panel_lines(data, &header, &dict, &toc[0]).unwrap();
        let images: Vec<(usize, ImageRef)> = lines.iter().enumerate().filter_map(|(i, l)| l.image.map(|m| (i, m))).collect();
        assert_eq!(images.len(), 1, "{lines:?}");
        let (at, image) = images[0];
        assert_eq!(image, ImageRef { offset: header.image_offset, flags: ART_CENTER });
        let text = |r: std::ops::Range<usize>| String::from_utf8(lines_text(&lines[r], TextKind::Codepage)).unwrap();
        assert!(text(0..at).contains("Before the picture.") && text(at + 1..lines.len()).contains("After the picture."));
        assert!(super::super::ipf_bitmap::read_bitmap(data, image.offset as usize).is_ok());
    }

    /// Index entries as wipfc's `index.cpp` writes them: an `:i1.`, an
    /// `:i2.` with a sort key and a synonym, a global `:i1.`.
    #[test]
    fn index_entries_parse() {
        let mut f = file(FLAG_HLP, b"Idx", &[entry(1, &[], None, b"A")]);
        let at = f.len() as u32;
        f.extend_from_slice(&[6, INDEX_PRIMARY, 0, 0, 0]);
        f.extend_from_slice(b"Folder");
        f.extend_from_slice(&[7, INDEX_SECONDARY | INDEX_SORT_KEY, 1, 1, 0, 2]);
        f.extend_from_slice(b"aaopen");
        f.extend_from_slice(&7u32.to_le_bytes());
        f.extend_from_slice(&[4, INDEX_PRIMARY | INDEX_GLOBAL, 0, 2, 0]);
        f.extend_from_slice(b"Zoom");
        f[34..36].copy_from_slice(&3u16.to_le_bytes());
        f[36..40].copy_from_slice(&at.to_le_bytes());
        let h = parse_header(&f).unwrap();
        let idx = parse_index(&f, &h).unwrap();
        assert_eq!(idx.len(), 3);
        assert_eq!((idx[0].primary, idx[0].toc, idx[0].text.as_slice(), idx[0].sort_key.clone()), (true, 0, &b"Folder"[..], None));
        assert_eq!((idx[1].secondary, idx[1].toc, idx[1].text.as_slice()), (true, 1, &b"open"[..]));
        assert_eq!((idx[1].sort_key.as_deref(), idx[1].synonyms.as_slice()), (Some(&b"aa"[..]), &[7u32][..]));
        assert!(idx[2].global && idx[2].primary);
        // Truncated: an entry past the end, a sort key longer than its body.
        f[34..36].copy_from_slice(&4u16.to_le_bytes());
        assert!(parse_index(&f, &parse_header(&f).unwrap()).is_err());
        let mut g = file(FLAG_HLP, b"", &[]);
        let at = g.len() as u32;
        g.extend_from_slice(&[2, INDEX_SORT_KEY, 0, 0, 0, 9, b'x']);
        g[34..36].copy_from_slice(&1u16.to_le_bytes());
        g[36..40].copy_from_slice(&at.to_le_bytes());
        assert!(parse_index(&g, &parse_header(&g).unwrap()).is_err());
    }

    /// The NLS table's country record names the codepage (wipfc's 12-byte
    /// record and IBM's 10-byte one); none, a short table or codepage 0
    /// leave the default.
    #[test]
    fn the_nls_table_names_the_codepage() {
        let mut f = file(FLAG_INF, b"", &[]);
        assert_eq!((nls_codepage(&f), text_codepage(&f)), (None, DEFAULT_CODEPAGE), "no NLS table");
        let at = f.len() as u32;
        for (rec, want) in [(vec![12u16, 0, 256, 1, 437, 0], Some(437)), (vec![10, 0, 256, 972, 862], Some(862)),
                            (vec![10, 0, 256, 0, 0], None), (vec![4, 0, 256, 1, 437], None)] {
            let mut g = f.clone();
            let bytes: Vec<u8> = rec.iter().flat_map(|w| w.to_le_bytes()).collect();
            g.extend_from_slice(&bytes);
            g[NLS_OFFSET_AT..NLS_OFFSET_AT + 4].copy_from_slice(&at.to_le_bytes());
            g[NLS_SIZE_AT..NLS_SIZE_AT + 4].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
            assert_eq!(nls_codepage(&g), want, "{rec:?}");
        }
        // A table past the end.
        f[NLS_OFFSET_AT..NLS_OFFSET_AT + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        f[NLS_SIZE_AT..NLS_SIZE_AT + 4].copy_from_slice(&12u32.to_le_bytes());
        assert_eq!(nls_codepage(&f), None);
    }

    #[test]
    fn headers_and_tocs_parse() {
        let f = file(FLAG_INF, b"My Book", &[
            entry(1 | TOC_HAS_CHILDREN, &[0], None, b"Introduction"),
            entry(2, &[1, 2], None, b"Details"),
            entry(1 | TOC_HIDDEN | TOC_EXTENDED, &[3], Some((EXT_SET_POS | EXT_SET_STYLE, 7)), b"Hidden"),
        ]);
        let h = parse_header(&f).unwrap();
        assert_eq!((h.help_library, h.version, h.toc_count, h.title.as_slice()), (false, (2, 2), 3, &b"My Book"[..]));
        let toc = parse_toc(&f, &h).unwrap();
        assert_eq!(toc.iter().map(|e| (e.level, e.title.as_slice())).collect::<Vec<_>>(),
                   vec![(1, &b"Introduction"[..]), (2, &b"Details"[..]), (1, &b"Hidden"[..])]);
        assert!(toc[0].has_children && !toc[1].has_children);
        assert_eq!(toc[1].cells, vec![1, 2]);
        assert!(toc[2].hidden && toc[2].extended, "the extended parts skipped");
        assert_eq!(toc[2].cells, vec![3]);
        assert!(parse_header(&file(FLAG_HLP, b"", &[])).unwrap().help_library);
    }

    /// The panel-number and panel-name tables, laid out as wipfc writes
    /// them (two runs: the keys, then the TOC indices).
    #[test]
    fn panel_numbers_and_names_find_toc_entries() {
        let mut f = file(FLAG_HLP, b"", &[]);
        let panels_at = f.len() as u32;
        for v in [7u16, 100, 2001, 2, 0, 1] { f.extend_from_slice(&v.to_le_bytes()); }
        let names_at = f.len() as u32;
        for v in [2u16, 5, 0, 2] { f.extend_from_slice(&v.to_le_bytes()); }
        f[22..24].copy_from_slice(&3u16.to_le_bytes());
        f[24..28].copy_from_slice(&panels_at.to_le_bytes());
        f[28..30].copy_from_slice(&2u16.to_le_bytes());
        f[30..34].copy_from_slice(&names_at.to_le_bytes());
        let h = parse_header(&f).unwrap();
        assert_eq!(parse_panel_numbers(&f, &h).unwrap(), vec![(7, 2), (100, 0), (2001, 1)]);
        assert_eq!(find_panel_number(&f, &h, 2001).unwrap(), Some(1));
        assert_eq!(find_panel_number(&f, &h, 5).unwrap(), None);
        let dict: Vec<&[u8]> = vec![b".", b"Hello", b"INTRO", b"one", b"Second", b"THIRD"];
        assert_eq!(find_panel_name(&f, &h, &dict, b"intro").unwrap(), Some(0));
        assert_eq!(find_panel_name(&f, &h, &dict, b"Third").unwrap(), Some(2));
        assert_eq!(find_panel_name(&f, &h, &dict, b"none").unwrap(), None);
        // A table past the end of the file is malformed.
        f[22..24].copy_from_slice(&900u16.to_le_bytes());
        let h = parse_header(&f).unwrap();
        assert!(parse_panel_numbers(&f, &h).is_err());
    }

    /// A file with a dictionary and one cell after a header: words,
    /// spacing toggles, line ends and an escape sequence decode to text.
    /// The escape sequences wipfc writes, decoded into lines (ADR-0146):
    /// styles, margins (counted from 1), an example with its own spacing,
    /// a link, hidden text, :nt.'s margin reset at the paragraph's end.
    #[test]
    fn formatted_lines_follow_the_escape_sequences() {
        let dict: Vec<&[u8]> = vec![b"Plain", b"bold", b"two", b"  ", b"kept", b"See", b"it", b"Secret", b"Note:", b"more"];
        let esc = |ty: u8, args: &[u8]| { let mut v = vec![TEXT_ESCAPE, args.len() as u8 + 2, ty]; v.extend_from_slice(args); v };
        let mut text = vec![TEXT_PARAGRAPH, 0];
        text.extend(esc(ESC_STYLE, &[2])); text.push(1); text.extend(esc(ESC_STYLE, &[0]));
        text.extend(esc(ESC_LEFT_MARGIN, &[5])); text.push(TEXT_PARAGRAPH); text.push(0);
        text.extend(esc(ESC_LEFT_MARGIN, &[1]));
        text.extend(esc(ESC_BEGIN_MONO, &[])); text.extend([2, 3, 4, TEXT_LINE_BREAK]); text.extend(esc(ESC_END_MONO, &[]));
        text.push(TEXT_PARAGRAPH); text.push(5);
        text.extend(esc(ESC_LINK, &[1, 0])); text.push(6); text.extend(esc(ESC_END_LINK, &[]));
        text.extend(esc(ESC_HIDE, b"x")); text.push(7); text.extend(esc(ESC_END_HIDE, &[]));
        text.push(TEXT_PARAGRAPH); text.push(8); text.extend(esc(ESC_NOTE_MARGIN, &[])); text.extend([9, TEXT_LINE_BREAK, 9]);
        text.push(TEXT_PARAGRAPH); text.push(9);
        let cell = Cell { local: (0..dict.len() as u16).collect(), text: &text };
        let mut b = LineBuilder::default();
        format_cell(&cell, &dict, &mut b).unwrap();
        b.end_line();
        let shown = String::from_utf8(lines_text(&b.lines, TextKind::Codepage)).unwrap();
        assert_eq!(shown, "Plain bold\r\n\r\n    Plain\r\ntwo  kept\r\n\r\nSee it\r\n\r\nNote: more\r\n      more\r\n\r\nmore\r\n");
        let first = &b.lines[0].spans;
        assert_eq!((first[0].style, first[1].style, first[1].text.as_slice()), (0, STYLE_BOLD, &b"bold"[..]));
        assert_eq!(b.lines[3].spans[0].style, STYLE_MONO, "the example");
        let see = &b.lines[5].spans;
        assert_eq!((see[1].text.as_slice(), see[1].link.clone()), (&b"it"[..], Some(Link::Panel(1))));
        assert!(!shown.contains("Secret"), "hidden text left out");
        // Hostile: an escape running past the cell is malformed, not a panic.
        let short = Cell { local: vec![], text: &[TEXT_ESCAPE, 1] };
        assert!(format_cell(&short, &dict, &mut LineBuilder::default()).is_err());
        let past = Cell { local: vec![], text: &[TEXT_ESCAPE, 40, ESC_LINK] };
        assert!(format_cell(&past, &dict, &mut LineBuilder::default()).is_ok(), "arguments past the end read as zero");
    }

    /// The extended header's font and database tables, as wipfc writes
    /// them; a table past the end of the file is malformed.
    #[test]
    fn fonts_and_databases_come_from_the_extended_header() {
        let mut f = vec![0u8; HEADER_SIZE];
        let ext = f.len();
        f[EXT_OFFSET_AT..EXT_OFFSET_AT + 4].copy_from_slice(&(ext as u32).to_le_bytes());
        f.extend([0u8; EXT_FIXED]);
        let fonts_at = f.len();
        for (face, h, w) in [(&b"System Proportional"[..], 0u16, 0u16), (b"Courier", 12, 8)] {
            let mut e = [0u8; FONT_ENTRY_SIZE];
            e[..face.len()].copy_from_slice(face);
            e[FONT_FACE_SIZE..FONT_FACE_SIZE + 2].copy_from_slice(&h.to_le_bytes());
            e[FONT_FACE_SIZE + 2..FONT_FACE_SIZE + 4].copy_from_slice(&w.to_le_bytes());
            e[FONT_FACE_SIZE + 4..].copy_from_slice(&850u16.to_le_bytes());
            f.extend(e);
        }
        let db_at = f.len();
        f.extend(b"\nOTHER.HLP\x05A.HL");
        let db_size = f.len() - db_at;
        f[ext + EXT_FONT_COUNT..ext + EXT_FONT_COUNT + 2].copy_from_slice(&2u16.to_le_bytes());
        f[ext + EXT_FONT_OFFSET..ext + EXT_FONT_OFFSET + 4].copy_from_slice(&(fonts_at as u32).to_le_bytes());
        f[ext + EXT_DB_COUNT..ext + EXT_DB_COUNT + 2].copy_from_slice(&2u16.to_le_bytes());
        f[ext + EXT_DB_OFFSET..ext + EXT_DB_OFFSET + 4].copy_from_slice(&(db_at as u32).to_le_bytes());
        f[ext + EXT_DB_SIZE..ext + EXT_DB_SIZE + 4].copy_from_slice(&(db_size as u32).to_le_bytes());
        let fonts = parse_fonts(&f).unwrap();
        assert_eq!(fonts.len(), 2);
        assert_eq!((fonts[1].face.as_slice(), fonts[1].height, fonts[1].width, fonts[1].codepage), (&b"Courier"[..], 12, 8, 850));
        assert_eq!(parse_databases(&f).unwrap(), vec![b"OTHER.HLP".to_vec(), b"A.HL".to_vec()]);
        // Without an extended header: no tables.
        let mut plain = f.clone();
        plain[EXT_OFFSET_AT..EXT_OFFSET_AT + 4].copy_from_slice(&0u32.to_le_bytes());
        assert!(parse_fonts(&plain).unwrap().is_empty() && parse_databases(&plain).unwrap().is_empty());
        // Hostile: a count past the file, an entry past its table.
        f[ext + EXT_FONT_COUNT..ext + EXT_FONT_COUNT + 2].copy_from_slice(&900u16.to_le_bytes());
        assert!(parse_fonts(&f).is_err());
        f[ext + EXT_DB_COUNT..ext + EXT_DB_COUNT + 2].copy_from_slice(&3u16.to_le_bytes());
        assert!(parse_databases(&f).is_err());
    }

    /// `:font.` (0x19) and a link into another library (0x1F: the
    /// database's index, the refid's length and text), as wipfc writes them.
    #[test]
    fn font_and_external_link_escapes() {
        let dict: Vec<&[u8]> = vec![b"aa", b"bb", b"go"];
        let esc = |ty: u8, args: &[u8]| { let mut v = vec![TEXT_ESCAPE, args.len() as u8 + 2, ty]; v.extend_from_slice(args); v };
        let mut text = vec![0];
        text.extend(esc(ESC_FONT, &[2])); text.push(1); text.extend(esc(ESC_FONT, &[0]));
        text.extend(esc(ESC_EXTERNAL, &[0, 3, b'F', b'A', b'R'])); text.push(2); text.extend(esc(ESC_END_LINK, &[]));
        let cell = Cell { local: (0..dict.len() as u16).collect(), text: &text };
        let mut b = LineBuilder::default();
        format_cell(&cell, &dict, &mut b).unwrap();
        b.end_line();
        let spans = &b.lines[0].spans;
        assert_eq!((spans[1].text.as_slice(), spans[1].font), (&b"bb "[..], 2));
        assert_eq!(spans[2].link, Some(Link::External { database: 0, id: b"FAR".to_vec() }));
        assert_eq!(spans[2].font, 0);
    }

    /// `:color.` as wipfc writes it (escapes 0x13 / 0x14 with PM's colour
    /// indices): spans of their own; an index past `CLR_PALEGRAY` reads as
    /// the default.
    #[test]
    fn colour_escapes_colour_the_spans() {
        let dict: Vec<&[u8]> = vec![b"aa", b"bb", b"cc"];
        let esc = |ty: u8, args: &[u8]| { let mut v = vec![TEXT_ESCAPE, args.len() as u8 + 2, ty]; v.extend_from_slice(args); v };
        let mut text = vec![0];
        text.extend(esc(ESC_FOREGROUND, &[2])); text.extend(esc(ESC_BACKGROUND, &[6])); text.push(1);
        text.extend(esc(ESC_FOREGROUND, &[0])); text.extend(esc(ESC_BACKGROUND, &[200])); text.push(2);
        let cell = Cell { local: (0..dict.len() as u16).collect(), text: &text };
        let mut b = LineBuilder::default();
        format_cell(&cell, &dict, &mut b).unwrap();
        b.end_line();
        let spans = &b.lines[0].spans;
        let colours: Vec<(&[u8], u8, u8)> = spans.iter().map(|s| (s.text.as_slice(), s.fg, s.bg)).collect();
        assert_eq!(colours, vec![(&b"aa "[..], 0, 0), (&b"bb "[..], 2, 6), (&b"cc"[..], 0, 0)]);
    }

    /// A file of one cell holding `text`, its local dictionary the global
    /// words `words` in order; with the cell's and the dictionary's offsets.
    fn one_cell_file(words: &[&[u8]], text: &[u8]) -> (Vec<u8>, u32, u32) {
        let mut f = vec![0u8; HEADER_SIZE];
        f[..3].copy_from_slice(MAGIC);
        f[3] = FLAG_INF;
        f[4..6].copy_from_slice(&(HEADER_SIZE as u16).to_le_bytes());
        let dict_at = f.len() as u32;
        for w in words { f.push(w.len() as u8 + 1); f.extend_from_slice(w); }
        let dict_size = f.len() as u32 - dict_at;
        let cell_at = f.len() as u32;
        let local_at = cell_at + CELL_FIXED as u32 + text.len() as u32;
        f.push(0);
        f.extend_from_slice(&local_at.to_le_bytes());
        f.push(words.len() as u8);
        f.extend_from_slice(&(text.len() as u16).to_le_bytes());
        f.extend_from_slice(text);
        for g in 0..words.len() as u16 { f.extend_from_slice(&g.to_le_bytes()); }
        let table = f.len() as u32;
        f.extend_from_slice(&cell_at.to_le_bytes());
        f[62..64].copy_from_slice(&1u16.to_le_bytes());
        f[64..68].copy_from_slice(&table.to_le_bytes());
        f[68..72].copy_from_slice(&dict_size.to_le_bytes());
        f[72..74].copy_from_slice(&(words.len() as u16).to_le_bytes());
        f[74..78].copy_from_slice(&dict_at.to_le_bytes());
        (f, cell_at, dict_at)
    }

    #[test]
    fn panel_lines_decode_words_spacing_and_escapes() {
        // Hello World <para> <toggle>a.b<toggle>... with an escape.
        let text = [0u8, 1, TEXT_PARAGRAPH, TEXT_TOGGLE_SPACING, 2, TEXT_SPACE, TEXT_ESCAPE, 3, 0x0B, 0xAA, 1,
                    TEXT_LINE_BREAK, TEXT_CENTER, 0];
        let (f, cell_at, dict_at) = one_cell_file(&[b"Hello", b"World", b"a.b"], &text);
        let h = parse_header(&f).unwrap();
        let dict = parse_dictionary(&f, &h).unwrap();
        assert_eq!(dict, vec![&b"Hello"[..], b"World", b"a.b"]);
        let entry = TocEntry { level: 1, hidden: false, has_children: false, extended: false, window: PanelWindow::default(), cells: vec![0], title: vec![] };
        let lines = panel_lines(&f, &h, &dict, &entry).unwrap();
        // 0x0B begins an example: a line of its own.
        assert_eq!(lines_text(&lines, TextKind::Codepage), b"Hello World\r\n\r\na.b\r\nWorld\r\nHello\r\n");
        // Hostile: a word past the local dictionary, a cell past the table,
        // a dictionary past the end, a zero-length word.
        let mut g = f.clone();
        g[cell_at as usize + CELL_FIXED] = 9;
        assert_eq!(panel_lines(&g, &h, &dict, &entry), Err(IpfError::Malformed("word index")));
        assert_eq!(parse_cell(&f, &h, 1), Err(IpfError::Malformed("cell index")));
        let big = IpfHeader { dict_size: u32::MAX, ..h.clone() };
        assert_eq!(parse_dictionary(&f, &big), Err(IpfError::Malformed("dictionary")));
        let mut z = f.clone();
        z[dict_at as usize] = 0;
        assert_eq!(parse_dictionary(&z, &h), Err(IpfError::Malformed("dictionary word")));
    }

    /// Code review 2026-12-08: a panel of the most cells, each the longest
    /// cell of the longest word, expanded to about 2 GB of text; it stops
    /// at `MAX_PANEL_TEXT` now.
    #[test]
    fn a_panels_text_is_bounded() {
        let word = [b'w'; 254];
        let text = vec![0u8; u16::MAX as usize - CELL_FIXED - 2];
        let (f, _, _) = one_cell_file(&[&word], &text);
        let h = parse_header(&f).unwrap();
        let dict = parse_dictionary(&f, &h).unwrap();
        // The most cells a TOC entry's size byte allows, all the same one.
        let entry = TocEntry { level: 1, hidden: false, has_children: false, extended: false, window: PanelWindow::default(), cells: vec![0; 126], title: vec![] };
        let lines = panel_lines(&f, &h, &dict, &entry).unwrap();
        let bytes: usize = lines.iter().flat_map(|l| &l.spans).map(|s| s.text.len()).sum();
        assert!(bytes > 0 && bytes <= MAX_PANEL_TEXT, "{bytes} bytes");
    }

    #[test]
    fn junk_is_refused_and_never_overread() {
        assert_eq!(parse_header(b"HSP"), Err(IpfError::NotIpf));
        let mut f = file(FLAG_INF, b"T", &[entry(1, &[0], None, b"A")]);
        let h = parse_header(&f).unwrap();
        // An entry claiming more cells than it holds.
        let at = HEADER_SIZE;
        f[at + 2] = 50;
        assert_eq!(parse_toc(&f, &h), Err(IpfError::Malformed("TOC entry cells")));
        // An offset table past the end.
        let big = IpfHeader { toc_count: 0xFFFF, ..h.clone() };
        assert_eq!(parse_toc(&f, &big), Err(IpfError::Malformed("TOC offset table")));
        // A TOC offset past the end.
        let mut g = file(FLAG_INF, b"T", &[entry(1, &[], None, b"A")]);
        let table = u32_at(&g, 18).unwrap() as usize;
        g[table..table + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_toc(&g, &parse_header(&g).unwrap()).is_err());
        let mut bad = file(FLAG_INF, b"T", &[]);
        bad[3] = 0;
        assert_eq!(parse_header(&bad), Err(IpfError::NotIpf), "neither INF nor HLP");
    }
}
