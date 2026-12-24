// SPDX-License-Identifier: GPL-3.0-or-later

//! A Warpine process's desktop when the session has a desktop server
//! (ADR-0052): instead of drawing on a window of its own, the process
//! renders each visible frame — client pels, title bar, border, menu bar,
//! text cursor — into a shared pixmap, each open pull-down and pop-up menu
//! into one of their own, and sends the server what it shows (`Update`):
//! the pictures back to front with their places and painted parts, the
//! damaged pixmap areas, its active frame and the frames it raised or
//! lowered.
//!
//! Pictures are rendered exactly as the layered compositor renders its frame
//! textures (`draw_placed_frame`, the same partial updates of changed client
//! pels), so the server's composite matches the in-process one pel for pel.

use std::collections::HashMap;
use std::sync::Arc;

use log::warn;

use crate::desktop::client::DesktopLink;
use crate::desktop::pixmap::{SharedPixmap, MAX_PIXMAP_DIM};
use crate::desktop::proto::{Area, ClientMsg, Item, Update, EFFECT_ICON, EFFECT_MAXIMIZED, EFFECT_NONE, EFFECT_ZOOM, MAX_DAMAGE, MAX_ITEMS, SHADOW_MENU, SHADOW_NONE, SHADOW_PARTS, SHADOW_WHOLE};
use crate::gui::cursor::CursorMark;
use crate::gui::damage::Rect;
use crate::gui::window_effects::State;
use crate::loader::MutexExt;

use super::{copy_rect, cursor_clip, painted_parts, partial_upload, Scene, SceneFrame};
use super::super::{draw_placed_frame, draw_placed_frame_at_scale, desktop_bg, paint_pulldown_at_scale, ChromeCache, FramePlacement};
use crate::gui::surface::Surface;

/// A pixmap this process shares with the server, by id.
struct Shared {
    id: u32,
    pix: SharedPixmap,
}

/// The most pixmaps, and bytes of them, that wait for the update without
/// them; any more are dropped at once, so that the old and the new pictures
/// stay within what the server lets a client hold.
const MAX_LEAVING: usize = 256;
const MAX_LEAVING_BYTES: u64 = 1 << 30;

/// What a frame's picture holds, to tell what must be redrawn.
struct FrameLayer {
    pixmap: Shared,
    size: (i32, i32),
    fb_size: (u32, u32),
    generation: u64,
    cursor: Option<CursorMark>,
    parts: Vec<Rect>,
    /// The open pull-down's picture and its height.
    pulldown: Option<(Shared, (i32, i32))>,
    /// The open cascades' pictures and heights, level by level.
    cascade: Vec<Option<(Shared, (i32, i32))>>,
}

/// The process's side of the shared desktop.
pub(in crate::gui::sdl_renderer) struct RemoteDesktop {
    link: Arc<DesktopLink>,
    /// Host pixels per pel of the pixmaps it shares (ADR-0159 step 2b
    /// part 3: the session's dp; 1 keeps them pels).
    dp: f64,
    size: (u32, u32),
    next_id: u32,
    /// The server the pictures were sent to (`DesktopLink::generation`).
    generation: u32,
    frames: HashMap<u32, FrameLayer>,
    overlay: Option<(Shared, u64)>,
    scratch: Vec<u32>,
    /// Pixmaps no picture is in any more, dropped after the next update:
    /// until then the server shows them.
    leaving: Vec<Shared>,
    /// The last update sent, without its damage, so an unchanged state is
    /// not sent again.
    last: Option<Update>,
    /// The host clipboard text, as the server last reported it.
    pub clipboard: String,
}

impl RemoteDesktop {
    pub fn new(link: Arc<DesktopLink>) -> RemoteDesktop {
        let size = link.size;
        let dp = f64::from(link.scale.dp);
        let generation = link.generation();
        RemoteDesktop { link, generation, dp, size, next_id: 1, frames: HashMap::new(), overlay: None, scratch: Vec::new(), leaving: Vec::new(),
                        last: None, clipboard: String::new() }
    }

    /// Whether the link is with another server than the pictures: then
    /// they are forgotten, and the next `compose` sends all of them
    /// (ADR-0224).
    pub fn on_a_new_server(&mut self) -> bool {
        let now = self.link.generation();
        if now == self.generation { return false; }
        self.generation = now;
        self.frames.clear();
        self.overlay = None;
        self.leaving.clear();
        self.last = None;
        true
    }

    pub fn link(&self) -> &Arc<DesktopLink> { &self.link }

    pub fn size(&self) -> (u32, u32) { self.size }

    pub fn resize(&mut self, w: u32, h: u32) { self.size = (w, h); }

    /// A new pixmap of `w × h` pels, in host pixels at the session's dp,
    /// announced to the server with its memfd.
    fn new_pixmap(&mut self, w: i32, h: i32) -> Option<Shared> {
        let (hw, hh) = (g(w, self.dp), g(h, self.dp));
        let pix = SharedPixmap::create(hw as u32, hh as u32)
            .map_err(|e| warn!("[GUI] no {hw}x{hh} shared pixmap: {e}")).ok()?;
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.link.send_to(self.generation, &ClientMsg::NewPixmap { id, width: hw as u32, height: hh as u32 }, pix.fd());
        Some(Shared { id, pix })
    }

    /// Let `s` go once the server was told what is shown without it.
    fn drop_pixmap(&mut self, s: Shared) {
        self.leaving.push(s);
        let bytes: u64 = self.leaving.iter().map(|s| u64::from(s.pix.width()) * u64::from(s.pix.height()) * 4).sum();
        if self.leaving.len() > MAX_LEAVING || bytes > MAX_LEAVING_BYTES { self.drop_leaving(); }
    }

    fn drop_leaving(&mut self) {
        for s in std::mem::take(&mut self.leaving) {
            self.link.send_to(self.generation, &ClientMsg::DropPixmap { id: s.id }, None);
        }
    }

    /// Bring the pictures up to date with `scene` and tell the server, with
    /// `session`: an update's activation, order, desktop and Task Bar, its
    /// pictures still to be filled in.
    pub fn compose(&mut self, scene: &Scene, session: Update) {
        let mut items = Vec::new();
        let mut damage = Vec::new();
        for f in &scene.frames {
            self.update_frame(f, scene.full || scene.chrome_changed.contains(&f.placement.hwnd),
                              &mut items, &mut damage);
        }
        // Frames no longer shown.
        let shown: Vec<u32> = scene.frames.iter().map(|f| f.placement.hwnd).collect();
        let gone: Vec<u32> = self.frames.keys().copied().filter(|h| !shown.contains(h)).collect();
        for h in gone {
            if let Some(l) = self.frames.remove(&h) {
                if let Some((pd, _)) = l.pulldown { self.drop_pixmap(pd); }
                for (c, _) in l.cascade.into_iter().flatten() { self.drop_pixmap(c); }
                self.drop_pixmap(l.pixmap);
            }
        }
        let overlay = self.update_overlay(scene, &mut damage);
        let overlay_takes_input = scene.overlay.as_ref().is_some_and(|o| o.takes_input);
        // Too much damage: whole pictures instead.
        if damage.len() > MAX_DAMAGE {
            damage = items.iter().map(|it: &Item| (it.pixmap, whole(&it.parts))).take(MAX_DAMAGE).collect();
        }
        items.truncate(MAX_ITEMS);
        let update = Update { items, damage, overlay, overlay_takes_input, ..session };
        let unchanged = update.damage.is_empty() && update.raised.is_empty() && update.lowered.is_empty()
            && self.last.as_ref().is_some_and(|l| *l == update);
        if !unchanged {
            self.link.send_to(self.generation, &ClientMsg::Update(update.clone()), None);
            self.last = Some(Update { damage: Vec::new(), raised: Vec::new(), lowered: Vec::new(), ..update });
        }
        // Only now: a composite of the server between a drop and the update
        // found no picture for the item (review of round fifty-three c).
        self.drop_leaving();
    }

    /// Bring frame `f`'s picture (and its pull-down's) up to date; add its
    /// items and damage.
    fn update_frame(&mut self, f: &SceneFrame, redraw: bool, items: &mut Vec<Item>, damage: &mut Vec<(u32, Area)>) {
        let p = f.placement;
        let limit = super::pels_within(MAX_PIXMAP_DIM as i32, self.dp);
        let (w, h) = (p.frame.width().min(limit), p.frame.height().min(limit));
        if w <= 0 || h <= 0 {
            if let Some(l) = self.frames.remove(&p.hwnd) { self.drop_pixmap(l.pixmap); }
            return;
        }
        let mut fb = f.surface.lock_or_recover();
        let reusable = !redraw && self.frames.get(&p.hwnd)
            .is_some_and(|l| l.size == (w, h) && l.fb_size == (fb.width, fb.height));
        if reusable {
            let layer = self.frames.get_mut(&p.hwnd).expect("checked above");
            let mut changed = Vec::new();
            if layer.generation != fb.generation() {
                changed.extend(fb.take_changes());
                layer.generation = fb.generation();
            }
            if layer.cursor != f.cursor {
                changed.extend([layer.cursor, f.cursor].iter().flatten().map(|c| c.surface_rect(fb.height)));
                layer.cursor = f.cursor;
            }
            for rect in changed {
                let (dst, src) = partial_upload(p, rect, (w, h));
                if dst.is_empty() { continue; }
                refresh_part(&layer.pixmap.pix, dst, src, &mut fb, f.cursor.as_ref(), &mut self.scratch, self.dp);
                damage.push((layer.pixmap.id, area(dst)));
            }
        } else {
            // The whole picture at the origin, without the pull-down.
            let local = p.moved_without_pulldown(-p.frame.x0, -p.frame.y0);
            self.scratch.clear();
            self.scratch.resize(w as usize * h as usize, desktop_bg());
            draw_placed_frame(&mut self.scratch, w as usize, &local, &fb, f.chrome, Rect::at(0, 0, w, h), false);
            if let Some(c) = &f.cursor {
                c.apply(&mut self.scratch, w as usize, (local.client.x0, local.client.y0), fb.height,
                        cursor_clip(&local));
            }
            let parts: Vec<Rect> = painted_parts(&local, fb.width, fb.height).iter()
                .map(|r| r.intersect(&Rect::at(0, 0, w, h)))
                .filter(|r| !r.is_empty())
                .collect();
            fb.take_changes();
            let (generation, fb_size) = (fb.generation(), (fb.width, fb.height));
            drop(fb);
            let old = self.frames.remove(&p.hwnd);
            let (pixmap, pulldown, cascade) = match old {
                Some(l) if l.size == (w, h) => (l.pixmap, l.pulldown, l.cascade),
                other => {
                    let Some(s) = self.new_pixmap(w, h) else {
                        if let Some(l) = other { self.drop_pixmap(l.pixmap); }
                        return;
                    };
                    if let Some(l) = other {
                        self.drop_pixmap(l.pixmap);
                        (s, l.pulldown, l.cascade)
                    } else {
                        (s, None, Vec::new())
                    }
                }
            };
            if self.dp == 1.0 {
                write_rect(&pixmap.pix, Rect::at(0, 0, w, h), &self.scratch, self.dp);
            } else {
                let mut fb = f.surface.lock_or_recover();
                let (host, hw) = self.frame_at_scale(&local, (w, h), &mut fb, f);
                drop(fb);
                for (y, row) in host.chunks(hw.max(1)).enumerate() {
                    pixmap.pix.write_row(0, y as i64, row);
                }
            }
            damage.push((pixmap.id, Area::new(0, 0, w, h)));
            self.frames.insert(p.hwnd, FrameLayer { pixmap, size: (w, h), fb_size, generation,
                                                    cursor: f.cursor, parts, pulldown, cascade });
        }
        let layer = self.frames.get(&p.hwnd).expect("present");
        items.push(Item { frame: p.hwnd, pixmap: layer.pixmap.id, x: p.frame.x0, y: p.frame.y0,
                          parts: layer.parts.iter().map(|r| area(*r)).collect(),
                          shadow: if f.shadow { SHADOW_WHOLE } else { SHADOW_NONE },
                          effect: match f.state {
                              State::Icon => EFFECT_ICON,
                              _ if !f.animated => EFFECT_NONE,
                              State::Maximized => EFFECT_MAXIMIZED,
                              State::Normal => EFFECT_ZOOM,
                          } });

        // The open pull-down and its cascade follow the chrome.
        let menu = f.chrome.menu.as_ref();
        let mut layer = self.frames.remove(&p.hwnd).expect("present");
        let pd = menu.and_then(|m| m.pulldown.as_ref());
        self.sync_menu_picture(&mut layer.pulldown, f.chrome, pd, reusable, p.pulldown, p.hwnd, items, damage);
        let cds: Vec<&super::super::Pulldown> = menu.map(|m| m.cascade_pd.iter().map(|(_, c)| c).collect()).unwrap_or_default();
        layer.cascade.resize_with(super::super::menubar::MAX_CASCADE_DEPTH, || None);
        let mut slots = std::mem::take(&mut layer.cascade);
        for (k, slot) in slots.iter_mut().enumerate() {
            self.sync_menu_picture(slot, f.chrome, cds.get(k).copied(), reusable, p.cascades[k], p.hwnd, items, damage);
        }
        layer.cascade = slots;
        self.frames.insert(p.hwnd, layer);
    }

    /// Frame `f`'s whole picture in host pixels (`local`: its placement at
    /// the origin without its pull-downs, `(w, h)` pels), drawn at the
    /// scale (HiDPI steps 2b and 4). `(pixels, width)`.
    fn frame_at_scale(&self, local: &FramePlacement, (w, h): (i32, i32), fb: &mut Surface, f: &SceneFrame)
                      -> (Vec<u32>, usize) {
        let dp = self.dp;
        let (hw, hh) = (g(w, dp).max(0) as usize, g(h, dp).max(0) as usize);
        let mut host = vec![desktop_bg(); hw * hh];
        draw_placed_frame_at_scale(&mut host, hw, dp, (0, 0), local, fb, f.chrome, f.cursor.as_ref(), Rect::at(0, 0, w, h), false);
        (host, hw)
    }

    /// Bring a pull-down's or cascade's picture in `slot` up to date with
    /// `pd`, and add its item at `rect` (of frame `hwnd`).
    #[allow(clippy::too_many_arguments)]
    fn sync_menu_picture(&mut self, slot: &mut Option<(Shared, (i32, i32))>, chrome: &ChromeCache,
                         pd: Option<&super::super::Pulldown>, reusable: bool, rect: Rect, hwnd: u32, items: &mut Vec<Item>,
                         damage: &mut Vec<(u32, Area)>) {
        let Some(pd) = pd else {
            if let Some((s, _)) = slot.take() { self.drop_pixmap(s); }
            return;
        };
        if !reusable || slot.as_ref().is_none_or(|(_, wh)| *wh != (pd.w, pd.h)) {
            if let Some((s, _)) = slot.take() { self.drop_pixmap(s); }
            if pd.h > 0 && let Some(s) = self.new_pixmap(pd.w, pd.h) {
                if self.dp == 1.0 {
                    write_rect(&s.pix, Rect::at(0, 0, pd.w, pd.h), &pd.pixels, self.dp);
                } else {
                    let (host, hw) = paint_pulldown_at_scale(chrome, pd, self.dp);
                    for (y, row) in host.chunks(hw.max(1)).enumerate() {
                        s.pix.write_row(0, y as i64, row);
                    }
                }
                damage.push((s.id, Area::new(0, 0, pd.w, pd.h)));
                *slot = Some((s, (pd.w, pd.h)));
            }
        }
        if let Some((s, (w, h))) = slot.as_ref() && !rect.is_empty() {
            items.push(Item { frame: hwnd, pixmap: s.id, x: rect.x0, y: rect.y0,
                              parts: vec![Area::new(0, 0, *w, *h)], shadow: SHADOW_MENU, effect: EFFECT_NONE });
        }
    }

    /// Bring the pop-up menu's picture up to date; its item, if one is open.
    fn update_overlay(&mut self, scene: &Scene, damage: &mut Vec<(u32, Area)>) -> Option<Item> {
        let Some(o) = &scene.overlay else {
            if let Some((s, _)) = self.overlay.take() { self.drop_pixmap(s); }
            return None;
        };
        let (w, h) = (o.rect.width(), o.rect.height());
        if w <= 0 || h <= 0 || o.pixels.len() < w as usize * h as usize {
            return None;
        }
        let fresh = self.overlay.as_ref().is_some_and(|(s, g)| {
            *g == o.generation && s.pix.width() == w as u32 && s.pix.height() == h as u32
        });
        if !fresh {
            if let Some((s, _)) = self.overlay.take() { self.drop_pixmap(s); }
            let s = self.new_pixmap(w, h)?;
            match o.hires {
                // Drawn at the scale (HiDPI step 4).
                Some(host) if self.dp != 1.0 => {
                    let hw = (g(w, self.dp).max(0) as usize).max(1);
                    for (y, row) in host.chunks(hw).enumerate() { s.pix.write_row(0, y as i64, row); }
                }
                _ => write_rect(&s.pix, Rect::at(0, 0, w, h), o.pixels, self.dp),
            }
            damage.push((s.id, Area::new(0, 0, w, h)));
            self.overlay = Some((s, o.generation));
        }
        let (s, _) = self.overlay.as_ref()?;
        Some(Item { frame: 0, pixmap: s.id, x: o.rect.x0, y: o.rect.y0, parts: o.parts.iter().map(|&p| area(p)).collect(),
                    shadow: if o.shadow { SHADOW_PARTS } else { SHADOW_NONE }, effect: EFFECT_NONE })
    }
}

/// Pel coordinate `i` of a pixmap as host pixels at `dp` (ADR-0159 step
/// 2b part 3): pel `i` covers `g(i)` up to `g(i + 1)`, from the top-left.
fn g(i: i32, dp: f64) -> i32 {
    (f64::from(i) * dp).round().clamp(-1e7, 1e7) as i32
}

/// Write `pels` (rows of `dst`'s width, pixmap pels) into `pix` at `dst`,
/// each pel filling its cell of host pixels at `dp`.
fn write_rect(pix: &SharedPixmap, dst: Rect, pels: &[u32], dp: f64) {
    let w = dst.width() as usize;
    if w == 0 { return; }
    if dp == 1.0 {
        for (i, row) in pels.chunks(w).take(dst.height() as usize).enumerate() {
            pix.write_row(dst.x0 as i64, dst.y0 as i64 + i as i64, row);
        }
        return;
    }
    let x0 = g(dst.x0, dp);
    let mut host = Vec::new();
    for (i, row) in pels.chunks(w).take(dst.height() as usize).enumerate() {
        host.clear();
        for (j, &p) in row.iter().enumerate() {
            let x = dst.x0 + j as i32;
            host.resize(host.len() + (g(x + 1, dp) - g(x, dp)).max(0) as usize, p);
        }
        let y = dst.y0 + i as i32;
        for hy in g(y, dp)..g(y + 1, dp) {
            pix.write_row(i64::from(x0), i64::from(hy), &host);
        }
    }
}

/// Copy the host pixels of surface `fb`'s copy under its pel rectangle
/// `src` into `pix` at the pixmap's pel rectangle `dst` (as large), so
/// what was drawn at the scale stays crisp; as much as both sides hold
/// where their grids round apart by a pixel.
fn write_hires(pix: &SharedPixmap, dst: Rect, fb: &mut crate::gui::surface::Surface, src: Rect, dp: f64) {
    let s = fb.hires_rect(src);
    let Some(h) = fb.hires() else { return };
    let (d0, dw, dh) = ((g(dst.x0, dp), g(dst.y0, dp)), g(dst.x1, dp) - g(dst.x0, dp), g(dst.y1, dp) - g(dst.y0, dp));
    let (w, rows) = (dw.min(s.width()).max(0) as usize, dh.min(s.height()).max(0));
    let hw = h.width as usize;
    for r in 0..rows {
        let at = (s.y0 + r) as usize * hw + s.x0 as usize;
        pix.write_row(i64::from(d0.0), i64::from(d0.1 + r), &h.buffer[at..at + w]);
    }
}

/// Bring the part `dst` of a frame's pixmap up to date from its surface's
/// pels `src` (as large), with the text cursor `cursor` over them: the
/// pels, or at a scale the surface's host-pixel copy with the cursor's
/// pels enlarged over it.
fn refresh_part(pix: &SharedPixmap, dst: Rect, src: Rect, fb: &mut Surface, cursor: Option<&CursorMark>,
                scratch: &mut Vec<u32>, dp: f64) {
    copy_rect(&fb.buffer, fb.width as usize, src, scratch);
    let under = cursor.map(|c| c.surface_rect(fb.height).intersect(&src)).filter(|r| !r.is_empty());
    if let (Some(c), Some(_)) = (cursor, under) {
        c.apply(scratch, src.width() as usize, (-src.x0, -src.y0), fb.height, Rect::at(0, 0, src.width(), src.height()));
    }
    if dp == 1.0 || fb.dp() == 1.0 {
        write_rect(pix, dst, scratch, dp);
        return;
    }
    // The client's pels as drawn at the scale; the cursor over them
    // enlarged from the pels.
    write_hires(pix, dst, fb, src, dp);
    if let Some(cr) = under {
        let sw = src.width() as usize;
        let pels: Vec<u32> = (cr.y0..cr.y1).flat_map(|y| {
            let at = (y - src.y0) as usize * sw + (cr.x0 - src.x0) as usize;
            scratch[at..at + cr.width() as usize].to_vec()
        }).collect();
        let off = (dst.x0 - src.x0, dst.y0 - src.y0);
        write_rect(pix, Rect::new(cr.x0 + off.0, cr.y0 + off.1, cr.x1 + off.0, cr.y1 + off.1), &pels, dp);
    }
}

fn area(r: Rect) -> Area {
    Area::new(r.x0, r.y0, r.width(), r.height())
}

/// The bounding box of `parts`.
fn whole(parts: &[Area]) -> Area {
    parts.iter().fold(None::<Rect>, |acc, a| {
        let r = Rect::at(a.x, a.y, a.w, a.h);
        Some(acc.map_or(r, |b| b.union(&r)))
    }).map_or(Area::default(), area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangles_are_written_row_by_row() {
        let pix = SharedPixmap::create(4, 3).unwrap();
        write_rect(&pix, Rect::at(1, 1, 2, 2), &[1, 2, 3, 4], 1.0);
        let mut row = [0; 4];
        pix.read_row(0, 1, &mut row);
        assert_eq!(row, [0, 1, 2, 0]);
        pix.read_row(0, 2, &mut row);
        assert_eq!(row, [0, 3, 4, 0]);
    }

    /// At a scale (ADR-0159 step 2b part 3) each pel fills its cell of
    /// host pixels; at 1.5 the cells are 2, 1, 2 … wide.
    #[test]
    fn pels_fill_their_cells_at_a_scale() {
        let pix = SharedPixmap::create(6, 6).unwrap();
        write_rect(&pix, Rect::at(1, 1, 2, 1), &[7, 9], 2.0);
        let mut row = [0; 6];
        for y in [2, 3] {
            pix.read_row(0, y, &mut row);
            assert_eq!(row, [0, 0, 7, 7, 9, 9], "row {y}");
        }
        let pix = SharedPixmap::create(5, 2).unwrap();
        write_rect(&pix, Rect::at(0, 0, 3, 1), &[1, 2, 3], 1.5);
        let mut row = [0; 5];
        pix.read_row(0, 0, &mut row);
        assert_eq!(row, [1, 1, 2, 3, 3]);
    }

    /// A client area is copied from its surface's copy in host pixels, so
    /// text drawn at the scale stays as drawn.
    #[test]
    fn client_areas_come_from_the_host_pixel_copy() {
        let mut fb = crate::gui::surface::Surface::new(3, 2);
        fb.set_dp(2.0);
        fb.draw(crate::gui::surface::DrawOp::Line { x1: 0, y1: 1, x2: 2, y2: 1, color: 0x123456,
            mix: crate::gui::surface::Mix::Overpaint, style: 0xFFFF });
        let pix = SharedPixmap::create(8, 4).unwrap();
        write_hires(&pix, Rect::at(1, 0, 3, 2), &mut fb, Rect::at(0, 0, 3, 2), 2.0);
        let mut row = [0; 8];
        pix.read_row(0, 0, &mut row);
        assert_eq!(row.map(|p| p & 0xFF_FFFF), [0, 0, 0x123456, 0x123456, 0x123456, 0x123456, 0x123456, 0x123456]);
    }

    /// A frame's changed part at a scale (the reusable path): the host-pixel
    /// copy where no cursor is, the cursor's pels enlarged where it is, at
    /// a whole scale and at 1.5 (code review 2026-12-09: untested).
    #[test]
    fn changed_parts_at_a_scale_take_the_copy_and_the_cursor() {
        use crate::gui::cursor::CursorKind;
        use crate::gui::surface::{DrawOp, Mix};
        for dp in [2.0, 1.5] {
            let mut fb = Surface::new(4, 2);
            fb.set_dp(dp as f32);
            fb.draw(DrawOp::Box { x1: 0, y1: 0, x2: 3, y2: 1, color: 0x102030, fill: true, mix: Mix::Overpaint });
            // A solid cursor over the surface's pel (1, 1) (top row), inverting it.
            let cursor = CursorMark { rect: (1, 1, 2, 2), clip: (0, 0, 4, 2), kind: CursorKind::Solid };
            let (pw, ph) = (g(6, dp), g(4, dp));
            let pix = SharedPixmap::create(pw as u32, ph as u32).unwrap();
            let mut scratch = Vec::new();
            // The surface whole, 1 pel right and 1 down in the pixmap.
            refresh_part(&pix, Rect::at(1, 1, 4, 2), Rect::at(0, 0, 4, 2), &mut fb, Some(&cursor), &mut scratch, dp);
            let at = |x: i32, y: i32| {
                let mut row = vec![0u32; pw as usize];
                pix.read_row(0, i64::from(y), &mut row);
                row[x as usize] & 0xFF_FFFF
            };
            let inverted = !0x102030 & 0xFF_FFFF;
            // Pel (0, 0) of the surface's top row: the copy; pel 1: the cursor.
            assert_eq!(at(g(1, dp), g(1, dp)), 0x102030, "dp {dp}: the copy");
            assert_eq!(at(g(2, dp), g(1, dp)), inverted, "dp {dp}: the cursor's pel enlarged");
            assert_eq!(at(g(3, dp) - 1, g(2, dp) - 1), inverted, "dp {dp}: its whole cell");
            assert_eq!(at(g(2, dp), g(2, dp)), 0x102030, "dp {dp}: the row below, the copy");
            assert_eq!(at(0, 0), 0, "dp {dp}: outside the part untouched");
        }
    }

    /// A picture replaced or gone is dropped only after the update without
    /// it, so the server always has the pixmaps of what it shows.
    #[test]
    fn a_pixmap_is_dropped_after_the_update_without_it() {
        use crate::desktop::proto::{ServerMsg, PROTOCOL_VERSION};
        use crate::gui::damage::Damage;
        let (client, server) = crate::desktop::transport::Conn::pair().unwrap();
        let t = std::thread::spawn(move || {
            let _ = server.recv().unwrap().unwrap();
            server.send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot: 4, width: 800, height: 600, frame_ns: 16_666_667,
                                              scale: 1000, text_scale: 1000 }.encode(), None).unwrap();
            let mut told = Vec::new();
            while told.len() < 7 {
                let (p, _) = server.recv().unwrap().unwrap();
                told.push(match ClientMsg::decode(&p).unwrap() {
                    ClientMsg::NewPixmap { id, .. } => format!("new {id}"),
                    ClientMsg::DropPixmap { id } => format!("drop {id}"),
                    ClientMsg::Update(u) => format!("shows {:?}", u.overlay.map(|o| o.pixmap)),
                    other => format!("{other:?}"),
                });
            }
            told
        });
        let mut r = RemoteDesktop::new(DesktopLink::handshake(client).unwrap());
        let (pixels, damage, none) = (vec![0u32; 12], Damage::new(800, 600), Default::default());
        for generation in [Some(1), Some(2), None] {
            let overlay = generation.map(|generation| super::super::Overlay { takes_input: true, fade: crate::gui::menu_fade::Fade::OVER,
                rect: Rect::at(0, 0, 4, 3), parts: vec![Rect::at(0, 0, 4, 3)], pixels: &pixels, hires: None, generation, shadow: false });
            let scene = Scene { frames: vec![], closing: vec![], damage: &damage, chrome_changed: &none, full: false, overlay };
            r.compose(&scene, Update::default());
        }
        assert_eq!(t.join().unwrap(), ["new 1", "shows Some(1)", "new 2", "shows Some(2)", "drop 1", "shows None", "drop 2"]);
    }

    #[test]
    fn the_bounding_box_covers_every_part() {
        assert_eq!(whole(&[Area::new(0, 0, 2, 2), Area::new(5, 1, 1, 4)]), Area::new(0, 0, 6, 5));
        assert_eq!(whole(&[]), Area::default());
    }
}
