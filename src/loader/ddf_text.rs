// SPDX-License-Identifier: GPL-3.0-or-later
//! The help text a program makes while it runs (dynamic data formatting,
//! the `Ddf…` calls, ADR-0254): what each call adds to the text, as the
//! lines a help file's panels decode to, under the same limits. `pm_ddf.rs`
//! has the calls themselves; nothing here knows of guests or windows.
//!
//! Behaviour follows the PM Reference's pages of the calls. The errors are
//! the numbers of `<pmhelp.h>`.

use super::ipf_file::{Align, ImageRef, Line, LineBuilder, Link, TextKind, ART_CENTER, ART_LEFT, ART_RIGHT, ART_RUNIN, COLOR_BLACK,
                      MAX_COLOR_INDEX, MAX_PANEL_LINES, STYLE_BOLD, STYLE_ITALIC, STYLE_MONO, STYLE_UNDERLINE};

// What a `Ddf…` call reports with WinGetLastError.
pub const HMERR_DDF_MEMORY: u32 = 0x3001;
pub const HMERR_DDF_ALIGN_TYPE: u32 = 0x3002;
pub const HMERR_DDF_BACKCOLOR: u32 = 0x3003;
pub const HMERR_DDF_FORECOLOR: u32 = 0x3004;
pub const HMERR_DDF_FONTSTYLE: u32 = 0x3005;
pub const HMERR_DDF_REFTYPE: u32 = 0x3006;
pub const HMERR_DDF_LIST_UNCLOSED: u32 = 0x3007;
pub const HMERR_DDF_LIST_UNINITIALIZED: u32 = 0x3008;
pub const HMERR_DDF_LIST_BREAKTYPE: u32 = 0x3009;
pub const HMERR_DDF_LIST_SPACING: u32 = 0x300A;
pub const HMERR_DDF_HINSTANCE: u32 = 0x300B;
pub const HMERR_DDF_EXCEED_MAX_LENGTH: u32 = 0x300C;
pub const HMERR_DDF_EXCEED_MAX_INC: u32 = 0x300D;
pub const HMERR_DDF_INVALID_DDF: u32 = 0x300E;
pub const HMERR_DDF_INVALID_PARM: u32 = 0x3010;

// Values of the calls' parameters.
pub const REFERENCE_BY_ID: u32 = 0;
pub const REFERENCE_BY_RES: u32 = 1;
const HMBT_NONE: u32 = 1;
const HMBT_ALL: u32 = 2;
const HMBT_FIT: u32 = 3;
const HMLS_SINGLELINE: u32 = 1;
const HMLS_DOUBLELINE: u32 = 2;
const TA_LEFT: u32 = 2;
const TA_CENTER: u32 = 3;
const TA_RIGHT: u32 = 4;
const FM_SEL_ITALIC: u32 = 0x01;
const FM_SEL_UNDERSCORE: u32 = 0x02;
const FM_SEL_BOLD: u32 = 0x20;
/// `DdfSetColor`: black, the help window's own colour, and the colour as
/// it is (`<pmhelp.h>`).
const CLR_BLACK: u32 = -1i32 as u32;
const CLR_DEFAULT: u32 = -3i32 as u32;
const CLR_UNCHANGED: u32 = -6i32 as u32;
/// The one named colour the page leaves out.
const CLR_NEUTRAL: u32 = 7;

/// The greatest `res=` number.
pub const MAX_RES: u32 = 64_000;
/// The most fonts of one text; the fonts of a page are counted in a byte.
pub const MAX_DDF_FONTS: usize = 64;
/// The largest font size kept, in points (the drawing has its own bound).
const MAX_POINTS: u32 = 1000;
/// The widest definition term column, in margin cells.
const MAX_TERM_WIDTH: u32 = 200;

/// A font `DdfSetFont` named: its face (UTF-8) and size in points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DdfFont {
    pub face: Vec<u8>,
    pub width: u16,
    pub height: u16,
}

/// A definition list being made.
#[derive(Debug, Clone, Copy)]
struct List {
    width: u8,
    breaks: u32,
    is_double: bool,
    has_items: bool,
}

/// A text being made. All its text is UTF-8.
#[derive(Debug)]
pub struct DdfText {
    b: LineBuilder,
    align: Align,
    formats: bool,
    list: Option<List>,
    fonts: Vec<DdfFont>,
    pictures: u32,
}

/// The finished text: its lines, whose font indexes count from 1 in
/// `fonts` and whose pictures are numbered in the order they were given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DdfLines {
    pub lines: Vec<Line>,
    pub fonts: Vec<DdfFont>,
}

type Done = Result<(), u32>;

impl Default for DdfText {
    /// "The default for dynamic data display is that text aligned on the
    /// left, and formatting is turned on".
    fn default() -> Self {
        DdfText { b: LineBuilder::new(TextKind::Utf8), align: Align::Left, formats: true, list: None, fonts: Vec::new(), pictures: 0 }
    }
}

impl DdfText {
    /// Bytes of text, and of what goes with it, so far.
    pub fn used(&self) -> usize { self.b.used() }

    /// How many pictures it has.
    pub fn pictures(&self) -> u32 { self.pictures }

    /// `HMERR_DDF_MEMORY` when `text`, each of whose lines has a link of
    /// `link` bytes, is more than fits.
    fn room_for(&self, text: &[u8], link: usize) -> Done {
        let breaks = text.iter().filter(|&&c| c == b'\n').count();
        if self.b.fits(text.len().saturating_add(link.saturating_mul(breaks + 1)), breaks + 1) { Ok(()) } else { Err(HMERR_DDF_MEMORY) }
    }

    /// Put `text` at the end: a new-line character ends its line.
    fn push(&mut self, text: &[u8]) {
        for (i, part) in text.split(|&c| c == b'\n').enumerate() {
            if i > 0 { self.b.break_line(); }
            let part = part.strip_suffix(b"\r").unwrap_or(part);
            if !part.is_empty() { self.b.push_text(part); }
        }
    }

    /// `DdfText`.
    pub fn text(&mut self, text: &[u8]) -> Done {
        self.room_for(text, 0)?;
        self.push(text);
        Ok(())
    }

    /// `DdfPara`: a paragraph begins.
    pub fn para(&mut self) -> Done {
        self.room_for(b"", 0)?;
        self.b.end_paragraph();
        Ok(())
    }

    /// `text` as a link to `link`.
    fn push_link(&mut self, text: &[u8], link: Link, cost: usize) -> Done {
        self.room_for(text, cost)?;
        self.b.set_link(Some(link));
        self.push(text);
        self.b.set_link(None);
        Ok(())
    }

    /// `DdfHyperText`: a link to the panel `reference` names, by its `res=`
    /// number ("otherwise it will default to a res number of zero", which
    /// no panel has) or its `id=`.
    pub fn hyper_text(&mut self, text: &[u8], reference: &[u8], kind: u32) -> Done {
        let link = match kind {
            REFERENCE_BY_RES => Link::Number(res_number(reference)),
            REFERENCE_BY_ID => Link::Name(reference.to_vec()),
            _ => return Err(HMERR_DDF_REFTYPE),
        };
        self.push_link(text, link, reference.len())
    }

    /// `DdfInform`: a link that sends `HM_INFORM` with `res`.
    pub fn inform(&mut self, text: &[u8], res: u32) -> Done {
        let res = u16::try_from(res).ok().filter(|&r| r != 0 && u32::from(r) <= MAX_RES).ok_or(HMERR_DDF_INVALID_PARM)?;
        self.push_link(text, Link::Inform(res), 0)
    }

    /// `DdfSetFormat`: off, lines are shown as they are.
    pub fn set_format(&mut self, on: bool) -> Done {
        if self.formats == on { return Ok(()); }
        self.b.begin_line();
        self.formats = on;
        self.b.set_style(STYLE_MONO, if on { 0 } else { STYLE_MONO });
        self.aligned();
        Ok(())
    }

    /// `DdfSetTextAlign`, which holds while formatting is off.
    pub fn set_text_align(&mut self, align: u32) -> Done {
        self.align = match align {
            TA_LEFT => Align::Left,
            TA_CENTER => Align::Center,
            TA_RIGHT => Align::Right,
            _ => return Err(HMERR_DDF_ALIGN_TYPE),
        };
        if !self.formats { self.b.begin_line(); }
        self.aligned();
        Ok(())
    }

    fn aligned(&mut self) {
        self.b.set_align(if self.formats { Align::Left } else { self.align });
    }

    /// `DdfSetColor`: the background and the text's colour from here on.
    pub fn set_color(&mut self, back: u32, fore: u32) -> Done {
        let back = color_index(back).ok_or(HMERR_DDF_BACKCOLOR)?;
        let fore = color_index(fore).ok_or(HMERR_DDF_FORECOLOR)?;
        self.b.set_colors(fore, back);
        Ok(())
    }

    /// `DdfSetFont`: no face, or "default", is the default font.
    pub fn set_font(&mut self, face: Option<&[u8]>, width: u32, height: u32) -> Done {
        let Some(face) = face.filter(|f| !f.eq_ignore_ascii_case(b"default")) else {
            self.b.set_font(0);
            return Ok(());
        };
        let points = |p: u32| p.min(MAX_POINTS) as u16;
        let font = DdfFont { face: face.to_vec(), width: points(width), height: points(height) };
        let at = match self.fonts.iter().position(|f| *f == font) {
            Some(at) => at,
            None if self.fonts.len() == MAX_DDF_FONTS => return Err(HMERR_DDF_MEMORY),
            None => {
                self.fonts.push(font);
                self.fonts.len() - 1
            }
        };
        self.b.set_font(at as u8 + 1);
        Ok(())
    }

    /// `DdfSetFontStyle`: 0 is the default style.
    pub fn set_font_style(&mut self, style: u32) -> Done {
        if style & !(FM_SEL_ITALIC | FM_SEL_BOLD | FM_SEL_UNDERSCORE) != 0 { return Err(HMERR_DDF_FONTSTYLE); }
        let of = |bit: u32, ours: u8| if style & bit != 0 { ours } else { 0 };
        self.b.set_style(STYLE_ITALIC | STYLE_BOLD | STYLE_UNDERLINE,
                         of(FM_SEL_ITALIC, STYLE_ITALIC) | of(FM_SEL_BOLD, STYLE_BOLD) | of(FM_SEL_UNDERSCORE, STYLE_UNDERLINE));
        Ok(())
    }

    /// Whether `DdfBitmap` takes the alignment `align`: one of the sides,
    /// `ART_RUNIN`, or both.
    pub fn picture_align(align: u32) -> Result<u8, u32> {
        let side = align & !u32::from(ART_RUNIN);
        let is_side = [0, ART_LEFT, ART_RIGHT, ART_CENTER].map(u32::from).contains(&side);
        if align == 0 || !is_side { return Err(HMERR_DDF_ALIGN_TYPE); }
        Ok(align as u8)
    }

    /// `DdfBitmap`, `DdfMetafile`: the next picture, placed as `flags`
    /// ([`Self::picture_align`]).
    pub fn picture(&mut self, flags: u8) -> Done {
        if !self.b.fits(0, 2) { return Err(HMERR_DDF_MEMORY); }
        self.b.push_image(ImageRef { offset: self.pictures, flags });
        self.pictures += 1;
        Ok(())
    }

    /// `DdfBeginList`: a definition list whose terms take `width`
    /// characters.
    pub fn begin_list(&mut self, width: u32, breaks: u32, spacing: u32) -> Done {
        if self.list.is_some() { return Err(HMERR_DDF_LIST_UNCLOSED); }
        if ![HMBT_NONE, HMBT_ALL, HMBT_FIT].contains(&breaks) { return Err(HMERR_DDF_LIST_BREAKTYPE); }
        if ![HMLS_SINGLELINE, HMLS_DOUBLELINE].contains(&spacing) { return Err(HMERR_DDF_LIST_SPACING); }
        self.room_for(b"", 0)?;
        self.b.begin_line();
        self.list = Some(List { width: width.min(MAX_TERM_WIDTH) as u8, breaks, is_double: spacing == HMLS_DOUBLELINE, has_items: false });
        Ok(())
    }

    /// `DdfListItem`: a term and its description.
    pub fn list_item(&mut self, term: &[u8], description: &[u8]) -> Done {
        let list = self.list.ok_or(HMERR_DDF_LIST_UNINITIALIZED)?;
        // The term's and the description's lines, and the blank one.
        let breaks = term.iter().chain(description).filter(|&&c| c == b'\n').count();
        if !self.b.fits(term.len() + description.len(), breaks + 3) { return Err(HMERR_DDF_MEMORY); }
        // A term begins a line, whatever text came before it.
        self.b.begin_line();
        if list.is_double && list.has_items { self.b.end_paragraph(); }
        self.push(term);
        let is_long = self.b.column() > list.width as usize;
        if list.breaks == HMBT_ALL || (list.breaks == HMBT_FIT && is_long) { self.b.begin_line(); } else { self.b.tab(list.width); }
        self.b.set_margin(list.width, false);
        self.push(description);
        self.b.set_margin(0, true);
        if let Some(l) = &mut self.list { l.has_items = true; }
        Ok(())
    }

    /// `DdfEndList`.
    pub fn end_list(&mut self) -> Done {
        self.list.take().ok_or(HMERR_DDF_LIST_UNINITIALIZED)?;
        self.b.begin_line();
        Ok(())
    }

    /// The text as it is now.
    pub fn finish(self) -> DdfLines {
        let lines = self.b.finish();
        debug_assert!(lines.len() <= MAX_PANEL_LINES);
        DdfLines { lines, fonts: self.fonts }
    }
}

/// The number in the string `reference`, 0 for none of 1 to 64000.
fn res_number(reference: &[u8]) -> u16 {
    std::str::from_utf8(reference).ok().and_then(|t| t.trim().parse::<u32>().ok())
        .filter(|&n| n <= MAX_RES).map_or(0, |n| n as u16)
}

/// A line's colour index for the colour `color` of `DdfSetColor`: `None`
/// inside for the colour as it is, outside for one that is not valid.
fn color_index(color: u32) -> Option<Option<u8>> {
    match color {
        CLR_DEFAULT => Some(Some(0)),
        CLR_BLACK => Some(Some(COLOR_BLACK)),
        CLR_UNCHANGED => Some(None),
        CLR_NEUTRAL => None,
        c if c != 0 && c <= u32::from(MAX_COLOR_INDEX) => Some(Some(c as u8)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::ipf_file::{lines_text, MAX_PANEL_TEXT};

    fn shown(t: DdfText) -> String { String::from_utf8(lines_text(&t.finish().lines, TextKind::Utf8)).unwrap().replace("\r\n", "|") }

    #[test]
    fn texts_join_and_new_lines_and_paragraphs_break_them() {
        let mut t = DdfText::default();
        t.text(b"One ").unwrap();
        t.text(b"two\nthree\r\nfour").unwrap();
        t.para().unwrap();
        t.text(b"five").unwrap();
        assert_eq!(shown(t), "One two|three|four||five|");
    }

    #[test]
    fn links_lead_to_numbers_names_and_the_program() {
        let mut t = DdfText::default();
        t.hyper_text(b"By number", b"120", REFERENCE_BY_RES).unwrap();
        t.hyper_text(b"not a number", b"x12", REFERENCE_BY_RES).unwrap();
        t.hyper_text(b"too great", b"64001", REFERENCE_BY_RES).unwrap();
        t.hyper_text(b"By name", b"WPDESKTOP", REFERENCE_BY_ID).unwrap();
        t.inform(b"Inform", 64_000).unwrap();
        t.text(b"plain").unwrap();
        assert_eq!(t.hyper_text(b"x", b"1", 2), Err(HMERR_DDF_REFTYPE));
        assert_eq!(t.inform(b"x", 0), Err(HMERR_DDF_INVALID_PARM));
        assert_eq!(t.inform(b"x", 64_001), Err(HMERR_DDF_INVALID_PARM));
        let links: Vec<_> = t.finish().lines[0].spans.iter().map(|s| s.link.clone()).collect();
        assert_eq!(links, [Some(Link::Number(120)), Some(Link::Number(0)), Some(Link::Name(b"WPDESKTOP".to_vec())),
                           Some(Link::Inform(64_000)), None]);
    }

    #[test]
    fn unformatted_lines_keep_their_spaces_and_their_side() {
        let mut t = DdfText::default();
        t.set_text_align(TA_RIGHT).unwrap();
        t.text(b"left").unwrap();
        t.set_format(false).unwrap();
        t.text(b"  right  \nright too").unwrap();
        t.set_format(true).unwrap();
        t.text(b"left again").unwrap();
        assert_eq!(t.set_text_align(1), Err(HMERR_DDF_ALIGN_TYPE));
        let lines = t.finish().lines;
        let of: Vec<_> = lines.iter().map(|l| (l.align, String::from_utf8_lossy(&l.spans[0].text).into_owned())).collect();
        assert_eq!(of, [(Align::Left, "left".into()), (Align::Right, "  right  ".into()), (Align::Right, "right too".into()),
                        (Align::Left, "left again".into())]);
        assert!(lines[1].spans[0].style & STYLE_MONO != 0 && lines[3].spans[0].style == 0);
    }

    #[test]
    fn colours_styles_and_fonts_follow_the_calls() {
        let mut t = DdfText::default();
        t.set_color(CLR_DEFAULT, 2).unwrap();
        t.set_font_style(FM_SEL_BOLD | FM_SEL_UNDERSCORE).unwrap();
        t.set_font(Some(b"Courier"), 10, 20).unwrap();
        t.text(b"a").unwrap();
        t.set_color(CLR_UNCHANGED, CLR_BLACK).unwrap();
        t.set_font(Some(b"DEFAULT"), 0, 0).unwrap();
        t.set_font_style(0).unwrap();
        t.text(b"b").unwrap();
        t.set_font(Some(b"Courier"), 10, 20).unwrap();
        t.text(b"c").unwrap();
        for (back, fore, error) in [(0, 1, HMERR_DDF_BACKCOLOR), (1, 7, HMERR_DDF_FORECOLOR), (1, 16, HMERR_DDF_FORECOLOR)] {
            assert_eq!(t.set_color(back, fore), Err(error));
        }
        assert_eq!(t.set_font_style(0x10), Err(HMERR_DDF_FONTSTYLE));
        let d = t.finish();
        let s = &d.lines[0].spans;
        assert_eq!((s[0].fg, s[0].bg, s[0].font, s[0].style), (2, 0, 1, STYLE_BOLD | STYLE_UNDERLINE));
        assert_eq!((s[1].fg, s[1].font, s[1].style), (COLOR_BLACK, 0, 0));
        assert_eq!(s[2].font, 1, "the same font is kept once");
        assert_eq!(d.fonts, [DdfFont { face: b"Courier".to_vec(), width: 10, height: 20 }]);
    }

    #[test]
    fn a_list_puts_its_descriptions_beside_or_below_the_terms() {
        for (breaks, expected) in [(HMBT_NONE, "ab  Short|abcdef Long|"), (HMBT_FIT, "ab  Short|abcdef|    Long|"), (HMBT_ALL, "ab|    Short|abcdef|    Long|")] {
            let mut t = DdfText::default();
            t.begin_list(4, breaks, HMLS_SINGLELINE).unwrap();
            t.list_item(b"ab", b"Short").unwrap();
            t.list_item(b"abcdef", b"Long").unwrap();
            t.end_list().unwrap();
            assert_eq!(shown(t), expected);
        }
        // Columns are characters, not bytes, a double-width one two.
        let mut t = DdfText::default();
        t.begin_list(6, HMBT_FIT, HMLS_SINGLELINE).unwrap();
        for term in ["Größe", "中文", "中文字字"] { t.list_item(term.as_bytes(), b"x").unwrap(); }
        assert_eq!(shown(t), "Größe x|中文  x|中文字字|      x|");
        // Text put into the list stays apart from the next term.
        let mut t = DdfText::default();
        t.begin_list(4, HMBT_NONE, HMLS_SINGLELINE).unwrap();
        t.text(b"note").unwrap();
        t.list_item(b"a", b"b").unwrap();
        assert_eq!(shown(t), "note|a   b|");
        let mut t = DdfText::default();
        assert_eq!(t.list_item(b"a", b"b"), Err(HMERR_DDF_LIST_UNINITIALIZED));
        assert_eq!(t.end_list(), Err(HMERR_DDF_LIST_UNINITIALIZED));
        assert_eq!(t.begin_list(4, 0, HMLS_SINGLELINE), Err(HMERR_DDF_LIST_BREAKTYPE));
        assert_eq!(t.begin_list(4, HMBT_ALL, 3), Err(HMERR_DDF_LIST_SPACING));
        t.begin_list(4, HMBT_NONE, HMLS_DOUBLELINE).unwrap();
        assert_eq!(t.begin_list(4, HMBT_NONE, HMLS_DOUBLELINE), Err(HMERR_DDF_LIST_UNCLOSED));
        t.list_item(b"a", b"b\nc").unwrap();
        t.list_item(b"d", b"e").unwrap();
        let lines = t.finish().lines;
        assert_eq!(lines.len(), 4, "a blank line between the items");
        assert_eq!((lines[0].tab, lines[0].spans[1].is_tabbed, lines[1].indent), (4, true, 4));
        assert!(lines[2].spans.is_empty());
    }

    #[test]
    fn pictures_are_numbered_and_placed() {
        let mut t = DdfText::default();
        for (align, flags) in [(1, Ok(1)), (0x12, Ok(0x12)), (0x10, Ok(0x10)), (0, Err(HMERR_DDF_ALIGN_TYPE)), (3, Err(HMERR_DDF_ALIGN_TYPE)), (8, Err(HMERR_DDF_ALIGN_TYPE)), (0x101, Err(HMERR_DDF_ALIGN_TYPE))] {
            assert_eq!(DdfText::picture_align(align), flags, "{align:#x}");
        }
        t.picture(1).unwrap();
        t.picture(4).unwrap();
        let images: Vec<_> = t.finish().lines.iter().filter_map(|l| l.image).collect();
        assert_eq!(images, [ImageRef { offset: 0, flags: 1 }, ImageRef { offset: 1, flags: 4 }]);
    }

    #[test]
    fn a_text_is_bounded_as_a_help_files_panel_is() {
        let mut t = DdfText::default();
        let big = vec![b'x'; MAX_PANEL_TEXT / 2];
        t.text(&big).unwrap();
        assert_eq!(t.text(&big), Err(HMERR_DDF_MEMORY));
        t.text(b"still room for this").unwrap();
        // A link counts once for each line it is on.
        let mut t = DdfText::default();
        let long = vec![b'n'; MAX_PANEL_TEXT / 4];
        assert_eq!(t.hyper_text(b"a\nb\nc\nd", &long, REFERENCE_BY_ID), Err(HMERR_DDF_MEMORY));
        t.hyper_text(b"a\nb", &long, REFERENCE_BY_ID).unwrap();
        assert!(t.finish().lines.iter().map(Line::cost).sum::<usize>() <= MAX_PANEL_TEXT);
        let mut t = DdfText::default();
        let lines = b"a\n".repeat(MAX_PANEL_LINES);
        assert_eq!(t.text(&lines), Err(HMERR_DDF_MEMORY));
        assert!(t.finish().lines.is_empty(), "a refused call adds nothing");
        let mut t = DdfText::default();
        for i in 0..MAX_DDF_FONTS as u32 { t.set_font(Some(b"F"), 0, i).unwrap(); }
        assert_eq!(t.set_font(Some(b"F"), 0, 999), Err(HMERR_DDF_MEMORY));
    }
}
