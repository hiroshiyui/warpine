// SPDX-License-Identifier: GPL-3.0-or-later
//! The `Ddf…` calls of HELPMGR (ADR-0254): a program that is sent
//! `HM_QUERY_DDF_DATA` makes the text for a `:ddf.` place of a help panel
//! with them, and answers with its `HDDF` (`help_ask.rs`). The text itself
//! is built by `ddf_text.rs`.
//!
//! An `HDDF` is a number, not an address. It belongs to the help instance
//! it was made for and ends with it, or when the help window takes it.
//! Pictures are copied when they are given, so the program may delete its
//! bitmap or metafile after the call.
//!
//! Behaviour follows the PM Reference. Unverified, Warpine's own: a
//! metafile is shown as the part of its page that has drawing, its
//! rectangle is in pels, and the numbers of texts and pels kept.

use std::collections::HashMap;
use std::sync::Arc;

use super::codepage::cp_decode;
use super::ddf_text::*;
use super::guest_ptr::GuestPtr;
use super::ipf_bitmap::{HelpBitmap, MAX_SIDE};
use super::ipf_file::{ART_LEFT, MAX_PANEL_TEXT};
use super::mutex_ext::MutexExt;
use super::help_page::DdfPart;
use super::pm_helpview::{points_to_px, MAX_PAGE_IMAGES, MAX_PAGE_PELS};
use super::Loader;
use crate::gui::font::FontSpec;

/// The greatest buffer and increment `DdfInitialize` takes (60 KB).
const MAX_BUFFER: u32 = 61_440;
/// The most texts being made at a time, and the pels of their pictures.
const MAX_TEXTS: usize = 64;
const MAX_TEXTS_PELS: u64 = 2 * MAX_PAGE_PELS;
/// The first and last `HDDF` (no address: nothing of a program lies
/// below 64 KB).
const FIRST_HDDF: u32 = 0xD000;
const LAST_HDDF: u32 = 0xDFFF;
/// A metafile's page, where nothing is drawn.
const PAGE_WHITE: u32 = 0x00FF_FFFF;

/// A text being made, by thread `tid`, the `begun`th of all.
#[derive(Debug)]
struct Making {
    help: u32,
    tid: u32,
    begun: u64,
    text: DdfText,
    pictures: Vec<Arc<HelpBitmap>>,
}

impl Making {
    fn pels(&self) -> u64 { self.pictures.iter().map(|p| pels(p.width, p.height)).sum() }
}

fn pels(width: u32, height: u32) -> u64 { u64::from(width) * u64::from(height) }

/// An open question for a text (`HM_QUERY_DDF_DATA`): which instance
/// asks, on which thread, and how many texts were begun before it.
#[derive(Debug, Clone, Copy)]
struct Question {
    id: u32,
    help: u32,
    tid: u32,
    begun: u64,
}

/// The texts being made, by `HDDF`, and the questions open for them, the
/// innermost last.
#[derive(Debug, Default)]
pub struct DdfTexts {
    texts: HashMap<u32, Making>,
    last: u32,
    begun: u64,
    questions: Vec<Question>,
    last_question: u32,
}

impl DdfTexts {
    /// Instance `help` asks the program for a text, on thread `tid`: the
    /// question's number, never 0.
    pub(super) fn ask(&mut self, tid: u32, help: u32) -> u32 {
        self.last_question = self.last_question.wrapping_add(1).max(1);
        self.questions.push(Question { id: self.last_question, help, tid, begun: self.begun });
        self.last_question
    }

    /// The instance whose question thread `tid` is answering: its own
    /// innermost one, else another thread's, whose window this thread has.
    /// 0: none.
    pub(super) fn asking(&self, tid: u32) -> u32 {
        let innermost = |of: &dyn Fn(&Question) -> bool| self.questions.iter().rev().find(|q| of(q)).map(|q| q.help);
        innermost(&|q| q.tid == tid).or_else(|| innermost(&|_| true)).unwrap_or(0)
    }

    /// Question `id` ended with `hddf` for its answer (0: with none): that
    /// text, when it is one of the instance's. What else its thread began
    /// for the instance meanwhile goes: nobody could free it any more.
    pub(super) fn answered(&mut self, id: u32, hddf: u32) -> Option<DdfPart> {
        let at = self.questions.iter().rposition(|q| q.id == id)?;
        let q = self.questions.remove(at);
        let part = if self.texts.get(&hddf).is_some_and(|t| t.help == q.help) { self.take(hddf) } else { None };
        self.texts.retain(|_, t| !(t.help == q.help && t.tid == q.tid && t.begun > q.begun));
        part
    }

    fn begin(&mut self, tid: u32, help: u32) -> Option<u32> {
        if self.texts.len() >= MAX_TEXTS { return None; }
        let next = |h: u32| if (FIRST_HDDF..LAST_HDDF).contains(&h) { h + 1 } else { FIRST_HDDF };
        let mut h = next(self.last);
        while self.texts.contains_key(&h) { h = next(h); }
        self.last = h;
        self.begun += 1;
        self.texts.insert(h, Making { help, tid, begun: self.begun, text: DdfText::default(), pictures: Vec::new() });
        Some(h)
    }

    /// The text `hddf`, no longer the program's.
    pub(super) fn take(&mut self, hddf: u32) -> Option<DdfPart> {
        let Making { text, pictures, .. } = self.texts.remove(&hddf)?;
        let DdfLines { lines, fonts } = text.finish();
        let fonts = fonts.iter().map(|f| {
            FontSpec::from_facename(&String::from_utf8_lossy(&f.face), false, false, points_to_px(f.height))
        }).collect();
        Some(DdfPart { lines, fonts, pictures })
    }

    /// Thread `tid` ended: its questions have no answer.
    pub(super) fn forget_thread(&mut self, tid: u32) {
        while let Some(id) = self.questions.iter().rev().find(|q| q.tid == tid).map(|q| q.id) { self.answered(id, 0); }
    }

    /// The help instances `doomed` are gone.
    pub(super) fn forget_windows(&mut self, doomed: &[u32]) {
        self.texts.retain(|_, t| !doomed.contains(&t.help));
        self.questions.retain(|q| !doomed.contains(&q.help));
    }
}

/// The smallest part of `picture` that has pels other than `page`.
fn drawn_part(picture: &HelpBitmap, page: u32) -> Option<HelpBitmap> {
    let width = picture.width as usize;
    let rows = || picture.rgb.chunks_exact(width);
    let is_drawn = |p: &u32| *p != page;
    let top = rows().position(|r| r.iter().any(is_drawn))?;
    let bottom = rows().rposition(|r| r.iter().any(is_drawn))?;
    let left = rows().filter_map(|r| r.iter().position(is_drawn)).min()?;
    let right = rows().filter_map(|r| r.iter().rposition(is_drawn)).max()?;
    let rgb = rows().take(bottom + 1).skip(top).flat_map(|r| &r[left..=right]).copied().collect();
    Some(HelpBitmap { width: (right - left + 1) as u32, height: (bottom - top + 1) as u32, rgb })
}

/// `picture` as large as fits in `cx` by `cy` pels with its proportions.
fn fitted(picture: &HelpBitmap, cx: u32, cy: u32) -> HelpBitmap {
    let (w, h) = (u64::from(picture.width), u64::from(picture.height));
    let (cx, cy) = (u64::from(cx), u64::from(cy));
    // The narrower of the two fits both ways.
    let (width, height) = if cx * h <= cy * w { (cx, (cx * h / w).max(1)) } else { ((cy * w / h).max(1), cy) };
    let rgb = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| picture.rgb[((y * h / height) * w + x * w / width) as usize]).collect();
    HelpBitmap { width: width as u32, height: height as u32, rgb }
}

impl Loader {
    /// What a `Ddf…` call returns: TRUE, or FALSE with its error.
    fn ddf_done(&self, tid: u32, done: Result<(), u32>) -> u32 {
        match done {
            Ok(()) => 1,
            Err(code) => self.pm_fail_value(tid, code, 0),
        }
    }

    /// Change text `hddf` by `f`.
    fn with_ddf(&self, tid: u32, hddf: u32, f: impl FnOnce(&mut DdfText) -> Result<(), u32>) -> u32 {
        let done = self.shared.window_mgr.lock_or_recover().help.ddf.texts.get_mut(&hddf)
            .ok_or(HMERR_DDF_INVALID_DDF).and_then(|m| f(&mut m.text));
        self.ddf_done(tid, done)
    }

    /// A string of the program's in UTF-8.
    fn ddf_string(&self, p: GuestPtr) -> Result<Vec<u8>, u32> {
        let raw = self.ddf_bytes(p)?;
        Ok(cp_decode(&raw, self.process_codepage()).into_bytes())
    }

    fn ddf_bytes(&self, p: GuestPtr) -> Result<Vec<u8>, u32> {
        if let Some(text) = self.cstr_at(p, MAX_PANEL_TEXT) { return Ok(text); }
        // Longer than any text may be, or none of the program's.
        Err(if !p.is_null() && self.read_at::<u8>(p).is_some() { HMERR_DDF_MEMORY } else { HMERR_DDF_INVALID_PARM })
    }

    /// Both strings of a call, then `f`.
    fn with_ddf_strings(&self, tid: u32, hddf: u32, texts: Result<(Vec<u8>, Vec<u8>), u32>,
                        f: impl FnOnce(&mut DdfText, &[u8], &[u8]) -> Result<(), u32>) -> u32 {
        self.with_ddf(tid, hddf, |t| {
            let (a, b) = texts?;
            f(t, &a, &b)
        })
    }

    /// `DdfInitialize(hwndHelpInstance, cbBuffer, ulIncrement)` → HDDF. The
    /// text grows as it is made; of the sizes only the bounds matter.
    pub(super) fn ddf_initialize(&self, tid: u32, help: u32, buffer: u32, increment: u32) -> u32 {
        let begun = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if !wm.help.is_instance(help) { Err(HMERR_DDF_HINSTANCE) }
            else if buffer > MAX_BUFFER { Err(HMERR_DDF_EXCEED_MAX_LENGTH) }
            else if increment > MAX_BUFFER { Err(HMERR_DDF_EXCEED_MAX_INC) }
            else { wm.help.ddf.begin(tid, help).ok_or(HMERR_DDF_MEMORY) }
        };
        begun.unwrap_or_else(|code| self.pm_fail_value(tid, code, 0))
    }

    /// `DdfText(hddf, pszText)`.
    pub(super) fn ddf_text(&self, tid: u32, hddf: u32, text: GuestPtr) -> u32 {
        let text = self.ddf_string(text);
        self.with_ddf(tid, hddf, |t| t.text(&text?))
    }

    /// `DdfPara(hddf)`.
    pub(super) fn ddf_para(&self, tid: u32, hddf: u32) -> u32 { self.with_ddf(tid, hddf, DdfText::para) }

    /// `DdfSetFormat(hddf, fFormatType)`.
    pub(super) fn ddf_set_format(&self, tid: u32, hddf: u32, on: u32) -> u32 {
        self.with_ddf(tid, hddf, |t| t.set_format(on != 0))
    }

    /// `DdfSetTextAlign(hddf, fAlign)`.
    pub(super) fn ddf_set_text_align(&self, tid: u32, hddf: u32, align: u32) -> u32 {
        self.with_ddf(tid, hddf, |t| t.set_text_align(align))
    }

    /// `DdfSetColor(hddf, fBackColor, fForColor)`.
    pub(super) fn ddf_set_color(&self, tid: u32, hddf: u32, back: u32, fore: u32) -> u32 {
        self.with_ddf(tid, hddf, |t| t.set_color(back, fore))
    }

    /// `DdfSetFontStyle(hddf, fFontStyle)`.
    pub(super) fn ddf_set_font_style(&self, tid: u32, hddf: u32, style: u32) -> u32 {
        self.with_ddf(tid, hddf, |t| t.set_font_style(style))
    }

    /// `DdfSetFont(hddf, pszFaceName, ulWidth, ulHeight)`.
    pub(super) fn ddf_set_font(&self, tid: u32, hddf: u32, face: GuestPtr, (width, height): (u32, u32)) -> u32 {
        let face = if face.is_null() { Ok(None) } else { self.ddf_string(face).map(Some) };
        self.with_ddf(tid, hddf, |t| {
            let face = face?;
            if face.as_ref().is_some_and(|f| f.len() > MAX_FACE_NAME) { return Err(HMERR_DDF_INVALID_PARM); }
            t.set_font(face.as_deref(), width, height)
        })
    }

    /// `DdfInform(hddf, pszText, resInformNumber)`.
    pub(super) fn ddf_inform(&self, tid: u32, hddf: u32, text: GuestPtr, res: u32) -> u32 {
        let text = self.ddf_string(text);
        self.with_ddf(tid, hddf, |t| t.inform(&text?, res))
    }

    /// `DdfHyperText(hddf, pszText, pszReference, fReferenceType)`. A
    /// panel's name stays in the program's codepage, as in the help file.
    pub(super) fn ddf_hyper_text(&self, tid: u32, hddf: u32, text: GuestPtr, reference: GuestPtr, kind: u32) -> u32 {
        let texts = self.ddf_string(text).and_then(|t| Ok((t, self.ddf_bytes(reference)?)));
        self.with_ddf_strings(tid, hddf, texts, |t, text, reference| t.hyper_text(text, reference, kind))
    }

    /// `DdfBeginList(hddf, ulWidthDT, fBreakType, fSpacing)`.
    pub(super) fn ddf_begin_list(&self, tid: u32, hddf: u32, width: u32, (breaks, spacing): (u32, u32)) -> u32 {
        self.with_ddf(tid, hddf, |t| t.begin_list(width, breaks, spacing))
    }

    /// `DdfListItem(hddf, pszTerm, pszDescription)`.
    pub(super) fn ddf_list_item(&self, tid: u32, hddf: u32, term: GuestPtr, description: GuestPtr) -> u32 {
        let texts = self.ddf_string(term).and_then(|t| Ok((t, self.ddf_string(description)?)));
        self.with_ddf_strings(tid, hddf, texts, DdfText::list_item)
    }

    /// `DdfEndList(hddf)`.
    pub(super) fn ddf_end_list(&self, tid: u32, hddf: u32) -> u32 { self.with_ddf(tid, hddf, DdfText::end_list) }

    /// `DdfBitmap(hddf, hbm, fAlign)`.
    pub(super) fn ddf_bitmap(&self, tid: u32, hddf: u32, hbm: u32, align: u32) -> u32 {
        let done = (|| {
            self.ddf_exists(hddf)?;
            let flags = DdfText::picture_align(align)?;
            self.ddf_picture(hddf, self.copied_bitmap(hbm)?, flags)
        })();
        self.ddf_done(tid, done)
    }

    /// `DdfMetafile(hddf, hmf, prclRect)`.
    pub(super) fn ddf_metafile(&self, tid: u32, hddf: u32, hmf: u32, rect: GuestPtr) -> u32 {
        let done = (|| {
            self.ddf_exists(hddf)?;
            let size = if rect.is_null() { None } else {
                let r = self.read_rectl_at(rect).ok_or(HMERR_DDF_INVALID_PARM)?;
                let side = |from: i32, to: i32| to.checked_sub(from).and_then(|d| u32::try_from(d).ok())
                    .filter(|d| (1..=MAX_SIDE).contains(d)).ok_or(HMERR_DDF_INVALID_PARM);
                Some((side(r.x_left, r.x_right)?, side(r.y_bottom, r.y_top)?))
            };
            let page = self.shared.window_mgr.lock_or_recover().metafiles.get(hmf).map(|m| m.bitmap).ok_or(HMERR_DDF_INVALID_PARM)?;
            let page = self.copied_bitmap(page)?;
            // One with no drawing adds nothing.
            let Some(drawn) = drawn_part(&page, PAGE_WHITE) else { return Ok(()) };
            self.ddf_picture(hddf, size.map_or(drawn.clone(), |(cx, cy)| fitted(&drawn, cx, cy)), ART_LEFT)
        })();
        self.ddf_done(tid, done)
    }

    fn ddf_exists(&self, hddf: u32) -> Result<(), u32> {
        if self.shared.window_mgr.lock_or_recover().help.ddf.texts.contains_key(&hddf) { Ok(()) } else { Err(HMERR_DDF_INVALID_DDF) }
    }

    /// A copy of bitmap `hbm`.
    fn copied_bitmap(&self, hbm: u32) -> Result<HelpBitmap, u32> {
        let surface = self.shared.window_mgr.lock_or_recover().bitmaps.get(&hbm).map(|b| b.surface.clone()).ok_or(HMERR_DDF_INVALID_PARM)?;
        let s = surface.lock_or_recover();
        if s.width == 0 || s.height == 0 || s.width > MAX_SIDE || s.height > MAX_SIDE { return Err(HMERR_DDF_MEMORY); }
        let rgb: Vec<u32> = (0..s.height as i32).rev().filter_map(|y| s.row_pels(y)).flatten().collect();
        if rgb.len() as u64 != pels(s.width, s.height) { return Err(HMERR_DDF_MEMORY); }
        Ok(HelpBitmap { width: s.width, height: s.height, rgb })
    }

    /// Put `picture` into text `hddf`.
    fn ddf_picture(&self, hddf: u32, picture: HelpBitmap, flags: u8) -> Result<(), u32> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let texts = &mut wm.help.ddf.texts;
        let all: u64 = texts.values().map(Making::pels).sum();
        let m = texts.get_mut(&hddf).ok_or(HMERR_DDF_INVALID_DDF)?;
        let size = pels(picture.width, picture.height);
        if m.pictures.len() >= MAX_PAGE_IMAGES || m.pels() + size > MAX_PAGE_PELS || all + size > MAX_TEXTS_PELS { return Err(HMERR_DDF_MEMORY); }
        m.text.picture(flags)?;
        m.pictures.push(Arc::new(picture));
        Ok(())
    }
}

/// The longest name of a face (`FACESIZE` is 32; a host font's may be
/// longer).
const MAX_FACE_NAME: usize = 128;

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::helpmgr::tests::an_instance;

    const TID: u32 = 1;
    const AT: u32 = 0x0020_0000;

    fn put(l: &Loader, at: u32, text: &[u8]) -> GuestPtr {
        l.guest_write_bytes(at, &[text, b"\0"].concat()).unwrap();
        GuestPtr::Narrow(at)
    }

    fn error(l: &Loader) -> u32 { l.shared.pm_errors.take(TID) & 0xFFFF }

    #[test]
    fn a_text_is_made_by_handle_and_ends_with_its_instance() {
        let l = Loader::new_mock();
        let help = an_instance(&l);
        for (h, buffer, increment, code) in [(help + 1, 0, 0, HMERR_DDF_HINSTANCE), (help, MAX_BUFFER + 1, 0, HMERR_DDF_EXCEED_MAX_LENGTH),
                                             (help, 0, MAX_BUFFER + 1, HMERR_DDF_EXCEED_MAX_INC)] {
            assert_eq!((l.ddf_initialize(TID, h, buffer, increment), error(&l)), (0, code));
        }
        let hddf = l.ddf_initialize(TID, help, MAX_BUFFER, MAX_BUFFER);
        assert_ne!(hddf, 0);
        // The program's codepage (437 here) becomes UTF-8.
        assert_eq!(l.ddf_text(TID, hddf, put(&l, AT, b"Sm\x94rg\x86s")), 1);
        assert_eq!((l.ddf_text(TID, hddf + 1, GuestPtr::Narrow(AT)), error(&l)), (0, HMERR_DDF_INVALID_DDF));
        assert_eq!((l.ddf_text(TID, hddf, GuestPtr::Narrow(0)), error(&l)), (0, HMERR_DDF_INVALID_PARM));
        let part = l.shared.window_mgr.lock_or_recover().help.ddf.take(hddf).unwrap();
        assert_eq!(part.lines[0].spans[0].text, "Smörgås".as_bytes());
        assert_eq!((l.ddf_para(TID, hddf), error(&l)), (0, HMERR_DDF_INVALID_DDF), "a taken text is no longer the program's");
        let made: Vec<u32> = (0..MAX_TEXTS).map(|_| l.ddf_initialize(TID, help, 0, 0)).collect();
        assert!(!made.contains(&0) && !made.contains(&hddf));
        assert_eq!((l.ddf_initialize(TID, help, 0, 0), error(&l)), (0, HMERR_DDF_MEMORY));
        l.win_destroy_help_instance(TID, help);
        assert!(l.shared.window_mgr.lock_or_recover().help.ddf.texts.is_empty());
    }

    /// A question is its thread's and its instance's; what was begun for it
    /// ends with it.
    #[test]
    fn a_question_takes_its_own_text_and_leaves_none() {
        let (one, two) = (10, 20);
        let mut d = DdfTexts::default();
        let early = d.begin(TID, one).unwrap();
        let (outer, inner) = (d.ask(TID, one), d.ask(TID, two));
        let other = d.ask(TID + 1, one);
        assert_eq!((d.asking(TID), d.asking(TID + 1), d.asking(TID + 2)), (two, one, one));
        let of = |d: &mut DdfTexts, tid: u32, help: u32| d.begin(tid, help).unwrap();
        let (outers, inners, left, others) = (of(&mut d, TID, one), of(&mut d, TID, two), of(&mut d, TID, two), of(&mut d, TID + 1, one));
        assert!(d.answered(inner, outers).is_none(), "another instance's");
        assert!(d.texts.contains_key(&outers) && !d.texts.contains_key(&inners) && !d.texts.contains_key(&left));
        assert_eq!(d.asking(TID), one);
        assert!(d.answered(outer, outers).is_some() && d.answered(outer, early).is_none(), "once");
        assert_eq!(d.asking(TID), one, "another thread's, whose window this one may have");
        assert!(d.texts.contains_key(&early) && d.texts.contains_key(&others));
        assert!(d.answered(other, 0).is_none());
        assert_eq!((d.asking(TID), d.texts.len()), (0, 1), "the one begun before any question is the program's yet");
        d.ask(TID, one);
        d.forget_windows(&[one]);
        assert_eq!((d.asking(TID), d.texts.len()), (0, 0));
    }

    #[test]
    fn every_call_reaches_its_text() {
        let l = Loader::new_mock();
        let h = l.ddf_initialize(TID, an_instance(&l), 0, 0);
        let (a, b) = (put(&l, AT, b"one"), put(&l, AT + 64, b"12"));
        for (name, done) in [
            ("DdfPara", l.ddf_para(TID, h)), ("DdfSetFormat", l.ddf_set_format(TID, h, 0)), ("DdfSetFormat", l.ddf_set_format(TID, h, 1)),
            ("DdfSetTextAlign", l.ddf_set_text_align(TID, h, 3)), ("DdfSetColor", l.ddf_set_color(TID, h, 15, 1)),
            ("DdfSetFont", l.ddf_set_font(TID, h, a, (10, 20))), ("DdfSetFont", l.ddf_set_font(TID, h, GuestPtr::Narrow(0), (0, 0))),
            ("DdfSetFontStyle", l.ddf_set_font_style(TID, h, 0x21)), ("DdfInform", l.ddf_inform(TID, h, a, 5)),
            ("DdfHyperText", l.ddf_hyper_text(TID, h, a, b, REFERENCE_BY_RES)), ("DdfBeginList", l.ddf_begin_list(TID, h, 10, (1, 1))),
            ("DdfListItem", l.ddf_list_item(TID, h, a, b)), ("DdfEndList", l.ddf_end_list(TID, h)),
        ] {
            assert_eq!(done, 1, "{name}");
        }
        assert_eq!((l.ddf_end_list(TID, h), error(&l)), (0, HMERR_DDF_LIST_UNINITIALIZED));
        let part = l.shared.window_mgr.lock_or_recover().help.ddf.take(h).unwrap();
        assert_eq!(part.fonts.len(), 1);
        assert_eq!(super::super::ipf_file::lines_text(&part.lines, super::super::ipf_file::TextKind::Utf8), b"oneone\r\none       12\r\n");
    }

    #[test]
    fn pictures_are_copied_top_row_first() {
        let l = Loader::new_mock();
        let h = l.ddf_initialize(TID, an_instance(&l), 0, 0);
        let hbm = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let mut picture = crate::gui::surface::Surface::new(3, 2);
            picture.put_row(0, &[0x00FF_FFFF, 0x00FF_FFFF, 0]);
            picture.put_row(1, &[0, 0x0000_00FF, 0]);
            wm.create_bitmap(picture, 24, 1)
        };
        assert_eq!(l.ddf_bitmap(TID, h, hbm, 1), 1);
        assert_eq!((l.ddf_bitmap(TID, h, hbm, 0), error(&l)), (0, HMERR_DDF_ALIGN_TYPE));
        assert_eq!((l.ddf_bitmap(TID, h, 0x1234, 1), error(&l)), (0, HMERR_DDF_INVALID_PARM));
        assert_eq!((l.ddf_metafile(TID, h, 0x1234, GuestPtr::Narrow(0)), error(&l)), (0, HMERR_DDF_INVALID_PARM));
        // More than a page may have.
        let bounded = l.ddf_initialize(TID, an_instance(&l), 0, 0);
        assert!((0..MAX_PAGE_IMAGES).all(|_| l.ddf_bitmap(TID, bounded, hbm, 1) == 1));
        assert_eq!((l.ddf_bitmap(TID, bounded, hbm, 1), error(&l)), (0, HMERR_DDF_MEMORY));
        let part = l.shared.window_mgr.lock_or_recover().help.ddf.take(h).unwrap();
        assert_eq!(part.pictures[0].rgb, [0, 0xFF, 0, 0xFF_FFFF, 0xFF_FFFF, 0], "row 1 is the upper one");
    }

    #[test]
    fn a_metafile_is_cut_to_its_drawing_and_fitted() {
        let mut rgb = vec![PAGE_WHITE; 30];
        for i in [13, 14, 19, 20] { rgb[i] = 7; }
        let page = HelpBitmap { width: 6, height: 5, rgb };
        let drawn = drawn_part(&page, PAGE_WHITE).unwrap();
        assert_eq!((drawn.width, drawn.height, drawn.rgb.as_slice()), (2, 2, &[7; 4][..]));
        assert!(drawn_part(&HelpBitmap { width: 1, height: 1, rgb: vec![PAGE_WHITE] }, PAGE_WHITE).is_none());
        let wide = HelpBitmap { width: 4, height: 2, rgb: (0..8).collect() };
        let f = fitted(&wide, 2, 100);
        assert_eq!((f.width, f.height, f.rgb), (2, 1, vec![0, 2]));
        let f = fitted(&wide, 100, 4);
        assert_eq!((f.width, f.height), (8, 4));
    }
}
