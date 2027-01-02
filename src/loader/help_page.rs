// SPDX-License-Identifier: GPL-3.0-or-later
//! A help page some of whose text the program makes (`:ddf.`, ADR-0254):
//! the panel's own lines, and for each place in them what the program
//! answered, put together into the lines the viewer shows.
//!
//! The whole page keeps to the limits of a help file's panel: what the
//! program made and no longer fits is left out. It is in UTF-8, whatever
//! the help file's codepage, as the program's text may have characters
//! that one lacks.

use std::sync::Arc;

use super::codepage::{cp_decode, CP_UTF8};
use super::ipf_bitmap::HelpBitmap;
use super::ipf_file::{ImageRef, Line, MAX_PANEL_LINES, MAX_PANEL_TEXT};
use super::pm_helpview::{image_pels, picture_pels, PageImages, ViewPage, MAX_PAGE_IMAGES, MAX_PAGE_PELS};
use crate::gui::font::FontSpec;

/// A text the program made: its lines (UTF-8), their fonts (from 1 on) and
/// the pictures they number.
#[derive(Debug, Clone, Default)]
pub struct DdfPart {
    pub lines: Vec<Line>,
    pub fonts: Vec<FontSpec>,
    pub pictures: Vec<Arc<HelpBitmap>>,
}

/// What a page is made of.
#[derive(Debug, Clone, Default)]
pub struct DdfPage {
    lines: Vec<Line>,
    fonts: Vec<FontSpec>,
    images: PageImages,
    /// The places, in the lines' order: their `res=` and what the program
    /// answered, if it did.
    parts: Vec<(u16, Option<Arc<DdfPart>>)>,
}

/// Where the pictures of a program's text are numbered from: past every
/// offset in a help file (16 MB at most).
const FIRST_PICTURE: u32 = 0xF000_0000;
/// The most fonts of a page: a span names its in a byte.
const MAX_PAGE_FONTS: usize = 255;

impl DdfPage {
    /// Whether place `i` shows nothing yet.
    pub fn is_open(&self, i: usize) -> bool { self.parts.get(i).is_some_and(|(_, part)| part.is_none()) }

    /// The places that show nothing yet, and their numbers.
    pub fn open_places(&self) -> Vec<(usize, u16)> {
        self.parts.iter().enumerate().filter(|(_, (_, part))| part.is_none()).map(|(i, (res, _))| (i, *res)).collect()
    }

    /// Let go of what the places `which` names show; how many there are.
    pub fn open(&mut self, which: impl Fn(u16) -> bool) -> usize {
        let places = self.parts.iter_mut().filter(|(res, _)| which(*res));
        places.map(|(_, part)| *part = None).count()
    }

    /// Place `i` shows `part`, or nothing when that does not fit with what
    /// the page holds: it is not kept then.
    pub fn fill(&mut self, i: usize, part: DdfPart) {
        let others = self.parts.iter().enumerate().filter(|&(j, _)| j != i).filter_map(|(_, (_, p))| p.as_deref());
        let own = Holds { lines: self.lines.len(), text: cost(&self.lines), fonts: self.fonts.len().max(1), pictures: self.images.len(), pels: image_pels(&self.images) };
        let fits = others.chain([&part]).fold(own, |h, p| h.with(p)).is_within_bounds();
        if !fits { log::warn!("help: a text the program made does not fit the page"); }
        if let Some(place) = self.parts.get_mut(i) { place.1 = Some(Arc::new(if fits { part } else { DdfPart::default() })); }
    }

    /// Let go of every picture, the file's and the program's: a page to go
    /// back to that is too old to keep them.
    fn forget_pictures(&mut self) {
        self.images = Vec::new();
        for part in self.parts.iter_mut().filter_map(|(_, part)| part.as_mut()).filter(|p| !p.pictures.is_empty()) {
            let part = Arc::make_mut(part);
            part.pictures = Vec::new();
            for line in &mut part.lines { line.image = None; }
        }
    }

    /// The lines, fonts and pictures to show.
    fn compose(&self) -> (Vec<Line>, Vec<FontSpec>, PageImages) {
        let mut out = Composed { lines: Vec::with_capacity(self.lines.len()), fonts: self.fonts.clone(), images: self.images.clone() };
        let mut parts = self.parts.iter();
        for line in &self.lines {
            if line.ddf.is_none() { out.lines.push(line.clone()); continue; }
            if let Some((_, Some(part))) = parts.next() { out.add(part); }
        }
        (out.lines, out.fonts, out.images)
    }
}

fn cost(lines: &[Line]) -> usize { lines.iter().map(Line::cost).sum() }

/// How much a page holds, its own and the program's texts.
#[derive(Debug, Clone, Copy)]
struct Holds {
    lines: usize,
    text: usize,
    fonts: usize,
    pictures: usize,
    pels: u64,
}

impl Holds {
    fn with(self, part: &DdfPart) -> Holds {
        Holds {
            lines: self.lines + part.lines.len(), text: self.text + cost(&part.lines), fonts: self.fonts + part.fonts.len(),
            pictures: self.pictures + part.pictures.len(), pels: self.pels + part.pictures.iter().map(|p| picture_pels(p)).sum::<u64>(),
        }
    }

    fn is_within_bounds(self) -> bool {
        self.lines <= MAX_PANEL_LINES && self.text <= MAX_PANEL_TEXT && self.fonts <= MAX_PAGE_FONTS
            && self.pictures <= MAX_PAGE_IMAGES && self.pels <= MAX_PAGE_PELS
    }
}

/// A page as it is put together.
struct Composed {
    lines: Vec<Line>,
    fonts: Vec<FontSpec>,
    images: PageImages,
}

impl Composed {
    /// Put `part`'s lines next ([`DdfPage::fill`] saw that they fit).
    fn add(&mut self, part: &DdfPart) {
        // Font 0 is the default, of the page and of the part.
        if self.fonts.is_empty() && !part.fonts.is_empty() { self.fonts.push(FontSpec::system()); }
        let pictures: PageImages = part.pictures.iter().zip(FIRST_PICTURE + self.images.len() as u32..).map(|(p, n)| (n, p.clone())).collect();
        let (font, picture) = (self.fonts.len().saturating_sub(1) as u8, FIRST_PICTURE + self.images.len() as u32);
        self.lines.extend(part.lines.iter().cloned().map(|mut line| {
            for span in &mut line.spans { if span.font != 0 { span.font += font; } }
            line.image = line.image.map(|i| ImageRef { offset: picture + i.offset, ..i });
            line
        }));
        self.fonts.extend_from_slice(&part.fonts);
        self.images.extend(pictures);
    }
}

impl ViewPage {
    /// The page with places for the program's texts, if its lines have
    /// any.
    pub fn with_places(mut self) -> ViewPage {
        let parts: Vec<_> = self.lines.iter().filter_map(|l| l.ddf).map(|res| (res, None)).collect();
        if parts.is_empty() { return self; }
        let from = self.codepage;
        let utf8 = |text: &[u8]| cp_decode(text, from).into_bytes();
        for span in self.lines.iter_mut().flat_map(|l| &mut l.spans) { span.text = utf8(&span.text); }
        (self.title, self.codepage) = (utf8(&self.title), CP_UTF8);
        let page = DdfPage { lines: std::mem::take(&mut self.lines), fonts: std::mem::take(&mut self.fonts), images: std::mem::take(&mut self.images), parts };
        self.change_places(page);
        self
    }

    /// The page's places are `page` from now on.
    fn change_places(&mut self, page: DdfPage) {
        (self.lines, self.fonts, self.images) = page.compose();
        self.ddf = Some(Arc::new(page));
    }

    /// Change the places by `f`, then put the page together again.
    pub fn with_ddf<R>(&mut self, f: impl FnOnce(&mut DdfPage) -> R) -> Option<R> {
        let mut page = Arc::unwrap_or_clone(self.ddf.take()?);
        let r = f(&mut page);
        self.change_places(page);
        Some(r)
    }

    /// Let go of the page's pictures: nothing stands where they were.
    pub fn forget_pictures(&mut self) {
        if self.with_ddf(DdfPage::forget_pictures).is_none() { self.images = Vec::new(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::ipf_file::{lines_text, Span, TextKind};

    fn line(text: &str) -> Line { Line { spans: vec![Span { text: text.as_bytes().to_vec(), ..Default::default() }], ..Line::default() } }

    fn place(res: u16) -> Line { Line { ddf: Some(res), ..Line::default() } }

    fn text(page: &ViewPage) -> String { String::from_utf8(lines_text(&page.lines, TextKind::Utf8)).unwrap().replace("\r\n", "|") }

    fn picture(width: u32, height: u32) -> Arc<HelpBitmap> { Arc::new(HelpBitmap { width, height, rgb: vec![0; (width * height) as usize] }) }

    #[test]
    fn the_programs_texts_stand_in_their_places() {
        let of_file = Span { text: b"Gr\x94\xE1e".to_vec(), font: 1, ..Default::default() };
        let lines = vec![Line { spans: vec![of_file], ..Line::default() }, place(7), line("end"), place(8)];
        let page = ViewPage { title: b"\x94".to_vec(), lines, codepage: 850, fonts: vec![FontSpec::system(); 3], ..Default::default() };
        let mut page = page.with_places();
        assert_eq!((text(&page).as_str(), page.title.as_slice()), ("Größe|end|", "ö".as_bytes()));
        assert_eq!(page.ddf.as_ref().unwrap().open_places(), [(0, 7), (1, 8)]);
        let mut made = line("made ☃");
        made.spans[0].font = 2;
        let image = Line { image: Some(ImageRef { offset: 0, flags: 1 }), ..Line::default() };
        let part = DdfPart { lines: vec![made, image], fonts: vec![FontSpec::system(); 2], pictures: vec![picture(2, 2)] };
        page.with_ddf(|d| d.fill(0, part.clone()));
        page.with_ddf(|d| d.fill(1, part));
        assert_eq!(text(&page), "Größe|made ☃||end|made ☃||");
        let fonts: Vec<u8> = page.lines.iter().flat_map(|l| &l.spans).map(|s| s.font).collect();
        assert_eq!((fonts.as_slice(), page.fonts.len()), (&[1, 4, 0, 6][..], 7));
        let offsets: Vec<u32> = page.lines.iter().filter_map(|l| l.image).map(|i| i.offset).collect();
        assert_eq!(offsets, page.images.iter().map(|(n, _)| *n).collect::<Vec<_>>());
        assert_ne!(offsets[0], offsets[1]);
        assert_eq!(page.with_ddf(|d| d.open(|res| res == 7)), Some(1));
        assert_eq!(text(&page), "Größe|end|made ☃||");
        assert_eq!(page.ddf.as_ref().unwrap().open_places(), [(0, 7)]);
    }

    #[test]
    fn what_does_not_fit_is_left_out() {
        let page = || ViewPage { lines: vec![line("one"), place(1), place(2)], codepage: 850, ..Default::default() }.with_places();
        let few = DdfPart { lines: vec![line("few")], ..Default::default() };
        for too_much in [
            DdfPart { lines: vec![Line::default(); MAX_PANEL_LINES], ..Default::default() },
            DdfPart { lines: vec![line(&"x".repeat(MAX_PANEL_TEXT))], ..Default::default() },
            DdfPart { fonts: vec![FontSpec::system(); MAX_PAGE_FONTS], lines: vec![line("fonts")], ..Default::default() },
            DdfPart { pictures: vec![picture(4096, 4096), picture(1, 1)], lines: vec![line("pels")], ..Default::default() },
            DdfPart { pictures: vec![picture(1, 1); MAX_PAGE_IMAGES + 1], lines: vec![line("pictures")], ..Default::default() },
        ] {
            let mut page = page();
            page.with_ddf(|d| { d.fill(0, too_much.clone()); d.fill(1, few.clone()); });
            assert_eq!(text(&page), "one|few|");
            let held = |page: &ViewPage| {
                let d = page.ddf.as_ref().unwrap();
                (d.parts.iter().map(|(_, p)| p.as_ref().unwrap().lines.len()).collect::<Vec<_>>(), d.open_places().len())
            };
            assert_eq!(held(&page), (vec![0, 1], 0), "what does not fit is not kept, nor asked for again");
            // Nor does it when it comes after one that does.
            page.with_ddf(|d| d.fill(1, too_much));
            assert_eq!((text(&page).as_str(), held(&page)), ("one|", (vec![0, 0], 0)));
        }
    }

    #[test]
    fn a_page_lets_go_of_its_pictures() {
        let image = |offset: u32| Line { image: Some(ImageRef { offset, flags: 1 }), ..Line::default() };
        let own = vec![(5, picture(3, 3))];
        let page = ViewPage { lines: vec![image(5), place(1), place(2)], images: own, codepage: 850, ..Default::default() };
        let mut page = page.with_places();
        let (first, second) = (picture(2, 2), picture(2, 2));
        page.with_ddf(|d| {
            d.fill(0, DdfPart { lines: vec![image(0), line("a")], pictures: vec![first.clone()], ..Default::default() });
            d.fill(1, DdfPart { lines: vec![line("b"), image(0)], pictures: vec![second.clone()], ..Default::default() });
        });
        assert_eq!((page.images.len(), Arc::strong_count(&first)), (3, 3), "the part's, the page's, and ours");
        page.forget_pictures();
        assert_eq!((Arc::strong_count(&first), Arc::strong_count(&second), page.images.len()), (1, 1, 0));
        assert_eq!(text(&page), "||a|b||");
        // One made later is not taken for one that went.
        page.with_ddf(|d| d.fill(1, DdfPart { lines: vec![image(0)], pictures: vec![second], ..Default::default() }));
        let shown: Vec<u32> = page.lines.iter().filter_map(|l| l.image).map(|i| i.offset).filter(|&o| o >= FIRST_PICTURE).collect();
        assert_eq!(shown, [page.images[0].0]);
    }
}
