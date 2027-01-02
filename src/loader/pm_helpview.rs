// SPDX-License-Identifier: GPL-3.0-or-later

//! The help viewer (ADR-0146 phase 2): the child of a help window that
//! shows a formatted panel. Warpine's own window class (`WC_HELPVIEW`), not a
//! PM control (not in `<pmwin.h>`): programs never make one. Its name
//! starts with `WC_` so that dialogs paint, hit-test and focus it as they
//! do their controls.
//!
//! A panel's lines (`ipf_file::panel_lines`: margins in character cells,
//! spans of text in a style, maybe a link) are laid out to the viewer's
//! width: words wrap at the right edge and continue at the line's margin;
//! a monospaced line (`:xmp.`, `:lines.`) is not wrapped, but cut. Italic
//! and bold spans use the system face's italic and bold forms, monospaced
//! ones IBM Plex Mono, underscored ones and links are underlined, and links
//! are drawn in their own colour.
//!
//! A click on a link, or Enter on the selected one (Tab and Shift+Tab move
//! between links), follows it: a panel or a footnote of the same library
//! shows in the viewer, the panel shown before is kept, and Backspace (or
//! Esc, which the help window takes as `DID_CANCEL`) goes back to it; an application message (`reftype=inform`)
//! sends `HM_INFORM` with its number to the help instance's active window
//! (PM Reference, `HM_INFORM`); a program link (`reftype=launch`) starts
//! its program (`WinStartApp`'s host part, with the data as parameters).
//! Panels of other libraries are not followed (`doc/TODOs.md`).
//!
//! Up / Down scroll a row, Page Up / Page Down a page, Home / End to the
//! top and bottom; the wheel's `WM_VSCROLL` scrolls rows.
//!
//! `:color.`'s colours (PM's `CLR_*` indices, as wipfc writes them) are
//! drawn in the default colour table's colours: a foreground over a link's
//! or the text's colour, a background filled behind the run.
//!
//! Unverified (Warpine's own, ADR-0146 addendum): the link colour, the
//! keys, the margin cell's width (the system face's `0`), and the history.

use std::collections::HashMap;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::ipf_file::{Align, Line, Link, COLOR_BLACK, ART_CENTER, ART_FIT, ART_RIGHT, ART_RUNIN, STYLE_BOLD, STYLE_ITALIC, STYLE_MONO, STYLE_UNDERLINE};
use super::pm_types::default_color;
use super::ApiResult;
use crate::gui::font::{self, FontFamily, FontSpec};

/// The viewer's window class.
pub const HELP_VIEW_CLASS: &str = "WC_HELPVIEW";
/// Space between the viewer's edge and its text (pels).
pub const HELP_VIEW_PAD: i32 = 4;
/// Colours: the page, text, links, the selected link's box.
const PAGE_COLOR: u32 = 0x00FF_FFFF;
const TEXT_COLOR: u32 = 0x0000_0000;
const LINK_COLOR: u32 = 0x0000_0080;
const FOCUS_COLOR: u32 = 0x0080_8080;
/// How far below a row's top its underline lies.
const UNDERLINE_GAP: i32 = 2;
/// The most panels kept to go back to.
pub const MAX_HISTORY: usize = 64;

/// One piece of a laid-out row: text in one style at `x` (pels from the
/// text's left edge), maybe a link (an index into the view's links).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub x: i32,
    pub w: i32,
    pub text: String,
    pub style: u8,
    pub link: Option<usize>,
    /// `:color.`'s colour indices (0: the default).
    pub fg: u8,
    pub bg: u8,
    /// `:font.`'s font table index (0: the default).
    pub font: u8,
}

/// One row of the laid-out panel. A row is as tall as its tallest face
/// (at least the system font's line), and its runs share one baseline,
/// `descent` above its bottom; both 0 until [`HelpView::relayout`] measures
/// them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row {
    pub runs: Vec<Run>,
    pub h: i32,
    pub descent: i32,
    /// A bitmap shown as the row (`:artwork.`), with its line's margin in pels.
    pub image: Option<(super::ipf_file::ImageRef, i32)>,
    /// A hypergraphic bitmap's links: each hot spot (in the bitmap's pels
    /// from its lower-left corner; `None` the whole bitmap) and its index
    /// in the view's links.
    pub areas: Vec<(Option<super::ipf_file::HotSpot>, usize)>,
    /// A run-in picture (`:artwork runin.`): it takes no height of its
    /// own, the text after it running beside it.
    pub beside: bool,
}

/// Where a picture of `bw` × `bh` pels lies in a text area `width` wide
/// whose view is `avail` high (0: not known): its left edge from the text's
/// left, width and height. `ART_FIT` scales it, keeping its proportions,
/// to fill the text's width without being taller than the view (Warpine's
/// reading of "scaled to the window"); it is then centred, else placed by
/// its alignment (left after the line's `margin`, centred, or right).
pub fn image_box(flags: u8, margin: i32, (bw, bh): (i32, i32), width: i32, avail: i32) -> (i32, i32, i32) {
    let (w, h) = if flags & ART_FIT != 0 && bw > 0 && bh > 0 && width > 0 {
        // The larger scale that fits both ways, in 1/1024ths.
        let by_w = (width as i64 * 1024) / bw as i64;
        let by_h = if avail > 2 * IMAGE_GAP { ((avail - 2 * IMAGE_GAP) as i64 * 1024) / bh as i64 } else { by_w };
        let scale = by_w.min(by_h).max(1);
        (((bw as i64 * scale) / 1024).clamp(1, MAX_FIT_SIDE) as i32, ((bh as i64 * scale) / 1024).clamp(1, MAX_FIT_SIDE) as i32)
    } else {
        (bw, bh)
    };
    let x = if flags & (ART_CENTER | ART_FIT) != 0 { (width - w) / 2 }
        else if flags & ART_RIGHT != 0 { width - w } else { margin };
    (x.max(0), w, h)
}

/// A selected picture link's dotted outline (Warpine's own look).
const SELECTED_OUTLINE_COLOR: u32 = 0x0000_0000;
const SELECTED_OUTLINE_DOTS: u16 = 0xAAAA;

/// The largest side a fitted picture is scaled to.
const MAX_FIT_SIDE: i64 = 4096;

/// A run's text colour: its `:color fc=`, else a link's or the text's.
pub fn run_color(run: &Run) -> u32 {
    match run.fg {
        0 if run.link.is_some() => LINK_COLOR,
        0 => TEXT_COLOR,
        fg => span_color(fg),
    }
}

/// A span's colour index as a colour.
fn span_color(index: u8) -> u32 {
    if index == COLOR_BLACK { TEXT_COLOR } else { default_color(index.into()) }
}

/// The face a span's style is drawn in.
pub fn style_font(style: u8) -> FontSpec {
    FontSpec {
        family: if style & STYLE_MONO != 0 { FontFamily::Mono } else { FontFamily::Sans },
        bold: style & STYLE_BOLD != 0,
        italic: style & STYLE_ITALIC != 0,
        ..FontSpec::system()
    }
}

/// The face of a run: its `:font.` (from the page's `fonts`, index 0 the
/// default) with its style's bold and italic, else its style's face.
pub fn run_font(style: u8, font: u8, fonts: &[FontSpec]) -> FontSpec {
    match fonts.get(font as usize).filter(|_| font != 0) {
        Some(f) => FontSpec { bold: f.bold || style & STYLE_BOLD != 0, italic: f.italic || style & STYLE_ITALIC != 0, ..*f },
        None => style_font(style),
    }
}

/// A help library's font table as faces (index 0, the default, is the
/// system font): `:font size=` gives points, drawn at 96 dpi.
pub fn library_fonts(fonts: &[super::ipf_file::IpfFont], codepage: u32) -> Vec<FontSpec> {
    fonts.iter().map(|f| {
        let face = super::codepage::cp_decode(&f.face, codepage);
        FontSpec::from_facename(&face, false, false, points_to_px(f.height))
    }).collect()
}

/// A font size in points as pels at 96 dpi.
pub fn points_to_px(points: u16) -> u32 { (u32::from(points) * POINTS_TO_PX_NUM).div_ceil(POINTS_TO_PX_DEN) }

/// Pels per point at 96 dpi: 4 / 3.
const POINTS_TO_PX_NUM: u32 = 4;
const POINTS_TO_PX_DEN: u32 = 3;

/// The width of one margin cell: the system face's digit zero.
pub fn cell_width() -> i32 {
    font::text_width("0", FontSpec::system()).max(1)
}

/// The height of a row.
pub fn row_height() -> i32 {
    font::metrics(FontSpec::system()).line_height
}

/// Lay `lines` out to `width` pels: rows of runs, and the links they name
/// (each span with a link gets its own index, kept across the rows it
/// wraps over). `decode` turns a span's bytes into text, `measure` gives
/// text's width in a style.
#[cfg(test)]
pub fn layout(lines: &[Line], width: i32, cell: i32, decode: &dyn Fn(&[u8]) -> String,
              measure: &dyn Fn(&str, u8, u8) -> i32) -> (Vec<Row>, Vec<Link>) {
    layout_with(lines, width, cell, decode, measure, &|_| None)
}

/// [`layout`] with run-in pictures: `runin` gives a run-in picture's size
/// (`None` for any other). Such a picture is a row of no height, and the
/// rows after it start past its right edge until they have covered its
/// height (each counted as a row of the system font; Warpine's own),
/// empty rows filling what text does not before the next picture or the
/// page's end.
pub fn layout_with(lines: &[Line], width: i32, cell: i32, decode: &dyn Fn(&[u8]) -> String,
                   measure: &dyn Fn(&str, u8, u8) -> i32,
                   runin: &dyn Fn(super::ipf_file::ImageRef) -> Option<(i32, i32)>) -> (Vec<Row>, Vec<Link>) {
    let mut rows = Vec::new();
    let mut links = Vec::new();
    // A run-in picture's indent and the height it still needs covered.
    let mut float: Option<(i32, i32)> = None;
    let row_step = row_height();
    let push = |rows: &mut Vec<Row>, row: Row, float: &mut Option<(i32, i32)>| {
        rows.push(row);
        if let Some((_, left)) = float {
            *left -= row_step;
            if *left <= 0 { *float = None; }
        }
    };
    let fill_float = |rows: &mut Vec<Row>, float: &mut Option<(i32, i32)>| {
        while let Some((indent, left)) = *float {
            rows.push(Row::default());
            let left = left - row_step;
            *float = (left > 0).then_some((indent, left));
        }
    };
    for line in lines {
        // The place of a text that is not there.
        if line.ddf.is_some() { continue; }
        let mut base = line.indent as i32 * cell;
        if let Some(image) = line.image {
            fill_float(&mut rows, &mut float);
            let margin = base;
            let areas = line.art_links.iter().map(|a| {
                links.push(a.link.clone());
                (a.area, links.len() - 1)
            }).collect();
            let size = runin(image);
            rows.push(Row { image: Some((image, margin)), areas, beside: size.is_some(), ..Row::default() });
            if let Some((w, h)) = size {
                float = Some((margin + w + IMAGE_GAP, h + 2 * IMAGE_GAP));
            }
            continue;
        }
        let margin_now = |float: &Option<(i32, i32)>, base: i32| float.map_or(base, |(indent, _)| indent.max(base));
        // A row that ends at `end`, where its line stands.
        let stands = |mut row: Row, end: i32| {
            let free = (width - end).max(0);
            let by = match line.align { Align::Left => 0, Align::Center => free / 2, Align::Right => free };
            for r in &mut row.runs { r.x += by; }
            row
        };
        let mut margin = margin_now(&float, base);
        let mono = !line.spans.is_empty() && line.spans.iter().all(|s| s.style & STYLE_MONO != 0);
        let mut row = Row::default();
        let mut x = margin;
        for span in &line.spans {
            let link = span.link.clone().map(|l| {
                links.push(l);
                links.len() - 1
            });
            if span.is_tabbed {
                // After a longer term, one cell on.
                base = i32::from(line.tab) * cell;
                x = if row.runs.is_empty() { margin_now(&float, base) } else { (x + cell).max(base) };
            }
            let text = decode(&span.text);
            // Words with the spaces after them; a monospaced line is one piece.
            let pieces: Vec<&str> = if mono { vec![text.as_str()] } else { text.split_inclusive(' ').collect() };
            for piece in pieces {
                let word = piece.trim_end_matches(' ');
                let w = measure(piece, span.style, span.font);
                let word_w = measure(word, span.style, span.font);
                if !mono && !row.runs.is_empty() && x + word_w > width {
                    push(&mut rows, finish_row(stands(std::mem::take(&mut row), x), measure), &mut float);
                    margin = margin_now(&float, base);
                    x = margin;
                    if word.is_empty() { continue; }
                }
                if !mono && x == margin && word.is_empty() { continue; }
                match row.runs.last_mut() {
                    Some(r) if r.style == span.style && r.link == link && r.fg == span.fg && r.bg == span.bg
                        && r.font == span.font && r.x + r.w == x => {
                        r.text.push_str(piece);
                        r.w += w;
                    }
                    _ => row.runs.push(Run { x, w, text: piece.to_string(), style: span.style, link, fg: span.fg,
                                             bg: span.bg, font: span.font }),
                }
                x += w;
            }
        }
        push(&mut rows, finish_row(stands(row, x), measure), &mut float);
    }
    fill_float(&mut rows, &mut float);
    (rows, links)
}

/// `row` without the spaces at its end (not drawn, nor underlined).
fn finish_row(mut row: Row, measure: &dyn Fn(&str, u8, u8) -> i32) -> Row {
    while let Some(r) = row.runs.last_mut() {
        let kept = r.text.trim_end_matches(' ');
        if kept.is_empty() {
            row.runs.pop();
            continue;
        }
        if kept.len() != r.text.len() {
            r.text.truncate(kept.len());
            r.w = measure(&r.text, r.style, r.font);
        }
        break;
    }
    row
}

/// What a viewer shows: a panel of a library and where it is scrolled.
#[derive(Debug, Clone, Default)]
pub struct ViewPage {
    pub title: Vec<u8>,
    pub lines: Vec<Line>,
    pub codepage: u32,
    /// The library the panel came from (its links name its panels); `None`
    /// for a page Warpine made (none: the contents and index name theirs).
    pub library: Option<String>,
    /// The first row shown.
    pub top: usize,
    /// The library's fonts (`library_fonts`), by `:font.` index.
    pub fonts: Vec<FontSpec>,
    /// The bitmaps its lines show, by file offset (`page_images`).
    pub images: PageImages,
    /// Which panel or list it is.
    pub shows: Shows,
    /// What the panel's heading says of its window.
    pub window: super::ipf_file::PanelWindow,
    /// The push buttons its control area has (`help_controls.rs`).
    pub controls: Vec<super::help_controls::Control>,
    /// The texts of the program's among its lines (`help_page.rs`).
    pub ddf: Option<std::sync::Arc<super::help_page::DdfPage>>,
}

/// A page's bitmaps, by the offset its lines name them by.
pub type PageImages = Vec<(u32, std::sync::Arc<super::ipf_bitmap::HelpBitmap>)>;

/// What a page is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Shows {
    /// The search's results.
    #[default]
    Results,
    /// The library's contents, or its index.
    Contents,
    Index,
    /// A panel, by its place in the library's contents and its number
    /// (`res=`), when it has one.
    Panel { toc: u16, number: Option<u16> },
}

impl Shows {
    /// Panel `toc` of help library `data`.
    pub(super) fn panel(data: &[u8], header: &super::ipf_file::IpfHeader, toc: u16) -> Shows {
        let numbers = super::ipf_file::parse_panel_numbers(data, header).unwrap_or_default();
        Shows::Panel { toc, number: numbers.into_iter().find(|&(_, t)| t == toc).map(|(n, _)| n) }
    }

    pub(super) fn toc(self) -> Option<u16> {
        match self { Shows::Panel { toc, .. } => Some(toc), _ => None }
    }
}

/// The bitmaps `lines` show, decoded from help file `data` (one each; one
/// that cannot be read, or past [`MAX_PAGE_PELS`], is left out, its row
/// then empty).
pub fn page_images(data: &[u8], lines: &[Line]) -> Vec<(u32, std::sync::Arc<super::ipf_bitmap::HelpBitmap>)> {
    let mut out: Vec<(u32, std::sync::Arc<super::ipf_bitmap::HelpBitmap>)> = Vec::new();
    let mut pels = 0u64;
    for image in lines.iter().filter_map(|l| l.image) {
        if out.iter().any(|(o, _)| *o == image.offset) || out.len() >= MAX_PAGE_IMAGES { continue; }
        // Its size is checked before it is decoded.
        let Some((w, h)) = super::ipf_bitmap::bitmap_size(data, image.offset as usize) else { continue };
        let size = u64::from(w) * u64::from(h);
        if pels + size > MAX_PAGE_PELS { continue; }
        if let Ok(b) = super::ipf_bitmap::read_bitmap(data, image.offset as usize) {
            pels += size;
            out.push((image.offset, std::sync::Arc::new(b)));
        }
    }
    out
}

/// The most bitmaps decoded for one page (Warpine's own bound).
pub const MAX_PAGE_IMAGES: usize = 64;
/// The most pels of one page's bitmaps together: one picture of the
/// largest size (`ipf_bitmap::MAX_SIDE` squared), 64 MB (code review
/// 2026-12-08: 64 such pictures took about 4 GB; Warpine's own bound).
pub const MAX_PAGE_PELS: u64 = 1 << 24;
/// The most pels of bitmaps a viewer keeps with the pages to go back to;
/// older pages beyond it let theirs go and show their text alone.
pub const MAX_HISTORY_PELS: u64 = 2 * MAX_PAGE_PELS;

/// The pels of `images`.
pub fn image_pels(images: &[(u32, std::sync::Arc<super::ipf_bitmap::HelpBitmap>)]) -> u64 {
    images.iter().map(|(_, b)| picture_pels(b)).sum()
}

/// A picture's pels.
pub fn picture_pels(b: &super::ipf_bitmap::HelpBitmap) -> u64 { u64::from(b.width) * u64::from(b.height) }
/// Pels above and below a bitmap's row.
const IMAGE_GAP: i32 = 4;

/// A viewer's state.
#[derive(Debug, Clone, Default)]
pub struct HelpView {
    /// The help instance it belongs to.
    pub instance: u32,
    pub page: ViewPage,
    /// Pages to go back to, newest last.
    pub history: Vec<ViewPage>,
    /// The selected link (Tab), by index.
    pub selected: Option<usize>,
    /// The layout of the last paint, for hit tests: rows, links, and the
    /// width it was made for.
    pub rows: Vec<Row>,
    pub links: Vec<Link>,
    pub width: i32,
    /// Where each row starts, in pels from the page's top (one more entry
    /// than rows: the last is the page's height).
    pub tops: Vec<i32>,
    /// The height the text area had at the last paint or message (0: not
    /// known yet), for scrolling by pels.
    pub avail: i32,
    /// The `avail` the layout was made for (fitted pictures follow it).
    pub laid_avail: i32,
    /// Its window's menu bar is the program's.
    pub has_own_bar: bool,
    /// The push buttons its control area shows: window and `res=`.
    pub buttons: Vec<(u32, u16)>,
    /// What the program is still to be asked about the page
    /// (`help_ask.rs`), and which showing of a page that is.
    pub asks: std::collections::VecDeque<super::help_ask::Ask>,
    /// A question was sent and not answered yet.
    pub asking: Option<super::help_ask::Ask>,
    /// The thread that asks it.
    pub asking_thread: u32,
    pub showing: u32,
}

impl HelpView {
    /// Show `page`, keeping the page shown now to go back to when `keep`.
    pub fn show(&mut self, page: ViewPage, keep: bool) {
        let old = std::mem::replace(&mut self.page, page);
        if keep && !old.lines.is_empty() {
            if self.history.len() == MAX_HISTORY { self.history.remove(0); }
            self.history.push(old);
            // The newest pages keep their pictures (code review 2026-12-08:
            // every page's were kept, up to 64 pages' worth).
            let mut pels = 0u64;
            for p in self.history.iter_mut().rev() {
                pels = pels.saturating_add(image_pels(&p.images));
                if pels > MAX_HISTORY_PELS { p.forget_pictures(); }
            }
        }
        self.begin_showing();
    }

    /// Another page is shown: the questions about the one before end.
    fn begin_showing(&mut self) {
        self.showing = self.showing.wrapping_add(1);
        self.asking = None;
        self.asks.clear();
        self.selected = None;
        self.width = 0;
    }

    /// Go back to the page shown before; false when there is none.
    pub fn back(&mut self) -> bool {
        let Some(page) = self.history.pop() else { return false };
        self.page = page;
        self.begin_showing();
        true
    }

    /// Lay the page out for a text area `width` pels wide, unless it is.
    pub fn relayout(&mut self, width: i32) {
        if self.width == width && self.laid_avail == self.avail && !self.rows.is_empty() { return; }
        self.laid_avail = self.avail;
        let cp = self.page.codepage;
        let decode = |b: &[u8]| super::codepage::cp_decode(b, cp);
        let fonts = self.page.fonts.clone();
        let measure = |t: &str, style: u8, f: u8| font::text_width(t, run_font(style, f, &fonts));
        let images = &self.page.images;
        let runin = |image: super::ipf_file::ImageRef| (image.flags & ART_RUNIN != 0).then(|| {
            images.iter().find(|(o, _)| *o == image.offset).map(|(_, b)| (b.width as i32, b.height as i32))
        }).flatten();
        (self.rows, self.links) = layout_with(&self.page.lines, width, cell_width(), &decode, &measure, &runin);
        self.width = width;
        let system = font::metrics(FontSpec::system());
        let mut y = 0;
        self.tops = vec![0];
        for row in &mut self.rows {
            if let Some((image, margin)) = row.image {
                let h = self.page.images.iter().find(|(o, _)| *o == image.offset)
                    .map_or(0, |(_, b)| image_box(image.flags, margin, (b.width as i32, b.height as i32), width, self.avail).2);
                (row.h, row.descent) = if row.beside { (0, 0) } else { ((h + 2 * IMAGE_GAP).max(row_height()), 0) };
                y += row.h;
                self.tops.push(y);
                continue;
            }
            // The tallest ascent over the deepest descent of its faces.
            let (ascent, descent) = row.runs.iter()
                .map(|r| font::metrics(run_font(r.style, r.font, &fonts)))
                .fold((system.line_height - system.descent, system.descent),
                      |(a, d), m| (a.max(m.line_height - m.descent), d.max(m.descent)));
            (row.h, row.descent) = ((ascent + descent).max(row_height()), descent);
            y += row.h;
            self.tops.push(y);
        }
    }

    /// The height of row `i` (the system font's line before the layout).
    pub fn row_h(&self, i: usize) -> i32 {
        self.rows.get(i).map_or(row_height(), |r| if r.beside { 0 } else if r.h > 0 { r.h } else { row_height() })
    }

    /// Where row `i` starts, in pels from the page's top.
    fn row_y(&self, i: usize) -> i32 {
        match self.tops.get(i) {
            Some(&y) => y,
            None => (0..i).map(|r| self.row_h(r)).sum(),
        }
    }

    /// The text area's height of a view `cy` pels high.
    pub fn text_height(cy: i32) -> i32 {
        (cy - 2 * HELP_VIEW_PAD).max(0)
    }

    /// How many whole rows from the top one a view `cy` pels high shows
    /// (at least one).
    pub fn visible_rows(&self, cy: i32) -> usize {
        let avail = Self::text_height(cy);
        let top = self.page.top;
        let start = self.row_y(top);
        let fits = (top..self.rows.len()).take_while(|&i| self.row_y(i) + self.row_h(i) - start <= avail).count();
        fits.max(1)
    }

    /// The furthest top row: the first of the rows at the end that fill
    /// the text area (`avail` pels; the last `visible` rows when unknown).
    fn last_top(&self, visible: usize) -> usize {
        let n = self.rows.len();
        if self.avail <= 0 { return n.saturating_sub(visible.max(1)); }
        let end = self.row_y(n);
        (0..n).find(|&i| end - self.row_y(i) <= self.avail).unwrap_or(n.saturating_sub(1))
            .min(n.saturating_sub(1))
    }

    /// Scroll by `delta` rows within a view `visible` rows high.
    pub fn scroll(&mut self, delta: i32, visible: usize) {
        let last = self.last_top(visible);
        self.page.top = (self.page.top as i64 + delta as i64).clamp(0, last as i64) as usize;
    }

    /// The link at text-area point `(x, y)` (pels from the top-left
    /// corner of the text).
    pub fn link_at(&self, x: i32, y: i32) -> Option<usize> {
        if y < 0 { return None; }
        let target = self.row_y(self.page.top) + y;
        // A run-in picture lies over the rows beside it.
        for (i, r) in self.rows.iter().enumerate().skip(self.page.top).filter(|(_, r)| r.beside) {
            if let Some((image, margin)) = r.image
                && let Some(link) = self.image_link_at(i, image, margin, x, target - self.row_y(i)) {
                return Some(link);
            }
        }
        let row = (self.page.top..self.rows.len()).find(|&i| target < self.row_y(i) + self.row_h(i))?;
        if let Some((image, margin)) = self.rows.get(row)?.image {
            return self.image_link_at(row, image, margin, x, target - self.row_y(row));
        }
        self.rows.get(row)?.runs.iter().find(|r| x >= r.x && x < r.x + r.w).and_then(|r| r.link)
    }

    /// The link of picture row `row` at `(x, dy)` (`dy` pels below the
    /// row's top): the first hot spot holding the point, in the bitmap's
    /// pels from its lower-left corner (a fitted picture's scaled back),
    /// or a whole-bitmap link.
    fn image_link_at(&self, row: usize, image: super::ipf_file::ImageRef, margin: i32, x: i32, dy: i32) -> Option<usize> {
        let areas = &self.rows.get(row)?.areas;
        if areas.is_empty() { return None; }
        let (_, bmp) = self.page.images.iter().find(|(o, _)| *o == image.offset)?;
        let (bw, bh) = (bmp.width as i32, bmp.height as i32);
        let (ix, w, h) = image_box(image.flags, margin, (bw, bh), self.width, self.laid_avail);
        let (px, py) = (x - ix, IMAGE_GAP + h - 1 - dy);
        if w <= 0 || h <= 0 || px < 0 || px >= w || py < 0 || py >= h { return None; }
        let (bx, by) = ((px as i64 * bw as i64 / w as i64) as i32, (py as i64 * bh as i64 / h as i64) as i32);
        areas.iter().find(|(area, _)| area.is_none_or(|(ax, ay, acx, acy)| {
            let (ax, ay, acx, acy) = (ax as i32, ay as i32, acx as i32, acy as i32);
            bx >= ax && bx < ax + acx && by >= ay && by < ay + acy
        })).map(|&(_, i)| i)
    }

    /// Move the selection to the next (`forward`) or previous link,
    /// wrapping around, and scroll it into a view `visible` rows high.
    pub fn select_next(&mut self, forward: bool, visible: usize) {
        let n = self.links.len();
        if n == 0 { return; }
        let next = match self.selected {
            None if forward => 0,
            None => n - 1,
            Some(i) if forward => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
        };
        self.selected = Some(next);
        if let Some(row) = self.rows.iter().position(|r| r.runs.iter().any(|x| x.link == Some(next))
            || r.areas.iter().any(|&(_, i)| i == next)) {
            let visible = visible.max(1);
            if row < self.page.top { self.page.top = row; }
            if row >= self.page.top + visible {
                // The row at the bottom: the first top from which it fits.
                let bottom = self.row_y(row) + self.row_h(row);
                self.page.top = if self.avail > 0 {
                    (0..=row).find(|&t| bottom - self.row_y(t) <= self.avail).unwrap_or(row)
                } else {
                    row + 1 - visible
                };
            }
        }
    }
}

/// Bring the help window's scroll bar (`helpmgr::HELP_SCROLL_ID`, beside
/// viewer `hwnd`) to the viewer's page: the top row its position, the rows
/// past the last page's top its range, the visible rows of all its thumb;
/// repainted when that changed.
fn sync_scroll_bar(wm: &mut super::pm_types::WindowManager, hwnd: u32, v: &HelpView, visible: usize) {
    let parent = wm.get_window(hwnd).map_or(0, |w| w.parent);
    let Some(sb) = wm.find_child_by_id(parent, super::helpmgr::HELP_SCROLL_ID) else { return };
    let rows = v.rows.len().min(i16::MAX as usize);
    let last = v.last_top(visible).min(i16::MAX as usize) as i16;
    let Some(w) = wm.get_window_mut(sb) else { return };
    let before = w.scrollbar.clone();
    w.scrollbar.set_range(v.page.top.min(i16::MAX as usize) as i16, 0, last);
    w.scrollbar.thumb_size = Some((visible.min(u16::MAX as usize) as u16, rows.max(1) as u16));
    if w.scrollbar != before {
        wm.invalidate(sb, None, false);
    }
}

/// A launch link's command (`:link reftype=launch object= data=`, as
/// wipfc writes it: the object, a space, the data) as the program and its
/// parameters.
pub fn launch_command(command: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let command = command.split(|&b| b == 0).next().unwrap_or(&[]);
    match command.iter().position(|&b| b == b' ') {
        Some(at) => (command[..at].to_vec(), command[at + 1..].to_vec()),
        None => (command.to_vec(), Vec::new()),
    }
}

/// The viewers, by window handle.
#[derive(Debug, Default)]
pub struct HelpViews {
    views: HashMap<u32, HelpView>,
}

impl HelpViews {
    pub fn get(&self, hwnd: u32) -> Option<&HelpView> {
        self.views.get(&hwnd)
    }

    pub fn get_mut(&mut self, hwnd: u32) -> Option<&mut HelpView> {
        self.views.get_mut(&hwnd)
    }

    pub fn insert(&mut self, hwnd: u32, view: HelpView) {
        self.views.insert(hwnd, view);
    }

    pub fn forget_windows(&mut self, doomed: &[u32]) {
        self.views.retain(|h, _| !doomed.contains(h));
    }

    /// Thread `tid` ended, maybe in a question: a page that waits for its
    /// answer would never ask again.
    pub fn forget_thread(&mut self, tid: u32) {
        for v in self.views.values_mut().filter(|v| v.asking.is_some() && v.asking_thread == tid) {
            v.asks.clear();
            v.asking = None;
        }
    }
}

/// What a key does in a viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewKey { LineUp, LineDown, PageUp, PageDown, Top, Bottom, NextLink, PrevLink, Follow, Back }

/// The viewer key of a `WM_CHAR`'s virtual key (`VK_*`, with Shift).
pub fn view_key(vk: u32, shift: bool) -> Option<ViewKey> {
    Some(match vk {
        VK_UP => ViewKey::LineUp,
        VK_DOWN => ViewKey::LineDown,
        VK_PAGEUP => ViewKey::PageUp,
        VK_PAGEDOWN => ViewKey::PageDown,
        VK_HOME => ViewKey::Top,
        VK_END => ViewKey::Bottom,
        VK_TAB if !shift => ViewKey::NextLink,
        VK_TAB | VK_BACKTAB => ViewKey::PrevLink,
        VK_ENTER | VK_NEWLINE => ViewKey::Follow,
        VK_BACKSPACE => ViewKey::Back,
        _ => return None,
    })
}

impl super::Loader {
    /// Paint viewer `hwnd` at `(x, y, cx, cy)` in its frame's surface.
    pub(super) fn paint_help_view(&self, p: &super::Painter, hwnd: u32, (x, y, cx, cy): (i32, i32, i32, i32)) {
        use crate::gui::surface::{DrawOp, Mix};
        p.fill((x, y, x + cx - 1, y + cy - 1), PAGE_COLOR);
        let width = cx - 2 * HELP_VIEW_PAD;
        let view = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(v) = wm.help_views.get_mut(hwnd) else { return };
            v.avail = HelpView::text_height(cy);
            v.relayout(width);
            let visible = v.visible_rows(cy);
            v.scroll(0, visible);
            let v = v.clone();
            sync_scroll_bar(&mut wm, hwnd, &v, visible);
            v
        };
        let left = x + HELP_VIEW_PAD;
        let top = y + cy - HELP_VIEW_PAD;
        let start = view.row_y(view.page.top);
        for (i, row) in view.rows.iter().enumerate().skip(view.page.top) {
            let row_h = view.row_h(i);
            let row_top = top - (view.row_y(i) - start);
            let bottom = row_top - row_h;
            if bottom < y + HELP_VIEW_PAD - row_h / 2 { break; }
            if let Some((image, margin)) = row.image
                && let Some((_, bmp)) = view.page.images.iter().find(|(o, _)| *o == image.offset) {
                // Placed (and fitted) in the text's width; cut to the view.
                let (bw, bh) = (bmp.width as i32, bmp.height as i32);
                let (dx, w, h) = image_box(image.flags, margin, (bw, bh), width, view.laid_avail);
                let ix = left + dx;
                let shown_w = w.min(x + cx - ix).max(0);
                if shown_w > 0 && bw > 0 && bh > 0 {
                    // Nearest pel of the bitmap for each shown pel.
                    let argb: Vec<u32> = (0..h as usize).flat_map(|r| {
                        let sr = r * bh as usize / h as usize;
                        (0..shown_w as usize).map(move |c| (sr, c * bw as usize / w as usize))
                    }).map(|(sr, sc)| bmp.rgb[sr * bw as usize + sc] | 0xFF00_0000).collect();
                    p.op(DrawOp::BlitAlpha { x: ix, y: row_top - IMAGE_GAP - h, w: shown_w as u32, h: h as u32, argb, hi: None });
                }
                // The selected link's hot spot (else the whole picture),
                // dotted round as a selected text link is underlined.
                if let Some(&(area, _)) = row.areas.iter().find(|&&(_, i)| Some(i) == view.selected)
                    && bw > 0 && bh > 0 {
                    let bottom = row_top - IMAGE_GAP - h;
                    let (ax, ay, acx, acy) = area.map_or((0, 0, bw, bh), |(a, b, c, d)| (a as i32, b as i32, c as i32, d as i32));
                    let (x1, y1) = (ix + ax * w / bw, bottom + ay * h / bh);
                    let (x2, y2) = (ix + (ax + acx) * w / bw - 1, bottom + (ay + acy) * h / bh - 1);
                    for (a, b, c, d) in [(x1, y1, x2, y1), (x2, y1, x2, y2), (x2, y2, x1, y2), (x1, y2, x1, y1)] {
                        p.op(DrawOp::Line { x1: a, y1: b, x2: c, y2: d, color: SELECTED_OUTLINE_COLOR, mix: Mix::Overpaint,
                                            style: SELECTED_OUTLINE_DOTS });
                    }
                }
                continue;
            }
            for run in &row.runs {
                let font = FontSpec { cjk: p.cjk, ..run_font(run.style, run.font, &view.page.fonts) };
                let color = run_color(run);
                let rx = left + run.x;
                if rx >= x + cx { continue; }
                if run.bg != 0 {
                    p.fill((rx, bottom, (rx + run.w - 1).min(x + cx - 1), row_top - 1), span_color(run.bg));
                }
                // The row's baseline, shared by its faces.
                let baseline = bottom + if row.descent > 0 { row.descent } else { font::metrics(font).descent };
                p.op(DrawOp::TextFont { x: rx, y: baseline, text: run.text.clone(), color, font, mix: Mix::Overpaint });
                // Underlines and the selection's box leave out the spaces
                // ending the run.
                let shown = run.text.trim_end_matches(' ');
                let w = if shown.len() == run.text.len() { run.w } else { font::text_width(shown, font) };
                if run.style & STYLE_UNDERLINE != 0 || run.link.is_some() {
                    let uy = baseline - UNDERLINE_GAP;
                    p.fill((rx, uy, (rx + w - 1).min(x + cx - 1), uy), color);
                }
                if run.link.is_some() && run.link == view.selected {
                    let m = font::metrics(font);
                    let top = (baseline - m.descent + m.line_height).min(row_top) - 1;
                    let r = (rx - 1, bottom, (rx + w).min(x + cx - 1), top);
                    for edge in [(r.0, r.1, r.2, r.1), (r.0, r.3, r.2, r.3), (r.0, r.1, r.0, r.3), (r.2, r.1, r.2, r.3)] {
                        p.fill(edge, FOCUS_COLOR);
                    }
                }
            }
        }
    }

    /// A message for viewer `hwnd`; `None` for messages it leaves to the
    /// default processing.
    pub(super) fn help_view_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> Option<ApiResult> {
        let tid = super::interrupt::current_vcpu().unwrap_or(0);
        let done = |v: u32| Some(ApiResult::Normal(v));
        let (cy, visible) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let cy = wm.get_window(hwnd).map_or(0, |w| w.cy);
            let v = wm.help_views.get_mut(hwnd)?;
            v.avail = HelpView::text_height(cy);
            (cy, v.visible_rows(cy))
        };
        match msg {
            HM_CONTROL => {
                self.help_add_control(hwnd, (mp1 >> 16) as u16);
                done(0)
            }
            HM_INVALIDATE_DDF_DATA => Some(self.help_invalidate_texts(tid, hwnd, mp1, mp2)),
            // What a program sends the viewer is for its instance.
            HM_DISMISS_WINDOW..=HM_SET_USERDATA => {
                let help = self.shared.window_mgr.lock_or_recover().help_views.get(hwnd)?.instance;
                Some(self.help_instance_message(tid, help, msg, mp1, mp2))
            }
            WM_BUTTON1DOWN => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                wm.put_focus(hwnd);
                drop(wm);
                // Window coordinates, bottom-left origin: the text's top-left
                // corner is HELP_VIEW_PAD in from the top-left.
                let (px, py) = ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32);
                let link = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    wm.help_views.get(hwnd).and_then(|v| v.link_at(px - HELP_VIEW_PAD, cy - HELP_VIEW_PAD - 1 - py))
                };
                match link {
                    Some(i) => Some(self.follow_help_link(tid, hwnd, i, 1)),
                    None => done(1),
                }
            }
            WM_VSCROLL => {
                let delta = match (mp2 >> 16) as u16 as u32 {
                    SB_LINEUP => -1,
                    SB_LINEDOWN => 1,
                    SB_PAGEUP => -(visible as i32),
                    SB_PAGEDOWN => visible as i32,
                    // The scroll bar's slider: its position is the top row.
                    SB_SLIDERTRACK | SB_SLIDERPOSITION => {
                        let row = (mp2 & 0xFFFF) as u16 as i16 as i32;
                        self.with_help_view(hwnd, |v| v.scroll(row - v.page.top as i32, visible));
                        return done(0);
                    }
                    _ => return done(0),
                };
                self.with_help_view(hwnd, |v| v.scroll(delta, visible));
                done(0)
            }
            WM_CHAR => {
                let flags = mp1 & 0xFFFF;
                let key = (flags & KC_KEYUP == 0 && flags & KC_VIRTUALKEY != 0)
                    .then(|| view_key(mp2 >> 16, flags & KC_SHIFT != 0)).flatten();
                let Some(key) = key else {
                    // Other keys go on to the help window (Esc, the system
                    // keys), as a button passes them to its owner.
                    let owner = self.shared.window_mgr.lock_or_recover().notify_target(hwnd);
                    if owner != 0 && owner != hwnd {
                        self.post_control_message(owner, WM_CHAR, mp1, mp2);
                    }
                    return done(0);
                };
                match key {
                    ViewKey::Follow => {
                        let sel = self.shared.window_mgr.lock_or_recover().help_views.get(hwnd).and_then(|v| v.selected);
                        if let Some(i) = sel { return Some(self.follow_help_link(tid, hwnd, i, 1)); }
                    }
                    ViewKey::Back => if let Some(r) = self.help_go_back(tid, hwnd, 1) { return Some(r); },
                    key => self.with_help_view(hwnd, |v| match key {
                        ViewKey::LineUp => v.scroll(-1, visible),
                        ViewKey::LineDown => v.scroll(1, visible),
                        ViewKey::PageUp => v.scroll(-(visible as i32), visible),
                        ViewKey::PageDown => v.scroll(visible as i32, visible),
                        ViewKey::Top => v.scroll(i32::MIN / 2, visible),
                        ViewKey::Bottom => v.scroll(i32::MAX / 2, visible),
                        ViewKey::NextLink => v.select_next(true, visible),
                        ViewKey::PrevLink => v.select_next(false, visible),
                        ViewKey::Follow | ViewKey::Back => {}
                    }),
                }
                done(1)
            }
            _ => None,
        }
    }

    /// Change viewer `hwnd` with `f` and repaint it.
    fn with_help_view(&self, hwnd: u32, f: impl FnOnce(&mut HelpView)) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let cy = wm.get_window(hwnd).map_or(0, |w| w.cy);
        let Some(v) = wm.help_views.get_mut(hwnd) else { return };
        f(v);
        let v = v.clone();
        let visible = v.visible_rows(cy);
        sync_scroll_bar(&mut wm, hwnd, &v, visible);
        let frame = wm.find_frame_for_hwnd(hwnd);
        wm.invalidate(hwnd, None, false);
        wm.mark_dirty(frame);
    }

    /// Follow link `index` of viewer `hwnd`, then return `ret`.
    fn follow_help_link(&self, tid: u32, hwnd: u32, index: usize, ret: u32) -> ApiResult {
        let done = ApiResult::Normal(ret);
        let (link, library, instance) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(v) = wm.help_views.get(hwnd) else { return done };
            (v.links.get(index).cloned(), v.page.library.clone(), v.instance)
        };
        match link {
            Some(Link::Panel(toc) | Link::Footnote(toc)) => {
                let Some(library) = library else { return done };
                let Some(page) = self.help_page_by_toc(&library, toc) else { return done };
                return self.show_help_page(tid, hwnd, page, ret);
            }
            Some(Link::Number(n)) => return self.follow_help_key(tid, hwnd, &super::helpmgr::PanelKey::Number(n), ret),
            Some(Link::Name(name)) => return self.follow_help_key(tid, hwnd, &super::helpmgr::PanelKey::Name(name), ret),
            Some(Link::Inform(res)) => {
                let to = self.help_communicator(instance);
                if to != 0 {
                    self.shared.window_mgr.lock_or_recover().post_msg(to, HM_INFORM, res as u32, 0);
                }
            }
            Some(Link::Launch(command)) => {
                let (exe, params) = launch_command(&command);
                if exe.is_empty() { return done; }
                let app = super::pm_startapp::AppLaunch {
                    notify: 0, exe, params, start_dir: None,
                    start: Default::default(), extra_env: Vec::new(),
                };
                if let Err(code) = self.launch_app(app) {
                    log::warn!("help: a launch link's program did not start ({code:#x})");
                }
            }
            Some(Link::External { database, id }) => {
                // The other library is named in this one's database table;
                // the panel there by its name (refid=).
                let Some(library) = library else { return done };
                let Some(other) = self.help_database_name(&library, database) else { return done };
                let Some(page) = self.help_page_by_name(&other, &id) else { return done };
                return self.show_help_page(tid, hwnd, page, ret);
            }
            None => {}
        }
        done
    }

    /// Viewer `view` shows `page` in place of the one it has, then `ret` is
    /// returned.
    pub(super) fn show_help_page(&self, tid: u32, view: u32, page: ViewPage, ret: u32) -> ApiResult {
        let help = self.shared.window_mgr.lock_or_recover().help_views.get(view).map_or(0, |v| v.instance);
        let page = self.furnished_page(help, page);
        let win = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let win = wm.get_window(view).map_or(0, |w| w.parent);
            wm.put_help_page(win, view, page, true);
            win
        };
        self.help_page_shown(tid, win, view, true, ret)
    }

    /// `page` with the push buttons of its control area and the places for
    /// what the program adds.
    pub(super) fn furnished_page(&self, help: u32, page: ViewPage) -> ViewPage {
        let controls = self.help_page_controls(help, page.library.as_deref(), page.window.control);
        ViewPage { controls, ..page }.with_places()
    }

    /// The panel at TOC index `toc` of library `name`, as a page.
    pub(super) fn help_page_by_toc(&self, name: &str, toc: u16) -> Option<ViewPage> {
        use super::ipf_file as ipf;
        let data = self.help_library(name)?;
        let header = ipf::parse_header(&data).ok()?;
        let dict = ipf::parse_dictionary(&data, &header).ok()?;
        let entries = ipf::parse_toc(&data, &header).ok()?;
        let entry = entries.get(toc as usize)?;
        let lines = ipf::panel_lines(&data, &header, &dict, entry).ok()?;
        let codepage = ipf::text_codepage(&data);
        let fonts = library_fonts(&ipf::parse_fonts(&data).unwrap_or_default(), codepage);
        let images = page_images(&data, &lines);
        let shows = Shows::panel(&data, &header, toc);
        Some(ViewPage { title: entry.title.clone(), lines, codepage, library: Some(name.to_string()), top: 0, fonts, images, shows,
                        window: entry.window, ..Default::default() })
    }

    /// The panel named `id` (`name=` / `id=`) of library `name`, as a page.
    pub(super) fn help_page_by_name(&self, name: &str, id: &[u8]) -> Option<ViewPage> {
        use super::ipf_file as ipf;
        let data = self.help_library(name)?;
        let header = ipf::parse_header(&data).ok()?;
        let dict = ipf::parse_dictionary(&data, &header).ok()?;
        let toc = ipf::find_panel_name(&data, &header, &dict, id).ok()??;
        drop(dict);
        self.help_page_by_toc(name, toc)
    }

    /// Entry `index` of library `name`'s database table: another library's
    /// name.
    fn help_database_name(&self, name: &str, index: u8) -> Option<String> {
        let data = self.help_library(name)?;
        let names = super::ipf_file::parse_databases(&data).ok()?;
        let cp = super::ipf_file::text_codepage(&data);
        names.get(index as usize).map(|n| super::codepage::cp_decode(n, cp))
    }

    /// The bitmaps `lines` of library `name` show (none when it cannot be read).
    pub(super) fn help_library_images(&self, name: &str, lines: &[Line])
                                      -> Vec<(u32, std::sync::Arc<super::ipf_bitmap::HelpBitmap>)> {
        self.help_library(name).map(|data| page_images(&data, lines)).unwrap_or_default()
    }

    /// Library `name`'s fonts as faces (none when it cannot be read).
    pub(super) fn help_library_fonts(&self, name: &str) -> Vec<FontSpec> {
        use super::ipf_file as ipf;
        self.help_library(name).map(|data| {
            library_fonts(&ipf::parse_fonts(&data).unwrap_or_default(), ipf::text_codepage(&data))
        }).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::ipf_file::{ImageRef, Span};

    fn span(text: &str, style: u8, link: Option<Link>) -> Span {
        Span { text: text.as_bytes().to_vec(), style, link, ..Default::default() }
    }

    /// Each character is 10 pels wide; decoding is Latin-1.
    fn lay(lines: &[Line], width: i32) -> (Vec<Row>, Vec<Link>) {
        let decode = |b: &[u8]| b.iter().map(|&c| c as char).collect::<String>();
        let measure = |t: &str, _, _| 10 * t.chars().count() as i32;
        layout(lines, width, 10, &decode, &measure)
    }

    fn texts(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| r.runs.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join("|")).collect()
    }

    /// A run-in picture takes no height; the rows after it start past its
    /// right edge until they cover its height, then at the margin again;
    /// text ending sooner leaves empty rows before the next picture.
    #[test]
    fn a_run_in_pictures_text_runs_beside_it() {
        use super::super::ipf_file::ImageRef;
        let pic = |flags| Line { image: Some(ImageRef { offset: 0, flags }), ..Line::default() };
        let words = Line { spans: vec![span("aa bb cc dd ee ff gg hh", 0, None)], ..Line::default() };
        let decode = |b: &[u8]| b.iter().map(|&c| c as char).collect::<String>();
        let measure = |t: &str, _, _| 10 * t.chars().count() as i32;
        let runin = |i: ImageRef| (i.flags & ART_RUNIN != 0).then_some((40, 2 * row_height() - 2 * IMAGE_GAP));
        let (rows, _) = layout_with(&[pic(ART_RUNIN), words.clone()], 100, 10, &decode, &measure, &runin);
        assert!(rows[0].beside && rows[0].image.is_some());
        let xs: Vec<i32> = rows[1..].iter().map(|r| r.runs[0].x).collect();
        assert_eq!(&xs[..2], &[40 + IMAGE_GAP, 40 + IMAGE_GAP], "beside the picture for its height");
        assert!(xs[2..].iter().all(|&x| x == 0), "then at the margin: {xs:?}");
        // Text shorter than the picture: empty rows up to the next one.
        let short = Line { spans: vec![span("aa", 0, None)], ..Line::default() };
        let (rows, _) = layout_with(&[pic(ART_RUNIN), short, pic(0)], 100, 10, &decode, &measure, &runin);
        assert_eq!(rows.len(), 4, "the picture, its text, an empty row, the next picture");
        assert!(rows[2].runs.is_empty() && rows[3].image.is_some() && !rows[3].beside);
    }

    /// `ART_FIT` scales a picture, keeping its proportions, to the text's
    /// width or the view's height, whichever is reached first, centred.
    #[test]
    fn a_fitted_picture_fills_the_width_or_the_height() {
        assert_eq!(image_box(ART_FIT, 0, (8, 4), 200, 0), (0, 200, 100), "the width alone");
        assert_eq!(image_box(ART_FIT, 0, (8, 4), 200, 50 + 2 * IMAGE_GAP), (50, 100, 50), "the height");
        assert_eq!(image_box(ART_RIGHT, 0, (8, 4), 200, 0), (192, 8, 4));
        assert_eq!(image_box(0, 12, (8, 4), 200, 0), (12, 8, 4), "after the margin");
        assert_eq!(image_box(ART_FIT, 0, (1, 60000), 200, 0).2, MAX_FIT_SIDE as i32, "bounded");
    }

    /// A hypergraphic picture's hot spots are links: a click in a corner
    /// follows its link, elsewhere the whole picture's.
    #[test]
    fn a_hypergraphic_pictures_hot_spots_are_links() {
        let data = include_bytes!("../../tests/ipf/artlink.hlp");
        let ipf = super::super::ipf_file::parse_header(data).unwrap();
        let toc = super::super::ipf_file::parse_toc(data, &ipf).unwrap();
        let dict = super::super::ipf_file::parse_dictionary(data, &ipf).unwrap();
        let lines = super::super::ipf_file::panel_lines(data, &ipf, &dict, &toc[0]).unwrap();
        let images = page_images(data, &lines);
        let mut v = HelpView::default();
        v.show(ViewPage { lines, codepage: 850, images, ..Default::default() }, false);
        v.relayout(300);
        let at = v.rows.iter().position(|r| !r.areas.is_empty()).expect("the hypergraphic row");
        assert_eq!(v.rows[at].areas.len(), 3);
        let (_, margin) = v.rows[at].image.unwrap();
        // The 8 × 8 picture at the row's left (after its margin), IMAGE_GAP
        // below the row's top; hot spots count from its lower-left corner.
        let top = v.row_y(at) - v.row_y(v.page.top);
        let pel = |bx: i32, by: i32| v.link_at(margin + bx, top + IMAGE_GAP + 7 - by);
        let corner = pel(1, 1).unwrap();
        assert!(matches!(v.links[corner], Link::Panel(_)), "the lower-left corner");
        assert!(matches!(v.links[pel(6, 6).unwrap()], Link::Footnote(_)), "the upper-right corner");
        let whole = pel(6, 1).unwrap();
        assert_ne!(whole, corner);
        assert!(matches!(v.links[whole], Link::Panel(_)), "the whole picture's link elsewhere");
        assert_eq!(v.link_at(margin + 20, top + IMAGE_GAP + 2), None, "beside the picture");
    }

    /// A panel's bitmap (`tests/ipf/artwork.hlp`: wipfc's `:artwork
    /// align=center.` of an 8 × 8 picture) is decoded for its page, its row
    /// is the picture's height with a gap above and below, and the viewer
    /// draws it centred in the text's width.
    #[test]
    fn a_panels_bitmap_is_drawn_centred_in_its_row() {
        use crate::gui::surface::DrawOp;
        let data = include_bytes!("../../tests/ipf/artwork.hlp");
        let ipf = super::super::ipf_file::parse_header(data).unwrap();
        let toc = super::super::ipf_file::parse_toc(data, &ipf).unwrap();
        let dict = super::super::ipf_file::parse_dictionary(data, &ipf).unwrap();
        let lines = super::super::ipf_file::panel_lines(data, &ipf, &dict, &toc[0]).unwrap();
        let images = page_images(data, &lines);
        assert_eq!(images.len(), 1);
        let l = super::super::Loader::new_mock();
        let (view, s, at) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window(super::super::pm_types::WindowManager::DIALOG_CLASS.into(), 0, 0);
            let w = wm.get_window_mut(frame).unwrap();
            (w.cx, w.cy, w.visible) = (400, 300, true);
            let view = wm.create_window(HELP_VIEW_CLASS.into(), frame, 0);
            let w = wm.get_window_mut(view).unwrap();
            (w.cx, w.cy, w.visible) = (400, 300, true);
            let mut v = HelpView::default();
            v.show(ViewPage { lines, codepage: 850, images, ..Default::default() }, false);
            v.relayout(400 - 2 * HELP_VIEW_PAD);
            let at = v.rows.iter().position(|r| r.image.is_some()).expect("an image row");
            assert_eq!(v.row_h(at), 8 + 2 * IMAGE_GAP);
            wm.help_views.insert(view, v);
            let s = wm.frame_surface(frame).unwrap();
            (view, s, at)
        };
        let _ = at;
        s.lock_or_recover().record = Some(Vec::new());
        l.dispatch_builtin_control(view, WM_PAINT, 0, 0);
        let ops = s.lock_or_recover().record.take().unwrap();
        let blit = ops.clone().into_iter().find_map(|o| match o {
            DrawOp::BlitAlpha { x, w, h, argb, .. } => Some((x, w, h, argb.len())),
            _ => None,
        });
        assert_eq!(blit, Some((HELP_VIEW_PAD + (400 - 2 * HELP_VIEW_PAD - 8) / 2, 8, 8, 64)), "{ops:?}");
    }

    /// A fitted picture (`tests/ipf/artlink.hlp`, `align=right fit` of an
    /// 8 × 8 picture) is drawn scaled across the text's width.
    #[test]
    fn a_fitted_picture_is_drawn_across_the_text() {
        use crate::gui::surface::DrawOp;
        let data = include_bytes!("../../tests/ipf/artlink.hlp");
        let ipf = super::super::ipf_file::parse_header(data).unwrap();
        let toc = super::super::ipf_file::parse_toc(data, &ipf).unwrap();
        let dict = super::super::ipf_file::parse_dictionary(data, &ipf).unwrap();
        let lines = super::super::ipf_file::panel_lines(data, &ipf, &dict, &toc[0]).unwrap();
        let images = page_images(data, &lines);
        let l = super::super::Loader::new_mock();
        let (view, s) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window(super::super::pm_types::WindowManager::DIALOG_CLASS.into(), 0, 0);
            let w = wm.get_window_mut(frame).unwrap();
            (w.cx, w.cy, w.visible) = (400, 800, true);
            let view = wm.create_window(HELP_VIEW_CLASS.into(), frame, 0);
            let w = wm.get_window_mut(view).unwrap();
            (w.cx, w.cy, w.visible) = (400, 800, true);
            let mut v = HelpView::default();
            v.show(ViewPage { lines, codepage: 850, images, ..Default::default() }, false);
            wm.help_views.insert(view, v);
            (view, wm.frame_surface(frame).unwrap())
        };
        s.lock_or_recover().record = Some(Vec::new());
        l.dispatch_builtin_control(view, WM_PAINT, 0, 0);
        let ops = s.lock_or_recover().record.take().unwrap();
        let blits: Vec<(i32, u32, u32)> = ops.into_iter().filter_map(|o| match o {
            DrawOp::BlitAlpha { x, w, h, .. } => Some((x, w, h)),
            _ => None,
        }).collect();
        let width = 400 - 2 * HELP_VIEW_PAD;
        assert_eq!(blits.first().copied(), Some((HELP_VIEW_PAD, width as u32, width as u32)), "{blits:?}");
        // Tab selects the hypergraphic picture's first link: its hot spot
        // is outlined.
        l.shared.window_mgr.lock_or_recover().help_views.get_mut(view).unwrap().select_next(true, 10);
        s.lock_or_recover().record = Some(Vec::new());
        l.dispatch_builtin_control(view, WM_PAINT, 0, 0);
        let ops = s.lock_or_recover().record.take().unwrap();
        let dots = ops.iter().filter(|o| matches!(o, DrawOp::Line { style: SELECTED_OUTLINE_DOTS, .. })).count();
        assert_eq!(dots, 4, "a dotted box round the hot spot");
    }

    #[test]
    fn words_wrap_at_the_width_and_keep_the_margin() {
        let line = Line { indent: 2, spans: vec![span("one two three four", 0, None)], ..Line::default() };
        let (rows, links) = lay(&[line], 120);
        assert_eq!(texts(&rows), vec!["one two", "three four"]);
        assert!(links.is_empty());
        assert_eq!(rows[0].runs[0].x, 20, "two cells of margin");
        assert_eq!(rows[1].runs[0].x, 20, "a wrapped row keeps the margin");
        assert_eq!(rows[0].runs[0].w, 70, "no trailing space");
    }

    #[test]
    fn styles_and_links_are_runs_of_their_own() {
        let line = Line { spans: vec![
            span("See ", 0, None), span("the other panel", STYLE_BOLD, Some(Link::Panel(3))), span(" now.", 0, None),
        ], ..Line::default() };
        let (rows, links) = lay(&[line], 140);
        assert_eq!(links, vec![Link::Panel(3)]);
        assert_eq!(texts(&rows), vec!["See |the other", "panel| now."]);
        assert_eq!(rows[0].runs[1].link, Some(0));
        assert_eq!(rows[1].runs[0].link, Some(0), "the link goes on over the wrap");
        assert_eq!(rows[1].runs[0].style, STYLE_BOLD);
        assert_eq!(rows[1].runs[1].x, 50, "after 'panel'");
    }

    #[test]
    fn monospaced_lines_keep_their_spaces_and_do_not_wrap() {
        let lines = [Line { indent: 1, spans: vec![span("a   b    c  d e f g", STYLE_MONO, None)], ..Line::default() }, Line::default()];
        let (rows, _) = lay(&lines, 60);
        assert_eq!(texts(&rows), vec!["a   b    c  d e f g", ""], "one row, cut when drawn; then a blank row");
    }

    #[test]
    fn links_are_hit_and_selected_in_turn() {
        let lines = [
            Line { spans: vec![span("First", 0, Some(Link::Panel(1)))], ..Line::default() },
            Line { spans: vec![span("plain", 0, None)], ..Line::default() },
            Line { spans: vec![span("Second", 0, Some(Link::Footnote(2)))], ..Line::default() },
        ];
        let mut v = HelpView::default();
        v.show(ViewPage { lines: lines.to_vec(), codepage: 850, ..Default::default() }, false);
        v.relayout(400);
        assert_eq!(v.links, vec![Link::Panel(1), Link::Footnote(2)]);
        let h = row_height();
        assert_eq!(v.link_at(2, 1), Some(0));
        assert_eq!(v.link_at(2, h + 1), None, "plain text");
        assert_eq!(v.link_at(2, 2 * h + 1), Some(1));
        assert_eq!(v.link_at(390, 1), None, "past the text");
        v.select_next(true, 1);
        assert_eq!(v.selected, Some(0));
        v.select_next(true, 1);
        assert_eq!((v.selected, v.page.top), (Some(1), 2), "scrolled to the selected link");
        v.select_next(true, 1);
        assert_eq!(v.selected, Some(0), "wrapped around");
        v.select_next(false, 3);
        assert_eq!(v.selected, Some(1));
    }

    /// A 1-bit help bitmap `w` × `h`, all pels 0, in raw blocks.
    fn blank_bitmap(w: u16, h: u16) -> Vec<u8> {
        const BLOCK: usize = 0x8000;
        let total = (w as usize).div_ceil(32) * 4 * h as usize;
        let mut blocks = Vec::new();
        let mut left = total;
        while left > 0 {
            let n = left.min(BLOCK);
            blocks.extend_from_slice(&((n + 1) as u16).to_le_bytes());
            blocks.push(0); // raw
            blocks.extend(std::iter::repeat_n(0u8, n));
            left -= n;
        }
        let mut b = b"bM".to_vec();
        b.extend_from_slice(&[0; 12]);
        b.extend_from_slice(&12u32.to_le_bytes());
        for v in [w, h, 1, 1] { b.extend_from_slice(&v.to_le_bytes()); }
        b.extend_from_slice(&[0, 0, 0, 0xFF, 0xFF, 0xFF]);
        b.extend_from_slice(&((2 + blocks.len()) as u32).to_le_bytes());
        b.extend_from_slice(&(BLOCK as u16).to_le_bytes());
        b.extend_from_slice(&blocks);
        b
    }

    /// Code review 2026-12-08: a page of 64 of the largest pictures took
    /// about 4 GB; a page's pictures are bounded together, and a viewer's
    /// history keeps the newest pages' only.
    #[test]
    fn a_pages_pictures_are_bounded() {
        let one = blank_bitmap(4096, 2048);
        let mut data = Vec::new();
        let mut lines = Vec::new();
        for _ in 0..3 {
            let offset = data.len() as u32;
            data.extend_from_slice(&one);
            lines.push(Line { image: Some(ImageRef { offset, flags: 0 }), ..Line::default() });
        }
        let images = page_images(&data, &lines);
        assert_eq!(images.len(), 2, "the third is past the bound");
        assert!(image_pels(&images) <= MAX_PAGE_PELS);
        // History: the older pages let their pictures go.
        let mut v = HelpView::default();
        let page = ViewPage { lines: lines.clone(), images, ..Default::default() };
        for _ in 0..5 { v.show(page.clone(), true); }
        let kept: u64 = v.history.iter().map(|p| image_pels(&p.images)).sum();
        assert!(kept <= MAX_HISTORY_PELS, "{kept} pels kept");
        assert!(!v.history.last().unwrap().images.is_empty(), "the newest keeps its pictures");
        assert!(v.history[0].images.is_empty());
    }

    #[test]
    fn scrolling_stays_in_the_panel_and_history_goes_back() {
        let many: Vec<Line> = (0..10).map(|i| Line { spans: vec![span(&format!("row {i}"), 0, None)], ..Line::default() }).collect();
        let mut v = HelpView::default();
        v.show(ViewPage { title: b"A".to_vec(), lines: many.clone(), codepage: 850, ..Default::default() }, true);
        assert!(v.history.is_empty(), "nothing was shown before");
        v.relayout(300);
        v.scroll(3, 4);
        assert_eq!(v.page.top, 3);
        v.scroll(100, 4);
        assert_eq!(v.page.top, 6, "the last page");
        v.scroll(-100, 4);
        assert_eq!(v.page.top, 0);
        v.scroll(2, 4);
        v.show(ViewPage { title: b"B".to_vec(), lines: many, codepage: 850, ..Default::default() }, true);
        assert_eq!(v.page.title, b"B");
        assert!(v.back());
        assert_eq!((v.page.title.as_slice(), v.page.top), (&b"A"[..], 2), "back where it was");
        assert!(!v.back(), "no older page");
    }

    #[test]
    fn colours_split_runs_and_choose_the_text_colour() {
        let lines = [Line { spans: vec![
            span("plain ", 0, None),
            Span { text: b"red".to_vec(), fg: 2, bg: 6, ..Default::default() },
            span(" link", 0, Some(Link::Panel(1))),
        ], ..Line::default() }];
        let (rows, _) = lay(&lines, 400);
        assert_eq!(texts(&rows), vec!["plain |red| link"]);
        let red = &rows[0].runs[1];
        assert_eq!((red.fg, red.bg), (2, 6));
        assert_eq!(run_color(red), 0x00FF_0000, "CLR_RED");
        assert_eq!(run_color(&rows[0].runs[0]), TEXT_COLOR);
        assert_eq!(run_color(&rows[0].runs[2]), LINK_COLOR);
    }

    /// The help window's scroll bar follows the viewer: its range the rows
    /// past the last page's top, its position the top row, its thumb the
    /// visible part; its slider scrolls the viewer.
    #[test]
    fn the_scroll_bar_follows_the_viewer() {
        use super::super::mutex_ext::MutexExt;
        let l = super::super::Loader::new_mock();
        let (view, sb) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let win = wm.create_window("F".into(), HWND_DESKTOP, 0);
            let sb = wm.create_window(super::super::pm_scrollbar::CLASS_SCROLLBAR.into(), win, 0);
            wm.get_window_mut(sb).unwrap().id = super::super::helpmgr::HELP_SCROLL_ID;
            let view = wm.create_window(HELP_VIEW_CLASS.into(), win, 0);
            wm.get_window_mut(view).unwrap().cy = 2 * HELP_VIEW_PAD + 4 * row_height();
            let many: Vec<Line> = (0..10).map(|i| Line { spans: vec![span(&format!("row {i}"), 0, None)], ..Line::default() }).collect();
            let mut v = HelpView::default();
            v.show(ViewPage { lines: many, codepage: 850, ..Default::default() }, false);
            v.relayout(300);
            wm.help_views.insert(view, v);
            (view, sb)
        };
        let bar = || l.shared.window_mgr.lock_or_recover().get_window(sb).unwrap().scrollbar.clone();
        l.help_view_message(view, WM_VSCROLL, 0, SB_LINEDOWN << 16);
        let s = bar();
        assert_eq!((s.pos, s.first, s.last, s.thumb_size), (1, 0, 6, Some((4, 10))));
        l.help_view_message(view, WM_VSCROLL, 0, (SB_SLIDERPOSITION << 16) | 5);
        assert_eq!(l.shared.window_mgr.lock_or_recover().help_views.get(view).unwrap().page.top, 5);
        assert_eq!(bar().pos, 5);
    }

    #[test]
    fn launch_links_name_a_program_and_its_parameters() {
        assert_eq!(launch_command(b"e.exe x y"), (b"e.exe".to_vec(), b"x y".to_vec()));
        assert_eq!(launch_command(b"VIEW.EXE"), (b"VIEW.EXE".to_vec(), Vec::new()));
        assert_eq!(launch_command(b"a.exe\0junk"), (b"a.exe".to_vec(), Vec::new()));
        assert_eq!(launch_command(b""), (Vec::new(), Vec::new()));
    }

    /// A library's fonts become faces (points at 96 dpi); a run takes its
    /// font with its style's bold and italic, and each row its own tallest
    /// face.
    #[test]
    fn fonts_choose_faces_and_the_row_height() {
        use super::super::ipf_file::IpfFont;
        let table = [IpfFont { face: b"System Proportional".to_vec(), height: 0, width: 0, codepage: 850 },
                     IpfFont { face: b"Courier".to_vec(), height: 12, width: 8, codepage: 850 },
                     IpfFont { face: b"Tms Rmn".to_vec(), height: 24, width: 12, codepage: 850 }];
        let fonts = library_fonts(&table, 850);
        assert_eq!((fonts[1].family, fonts[1].px), (FontFamily::Mono, 16));
        assert_eq!((fonts[2].family, fonts[2].px), (FontFamily::Serif, 32));
        let bold = run_font(STYLE_BOLD, 2, &fonts);
        assert!(bold.bold && bold.family == FontFamily::Serif);
        assert_eq!(run_font(0, 0, &fonts), style_font(0), "index 0: the style's face");
        assert_eq!(run_font(0, 9, &fonts), style_font(0), "an unknown index too");
        let lines = vec![Line { spans: vec![span("small ", 0, None),
                                                        Span { text: b"BIG".to_vec(), font: 2, ..Default::default() }], ..Line::default() },
                         Line { spans: vec![span("small again", 0, None)], ..Line::default() }];
        let mut v = HelpView::default();
        v.show(ViewPage { lines, codepage: 850, fonts: fonts.clone(), ..Default::default() }, false);
        v.relayout(400);
        assert_eq!(v.rows[0].runs[1].font, 2);
        let big = font::metrics(fonts[2]);
        assert!(v.row_h(0) >= big.line_height && v.row_h(0) > row_height(), "the tall face sets its row's height");
        assert_eq!(v.row_h(1), row_height(), "a row of the system face keeps its height");
        assert_eq!(v.rows[0].descent, big.descent.max(font::metrics(FontSpec::system()).descent), "one baseline");
        assert_eq!(v.tops, vec![0, v.row_h(0), v.row_h(0) + row_height()]);
    }

    /// Rows of different heights: the view scrolls, hits and selects by
    /// pels, and its last page is the rows that fill it from the end.
    #[test]
    fn rows_of_different_heights_scroll_and_hit_by_pels() {
        use super::super::ipf_file::IpfFont;
        let fonts = library_fonts(&[IpfFont { face: b"System Proportional".to_vec(), height: 0, width: 0, codepage: 850 },
                                    IpfFont { face: b"Tms Rmn".to_vec(), height: 36, width: 0, codepage: 850 }], 850);
        let tall = |t: &str, link| Line { spans: vec![Span { text: t.as_bytes().to_vec(), font: 1, link, ..Default::default() }], ..Line::default() };
        let small = |t: &str| Line { spans: vec![span(t, 0, None)], ..Line::default() };
        let lines = vec![tall("Title", None), small("a"), small("b"), tall("Big link", Some(Link::Panel(7))), small("c")];
        let mut v = HelpView::default();
        v.show(ViewPage { lines, codepage: 850, fonts, ..Default::default() }, false);
        v.relayout(400);
        let (t, s) = (v.row_h(0), row_height());
        assert!(t > 2 * s, "a tall row");
        // A view as high as a tall row and two small ones.
        let cy = 2 * HELP_VIEW_PAD + t + 2 * s;
        v.avail = HelpView::text_height(cy);
        assert_eq!(v.visible_rows(cy), 3, "Title, a and b");
        assert_eq!(v.link_at(2, t + 2 * s + 1), Some(0), "the big link below them");
        v.scroll(100, 3);
        assert_eq!(v.page.top, 2, "the last page: b, Big link, c");
        assert_eq!(v.visible_rows(cy), 3);
        v.scroll(-100, 3);
        v.select_next(true, v.visible_rows(cy));
        assert_eq!((v.selected, v.page.top), (Some(0), 1), "scrolled until the link's row fits");
    }

    #[test]
    fn keys_map_to_viewer_actions() {
        assert_eq!(view_key(VK_DOWN, false), Some(ViewKey::LineDown));
        assert_eq!(view_key(VK_TAB, false), Some(ViewKey::NextLink));
        assert_eq!(view_key(VK_TAB, true), Some(ViewKey::PrevLink));
        assert_eq!(view_key(VK_BACKTAB, false), Some(ViewKey::PrevLink));
        assert_eq!(view_key(VK_BACKSPACE, false), Some(ViewKey::Back));
        assert_eq!(view_key(VK_ESC, false), None, "the help window's Esc (DID_CANCEL) goes back");
        assert_eq!(view_key(VK_ENTER, false), Some(ViewKey::Follow));
        assert_eq!(view_key(VK_F1, false), None);
    }
}
