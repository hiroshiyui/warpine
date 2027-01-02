// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The resource compiler (ADR-0099): a resource script to resources and to
//! a `.res` file, and with a PO file to a translation of it (ADR-0237).
//! `src/bin/os2rc.rs` is its command line and says what it takes; the fuzz
//! target `os2rc` and the tests of `src/texts.rs` include it too. The
//! including crate declares `mod cpp` and `mod po` at its root.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::po;
use crate::cpp::{err, Error as RcError, Eval, Kind, Loc, Preprocessor, Result, Tok, Val};

/// The names a resource script sees defined.
const PREDEFINED: &[&str] = &["RC_INVOKED", "__WARPINE_RC__", "__OS2__"];

/// Included resource scripts emit their lines; headers only their
/// directives, so a script can include the SDK's os2.h. A `.def` holds
/// lines a script and C code share, through a macro each defines.
fn is_script(path: &Path) -> bool {
    matches!(path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(), Some("rc" | "dlg" | "def"))
}

// ─── Constants ────────────────────────────────────────────────────────────────

pub(crate) mod consts {
    // Resource types (<pmwin.h> RT_*).
    pub const RT_POINTER: u16 = 1;
    pub const RT_BITMAP: u16 = 2;
    pub const RT_MENU: u16 = 3;
    pub const RT_DIALOG: u16 = 4;
    pub const RT_STRING: u16 = 5;
    pub const RT_FONT: u16 = 7;
    pub const RT_ACCELTABLE: u16 = 8;
    pub const RT_RCDATA: u16 = 9;
    pub const RT_MESSAGE: u16 = 10;
    pub const RT_DLGINCLUDE: u16 = 11;
    pub const RT_HELPTABLE: u16 = 18;
    pub const RT_HELPSUBTABLE: u16 = 19;
    pub const RT_DEFAULTICON: u16 = 22;
    /// The name the default-icon copy of pointer 1 (and DEFAULTICON) gets.
    pub const DEFAULTICON_NAME: u16 = 22;
    /// The pointer name DEFAULTICON's file gets.
    pub const DEFAULTICON_POINTER_NAME: u16 = 999;

    // Memory flags of a .res entry.
    pub const MF_MOVEABLE: u16 = 0x0010;
    pub const MF_PURE: u16 = 0x0020;
    pub const MF_PRELOAD: u16 = 0x0040;
    pub const MF_DISCARDABLE: u16 = 0x1000;
    pub const DEFAULT_FLAGS: u16 = MF_DISCARDABLE | MF_PURE | MF_MOVEABLE;
    /// The high word of a help table's subtable that names a
    /// HELPSUBTABLE resource instead of pointing at one.
    pub const HELP_RESOURCE_MARK: u16 = 0xFFFF;
    /// Accelerator tables and bitmaps are not discardable.
    pub const ACCEL_FLAGS: u16 = MF_PURE | MF_MOVEABLE;
    pub const BITMAP_FLAGS: u16 = MF_PURE | MF_MOVEABLE;

    /// The codepage of resources before any CODEPAGE statement.
    pub const DEFAULT_CODEPAGE: u16 = 850;

    // Menus.
    pub const MIS_TEXT: u16 = 0x0001;
    pub const MIS_SEPARATOR: u16 = 0x0004;
    pub const MIS_SUBMENU: u16 = 0x0010;
    pub const MIA_DISABLED: u16 = 0x4000;
    /// The id of a MENUITEM SEPARATOR.
    pub const SEPARATOR_ID: u16 = 0xFFFF;
    /// The word after a menu template's codepage.
    pub const MENU_TEMPLATE_WORD: u16 = 4;
    pub const MENU_HEADER_SIZE: usize = 10;

    // Accelerators.
    pub const AF_CHAR: u16 = 0x0001;
    pub const AF_VIRTUALKEY: u16 = 0x0002;
    pub const AF_SCANCODE: u16 = 0x0004;
    pub const AF_SHIFT: u16 = 0x0008;
    pub const AF_CONTROL: u16 = 0x0010;
    pub const AF_ALT: u16 = 0x0020;
    pub const AF_LONEKEY: u16 = 0x0040;
    pub const AF_SYSCOMMAND: u16 = 0x0100;
    pub const AF_HELP: u16 = 0x0200;

    // Window and control styles.
    pub const WS_VISIBLE: u32 = 0x8000_0000;
    pub const WS_CLIPSIBLINGS: u32 = 0x1000_0000;
    pub const WS_SAVEBITS: u32 = 0x0400_0000;
    pub const WS_GROUP: u32 = 0x0001_0000;
    pub const WS_TABSTOP: u32 = 0x0002_0000;
    pub const FS_DLGBORDER: u32 = 0x0000_0080;
    pub const BS_PUSHBUTTON: u32 = 0;
    pub const BS_CHECKBOX: u32 = 1;
    pub const BS_AUTOCHECKBOX: u32 = 2;
    pub const BS_RADIOBUTTON: u32 = 3;
    pub const BS_AUTORADIOBUTTON: u32 = 4;
    pub const BS_DEFAULT: u32 = 0x0400;
    pub const SS_TEXT: u32 = 1;
    pub const SS_GROUPBOX: u32 = 2;
    pub const SS_ICON: u32 = 3;
    pub const DT_CENTER: u32 = 0x0100;
    pub const DT_RIGHT: u32 = 0x0200;
    pub const ES_AUTOSCROLL: u32 = 0x0004;
    pub const CBS_SIMPLE: u32 = 1;
    pub const MLS_BORDER: u32 = 0x0002;

    // Window class atoms: the low word of WC_* (0xFFFF00nn).
    pub const CLASS_ATOM_HIGH: u32 = 0xFFFF_0000;
    pub const ATOM_FRAME: u16 = 1;
    pub const ATOM_COMBOBOX: u16 = 2;
    pub const ATOM_BUTTON: u16 = 3;
    pub const ATOM_STATIC: u16 = 5;
    pub const ATOM_ENTRYFIELD: u16 = 6;
    pub const ATOM_LISTBOX: u16 = 7;
    pub const ATOM_MLE: u16 = 10;
    pub const ATOM_SPINBUTTON: u16 = 0x20;
    pub const ATOM_CONTAINER: u16 = 0x25;
    pub const ATOM_SLIDER: u16 = 0x26;
    pub const ATOM_VALUESET: u16 = 0x27;
    pub const ATOM_NOTEBOOK: u16 = 0x28;

    // Dialog templates.
    pub const DLG_HEADER_SIZE: usize = 14;
    pub const DLGTITEM_SIZE: usize = 30;
    pub const DLG_STATUS: u16 = 1;
    pub const NO_OFFSET: u16 = 0xFFFF;
    /// The text of an ICON control: 0xFF and the pointer's resource id.
    pub const RESOURCE_TEXT_MARK: u8 = 0xFF;

    // String and message tables.
    pub const STRINGS_PER_BUNDLE: u16 = 16;
    pub const MAX_STRING: usize = 254;
}
use consts::*;

// ─── Resources ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Resource {
    pub type_id: u16,
    pub name: u16,
    pub flags: u16,
    pub data: Vec<u8>,
}

/// A menu item.
#[derive(Debug, Clone, PartialEq)]
struct MenuItem {
    style: u16,
    attr: u16,
    id: u16,
    text: Vec<u8>,
    children: Vec<MenuItem>,
}

/// A window class: a predefined one by atom, or a registered one by name.
#[derive(Debug, Clone, PartialEq)]
enum Class {
    Atom(u16),
    Name(Vec<u8>),
}

/// A dialog item's text: a string, or (ICON controls) a resource id.
#[derive(Debug, Clone, PartialEq)]
enum Text {
    Str(Vec<u8>),
    ResId(u16),
}

/// A dialog template item and its children.
#[derive(Debug, Clone, PartialEq)]
struct DlgItem {
    class: Class,
    text: Text,
    style: u32,
    x: i16,
    y: i16,
    cx: i16,
    cy: i16,
    id: u16,
    ctl_data: Option<Vec<u8>>,
    pres_params: Vec<(u32, Vec<u8>)>,
    children: Vec<DlgItem>,
}

/// A control statement: its class, default style and whether it has text.
struct ControlKind {
    keyword: &'static str,
    class: u16,
    style: u32,
    has_text: bool,
}

const CONTROLS: &[ControlKind] = &[
    ControlKind { keyword: "AUTOCHECKBOX", class: ATOM_BUTTON, style: BS_AUTOCHECKBOX | WS_TABSTOP | WS_VISIBLE, has_text: true },
    ControlKind { keyword: "AUTORADIOBUTTON", class: ATOM_BUTTON, style: BS_AUTORADIOBUTTON | WS_VISIBLE, has_text: true },
    ControlKind { keyword: "CHECKBOX", class: ATOM_BUTTON, style: BS_CHECKBOX | WS_TABSTOP | WS_VISIBLE, has_text: true },
    ControlKind { keyword: "RADIOBUTTON", class: ATOM_BUTTON, style: BS_RADIOBUTTON | WS_VISIBLE, has_text: true },
    ControlKind { keyword: "PUSHBUTTON", class: ATOM_BUTTON, style: BS_PUSHBUTTON | WS_TABSTOP | WS_VISIBLE, has_text: true },
    ControlKind { keyword: "DEFPUSHBUTTON", class: ATOM_BUTTON,
                  style: BS_PUSHBUTTON | BS_DEFAULT | WS_TABSTOP | WS_VISIBLE, has_text: true },
    ControlKind { keyword: "LTEXT", class: ATOM_STATIC, style: SS_TEXT | WS_GROUP | WS_VISIBLE, has_text: true },
    ControlKind { keyword: "CTEXT", class: ATOM_STATIC, style: SS_TEXT | DT_CENTER | WS_GROUP | WS_VISIBLE, has_text: true },
    ControlKind { keyword: "RTEXT", class: ATOM_STATIC, style: SS_TEXT | DT_RIGHT | WS_GROUP | WS_VISIBLE, has_text: true },
    ControlKind { keyword: "GROUPBOX", class: ATOM_STATIC, style: SS_GROUPBOX | WS_GROUP | WS_VISIBLE, has_text: true },
    ControlKind { keyword: "ENTRYFIELD", class: ATOM_ENTRYFIELD, style: ES_AUTOSCROLL | WS_TABSTOP | WS_VISIBLE, has_text: true },
    ControlKind { keyword: "LISTBOX", class: ATOM_LISTBOX, style: WS_TABSTOP | WS_VISIBLE, has_text: false },
    ControlKind { keyword: "COMBOBOX", class: ATOM_COMBOBOX, style: CBS_SIMPLE | WS_TABSTOP | WS_VISIBLE, has_text: true },
    ControlKind { keyword: "MLE", class: ATOM_MLE, style: MLS_BORDER | WS_TABSTOP | WS_VISIBLE, has_text: true },
    ControlKind { keyword: "SPINBUTTON", class: ATOM_SPINBUTTON, style: WS_TABSTOP | WS_VISIBLE, has_text: false },
    ControlKind { keyword: "SLIDER", class: ATOM_SLIDER, style: WS_TABSTOP | WS_VISIBLE, has_text: false },
    ControlKind { keyword: "VALUESET", class: ATOM_VALUESET, style: WS_TABSTOP | WS_VISIBLE, has_text: false },
    ControlKind { keyword: "CONTAINER", class: ATOM_CONTAINER, style: WS_TABSTOP | WS_VISIBLE, has_text: false },
    ControlKind { keyword: "NOTEBOOK", class: ATOM_NOTEBOOK, style: WS_TABSTOP | WS_VISIBLE, has_text: false },
];

/// What a frame-like statement (DIALOG, FRAME, WINDOW) defaults to.
const DIALOG_STYLE: u32 = FS_DLGBORDER | WS_SAVEBITS | WS_CLIPSIBLINGS;
const FRAME_STYLE: u32 = WS_VISIBLE;

struct Parser<'a> {
    toks: &'a [Tok],
    pos: usize,
    files: &'a [PathBuf],
    search: &'a [PathBuf],
    /// Whether ICON, BITMAP, … may read their files.
    reads_files: bool,
    codepage: u16,
    out: Vec<Resource>,
    /// String and message table bundles, by (type, bundle id).
    bundles: BTreeMap<(u16, u16), Bundle>,
    /// With `--po`: the translations of the texts.
    translation: Option<&'a mut Translation>,
}

/// The texts of a PO file, and what was found wrong with them.
#[derive(Default)]
struct Translation {
    /// By the English text, whether it was used.
    texts: BTreeMap<String, (po::Entry, bool)>,
    faults: Vec<RcError>,
}

/// The code page of a translation: UTF-8, as its PO file is.
const TRANSLATION_CODEPAGE: u16 = 1208;

impl Translation {
    fn of(file: &str) -> std::result::Result<Translation, String> {
        Ok(Translation { texts: po::parse(file)?.into_iter().map(|e| (e.english.clone(), (e, false))).collect(), faults: Vec::new() })
    }

    /// The translation of `text`, which stands at `loc`; one without
    /// letters is the same in every language.
    fn of_text(&mut self, text: Vec<u8>, loc: Loc) -> Vec<u8> {
        if !text.iter().any(|b| b.is_ascii_alphabetic() || !b.is_ascii()) { return text; }
        let fault = |msg| RcError { loc: Some(loc), msg };
        let english = String::from_utf8_lossy(&text);
        match self.texts.get_mut(english.as_ref()) {
            None => self.faults.push(fault(format!("no translation of {english:?}"))),
            Some((e, used)) => {
                let lost = po::faults(&e.english, &e.text);
                if !lost.is_empty() && !*used { self.faults.push(fault(format!("the translation of {english:?} differs in {}", lost.join(", ")))); }
                *used = true;
                return e.text.clone().into_bytes();
            }
        }
        text
    }
}

/// A bundle of 16 strings: the codepage and memory flags of the block
/// that started it, and the strings given so far.
struct Bundle {
    codepage: u16,
    flags: u16,
    strings: Vec<Option<Vec<u8>>>,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Tok> { self.toks.get(self.pos) }
    fn loc(&self) -> Loc { self.peek().or(self.toks.last()).map_or(Loc::default(), |t| t.loc) }
    fn at(&self, p: &str) -> bool { self.peek().is_some_and(|t| t.is_punct(p)) }
    fn at_keyword(&self, k: &str) -> bool { self.peek().is_some_and(|t| t.is_keyword(k)) }

    fn eat(&mut self, p: &str) -> bool {
        if self.at(p) { self.pos += 1; true } else { false }
    }

    fn expect(&mut self, p: &str) -> Result<()> {
        if self.eat(p) { Ok(()) } else { err(self.loc(), format!("expected {p}")) }
    }

    fn keyword(&mut self) -> Result<String> {
        match self.peek().and_then(Tok::ident) {
            Some(k) => { self.pos += 1; Ok(k.to_ascii_uppercase()) }
            None => err(self.loc(), "expected a keyword"),
        }
    }

    fn begin(&mut self) -> Result<()> {
        if self.at_keyword("BEGIN") || self.at("{") { self.pos += 1; Ok(()) } else { err(self.loc(), "expected BEGIN") }
    }

    fn at_end(&self) -> bool { self.at_keyword("END") || self.at("}") }

    fn end(&mut self) -> Result<()> {
        if self.at_end() { self.pos += 1; Ok(()) } else { err(self.loc(), "expected END") }
    }

    /// An integer expression.
    fn expr(&mut self) -> Result<Val> {
        let mut ev = Eval { toks: self.toks, pos: self.pos, unknown_is_zero: false, nesting: 0 };
        let v = ev.ternary()?;
        self.pos = ev.pos;
        Ok(v)
    }

    fn number<T: TryFrom<i64>>(&mut self, what: &str, min: i64, max: i64) -> Result<T> {
        let loc = self.loc();
        let (v, _) = self.expr()?;
        if v < min || v > max {
            return err(loc, format!("{what} {v} is out of range"));
        }
        // Negative values keep their bit pattern (-1 as 0xFFFF).
        let wrapped = if v < 0 { v + max + 1 } else { v };
        T::try_from(wrapped).map_err(|_| RcError { loc: Some(loc), msg: format!("{what} {v} is out of range") })
    }

    fn word(&mut self, what: &str) -> Result<u16> { self.number(what, -0x8000, 0xFFFF) }
    fn coord(&mut self) -> Result<i16> {
        let loc = self.loc();
        let (v, _) = self.expr()?;
        i16::try_from(v).map_err(|_| RcError { loc: Some(loc), msg: format!("a coordinate {v} is out of range") })
    }

    fn long(&mut self, what: &str) -> Result<u32> { self.number(what, -0x8000_0000, 0xFFFF_FFFF) }

    /// A style: alternatives joined by |, each possibly NOT (clearing its
    /// bits); `default` is the starting value.
    fn style(&mut self, default: u32) -> Result<u32> {
        let mut set = default;
        loop {
            if self.at_keyword("NOT") {
                self.pos += 1;
                let loc = self.loc();
                let mut ev = Eval { toks: self.toks, pos: self.pos, unknown_is_zero: false, nesting: 0 };
                let v = ev.binary(3)?; // above |, so NOT binds to one alternative
                self.pos = ev.pos;
                let v = u32::try_from(v.0 & 0xFFFF_FFFF).map_err(|_| RcError { loc: Some(loc), msg: "bad style".into() })?;
                set &= !v;
            } else {
                let loc = self.loc();
                let mut ev = Eval { toks: self.toks, pos: self.pos, unknown_is_zero: false, nesting: 0 };
                let v = ev.binary(3)?;
                self.pos = ev.pos;
                if v.0 < -0x8000_0000 || v.0 > 0xFFFF_FFFF { return err(loc, "style out of range"); }
                set |= (v.0 & 0xFFFF_FFFF) as u32;
            }
            if !self.eat("|") { return Ok(set); }
        }
    }

    /// A string: adjacent quoted strings joined.
    fn string(&mut self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut any = false;
        while let Some(Kind::Str(s)) = self.peek().map(|t| &t.kind) {
            out.extend_from_slice(s);
            self.pos += 1;
            any = true;
        }
        if any { Ok(out) } else { err(self.loc(), "expected a string") }
    }

    /// A string the user reads: with `--po` its translation.
    fn shown_string(&mut self) -> Result<Vec<u8>> {
        let loc = self.loc();
        let s = self.string()?;
        Ok(match &mut self.translation { Some(t) => t.of_text(s, loc), None => s })
    }

    /// The code page of the resource being read.
    fn text_codepage(&self) -> u16 { if self.translation.is_some() { TRANSLATION_CODEPAGE } else { self.codepage } }

    fn at_string(&self) -> bool { matches!(self.peek().map(|t| &t.kind), Some(Kind::Str(_))) }

    /// The memory and load options after a resource's name.
    fn options(&mut self, mut flags: u16) -> u16 {
        while let Some(k) = self.peek().and_then(Tok::ident).map(str::to_ascii_uppercase) {
            match k.as_str() {
                "PRELOAD" => flags |= MF_PRELOAD,
                "LOADONCALL" => flags &= !MF_PRELOAD,
                "MOVEABLE" => flags |= MF_MOVEABLE,
                "FIXED" => flags &= !MF_MOVEABLE,
                "DISCARDABLE" => flags |= MF_DISCARDABLE,
                "PURE" => flags |= MF_PURE,
                "IMPURE" => flags &= !MF_PURE,
                "SEGALIGN" => {}
                _ => break,
            }
            self.pos += 1;
        }
        flags
    }

    /// A file name: a string, or the rest of the line as written.
    fn file_name(&mut self) -> Result<String> {
        if self.at_string() {
            return Ok(String::from_utf8_lossy(&self.string()?).into_owned());
        }
        let Some(first) = self.peek() else { return err(self.loc(), "expected a file name") };
        let mut name = String::new();
        while let Some(t) = self.peek() {
            if t.loc != first.loc || (!name.is_empty() && t.space_before) { break; }
            name.push_str(&t.text);
            self.pos += 1;
        }
        Ok(name)
    }

    fn read_file(&self, name: &str, loc: Loc) -> Result<Vec<u8>> {
        if !self.reads_files {
            return err(loc, format!("cannot read {name}: no files here"));
        }
        let here = self.files.get(loc.file).and_then(|f| f.parent()).map(Path::to_path_buf);
        let candidates = std::iter::once(PathBuf::from(name))
            .chain(here.map(|d| d.join(name)))
            .chain(self.search.iter().map(|d| d.join(name)));
        // Regular files only: a device such as /dev/zero never ends.
        for c in candidates.filter(|c| c.is_file()) {
            if let Ok(data) = std::fs::read(&c) { return Ok(data); }
        }
        err(loc, format!("cannot read {name}"))
    }

    fn push(&mut self, type_id: u16, name: u16, flags: u16, data: Vec<u8>) {
        self.out.push(Resource { type_id, name, flags, data });
    }

    fn statements(&mut self) -> Result<()> {
        while self.peek().is_some() {
            let loc = self.loc();
            let k = self.keyword()?;
            match k.as_str() {
                "ICON" | "POINTER" | "BITMAP" | "FONT" => {
                    let name = self.word("a resource id")?;
                    let type_id = match k.as_str() { "BITMAP" => RT_BITMAP, "FONT" => RT_FONT, _ => RT_POINTER };
                    let flags = self.options(if type_id == RT_BITMAP { BITMAP_FLAGS } else { DEFAULT_FLAGS });
                    let file = self.file_name()?;
                    let data = self.read_file(&file, loc)?;
                    if type_id == RT_POINTER && name == 1 {
                        self.push(RT_DEFAULTICON, DEFAULTICON_NAME, flags, data.clone());
                    }
                    self.push(type_id, name, flags, data);
                }
                "DEFAULTICON" => {
                    let file = self.file_name()?;
                    let data = self.read_file(&file, loc)?;
                    self.push(RT_DEFAULTICON, DEFAULTICON_NAME, DEFAULT_FLAGS, data.clone());
                    self.push(RT_POINTER, DEFAULTICON_POINTER_NAME, DEFAULT_FLAGS, data);
                }
                "RESOURCE" => {
                    // A type given as a name ("MYTYPE", or an identifier no
                    // #define gives a value): Open Watcom's wrc writes it as
                    // a string, but an LX program's resources have numeric
                    // types and ids only (its resource table, DosGetResource),
                    // so nothing could load it.
                    if let Some(t) = self.peek() && let Kind::Str(_) | Kind::Ident(_) = &t.kind {
                        return err(loc, format!("RESOURCE type {} is a name: an OS/2 program's resources have numeric \
                                                 types and ids only (DosGetResource), so give it a number with #define",
                                                t.text));
                    }
                    let type_id = self.word("a resource type")?;
                    self.eat(",");
                    let name = self.word("a resource id")?;
                    let flags = self.options(DEFAULT_FLAGS);
                    let file = self.file_name()?;
                    let data = self.read_file(&file, loc)?;
                    self.push(type_id, name, flags, data);
                }
                "DLGINCLUDE" => {
                    let name = self.word("a resource id")?;
                    let flags = self.options(DEFAULT_FLAGS);
                    let mut file = self.file_name()?.into_bytes();
                    file.push(0);
                    self.push(RT_DLGINCLUDE, name, flags, file);
                }
                "CODEPAGE" => self.codepage = self.word("a codepage")?,
                "RCDATA" => {
                    let name = self.word("a resource id")?;
                    let flags = self.options(DEFAULT_FLAGS);
                    self.begin()?;
                    let data = self.data_list(true)?;
                    self.end()?;
                    self.push(RT_RCDATA, name, flags, data);
                }
                "MENU" => {
                    let name = self.word("a resource id")?;
                    let flags = self.options(DEFAULT_FLAGS);
                    let items = self.menu_items(0)?;
                    let data = encode_menu(&items, self.text_codepage());
                    self.push(RT_MENU, name, flags, data);
                }
                "ACCELTABLE" => {
                    let name = self.word("a resource id")?;
                    let flags = self.options(ACCEL_FLAGS);
                    let data = self.accel_table()?;
                    self.push(RT_ACCELTABLE, name, flags, data);
                }
                "STRINGTABLE" | "MESSAGETABLE" => {
                    let type_id = if k == "STRINGTABLE" { RT_STRING } else { RT_MESSAGE };
                    let flags = self.options(DEFAULT_FLAGS);
                    self.string_table(type_id, flags)?;
                }
                "DLGTEMPLATE" | "WINDOWTEMPLATE" => {
                    let name = self.word("a resource id")?;
                    let flags = self.options(DEFAULT_FLAGS);
                    self.begin()?;
                    let item = self.dlg_item(0)?;
                    if !self.at_end() {
                        return err(self.loc(), "a dialog template holds one top-level window");
                    }
                    self.end()?;
                    let data = encode_dialog(&item, self.text_codepage(), loc)?;
                    self.push(RT_DIALOG, name, flags, data);
                }
                "HELPTABLE" => {
                    let name = self.word("a resource id")?;
                    let flags = self.options(DEFAULT_FLAGS);
                    let data = self.help_table()?;
                    self.push(RT_HELPTABLE, name, flags, data);
                }
                "HELPSUBTABLE" => {
                    let name = self.word("a resource id")?;
                    let flags = self.options(DEFAULT_FLAGS);
                    let data = self.help_subtable()?;
                    self.push(RT_HELPSUBTABLE, name, flags, data);
                }
                "ASSOCTABLE" | "FONTDIR" => {
                    return err(loc, format!("{k} is not supported yet"));
                }
                other => return err(loc, format!("unknown statement {other}")),
            }
        }
        Ok(())
    }

    /// A HELPTABLE's body (IPF Programming Guide, "Defining Help Tables as
    /// Resources"): `HELPITEM window, subtable, extended-panel` lines, each
    /// written as the in-memory `HELPTABLE` entry with the subtable as a
    /// resource (its id, then 0xFFFF), and a 0 word after the last (as
    /// Open Watcom's wrc writes them).
    fn help_table(&mut self) -> Result<Vec<u8>> {
        self.begin()?;
        let mut out = Vec::new();
        while !self.at_end() {
            if self.keyword()? != "HELPITEM" { return err(self.loc(), "expected HELPITEM"); }
            let window = self.word("a window id")?;
            self.eat(",");
            let subtable = self.word("a help subtable id")?;
            self.eat(",");
            let extended = self.word("an extended help panel")?;
            for w in [window, subtable, HELP_RESOURCE_MARK, extended] { out.extend_from_slice(&w.to_le_bytes()); }
        }
        self.end()?;
        out.extend_from_slice(&0u16.to_le_bytes());
        Ok(out)
    }

    /// A HELPSUBTABLE's body: an optional `SUBITEMSIZE n` (default 2),
    /// then `HELPSUBITEM field, panel [, integer…]` lines; written as the
    /// size, each item's words and a 0 word.
    fn help_subtable(&mut self) -> Result<Vec<u8>> {
        let size = if self.at_keyword("SUBITEMSIZE") {
            self.pos += 1;
            let n = self.word("a subitem size")?;
            if n < 2 { return err(self.loc(), "SUBITEMSIZE must be at least 2"); }
            n
        } else { 2 };
        self.begin()?;
        let mut out = size.to_le_bytes().to_vec();
        while !self.at_end() {
            if self.keyword()? != "HELPSUBITEM" { return err(self.loc(), "expected HELPSUBITEM"); }
            let mut words = vec![self.word("a field id")?];
            while self.eat(",") { words.push(self.word("a help subitem value")?); }
            for w in words { out.extend_from_slice(&w.to_le_bytes()); }
        }
        self.end()?;
        out.extend_from_slice(&0u16.to_le_bytes());
        Ok(out)
    }

    /// RCDATA and CTLDATA items, separated by commas: strings (with their
    /// NUL) and numbers, 2 bytes each; in RCDATA a number with an L suffix
    /// takes 4 (CTLDATA keeps every number to 2, as wrc does).
    fn data_list(&mut self, longs: bool) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        while !self.at_end() && self.peek().is_some() && !self.at_attribute() {
            if self.at_string() {
                out.extend(self.string()?);
                out.push(0);
            } else {
                let loc = self.loc();
                let (v, long) = self.expr()?;
                if long && longs {
                    if !(-0x8000_0000..=0xFFFF_FFFF).contains(&v) { return err(loc, "value out of range"); }
                    out.extend_from_slice(&(v as u32).to_le_bytes());
                } else {
                    if !(-0x8000..=0xFFFF).contains(&v) && !(long && !longs && (-0x8000_0000..=0xFFFF_FFFF).contains(&v)) {
                        return err(loc, "value out of range (add L for 32 bits)");
                    }
                    out.extend_from_slice(&(v as u16).to_le_bytes());
                }
            }
            if !self.eat(",") { break; }
        }
        Ok(out)
    }

    /// A menu's items; `depth` submenus deep (at most `MAX_MENU_DEPTH`,
    /// as PM loads them; code review 2026-12-03: nesting had no bound).
    fn menu_items(&mut self, depth: usize) -> Result<Vec<MenuItem>> {
        if depth >= MAX_MENU_DEPTH { return err(self.loc(), "submenus nested too deeply"); }
        self.begin()?;
        let mut items = Vec::new();
        while !self.at_end() {
            let loc = self.loc();
            let k = self.keyword()?;
            match k.as_str() {
                "MENUITEM" if self.at_keyword("SEPARATOR") => {
                    self.pos += 1;
                    items.push(MenuItem { style: MIS_SEPARATOR, attr: MIA_DISABLED, id: SEPARATOR_ID,
                                          text: Vec::new(), children: Vec::new() });
                }
                "MENUITEM" | "SUBMENU" => {
                    let text = self.shown_string()?;
                    self.expect(",")?;
                    let id = self.word("a menu item id")?;
                    let mut style = None;
                    let mut attr = 0;
                    if self.eat(",") {
                        if !self.at(",") { style = Some(self.style(0)? as u16); }
                        if self.eat(",") { attr = self.style(0)? as u16; }
                    }
                    let mut style = style.unwrap_or(MIS_TEXT);
                    let children = if k == "SUBMENU" {
                        style |= MIS_SUBMENU;
                        self.menu_items(depth + 1)?
                    } else {
                        Vec::new()
                    };
                    items.push(MenuItem { style, attr, id, text, children });
                }
                other => return err(loc, format!("expected MENUITEM or SUBMENU, found {other}")),
            }
        }
        self.end()?;
        Ok(items)
    }

    fn accel_table(&mut self) -> Result<Vec<u8>> {
        self.begin()?;
        let mut entries: Vec<[u16; 3]> = Vec::new();
        while !self.at_end() {
            let loc = self.loc();
            let (mut fs, key) = if self.at_string() {
                let s = self.string()?;
                match s.as_slice() {
                    [b'^', c] => (AF_CONTROL, u16::from(*c)),
                    [c] => (0, u16::from(*c)),
                    _ => return err(loc, "an accelerator key is one character, or ^ and one"),
                }
            } else {
                (0, self.word("a key")?)
            };
            self.expect(",")?;
            let cmd = self.word("a command")?;
            while self.eat(",") {
                let loc = self.loc();
                fs |= match self.keyword()?.as_str() {
                    "CHAR" => AF_CHAR,
                    "VIRTUALKEY" => AF_VIRTUALKEY,
                    "SCANCODE" => AF_SCANCODE,
                    "SHIFT" => AF_SHIFT,
                    "CONTROL" => AF_CONTROL,
                    "ALT" => AF_ALT,
                    "LONEKEY" => AF_LONEKEY,
                    "SYSCOMMAND" => AF_SYSCOMMAND,
                    "HELP" => AF_HELP,
                    other => return err(loc, format!("unknown accelerator option {other}")),
                };
            }
            if fs & AF_VIRTUALKEY == 0 { fs |= AF_CHAR; }
            entries.push([fs, key, cmd]);
        }
        self.end()?;
        let count = u16::try_from(entries.len()).map_err(|_| RcError { loc: Some(self.loc()), msg: "too many accelerators".into() })?;
        let mut out = Vec::with_capacity(4 + entries.len() * 6);
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&self.codepage.to_le_bytes());
        for e in entries { for w in e { out.extend_from_slice(&w.to_le_bytes()); } }
        Ok(out)
    }

    fn string_table(&mut self, type_id: u16, flags: u16) -> Result<()> {
        self.begin()?;
        while !self.at_end() {
            let loc = self.loc();
            let id = self.word("a string id")?;
            self.eat(",");
            let s = if type_id == RT_STRING { self.shown_string()? } else { self.string()? };
            if s.len() > MAX_STRING {
                return err(loc, format!("string {id} is longer than {MAX_STRING} bytes"));
            }
            let bundle = id / STRINGS_PER_BUNDLE + 1;
            let codepage = self.text_codepage();
            let entry = self.bundles.entry((type_id, bundle))
                .or_insert_with(|| Bundle { codepage, flags, strings: vec![None; STRINGS_PER_BUNDLE as usize] });
            let slot = &mut entry.strings[(id % STRINGS_PER_BUNDLE) as usize];
            if slot.is_some() {
                return err(loc, format!("string {id} is defined twice"));
            }
            *slot = Some(s);
        }
        self.end()
    }

    fn at_attribute(&self) -> bool { self.at_keyword("CTLDATA") || self.at_keyword("PRESPARAMS") }

    /// A class: a string names one, a number is a predefined one's atom.
    fn class(&mut self) -> Result<Class> {
        if self.at_string() { return Ok(Class::Name(self.string()?)); }
        let loc = self.loc();
        let v = self.long("a window class")?;
        if v >> 16 == CLASS_ATOM_HIGH >> 16 || v <= 0xFFFF {
            Ok(Class::Atom(v as u16))
        } else {
            err(loc, "a window class is a WC_* value or a string")
        }
    }

    /// One dialog item (DIALOG, FRAME, WINDOW, CONTROL or a control
    /// statement), with its attributes and children.
    fn dlg_item(&mut self, depth: usize) -> Result<DlgItem> {
        let loc = self.loc();
        if depth >= MAX_DIALOG_DEPTH { return err(loc, "dialog items nested too deeply"); }
        let k = self.keyword()?;
        let frame_like = matches!(k.as_str(), "DIALOG" | "FRAME" | "WINDOW");
        let control = CONTROLS.iter().find(|c| c.keyword == k);
        if !frame_like && k != "CONTROL" && k != "ICON" && control.is_none() {
            return err(loc, format!("unknown dialog item {k}"));
        }

        let text = if k == "ICON" {
            let id = self.word("a pointer resource id")?;
            self.expect(",")?;
            Text::ResId(id)
        } else if control.is_some_and(|c| !c.has_text) {
            Text::Str(Vec::new())
        } else {
            let t = self.shown_string()?;
            self.expect(",")?;
            Text::Str(t)
        };
        let id = self.word("an item id")?;
        self.expect(",")?;
        let x = self.coord()?;
        self.expect(",")?;
        let y = self.coord()?;
        self.expect(",")?;
        let cx = self.coord()?;
        self.expect(",")?;
        let cy = self.coord()?;

        let (class, default_style) = match k.as_str() {
            "DIALOG" => (Class::Atom(ATOM_FRAME), DIALOG_STYLE),
            "FRAME" => (Class::Atom(ATOM_FRAME), FRAME_STYLE),
            "ICON" => (Class::Atom(ATOM_STATIC), SS_ICON | WS_VISIBLE),
            "WINDOW" | "CONTROL" => {
                self.expect(",")?;
                (self.class()?, 0)
            }
            _ => {
                let c = control.expect("checked above");
                (Class::Atom(c.class), c.style)
            }
        };
        let mut style = default_style;
        let mut frame_flags = 0;
        if self.eat(",") {
            if !self.at(",") { style = self.style(default_style)?; }
            if frame_like && self.eat(",") { frame_flags = self.long("frame flags")?; }
        }
        let mut ctl_data = frame_like.then(|| frame_flags.to_le_bytes().to_vec());

        let mut pres_params = Vec::new();
        loop {
            if self.at_keyword("CTLDATA") {
                self.pos += 1;
                ctl_data = Some(self.data_list(false)?);
            } else if self.at_keyword("PRESPARAMS") {
                self.pos += 1;
                let id = self.long("a presentation parameter")?;
                let mut value = Vec::new();
                while self.eat(",") {
                    if self.at_string() {
                        value.extend(self.string()?);
                        value.push(0);
                    } else {
                        value.extend_from_slice(&self.long("a presentation parameter value")?.to_le_bytes());
                    }
                }
                pres_params.push((id, value));
            } else {
                break;
            }
        }

        let mut children = Vec::new();
        if self.at_keyword("BEGIN") || self.at("{") {
            self.pos += 1;
            while !self.at_end() {
                children.push(self.dlg_item(depth + 1)?);
            }
            self.end()?;
        }
        Ok(DlgItem { class, text, style, x, y, cx, cy, id, ctl_data, pres_params, children })
    }

    /// The string and message bundles, after the other resources.
    fn finish(mut self) -> Vec<Resource> {
        for ((type_id, bundle), Bundle { codepage, flags, strings }) in std::mem::take(&mut self.bundles) {
            let mut data = codepage.to_le_bytes().to_vec();
            for s in strings {
                let s = s.unwrap_or_default();
                data.push((s.len() + 1) as u8);
                data.extend_from_slice(&s);
                data.push(0);
            }
            self.push(type_id, bundle, flags, data);
        }
        self.out
    }
}

/// The deepest nesting of a dialog's items (Warpine's limit).
const MAX_DIALOG_DEPTH: usize = 32;

/// The deepest submenu nesting a menu template may have: Warpine's PM
/// loads no deeper (`pm_menuitems::MAX_MENU_DEPTH`, ADR-0155 addendum).
pub(crate) const MAX_MENU_DEPTH: usize = 16;

// ─── Encoders ─────────────────────────────────────────────────────────────────

/// A menu template: size, codepage, a word 4, the item count, the items;
/// a submenu's items follow its item as a template of their own.
fn encode_menu(items: &[MenuItem], codepage: u16) -> Vec<u8> {
    let mut body = Vec::new();
    for item in items {
        body.extend_from_slice(&item.style.to_le_bytes());
        body.extend_from_slice(&item.attr.to_le_bytes());
        body.extend_from_slice(&item.id.to_le_bytes());
        if item.style & MIS_SEPARATOR == 0 {
            body.extend_from_slice(&item.text);
            body.push(0);
        }
        if item.style & MIS_SUBMENU != 0 {
            body.extend(encode_menu(&item.children, codepage));
        }
    }
    let mut out = Vec::with_capacity(MENU_HEADER_SIZE + body.len());
    out.extend_from_slice(&((MENU_HEADER_SIZE + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&codepage.to_le_bytes());
    out.extend_from_slice(&MENU_TEMPLATE_WORD.to_le_bytes());
    out.extend_from_slice(&(items.len() as u16).to_le_bytes());
    out.extend(body);
    out
}

/// The items of a dialog in template order (depth first), each with its
/// number of children.
fn flatten<'a>(item: &'a DlgItem, out: &mut Vec<&'a DlgItem>) {
    out.push(item);
    for c in &item.children { flatten(c, out); }
}

/// A dialog template: the 14-byte header, the 30-byte items, then a pool
/// with each item's class name, text, control data and presentation
/// parameters, item by item.
fn encode_dialog(root: &DlgItem, codepage: u16, loc: Loc) -> Result<Vec<u8>> {
    let mut items = Vec::new();
    flatten(root, &mut items);
    let mut pool: Vec<u8> = Vec::new();
    let pool_start = DLG_HEADER_SIZE + items.len() * DLGTITEM_SIZE;
    let mut records = Vec::with_capacity(items.len() * DLGTITEM_SIZE);
    let offset = |pool: &Vec<u8>| -> Result<u16> {
        u16::try_from(pool_start + pool.len()).map_err(|_| RcError { loc: Some(loc), msg: "dialog template larger than 64 KB".into() })
    };
    for item in &items {
        let (cch_class, off_class) = match &item.class {
            Class::Atom(a) => (0u16, *a),
            Class::Name(n) => {
                let off = offset(&pool)?;
                pool.extend_from_slice(n);
                pool.push(0);
                (n.len() as u16, off)
            }
        };
        let off_text = offset(&pool)?;
        let cch_text = match &item.text {
            Text::Str(s) => {
                pool.extend_from_slice(s);
                pool.push(0);
                s.len() as u16
            }
            Text::ResId(id) => {
                pool.push(RESOURCE_TEXT_MARK);
                pool.extend_from_slice(&id.to_le_bytes());
                3
            }
        };
        let off_ctl = match &item.ctl_data {
            Some(d) => { let o = offset(&pool)?; pool.extend_from_slice(d); o }
            None => NO_OFFSET,
        };
        let off_pp = if item.pres_params.is_empty() { NO_OFFSET } else {
            let o = offset(&pool)?;
            let total: usize = item.pres_params.iter().map(|(_, v)| 8 + v.len()).sum();
            pool.extend_from_slice(&(total as u32).to_le_bytes());
            for (id, v) in &item.pres_params {
                pool.extend_from_slice(&id.to_le_bytes());
                pool.extend_from_slice(&(v.len() as u32).to_le_bytes());
                pool.extend_from_slice(v);
            }
            o
        };
        for w in [0u16, item.children.len() as u16, cch_class, off_class, cch_text, off_text] {
            records.extend_from_slice(&w.to_le_bytes());
        }
        records.extend_from_slice(&item.style.to_le_bytes());
        for w in [item.x as u16, item.y as u16, item.cx as u16, item.cy as u16, item.id, off_pp, off_ctl] {
            records.extend_from_slice(&w.to_le_bytes());
        }
    }
    let total = pool_start + pool.len();
    let total16 = u16::try_from(total).map_err(|_| RcError { loc: Some(loc), msg: "dialog template larger than 64 KB".into() })?;
    let mut out = Vec::with_capacity(total);
    for w in [total16, 0, codepage, DLG_HEADER_SIZE as u16, DLG_STATUS, NO_OFFSET, 0] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    out.extend(records);
    out.extend(pool);
    Ok(out)
}

/// A .res file: each resource as 0xFF, type, 0xFF, name, flags, size, data.
pub(crate) fn write_res(resources: &[Resource]) -> Vec<u8> {
    let mut out = Vec::new();
    for r in resources {
        out.push(0xFF);
        out.extend_from_slice(&r.type_id.to_le_bytes());
        out.push(0xFF);
        out.extend_from_slice(&r.name.to_le_bytes());
        out.extend_from_slice(&r.flags.to_le_bytes());
        out.extend_from_slice(&(r.data.len() as u32).to_le_bytes());
        out.extend_from_slice(&r.data);
    }
    out
}

/// Compile the script at `input`.
pub(crate) fn compile(input: &Path, include_dirs: &[PathBuf], defines: &[String]) -> std::result::Result<Vec<Resource>, String> {
    let text = std::fs::read(input).map_err(|e| format!("{}: {e}", input.display()))?;
    compile_source(&text, input, include_dirs, defines, true, None)
}

/// The translation of the script at `input` by the PO file `po`: its
/// strings, menus and dialogs. `Err` has a line for each fault.
pub(crate) fn compile_translation(input: &Path, include_dirs: &[PathBuf], defines: &[String], po: &Path) -> std::result::Result<Vec<Resource>, String> {
    let text = std::fs::read(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let named = |e: String| format!("{}: {e}", po.display());
    let mut translation = Translation::of(&std::fs::read_to_string(po).map_err(|e| named(e.to_string()))?).map_err(named)?;
    let out = compile_source(&text, input, include_dirs, defines, true, Some(&mut translation))?;
    let unused: Vec<String> = translation.texts.values().filter(|(_, used)| !used)
        .map(|(e, _)| format!("{}:{}: {:?} is no text of {}", po.display(), e.line, e.english, input.display())).collect();
    if !unused.is_empty() { return Err(unused.join("\n")); }
    Ok(out.into_iter().filter(|r| matches!(r.type_id, RT_STRING | RT_MENU | RT_DIALOG)).collect())
}

/// Compile the script `text` alone into a .res file: no `#include`,
/// `RCINCLUDE` or resource file is read (the fuzz target's entry,
/// ADR-0112).
#[allow(dead_code)]
pub(crate) fn compile_in_memory(text: &[u8]) -> std::result::Result<Vec<u8>, String> {
    compile_source(text, Path::new("input.rc"), &[], &[], false, None).map(|r| write_res(&r))
}

/// The dialogs of a script's translation, by their ids, for the test that
/// their texts have room (`src/texts.rs`).
#[allow(dead_code)]
pub(crate) fn dialogs_of_translation(input: &Path, include_dirs: &[PathBuf], po: &Path) -> std::result::Result<Vec<(u16, Vec<u8>)>, String> {
    Ok(compile_translation(input, include_dirs, &[], po)?.into_iter().filter(|r| r.type_id == RT_DIALOG).map(|r| (r.name, r.data)).collect())
}

/// Compile `text`, the script at `input`; files are read only when
/// `reads_files`; its texts are those of `translation`, if given.
fn compile_source(text: &[u8], input: &Path, include_dirs: &[PathBuf], defines: &[String], reads_files: bool, translation: Option<&mut Translation>)
                  -> std::result::Result<Vec<Resource>, String> {
    let mut pre = Preprocessor::new(include_dirs.to_vec(), PREDEFINED);
    pre.reads_files = reads_files;
    pre.emits = is_script;
    pre.include_keyword = Some("RCINCLUDE");
    let describe = |e: RcError, files: &[PathBuf]| match e.loc {
        Some(l) if l.line > 0 => format!("{}:{}: {}", files.get(l.file).map_or("?".into(), |f| f.display().to_string()), l.line, e.msg),
        Some(l) => format!("{}: {}", files.get(l.file).map_or("?".into(), |f| f.display().to_string()), e.msg),
        None => e.msg,
    };
    for d in defines {
        pre.define_cmdline(d).map_err(|e| e.msg)?;
    }
    if let Err(e) = pre.run_text(text, input, true, None) {
        return Err(describe(e, &pre.files));
    }
    let toks = std::mem::take(&mut pre.out);
    let mut parser = Parser { toks: &toks, pos: 0, files: &pre.files, search: include_dirs, reads_files, codepage: DEFAULT_CODEPAGE,
                              out: Vec::new(), bundles: BTreeMap::new(), translation };
    match parser.statements() {
        Ok(()) => match parser.translation.as_mut().map(|t| std::mem::take(&mut t.faults)) {
            Some(faults) if !faults.is_empty() => Err(faults.into_iter().map(|e| describe(e, &pre.files)).collect::<Vec<_>>().join("\n")),
            _ => Ok(parser.finish()),
        },
        Err(e) => Err(describe(e, &pre.files)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_coordinates_may_be_negative_and_items_nest_to_a_bound() {
        let dialog = |x: &str, inner: &str| compile_in_memory(
            format!("DLGTEMPLATE 1\nBEGIN\nDIALOG \"\", 1, {x}, 5, 10, 20\nBEGIN\n{inner}END\nEND\n").as_bytes());
        let res = dialog("-3", "").unwrap();
        let at = res.windows(8).position(|w| w == [0xFD, 0xFF, 5, 0, 10, 0, 20, 0]);
        assert!(at.is_some(), "-3 is stored as a SHORT: {res:x?}");
        assert!(dialog("40000", "").is_err());
        let nested = |n: usize| format!("{}{}", "DIALOG \"\", 2, 0, 0, 1, 1\nBEGIN\n".repeat(n), "END\n".repeat(n));
        assert!(dialog("0", &nested(MAX_DIALOG_DEPTH - 1)).is_ok());
        assert!(dialog("0", &nested(MAX_DIALOG_DEPTH)).is_err_and(|e| e.contains("nested too deeply")));
    }
}
