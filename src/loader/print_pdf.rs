// SPDX-License-Identifier: GPL-3.0-or-later
//
// The PDF printer's output (ADR-0202, ADR-0239): a print job's pages, each
// what the program drew on it (`gui/page_record.rs`), written as a PDF 1.4
// file (ISO 32000-1's syntax, which PDF 1.4 shares: a header, numbered
// objects, a cross-reference table and a trailer).
//
// A page's content stream paints its items in order: text, rectangles and
// paths, and pictures as image XObjects (DeviceRGB, 8 bits a component).
// Fonts are Type 3 (9.6.5): the outlines of the characters used as small
// content streams, with their Unicode values in a ToUnicode CMap (9.10.3),
// by which readers find and copy the text.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::gui::face::{OutlineCurve, Point};
use crate::gui::font::{self, GlyphFace};
use crate::gui::page_record::{PageDrawing, PageItem, PageStroke, PlacedGlyph};
use crate::gui::region::FillRule;
use crate::gui::surface::SOLID_LINE;

/// One page of `width` × `height` pels and what is on it.
pub struct Page {
    pub width: u32,
    pub height: u32,
    pub items: Vec<PageItem>,
}

/// The characters of one PDF font: a character's code is a byte.
const FONT_CODES: usize = 256;
/// The different characters a document's fonts hold (Warpine's bound):
/// their outlines are read and written when it is.
const MAX_GLYPHS: usize = 65_536;
/// Characters this near the place the text is at (pels) go on from there.
const NEAR: f32 = 0.005;
/// Corners sharper than a right angle are cut off (just above √2).
const MITER_LIMIT: f32 = 1.42;
/// How hard streams are compressed (zlib's level).
const COMPRESSION: u8 = 6;

/// A PDF text string: printable ASCII as a literal, the delimiters escaped;
/// any other text in UTF-16 (7.9.2.2).
fn text_string(text: &str) -> String {
    let text: String = text.chars().take(255).collect();
    let mut out = String::with_capacity(text.len() + 2);
    if text.chars().all(|c| (' '..='~').contains(&c)) {
        out.push('(');
        for c in text.chars() {
            if matches!(c, '(' | ')' | '\\') { out.push('\\'); }
            out.push(c);
        }
        out.push(')');
    } else {
        out.push_str("<FEFF");
        for unit in text.encode_utf16() { let _ = write!(out, "{unit:04X}"); }
        out.push('>');
    }
    out
}

/// `v` as PDF writes numbers: no exponent, no more than three decimals, a
/// value that is none as 0.
fn number(v: f32) -> String {
    let v = if v.is_finite() { f64::from(v) } else { 0.0 };
    let mut s = format!("{v:.3}");
    s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
    if s == "-0" || s.is_empty() { "0".to_string() } else { s }
}

/// `values` as numbers, a space after each.
fn numbers(out: &mut String, values: &[f32]) {
    for &v in values { out.push_str(&number(v)); out.push(' '); }
}

/// The colour `0x00RRGGBB` with its operator (`rg`: filling, `RG`: lines).
fn colour(out: &mut String, color: u32, operator: &str) {
    let part = |shift: u32| ((color >> shift) & 0xFF) as f32 / 255.0;
    numbers(out, &[part(16), part(8), part(0)]);
    let _ = writeln!(out, "{operator}");
}

/// The file's objects: numbers given out first, bodies written in any
/// order.
struct Objects {
    out: Vec<u8>,
    offsets: Vec<usize>,
}

impl Objects {
    fn new() -> Objects { Objects { out: b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec(), offsets: Vec::new() } }

    /// The number of an object to be written.
    fn reserve(&mut self) -> usize {
        self.offsets.push(0);
        self.offsets.len()
    }

    fn write(&mut self, id: usize, body: &[u8]) {
        self.offsets[id - 1] = self.out.len();
        self.out.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
        self.out.extend_from_slice(body);
        self.out.extend_from_slice(b"\nendobj\n");
    }

    /// Object `id` as a stream of the zlib data `data`, `entries` in its
    /// dictionary.
    fn write_zlib(&mut self, id: usize, entries: &str, data: &[u8]) {
        let mut body = format!("<< {entries}/Filter /FlateDecode /Length {} >>\nstream\n", data.len()).into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(b"\nendstream");
        self.write(id, &body);
    }

    fn write_stream(&mut self, id: usize, data: &str) {
        self.write_zlib(id, "", &miniz_oxide::deflate::compress_to_vec_zlib(data.as_bytes(), COMPRESSION));
    }

    /// The cross-reference table and the trailer; the whole file.
    fn finish(mut self, root: usize, info: usize) -> Vec<u8> {
        let xref = self.out.len();
        let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", self.offsets.len() + 1);
        for o in &self.offsets { let _ = writeln!(table, "{o:010} 00000 n "); }
        let _ = write!(table, "trailer\n<< /Size {} /Root {root} 0 R /Info {info} 0 R >>\nstartxref\n{xref}\n%%EOF\n", self.offsets.len() + 1);
        self.out.extend_from_slice(table.as_bytes());
        self.out
    }
}

/// A character's code in a font of the document, and its advance in ems.
#[derive(Clone, Copy)]
struct Code {
    font: usize,
    code: u8,
    advance: f32,
}

/// One PDF font: up to [`FONT_CODES`] characters of one face.
struct Font {
    face: GlyphFace,
    chars: Vec<char>,
}

/// The document's fonts, made as its text is written.
#[derive(Default)]
struct Fonts {
    fonts: Vec<Font>,
    codes: HashMap<(GlyphFace, char), Code>,
    /// The font of each face that still takes characters.
    open: HashMap<GlyphFace, usize>,
}

impl Fonts {
    /// The code of `ch` from `face`; `None` past the document's bound.
    fn code(&mut self, face: GlyphFace, ch: char) -> Option<Code> {
        if let Some(&c) = self.codes.get(&(face, ch)) { return Some(c); }
        if self.codes.len() >= MAX_GLYPHS { return None; }
        let fonts = &mut self.fonts;
        let font = *self.open.entry(face).and_modify(|n| {
            if fonts[*n].chars.len() >= FONT_CODES {
                *n = fonts.len();
                fonts.push(Font { face, chars: Vec::new() });
            }
        }).or_insert_with(|| {
            fonts.push(Font { face, chars: Vec::new() });
            fonts.len() - 1
        });
        let chars = &mut fonts[font].chars;
        let code = Code { font, code: chars.len() as u8, advance: font::glyph_curves(face, ch).1 / font::face_em(face) };
        chars.push(ch);
        self.codes.insert((face, ch), code);
        Some(code)
    }

    /// Write every font; the resource dictionary naming them.
    fn write(&self, objects: &mut Objects) -> String {
        let mut names = String::new();
        for (i, f) in self.fonts.iter().enumerate() {
            let id = objects.reserve();
            write_font(objects, id, f);
            let _ = write!(names, "/F{i} {id} 0 R ");
        }
        names
    }
}

/// `f` as Type 3 font object `id`, a stream for each of its characters.
fn write_font(objects: &mut Objects, id: usize, f: &Font) {
    let (mut procs, mut names, mut widths) = (String::new(), String::new(), String::new());
    let mut all: Option<[f32; 4]> = None;
    for (code, &ch) in f.chars.iter().enumerate() {
        let (curves, advance) = font::glyph_curves(f.face, ch);
        let bounds = bounds_of(&curves);
        if let Some(b) = bounds {
            all = Some(all.map_or(b, |a| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]));
        }
        let stream = objects.reserve();
        objects.write_stream(stream, &glyph_stream(&curves, advance, bounds.unwrap_or_default()));
        let _ = write!(procs, "/g{code} {stream} 0 R ");
        let _ = write!(names, "/g{code} ");
        numbers(&mut widths, &[advance]);
    }
    let unicode = objects.reserve();
    objects.write_stream(unicode, &to_unicode(&f.chars));
    let mut bbox = String::new();
    numbers(&mut bbox, &all.unwrap_or_default());
    let unit = 1.0 / f64::from(font::face_em(f.face));
    objects.write(id, format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [{bbox}] /FontMatrix [{unit:.10} 0 0 {unit:.10} 0 0] /CharProcs << {procs}>> \
         /Encoding << /Type /Encoding /Differences [0 {names}] >> /FirstChar 0 /LastChar {} /Widths [{widths}] \
         /Resources << >> /ToUnicode {unicode} 0 R >>", f.chars.len() - 1).as_bytes());
}

/// The points a curve goes through or is drawn towards.
fn points_of(c: &OutlineCurve) -> [Point; 4] {
    match *c {
        OutlineCurve::Line(a, b) => [a, a, b, b],
        OutlineCurve::Quad(a, c, b) => {
            // The same curve as a cubic one, which is all PDF has.
            let toward = |p: Point| Point { x: p.x + (c.x - p.x) * 2.0 / 3.0, y: p.y + (c.y - p.y) * 2.0 / 3.0 };
            [a, toward(a), toward(b), b]
        }
        OutlineCurve::Cubic(a, c, d, b) => [a, c, d, b],
    }
}

/// Left, bottom, right and top of `curves`; `None` for no shape.
fn bounds_of(curves: &[OutlineCurve]) -> Option<[f32; 4]> {
    curves.iter().flat_map(points_of).map(|p| [p.x, p.y, p.x, p.y])
        .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
}

/// A character's content stream: its advance and bounds (`d1`: a shape in
/// the text's colour), then its outline filled.
fn glyph_stream(curves: &[OutlineCurve], advance: f32, bounds: [f32; 4]) -> String {
    let mut out = String::new();
    numbers(&mut out, &[advance, 0.0]);
    numbers(&mut out, &bounds);
    out.push_str("d1\n");
    let mut at = None;
    for c in curves {
        let [a, p, q, b] = points_of(c);
        if at != Some(a) { numbers(&mut out, &[a.x, a.y]); out.push_str("m\n"); }
        if matches!(c, OutlineCurve::Line(..)) {
            numbers(&mut out, &[b.x, b.y]);
            out.push_str("l\n");
        } else {
            numbers(&mut out, &[p.x, p.y, q.x, q.y, b.x, b.y]);
            out.push_str("c\n");
        }
        at = Some(b);
    }
    if !curves.is_empty() { out.push('f'); }
    out
}

/// The CMap giving each code's character.
fn to_unicode(chars: &[char]) -> String {
    let mut out = String::from("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
        /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
        /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<00> <FF>\nendcodespacerange\n");
    // (At most 100 lines a section.)
    for (n, part) in chars.chunks(100).enumerate() {
        let _ = writeln!(out, "{} beginbfchar", part.len());
        for (i, ch) in part.iter().enumerate() {
            let _ = write!(out, "<{:02X}> <", n * 100 + i);
            for unit in ch.encode_utf16(&mut [0; 2]) { let _ = write!(out, "{unit:04X}"); }
            out.push_str(">\n");
        }
        out.push_str("endbfchar\n");
    }
    out.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    out
}

/// A dashed line's lengths and where it starts in them, for the 16-pel
/// `style` (its top bit the first pel).
fn dashes(style: u16) -> (Vec<f32>, f32) {
    let on = |n: u32| style & (0x8000 >> (n % 16)) != 0;
    // Begin where a dash does.
    let Some(start) = (0..16).find(|&n| on(n) && !on(n + 15)) else { return (Vec::new(), 0.0) };
    let mut runs = vec![0.0f32];
    for n in start..start + 16 {
        if n > start && on(n) != on(n - 1) { runs.push(0.0); }
        if let Some(run) = runs.last_mut() { *run += 1.0; }
    }
    (runs, ((16 - start) % 16) as f32)
}

/// `points` of an open line, from one edge of its first pel to the far edge
/// of its last: a dashed line has no ends of its own.
fn to_its_ends(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut out = points.to_vec();
    // `a` half a pel further away from `b`.
    let further = |a: (f32, f32), b: (f32, f32)| {
        let (dx, dy) = (a.0 - b.0, a.1 - b.1);
        let length = dx.hypot(dy);
        if length > 0.0 { (a.0 + dx / length / 2.0, a.1 + dy / length / 2.0) } else { a }
    };
    if let [first, second, ..] = *points { out[0] = further(first, second); }
    if let [.., before, last] = *points && let Some(end) = out.last_mut() { *end = further(last, before); }
    out
}

/// What a page needs beside its content: its pictures' objects.
struct Content {
    out: String,
    pictures: Vec<usize>,
}

impl Content {
    /// The look of the lines that follow, `begun` pels into its first pel.
    fn stroke(&mut self, s: &PageStroke, begun: f32) {
        colour(&mut self.out, s.color, "RG");
        numbers(&mut self.out, &[s.width]);
        // A brush as wide as the line, the pel at either end in full.
        let (runs, phase) = if s.style == SOLID_LINE { (Vec::new(), 0.0) } else { dashes(s.style) };
        let _ = write!(self.out, "w {} J [", if runs.is_empty() { 2 } else { 0 });
        numbers(&mut self.out, &runs);
        let _ = writeln!(self.out, "] {} d", number(if runs.is_empty() { 0.0 } else { phase + begun }));
    }

    fn path(&mut self, figures: &[(Vec<(f32, f32)>, bool)], fill: Option<(u32, FillRule)>, stroke: Option<PageStroke>) {
        // A line whose style shows none of its pels.
        let stroke = stroke.filter(|s| s.style != 0);
        if let Some((color, _)) = fill { colour(&mut self.out, color, "rg"); }
        // A closed figure's start is the middle of a pel, an open one's an edge
        // (`to_its_ends`).
        if let Some(s) = &stroke { self.stroke(s, if figures.iter().any(|(_, closed)| *closed) { 0.5 } else { 0.0 }); }
        let dashed = stroke.is_some_and(|s| s.style != SOLID_LINE);
        for (points, closed) in figures {
            let ends;
            let points = if dashed && fill.is_none() && !closed { ends = to_its_ends(points); &ends } else { points };
            for (i, &(x, y)) in points.iter().enumerate() {
                numbers(&mut self.out, &[x, y]);
                self.out.push_str(if i == 0 { "m\n" } else { "l\n" });
            }
            if *closed { self.out.push_str("h\n"); }
        }
        self.out.push_str(match (fill.map(|(_, rule)| rule), stroke.is_some()) {
            (Some(FillRule::Alternate), false) => "f*\n",
            (Some(FillRule::Winding), false) => "f\n",
            (Some(FillRule::Alternate), true) => "B*\n",
            (Some(FillRule::Winding), true) => "B\n",
            (None, true) => "S\n",
            (None, false) => "n\n",
        });
    }

    /// Characters: as long as they stand on one line, one `TJ` with what
    /// each is moved by; `None` past the document's bound of characters.
    fn text(&mut self, glyphs: &[PlacedGlyph], m: [f32; 4], color: u32, fonts: &mut Fonts) -> Option<()> {
        let det = m[0] * m[3] - m[1] * m[2];
        if det == 0.0 || !det.is_finite() { return Some(()); }
        self.out.push_str("BT\n");
        colour(&mut self.out, color, "rg");
        // The font and size set, and where the text has got to on the page.
        let mut now: Option<(usize, f32, f32, f32)> = None;
        for g in glyphs.iter().filter(|g| g.size > 0.0) {
            let code = fonts.code(g.face, g.ch)?;
            let mut place = true;
            if let Some((font, size, x, y)) = now && font == code.font && size == g.size {
                // The way there along the line and across it.
                let (dx, dy) = (g.x - x, g.y - y);
                let (along, across) = ((m[3] * dx - m[1] * dy) / det, (m[0] * dy - m[2] * dx) / det);
                if across.abs() <= NEAR {
                    if along.abs() > NEAR { let _ = write!(self.out, "{} ", number(-along * 1000.0 / size)); }
                    place = false;
                }
            }
            if place {
                if now.is_some() { self.out.push_str("] TJ\n"); }
                let _ = write!(self.out, "/F{} {} Tf ", code.font, number(g.size));
                numbers(&mut self.out, &[m[0], m[2], m[1], m[3], g.x, g.y]);
                self.out.push_str("Tm [");
            }
            let _ = write!(self.out, "<{:02X}>", code.code);
            let advance = code.advance * g.size;
            now = Some((code.font, g.size, g.x + m[0] * advance, g.y + m[2] * advance));
        }
        self.out.push_str(if now.is_some() { "] TJ\nET\n" } else { "ET\n" });
        Some(())
    }

    fn item(&mut self, item: &PageItem, objects: &mut Objects, fonts: &mut Fonts) -> Option<()> {
        if !item.clip.is_empty() {
            self.out.push_str("q\n");
            for r in &item.clip {
                numbers(&mut self.out, &[r.x0 as f32, r.y0 as f32, (r.x1 - r.x0) as f32, (r.y1 - r.y0) as f32]);
                self.out.push_str("re\n");
            }
            self.out.push_str("W n\n");
        }
        match &item.drawing {
            PageDrawing::Rect { x, y, w, h, color } => {
                colour(&mut self.out, *color, "rg");
                numbers(&mut self.out, &[*x, *y, *w, *h]);
                self.out.push_str("re f\n");
            }
            PageDrawing::Path { figures, fill, stroke } => self.path(figures, *fill, *stroke),
            PageDrawing::Text { glyphs, matrix, color } => self.text(glyphs, *matrix, *color, fonts)?,
            PageDrawing::Picture { x, y, w, h, zlib_rgb } => {
                let id = objects.reserve();
                objects.write_zlib(id, &format!("/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 "), zlib_rgb);
                let _ = writeln!(self.out, "q {w} 0 0 {h} {x} {y} cm /Im{} Do Q", self.pictures.len());
                self.pictures.push(id);
            }
        }
        if !item.clip.is_empty() { self.out.push_str("Q\n"); }
        Some(())
    }
}

/// The PDF file of `pages`, titled `title`, at `dpi` pels an inch; `None`
/// when its text has more different characters than a document holds.
pub fn document(title: &str, pages: &[Page], dpi: u32) -> Option<Vec<u8>> {
    let point = 72.0 / dpi.max(1) as f32;
    let mut objects = Objects::new();
    let mut fonts = Fonts::default();
    let (catalog, tree, info, font_names) = (objects.reserve(), objects.reserve(), objects.reserve(), objects.reserve());
    objects.write(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>").as_bytes());
    objects.write(info, format!("<< /Title {} /Producer (Warpine) >>", text_string(title)).as_bytes());
    let mut kids = String::new();
    for p in pages {
        let (page, stream) = (objects.reserve(), objects.reserve());
        // From here on a unit is a pel. Lines meet as the pel brush's do:
        // square corners, and no spike at a sharper one.
        let mut content = Content { out: format!("{0} 0 0 {0} 0 0 cm {MITER_LIMIT} M\n", number(point)), pictures: Vec::new() };
        for item in &p.items { content.item(item, &mut objects, &mut fonts)?; }
        objects.write_stream(stream, &content.out);
        let mut pictures = String::new();
        for (i, id) in content.pictures.iter().enumerate() { let _ = write!(pictures, "/Im{i} {id} 0 R "); }
        objects.write(page, format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 {:.2} {:.2}] /Contents {stream} 0 R \
             /Resources << /Font {font_names} 0 R /XObject << {pictures}>> >> >>",
            p.width as f32 * point, p.height as f32 * point).as_bytes());
        let _ = write!(kids, "{page} 0 R ");
    }
    let names = fonts.write(&mut objects);
    objects.write(font_names, format!("<< {names}>>").as_bytes());
    objects.write(tree, format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.trim_end(), pages.len()).as_bytes());
    Some(objects.finish(catalog, info))
}

#[cfg(test)]
#[path = "../../tests/integration/pdf_reader.rs"]
mod pdf_reader;

#[cfg(test)]
mod tests {
    use super::*;
    use super::pdf_reader::{read, PdfPage};
    use crate::gui::font::{CjkRegion, FontFamily, FontSpec};
    use crate::gui::region::{RRect, Region};
    use crate::gui::surface::{AreaFill, DrawOp, Mix, Pattern, Stroke, Surface};

    const FONT: FontSpec = FontSpec { family: FontFamily::Sans, bold: false, italic: false, px: 16, cjk: CjkRegion::Japanese };
    const RED: u32 = 0x00FF_0000;

    /// A white page of 200 × 100 pels that `draw` drew on.
    fn page(draw: impl FnOnce(&mut Surface)) -> Page {
        let mut s = Surface::new(200, 100);
        s.record_page();
        s.draw(DrawOp::Box { x1: 0, y1: 0, x2: 199, y2: 99, color: 0x00FF_FFFF, fill: true, mix: Mix::Overpaint });
        draw(&mut s);
        Page { width: 200, height: 100, items: s.take_page() }
    }

    /// What a reader finds on it.
    fn read_page(draw: impl FnOnce(&mut Surface)) -> PdfPage {
        let file = document("x", &[page(draw)], 96).expect("a document");
        read(&file).1.pop().expect("a page")
    }

    fn text(x: i32, y: i32, text: &str, mix: Mix) -> DrawOp {
        DrawOp::TextFont { x, y, text: text.to_string(), color: RED, font: FONT, mix }
    }

    fn fill(color: u32) -> AreaFill { AreaFill { pattern: Pattern::solid(color), mix: Mix::Overpaint, back_mix: None } }

    #[test]
    fn text_is_read_back_where_it_was_drawn() {
        let line = "Price: 12 € (net) — 價格 値段";
        let p = read_page(|s| {
            s.draw(text(10, 50, line, Mix::Overpaint));
            s.draw(DrawOp::Text { x: 5, y: 20, text: "OK".into(), color: 0, cjk: CjkRegion::Japanese });
        });
        assert_eq!(p.text(), format!("{line}\nOK"));
        assert_eq!(p.size, (150.0, 75.0), "points");
        assert!(p.pictures.is_empty(), "no pels");
        // Each character stands where the screen has it (at whole pels, its
        // stems being snapped), to a tenth of a pel after the whole line.
        assert!(font::snaps_stems(FONT));
        let mut pen = 0.0f32;
        for (shown, ch) in p.shown.iter().zip(line.chars()) {
            assert!((shown.x - (10.0 + pen.round())).abs() < 0.1 && shown.y == 50.0, "{ch}: {shown:?}, not {pen}");
            pen += font::char_advance(ch, FONT);
        }
        assert!(p.content.contains("1 0 0 rg"), "red");
        assert_eq!(p.shown.last().unwrap().y, (20 + font::metrics(FontSpec::system()).descent) as f32, "a control's text stands on its line");
    }

    /// Characters placed one by one, and turned: a run going up the page.
    #[test]
    fn placed_and_turned_characters_are_read_back() {
        let run = |glyphs: &[(char, i32, i32)], matrix| DrawOp::GlyphRun { glyphs: glyphs.to_vec(), color: 0, font: FONT, mix: Mix::Overpaint, matrix };
        let p = read_page(|s| {
            s.draw(run(&[('A', 10, 10), ('B', 40, 10), ('C', 70, 14)], [1.0, 0.0, 0.0, 1.0]));
            s.draw(run(&[('u', 150, 20), ('p', 150, 40)], [0.0, -1.0, 1.0, 0.0]));
        });
        let places: Vec<(char, f32, f32)> = p.shown.iter().map(|s| (s.ch, s.x.round(), s.y.round())).collect();
        assert_eq!(places, [('A', 10., 10.), ('B', 40., 10.), ('C', 70., 14.), ('u', 150., 20.), ('p', 150., 40.)]);
        assert!(p.content.contains("0 1 -1 0 150 20 Tm"), "a quarter turn left:\n{}", p.content);
    }

    #[test]
    fn lines_boxes_and_figures_are_paths() {
        let p = read_page(|s| {
            s.draw(DrawOp::Box { x1: 9, y1: 5, x2: 3, y2: 8, color: RED, fill: true, mix: Mix::Overpaint });
            s.draw(DrawOp::Box { x1: 20, y1: 5, x2: 30, y2: 8, color: 0, fill: false, mix: Mix::Overpaint });
            s.draw(DrawOp::Line { x1: 0, y1: 20, x2: 50, y2: 20, color: 0, mix: Mix::Overpaint, style: SOLID_LINE });
            s.draw(DrawOp::Pel { x: 60, y: 61, color: 0, mix: Mix::Overpaint });
            let square = vec![(40, 40), (60, 40), (60, 60), (40, 60)];
            s.draw(DrawOp::Shape { points: square.clone(), closed: true, fill: Some(fill(RED)),
                                   stroke: Some(Stroke { color: 0x0000_00FF, mix: Mix::Overpaint, style: SOLID_LINE, width: 4 }) });
            s.draw(DrawOp::Figures { figures: vec![(square, true)], rule: Some(FillRule::Winding), boundary: 0, fill: Some(fill(RED)), stroke: None });
        });
        let has = |what: &str| assert!(p.content.contains(what), "{what:?} in\n{}", p.content);
        has("1 0 0 rg\n3 5 7 4 re f\n");
        has("20.5 5.5 m\n30.5 5.5 l\n30.5 8.5 l\n20.5 8.5 l\nh\nS\n");
        has("1 w 2 J [] 0 d\n0.5 20.5 m\n50.5 20.5 l\nS\n");
        has("60 61 1 1 re f\n");
        // A brush 4 pels wide reaches one pel further up and right.
        has("1 0 0 rg\n40.5 40.5 m\n60.5 40.5 l\n60.5 60.5 l\n40.5 60.5 l\nh\nf*\n");
        has("0 0 1 RG\n4 w 2 J [] 0 d\n41 41 m\n61 41 l\n61 61 l\n41 61 l\nh\nS\n");
        has("cm 1.42 M\n");
        has("1 0 0 rg\n40 41 m\n60 41 l\n60 61 l\n40 61 l\nh\nf\n");
        assert!(p.pictures.is_empty());
    }

    /// A curve keeps the points it had before they were rounded to pels.
    #[test]
    fn arcs_use_their_exact_points() {
        let shape = DrawOp::Shape { points: vec![(10, 10), (20, 12)], closed: false, fill: None,
                                    stroke: Some(Stroke { color: 0, mix: Mix::Overpaint, style: SOLID_LINE, width: 1 }) };
        let p = read_page(|s| s.draw(DrawOp::Fine { shape: Box::new(shape), points: vec![vec![(10.25, 10.0), (19.75, 12.125)]] }));
        assert!(p.content.contains("10.75 10.5 m\n20.25 12.625 l\nS\n"), "{}", p.content);
    }

    #[test]
    fn line_styles_are_dashes() {
        // 12 on, 4 off, from the first pel on.
        assert_eq!(dashes(0xFFF0), (vec![12.0, 4.0], 0.0));
        // Two pels off first: the dash before them has 14 pels behind it.
        assert_eq!(dashes(0x3FFF), (vec![14.0, 2.0], 14.0));
        assert_eq!(dashes(0xF0F0), (vec![4.0; 4], 0.0));
        assert_eq!(dashes(SOLID_LINE), (Vec::new(), 0.0));
        let line = |style| read_page(|s| s.draw(DrawOp::Line { x1: 0, y1: 5, x2: 40, y2: 5, color: 0, mix: Mix::Overpaint, style })).content;
        assert!(line(0xFFF0).contains("1 w 0 J [12 4 ] 0 d\n0 5.5 m\n41 5.5 l\n"), "all 41 pels: {}", line(0xFFF0));
        let square = DrawOp::Shape { points: vec![(5, 5), (25, 5), (25, 25)], closed: true, fill: None,
                                     stroke: Some(Stroke { color: 0, mix: Mix::Overpaint, style: 0xFFF0, width: 1 }) };
        assert!(read_page(|s| s.draw(square)).content.contains("[12 4 ] 0.5 d\n5.5 5.5 m\n"), "from the middle of its first pel");
        assert!(!line(0).contains("S\n"), "a line of no pels");
    }

    /// What PDF cannot say is a picture of the pels as they are after it,
    /// between what came before and after.
    #[test]
    fn a_mix_becomes_a_picture_of_its_pels() {
        let p = read_page(|s| {
            s.draw(text(10, 50, "under", Mix::Overpaint));
            s.draw(DrawOp::Box { x1: 0, y1: 0, x2: 9, y2: 9, color: RED, fill: true, mix: Mix::Overpaint });
            s.draw(DrawOp::Box { x1: 5, y1: 0, x2: 14, y2: 9, color: RED, fill: true, mix: Mix::Xor });
            s.draw(text(10, 30, "over", Mix::Overpaint));
        });
        assert_eq!(p.text(), "under\nover");
        let (w, h, rgb) = &p.pictures[0];
        assert_eq!((p.pictures.len(), *w, *h, rgb.len()), (1, 10, 10, 300));
        assert_eq!((&rgb[..3], &rgb[27..30]), (&[0, 0, 0][..], &[0, 255, 255][..]), "red on red, red on white");
        let at = |what: &str| p.content.find(what).unwrap_or_else(|| panic!("{what:?} in\n{}", p.content));
        assert!(at("0 0 10 10 re f") < at("q 10 0 0 10 5 0 cm /Im0 Do Q") && at("/Im0 Do") < p.content.rfind("BT").unwrap());
        // Pels of one colour need no picture, and pieces side by side are one.
        let p = read_page(|s| for x in 0..4 {
            s.draw(DrawOp::Pels { x: 10 * x, y: 50, w: 10, h: 10, pels: vec![RED; 100] });
        });
        assert!(p.pictures.is_empty() && p.content.contains("1 0 0 rg\n0 50 40 10 re f\n"), "{}", p.content);
        // A mix that leaves everything alone is nothing.
        assert_eq!(read_page(|s| s.draw(text(0, 0, "no", Mix::LeaveAlone))).content.lines().count(), 1);
    }

    /// A clip region clips the item; what a fine one clips is a picture.
    #[test]
    fn a_clip_is_the_items() {
        let clip = Region::from_rects(&[RRect::new(0, 40, 30, 70), RRect::new(60, 40, 70, 70)]).unwrap();
        let p = read_page(|s| {
            s.draw_clipped(text(10, 50, "clipped text", Mix::Overpaint), Some(&clip));
            s.draw(text(10, 20, "free", Mix::Overpaint));
        });
        assert_eq!(p.text(), "clipped text\nfree");
        assert!(p.content.contains("q\n0 40 30 30 re\n60 40 10 30 re\nW n\nBT\n"), "{}", p.content);
        assert_eq!((p.content.matches("W n").count(), p.content.matches("Q\n").count()), (1, 1));
        let holes: Vec<RRect> = (0..40).flat_map(|y| [RRect::new(0, 2 * y, 50, 2 * y + 1), RRect::new(60, 2 * y, 90, 2 * y + 1)]).collect();
        let p = read_page(|s| s.draw_clipped(text(10, 50, "finely", Mix::Overpaint), Some(&Region::from_rects(&holes).unwrap())));
        assert_eq!((p.text().as_str(), p.pictures.len()), ("", 1));
    }

    #[test]
    fn a_page_painted_over_starts_again() {
        let blue = |s: &mut Surface| s.draw(DrawOp::Box { x1: -5, y1: 0, x2: 500, y2: 99, color: 0xFF, fill: true, mix: Mix::Overpaint });
        let p = read_page(|s| { s.draw(text(10, 50, "gone", Mix::Overpaint)); blue(s); s.draw(text(10, 50, "there", Mix::Overpaint)); });
        assert_eq!(p.text(), "there");
        assert!(p.content.contains("0 0 1 rg\n0 0 200 100 re f\n"));
    }

    /// Past its bound a page goes on as pels, with what it had.
    #[test]
    fn a_page_of_too_many_items_goes_on_as_a_picture() {
        let mut s = Surface::new(200, 100);
        s.record_page();
        s.draw(text(10, 80, "first", Mix::Overpaint));
        for i in 0..200_000 { s.draw(DrawOp::Pel { x: i * 7 % 200, y: (i / 200) % 50, color: 0, mix: Mix::Overpaint }); }
        s.draw(text(10, 60, "last", Mix::Overpaint));
        assert!(s.page_bytes() < 9 << 20, "{}", s.page_bytes());
        let page = Page { width: 200, height: 100, items: s.take_page() };
        let p = read(&document("x", &[page], 96).unwrap()).1.pop().unwrap();
        assert_eq!((p.text().as_str(), p.pictures.len()), ("first", 1));
        assert!(p.pictures[0].2.contains(&255), "the last text's paper");
    }

    /// Characters no outline face has are GNU Unifont's, as shapes.
    #[test]
    fn bitmap_characters_are_shapes_with_their_text() {
        let ch = ('\u{0370}'..'\u{3000}').find(|&ch| font::glyph_face(ch, FONT).0 == GlyphFace::Bitmap && !font::glyph_curves(GlyphFace::Bitmap, ch).0.is_empty())
            .expect("a character only Unifont has");
        let (curves, advance) = font::glyph_curves(GlyphFace::Bitmap, ch);
        assert!(!curves.is_empty() && advance >= 8.0);
        let [left, bottom, right, top] = bounds_of(&curves).unwrap();
        assert!(left >= 0.0 && right <= advance && bottom >= -2.0 && top <= 14.0);
        assert_eq!(read_page(|s| s.draw(text(3, 50, &format!("a{ch}b"), Mix::Overpaint))).text(), format!("a{ch}b"));
    }

    /// More characters than one font holds, and the document's bound.
    #[test]
    fn many_characters_take_more_fonts() {
        let all: String = ('\u{4E00}'..'\u{4F40}').collect();
        let p = page(|s| for (i, line) in all.chars().collect::<Vec<_>>().chunks(20).enumerate() {
            s.draw(text(0, i as i32 * 6, &line.iter().collect::<String>(), Mix::Overpaint));
        });
        let file = document("Größe: 價格", &[p], 96).unwrap();
        let (title, pages) = read(&file);
        assert_eq!(pages[0].text().replace('\n', ""), all);
        assert!(file.windows(3).any(|w| w == b"/F1"), "a second font");
        assert_eq!(title, "<FEFF0047007200F600DF0065003A002050F9683C>");
        let mut fonts = Fonts::default();
        for i in 0..MAX_GLYPHS as u32 { fonts.codes.insert((GlyphFace::Bitmap, char::from_u32(0x1_0000 + i).unwrap()), Code { font: 0, code: 0, advance: 0.0 }); }
        assert!(fonts.code(GlyphFace::Bitmap, 'a').is_none());
        assert!(fonts.code(GlyphFace::Bitmap, '\u{1_0000}').is_some(), "one it has");
    }

    #[test]
    fn titles_are_strings() {
        assert_eq!(text_string("A (b) \\ c"), "(A \\(b\\) \\\\ c)");
        assert_eq!(text_string("é"), "<FEFF00E9>");
        assert_eq!([0.0, -0.0001, 1.5, -2.25, 1e9, f32::NAN, 0.1234].map(number), ["0", "0", "1.5", "-2.25", "1000000000", "0", "0.123"]);
        assert_eq!(read(&document("(x)", &[], 96).unwrap()).0, "(\\(x\\))");
    }
}
