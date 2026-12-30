// SPDX-License-Identifier: GPL-3.0-or-later
//
// PGL beside GPI ("OpenGL on OS/2 Warp", ADR-0217): GPI drawing into an
// indirect context's front buffer, by a bitmap in a memory presentation
// space, and display lists of the glyphs of GPI's fonts.

use super::mutex_ext::MutexExt;
use super::opengl::{Context, OpenGl, Program};
use super::opengl_pgl::Present;
use super::pm_fontdlg::{choice_from_fattrs, FATTRS_SIZE};
use super::pm_types::{DeviceContext, DrawTarget};
use super::Loader;
use crate::gpu::gl::tables::o;
use crate::gpu::gl::wire::Message;
use crate::gpu::gl::{call, own, Param};
use crate::gui::font::{self, FontSpec};
use crate::gui::surface::Surface;

/// The most lists one call makes: a font's characters.
const MAX_GLYPHS: u32 = 0x1_0000;
const LIST_INDEX: u32 = 0x0B33;
const COMPILE: u64 = 0x1300;
/// `GL_COLOR_BUFFER_BIT`: the group the buffers drawn into are in.
const COLOR_BUFFER_BIT: u32 = 0x4000;
const OPAQUE: u32 = 0xFF00_0000;
const BITMAP_BITS: u16 = 24;
/// A pel at least half covered is one of a glyph's bitmap.
const COVERED: u8 = 0x80;
/// Where `usCodePage` is in a `FATTRS`.
const FATTRS_CODEPAGE: usize = 42;

/// What GPI draws into: the front buffer's picture as a bitmap.
pub(super) struct Gpi {
    hdc: u32,
    hps: u32,
    bitmap: u32,
    size: (u32, u32),
    /// The window whose picture it has since `pglWaitGL` or
    /// `pglGrabFrontBitmap`, until `pglWaitPM` gives it back.
    drawn_on: Option<u32>,
    /// The bitmap's generation when it got OpenGL's picture.
    taken_at: Option<u64>,
    pub(super) is_grabbed: bool,
}

/// A character's bitmap for `glBitmap`: the lowest row first, a byte's
/// highest bit its left pel.
#[derive(Debug, PartialEq)]
struct Glyph { width: usize, height: usize, left: i32, below: i32, advance: f32, bits: Vec<u8> }

fn glyph(ch: char, spec: FontSpec) -> Glyph {
    let mut text = [0; 4];
    let text: &str = ch.encode_utf8(&mut text);
    let advance = font::char_advance(ch, spec);
    // (Some glyphs reach outside their box.)
    let margin = usize::from(spec.px) + 2;
    let (w, h) = (advance.ceil().max(0.0) as usize + 2 * margin, 3 * margin);
    let mut covered = vec![0u32; w * h];
    font::draw_text_with(&mut covered, w, h, margin as i32, 2 * margin as i32, text, spec, |pel, cov| *pel = u32::from(cov >= COVERED));
    let rows: Vec<&[u32]> = covered.chunks(w).collect();
    let used = |row: &&[u32]| row.contains(&1);
    let advance = advance.round();
    let (Some(top), Some(bottom)) = (rows.iter().position(used), rows.iter().rposition(used)) else {
        return Glyph { width: 0, height: 0, left: 0, below: 0, advance, bits: Vec::new() };
    };
    let columns = |c: &usize| rows.iter().any(|r| r[*c] == 1);
    let (left, right) = ((0..w).find(columns).unwrap_or(0), (0..w).rev().find(columns).unwrap_or(0));
    let bits = rows[top..=bottom].iter().rev().flat_map(|row| {
        row[left..=right].chunks(8).map(|eight| eight.iter().enumerate().fold(0u8, |b, (i, &on)| b | (on as u8) << (7 - i)))
    }).collect();
    Glyph { width: right - left + 1, height: bottom - top + 1, left: left as i32 - margin as i32, below: bottom as i32 + 1 - 2 * margin as i32, advance, bits }
}

/// The character `code` of codepage `cp`: one byte, or a lead byte and the
/// one after it; `None` when there is none.
fn character(code: u32, cp: u32) -> Option<char> {
    let bytes = match code { 0..=0xFF => vec![code as u8], 0x100..=0xFFFF => vec![(code >> 8) as u8, code as u8], _ => return None };
    let text = super::codepage::cp_decode_strict(&bytes, cp)?;
    let mut of = text.chars();
    of.next().filter(|c| of.next().is_none() && !c.is_control())
}

/// The message of a `gl` call with these values and, last, `data`.
fn message(ordinal: u32, values: &[u64], data: Option<&[u8]>) -> Option<Message> {
    let mut m = Message::new(ordinal);
    for (p, &v) in call(ordinal)?.1.params.iter().zip(values) { if let Param::Value(ty) = p { m.value(*ty, v); } }
    if data.is_some() { m.data(data); }
    Some(m)
}

/// Display lists `base` and on, one for each character from `first` on.
fn make_lists(context: &Context, spec: FontSpec, cp: u32, first: u32, count: u32, base: u32) -> Option<()> {
    for (code, list) in (first..first.checked_add(count)?).zip(base..=u32::MAX) {
        context.values(o::glNewList, &[u64::from(list), COMPILE]);
        if let Some(g) = character(code, cp).map(|ch| glyph(ch, spec)) {
            let at = [-g.left as f32, g.below as f32, g.advance, 0.0].map(|v| u64::from(v.to_bits()));
            let values = [&[g.width as u64, g.height as u64][..], &at].concat();
            context.queue(message(o::glBitmap, &values, Some(&g.bits))?);
        }
        context.values(o::glEndList, &[]);
    }
    Some(())
}

impl Loader {
    /// `pglUseFont`: the lists of a logical font of `hps`; without it there,
    /// of the one its attributes describe.
    pub(super) fn pgl_use_font(&self, program: Program, a: &[u64]) -> bool {
        let word = |i: usize| a.get(i).map_or(0, |&v| v as u32);
        let Some(attributes) = program.read(a[2], FATTRS_SIZE) else { return false };
        let known = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(ps) = wm.ps_map.get(&word(1)) else { return false };
            ps.log_fonts.get(&word(3)).map(|f| f.font.spec)
        };
        let spec = known.unwrap_or_else(|| choice_from_fattrs(&attributes).spec());
        let cp = u32::from(u16::from_le_bytes([attributes[FATTRS_CODEPAGE], attributes[FATTRS_CODEPAGE + 1]]));
        self.pgl_lists(spec, if cp != 0 { cp } else { self.ps_codepage(word(1)) }, word(4), word(5), word(6))
    }

    /// `pglUsePMBitmapFont`, which names no presentation space: the logical
    /// font `id` of the one made last that has it; 0 is the system's font.
    pub(super) fn pgl_use_font_of_id(&self, id: u32, first: u32, count: u32, base: u32) -> bool {
        let found = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.ps_map.values().filter(|ps| ps.log_fonts.contains_key(&id)).max_by_key(|ps| ps.hps).map(|ps| (ps.hps, ps.log_fonts[&id].font.spec))
        };
        let (hps, spec) = match found { Some(f) => f, None if id == 0 => (0, FontSpec::system()), None => return false };
        self.pgl_lists(spec, self.ps_codepage(hps), first, count, base)
    }

    fn pgl_lists(&self, spec: FontSpec, cp: u32, first: u32, count: u32, base: u32) -> bool {
        if count > MAX_GLYPHS || first.checked_add(count).is_none() || base == 0 { return false; }
        let mut state = self.shared.opengl.lock_or_recover();
        let Some(context) = state.context() else { return false };
        // (In a list the program makes, no other can be made.)
        if context.integer(LIST_INDEX) != Some(0) { return false; }
        make_lists(context, spec, cp, first, count, base).is_some()
    }

    /// The front buffer of the current window as a bitmap, for GPI;
    /// `None` without a current context, or with a direct one.
    fn pgl_front(&self, state: &mut OpenGl) -> Option<(u32, u32)> {
        self.opengl_follow_window(state);
        let (id, hwnd) = state.current?;
        let context = state.contexts.get_mut(&id).filter(|c| !c.is_direct)?;
        if context.ask(Message::of_words(own::PRESENT, &[id, hwnd, 1]))?.answer.value == 0 { return None; }
        let picture = context.pictures.get(&hwnd)?.clone();
        let size = (picture.width(), picture.height());
        let gpi = self.pgl_gpi(&mut context.gpi, size)?;
        // What GPI drew and nobody has brought back yet stays.
        if gpi.drawn_on != Some(hwnd) || !self.pgl_has_drawn(gpi) {
            self.draw_picture(DrawTarget::Bitmap(gpi.bitmap), &picture, size.1);
            gpi.taken_at = self.pgl_generation(gpi.bitmap);
        }
        gpi.drawn_on = Some(hwnd);
        Some((gpi.hps, gpi.bitmap))
    }

    fn pgl_generation(&self, bitmap: u32) -> Option<u64> {
        let surface = self.shared.window_mgr.lock_or_recover().bitmaps.get(&bitmap)?.surface.clone();
        let generation = surface.lock_or_recover().generation();
        Some(generation)
    }

    /// Whether GPI changed the bitmap since it was given OpenGL's picture.
    fn pgl_has_drawn(&self, gpi: &Gpi) -> bool { self.pgl_generation(gpi.bitmap) != gpi.taken_at }

    /// The presentation space and its bitmap, made anew when they are gone
    /// or, the bitmap, of another size.
    fn pgl_gpi<'a>(&self, gpi: &'a mut Option<Gpi>, size: (u32, u32)) -> Option<&'a mut Gpi> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let is_whole = gpi.as_ref().is_some_and(|g| wm.ps_map.get(&g.hps).is_some_and(|ps| ps.hdc == g.hdc) && wm.dcs.contains_key(&g.hdc));
        if !is_whole {
            if let Some(old) = gpi.take() { old.remove(&mut wm); }
            let (hdc, hps) = (wm.open_dc(DeviceContext::Memory), wm.create_ps(0));
            wm.ps_map.get_mut(&hps)?.hdc = hdc;
            *gpi = Some(Gpi { hdc, hps, bitmap: 0, size, drawn_on: None, taken_at: None, is_grabbed: false });
        }
        let g = gpi.as_mut()?;
        if g.size != size || !wm.bitmaps.contains_key(&g.bitmap) || wm.ps_map.get(&g.hps).is_none_or(|ps| ps.bitmap != g.bitmap) {
            if wm.bitmap_owner(g.bitmap).is_none_or(|ps| ps == g.hps) { wm.remove_bitmap(g.bitmap); }
            if !wm.bitmap_room(size.0, size.1) { return None; }
            (g.bitmap, g.size, g.drawn_on) = (wm.create_bitmap(Surface::new(size.0, size.1), BITMAP_BITS, 1), size, None);
            wm.ps_map.get_mut(&g.hps)?.bitmap = g.bitmap;
        }
        Some(g)
    }

    /// `pglWaitGL`: where GPI draws into OpenGL's picture, or 0.
    pub(super) fn pgl_wait_gl(&self) -> u32 {
        let mut state = self.shared.opengl.lock_or_recover();
        self.pgl_front(&mut state).map_or(0, |(hps, _)| hps)
    }

    /// `pglGrabFrontBitmap`; the window's buffers keep their size until it
    /// is released.
    pub(super) fn pgl_grab(&self) -> Option<(u32, u32)> {
        let mut state = self.shared.opengl.lock_or_recover();
        let of = self.pgl_front(&mut state)?;
        state.context()?.gpi.as_mut()?.is_grabbed = true;
        Some(of)
    }

    /// `pglReleaseFrontBitmap`: whether one was grabbed.
    pub(super) fn pgl_release(&self) -> bool {
        let mut state = self.shared.opengl.lock_or_recover();
        state.context().and_then(|c| c.gpi.as_mut()).is_some_and(|g| std::mem::replace(&mut g.is_grabbed, false))
    }

    /// `pglWaitPM`: what GPI drew becomes the front buffer's, and is shown.
    pub(super) fn pgl_wait_pm(&self) -> Option<Present> {
        let mut state = self.shared.opengl.lock_or_recover();
        let (id, hwnd) = state.current?;
        let context = state.context()?;
        let gpi = context.gpi.as_mut()?;
        gpi.drawn_on.take_if(|w| *w == hwnd)?;
        // (Without a drawing, OpenGL's own may be newer.)
        if !self.pgl_has_drawn(gpi) { return None; }
        let (bitmap, (w, h)) = (gpi.bitmap, gpi.size);
        let surface = self.shared.window_mgr.lock_or_recover().bitmaps.get(&bitmap)?.surface.clone();
        let pels: Vec<u32> = {
            let surface = surface.lock_or_recover();
            (0..h as i32).filter_map(|y| surface.row_pels(y)).flatten().map(|p| p | OPAQUE).collect()
        };
        let mut m = Message::of_words(own::PUT, &[id, hwnd, w, h]);
        m.data(Some(bytemuck::cast_slice(&pels)));
        context.queue(m);
        if context.ask(Message::of_words(own::PRESENT, &[id, hwnd, 1]))?.answer.value == 0 { return None; }
        Some(Present::new(hwnd, context.pictures.get(&hwnd)?.clone(), None))
    }

    /// `pglCopyContext`: not to the current context.
    pub(super) fn pgl_copy(&self, from: u32, to: u32, mask: u32) -> bool {
        let mut state = self.shared.opengl.lock_or_recover();
        if state.current.is_some_and(|c| c.0 == to) { return false; }
        let (Some(a), Some(b)) = (state.contexts.get(&from), state.contexts.get(&to)) else { return false };
        // (Then one takes nothing else, and no driver leaves it so well.)
        if a.is_begun || b.is_begun { return false; }
        // (Not one of a graphics process that is gone.)
        if !std::sync::Arc::ptr_eq(&a.link, &b.link) { return false; }
        let is_copied = a.ask(Message::of_words(own::COPY, &[from, to, mask])).is_some_and(|r| r.answer.value != 0);
        let shows_front = mask & COLOR_BUFFER_BIT != 0 && a.shows_front && a.is_double == b.is_double;
        if is_copied && shows_front && let Some(b) = state.contexts.get_mut(&to) { b.shows_front = true; }
        is_copied
    }

    /// A context is gone, and what GPI drew into for it.
    pub(super) fn pgl_drop_gpi(&self, gpi: Option<Gpi>) {
        if let Some(g) = gpi { g.remove(&mut self.shared.window_mgr.lock_or_recover()); }
    }
}

impl Gpi {
    fn remove(self, wm: &mut super::pm_types::WindowManager) {
        if wm.bitmap_owner(self.bitmap).is_none_or(|ps| ps == self.hps) { wm.remove_bitmap(self.bitmap); }
        wm.remove_ps(self.hps);
        wm.dcs.remove(&self.hdc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glyph_is_a_bitmap_from_its_baseline() {
        let spec = FontSpec::system();
        let (l, p, blank) = (glyph('l', spec), glyph('p', spec), glyph(' ', spec));
        assert!(l.height > l.width && l.below <= 0 && l.advance >= 1.0, "{l:?}");
        assert!(p.below > 0, "p reaches below the line: {p:?}");
        assert_eq!((blank.width, blank.bits.len()), (0, 0));
        assert_eq!(blank.advance, font::char_advance(' ', spec).round());
        assert_eq!(p.bits.len(), p.width.div_ceil(8) * p.height);
        // An L's foot is its lowest row, which comes first.
        let foot = glyph('L', FontSpec { px: 40, ..spec });
        let row = |r: usize| foot.bits[r * foot.width.div_ceil(8)..][..foot.width.div_ceil(8)].iter().map(|b| b.count_ones()).sum::<u32>();
        assert!(row(0) as usize == foot.width && row(foot.height - 1) < row(0) / 2, "{foot:?}");
    }

    #[test]
    fn characters_are_those_of_the_codepage() {
        assert_eq!(character(0x41, 437), Some('A'));
        assert_eq!(character(0x81, 437), Some('ü'));
        assert_eq!((character(0x88, 932), character(0x1_0000, 437), character(7, 1004)), (None, None, None));
        assert_eq!(character(0x889F, 932), Some('亜'));
    }

    #[test]
    fn a_lists_message_has_its_values_and_bits() {
        assert!(message(o::glBitmap, &[8, 1, 0, 0, 0, 0], Some(&[1])).is_some());
        assert!(message(u32::MAX, &[], None).is_none());
    }

    /// The presentation space stays while the window changes its size, and
    /// all goes with the context.
    #[test]
    fn gpi_draws_into_a_bitmap_of_the_windows_size() {
        let l = Loader::new_mock();
        let mut gpi = None;
        let count = || { let wm = l.shared.window_mgr.lock_or_recover(); (wm.ps_map.len(), wm.bitmaps.len(), wm.dcs.len()) };
        let before = count();
        let (hps, bitmap) = { let g = l.pgl_gpi(&mut gpi, (30, 20)).unwrap(); g.drawn_on = Some(1); (g.hps, g.bitmap) };
        assert_eq!({ let g = l.pgl_gpi(&mut gpi, (30, 20)).unwrap(); (g.hps, g.bitmap, g.drawn_on) }, (hps, bitmap, Some(1)));
        let g = l.pgl_gpi(&mut gpi, (40, 20)).unwrap();
        assert!(g.hps == hps && g.bitmap != bitmap && g.drawn_on.is_none());
        assert_eq!(count(), (before.0 + 1, before.1 + 1, before.2 + 1));
        // A program that destroys it gets another.
        l.shared.window_mgr.lock_or_recover().remove_ps(hps);
        assert!(l.pgl_gpi(&mut gpi, (40, 20)).unwrap().hps != hps);
        l.pgl_drop_gpi(gpi);
        assert_eq!(count(), before);
    }
}
