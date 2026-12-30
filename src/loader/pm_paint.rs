// SPDX-License-Identifier: GPL-3.0-or-later

//! Window painting: update rectangles, `WinBeginPaint`, `WinEndPaint`,
//! `WinFillRect`, `WinScrollWindow`, `WinDrawBorder`.
//!
//! Every window has an update rectangle ([`OS2Window::update`](super::pm_types::OS2Window),
//! window coordinates, exclusive at the right and top). PM keeps an update
//! *region*; Warpine keeps its bounding rectangle:
//!
//! - `WinInvalidateRect` adds a rectangle (NULL = the whole window) and,
//!   when there is something to paint, makes sure one `WM_PAINT` for the
//!   window waits in its queue (it ranks below posted messages and input,
//!   `pm_input::Rank`). Descendants are invalidated with it when
//!   `fIncludeChildren` is set or the window is not `WS_CLIPCHILDREN` (the
//!   PM Reference, WinInvalidateRect).
//! - `WinValidateRect` removes a rectangle: exactly when what is left is a
//!   rectangle, otherwise the update rectangle stays (an over-approximation:
//!   at worst a window paints more than it must).
//! - `WinQueryUpdateRect` reports it; `WinBeginPaint` reports it and empties
//!   it. When the update rectangle becomes empty, the waiting `WM_PAINT` is
//!   withdrawn: `WM_PAINT` comes only while there is something to paint.
//!
//! The presentation space of `WinBeginPaint` is not clipped to the update
//! rectangle (drawing outside it shows).
//!
//! `WinScrollWindow` moves the pels of the window's surface; the area the
//! scroll uncovers can be added to the update rectangle (`SW_INVALIDATERGN`)
//! and child windows can move with the pels (`SW_SCROLLCHILDREN`).
//! `WinDrawBorder` draws a rectangle's border (and interior) with a pattern
//! raster operation.

use super::guest_ptr::GuestPtr;
use super::pm_attrs::Prim;
use super::constants::*;
use super::mutex_ext::MutexExt;
use crate::gui::region::{RRect, RectOrder, Region, SetOp};
use super::pm_rect::{Rectl, EMPTY_RECTL, RECTL_SIZE};
use super::pm_types::{OS2Message, PaintOuter, PsOrigin, WindowManager};
use super::{ApiResult, Loader};
use crate::gui::surface::{AreaFill, Pattern};
use crate::gui::{DrawOp, Mix};

/// The `flCmd` bits `WinDrawBorder` knows (`<pmwin.h>`).
const DB_ALL_FLAGS: u32 = DB_ROP | DB_INTERIOR | DB_AREAATTRS | DB_STANDARD | DB_DLGBORDER | DB_RELIEF;
/// The flags of a border that stands out or is sunk (one of them at most,
/// and not with `DB_DLGBORDER`).
const DB_RELIEF: u32 = DB_RAISED | DB_DEPRESSED;
/// The widest side of such a border, in pels; a wider one is drawn as wide
/// as this. Each row of its corners is a rectangle of its own.
const MAX_RELIEF: i32 = 256;

/// `WinDrawBorder(DB_DLGBORDER)` border colours: those of Warpine's active
/// and inactive title bars (the compositor's chrome).
pub const DLG_BORDER_ACTIVE_COLOR: u32 = 0x0000_0080;
pub const DLG_BORDER_INACTIVE_COLOR: u32 = 0x0040_4040;

/// Scroll distances beyond this are clamped: no surface is that large, so
/// the result is the same and the arithmetic cannot overflow.
const MAX_SCROLL: i32 = 1 << 20;
/// The most windows one `WinUpdateWindow` repaints.
const MAX_UPDATE_WINDOWS: usize = 4096;

/// `a` less `b` as disjoint rectangles (at most four; none when `b` covers
/// `a`).
pub fn rect_difference(a: &Rectl, b: &Rectl) -> Vec<Rectl> {
    if a.is_empty() { return Vec::new(); }
    let Some(i) = a.intersect(b) else { return vec![*a] };
    [
        Rectl::new(a.x_left, a.y_bottom, a.x_right, i.y_bottom),   // below
        Rectl::new(a.x_left, i.y_top, a.x_right, a.y_top),         // above
        Rectl::new(a.x_left, i.y_bottom, i.x_left, i.y_top),       // left
        Rectl::new(i.x_right, i.y_bottom, a.x_right, i.y_top),     // right
    ].into_iter().filter(|r| !r.is_empty()).collect()
}

/// Most `WinBeginPaint`s open at one time in one presentation space whose
/// earlier state is kept; further ones go back to the last of them.
const MAX_NESTED_PAINTS: usize = 16;

/// How deep invalidation and validation go into child windows.
const MAX_PAINT_DEPTH: usize = 64;

/// Rectangle `r` as a region.
pub fn region_of_rect(r: &Rectl) -> Region {
    if r.is_empty() { Region::empty() } else { Region::rect(RRect::new(r.x_left, r.y_bottom, r.x_right, r.y_top)) }
}

/// The bounding rectangle of `r` (empty for an empty region).
pub fn bounds_of(r: &Region) -> Rectl {
    r.bounds().map_or(EMPTY_RECTL, |b| Rectl::new(b.x0, b.y0, b.x1, b.y1))
}

/// `a` ∪ `b`; when that is too complex to keep, the bounding rectangle of
/// both.
fn union(a: &Region, b: &Region) -> Region {
    Region::combine(a, b, SetOp::Or).unwrap_or_else(|| region_of_rect(&bounds_of(a).union(&bounds_of(b))))
}

/// The disjoint rectangles that make up all of `rects` together.
fn joined(rects: impl Iterator<Item = Rectl>) -> Vec<Rectl> {
    rects.fold(Region::empty(), |all, r| union(&all, &region_of_rect(&r)))
        .rects(RectOrder::LeftRightTopBottom).into_iter().map(|r| Rectl::new(r.x0, r.y0, r.x1, r.y1)).collect()
}

fn area(r: &Rectl) -> i64 {
    if r.is_empty() { 0 } else { (r.x_right - r.x_left) as i64 * (r.y_top - r.y_bottom) as i64 }
}

/// The bounding rectangle of disjoint `rects` and the complexity of their
/// union (`RGN_NULL`, `RGN_RECT`, `RGN_COMPLEX`).
pub fn region_of(rects: &[Rectl]) -> (Rectl, u32) {
    let bound = rects.iter().fold(EMPTY_RECTL, |acc, r| acc.union(r));
    let complexity = if bound.is_empty() {
        RGN_NULL
    } else if rects.iter().map(area).sum::<i64>() == area(&bound) {
        RGN_RECT
    } else {
        RGN_COMPLEX
    };
    (bound, complexity)
}

/// Inclusive corners `(x1, y1, x2, y2)` of a rectangle to fill.
pub type Corners = (i32, i32, i32, i32);

/// The parts of a `WinDrawBorder` rectangle `rc` (exclusive at the right and
/// top) as inclusive corner pairs: the border pieces for side widths `cx`
/// and `cy`, and the interior. When the borders meet or overlap, the whole
/// rectangle is one border piece without interior; with no border, the
/// whole rectangle is the interior (the PM Reference, WinDrawBorder).
pub fn border_parts(rc: &Rectl, cx: i32, cy: i32) -> (Vec<Corners>, Option<Corners>) {
    if rc.is_empty() { return (Vec::new(), None); }
    let (l, b, r, t) = (rc.x_left, rc.y_bottom, rc.x_right - 1, rc.y_top - 1);
    // In i64: the rectangle is the program's (code review 2026-12-04: one
    // from i32::MIN to i32::MAX overflowed).
    let (w, h) = (i64::from(r) - i64::from(l) + 1, i64::from(t) - i64::from(b) + 1);
    let (cx, cy) = (cx.max(0), cy.max(0));
    if cx == 0 && cy == 0 {
        return (Vec::new(), Some((l, b, r, t)));
    }
    if 2 * i64::from(cx) >= w || 2 * i64::from(cy) >= h {
        return (vec![(l, b, r, t)], None);
    }
    let mut parts = Vec::new();
    if cy > 0 {
        parts.push((l, b, r, b + cy - 1));
        parts.push((l, t - cy + 1, r, t));
    }
    if cx > 0 {
        parts.push((l, b + cy, l + cx - 1, t - cy));
        parts.push((r - cx + 1, b + cy, r, t - cy));
    }
    (parts, Some((l + cx, b + cy, r - cx, t - cy)))
}

/// The left and top part of the border [`border_parts`] gives for the same
/// arguments, as rectangles; the rest is its right and bottom part. The two
/// meet along the diagonals of the bottom left and top right corners, whose
/// own pels belong to the right and bottom part. Sides that meet in the
/// middle stop there.
pub fn relief_parts(rc: &Rectl, cx: i32, cy: i32) -> Vec<Corners> {
    if rc.is_empty() { return Vec::new(); }
    let (l, b, r, t) = (rc.x_left, rc.y_bottom, rc.x_right - 1, rc.y_top - 1);
    let half = |low: i32, high: i32| ((i64::from(high) - i64::from(low) + 1) / 2).min(i64::from(MAX_RELIEF)) as i32;
    let (cx, cy) = (cx.clamp(0, half(l, r)), cy.clamp(0, half(b, t)));
    let mut parts = Vec::new();
    if cx > 0 && b + cy <= t - cy {
        parts.push((l, b + cy, l + cx - 1, t - cy));
    }
    for row in 0..cy {
        // Pels of the row before the diagonal, counted from the left at the
        // bottom and from the right at the top.
        let across = row * cx / cy;
        if across > 0 { parts.push((l, b + row, l + across - 1, b + row)); }
        let shade = (across + 1).min(cx);
        if l <= r - shade { parts.push((l, t - row, r - shade, t - row)); }
    }
    parts
}

/// The area mix a `DB_*` raster operation stands for, `ps_mix` being the
/// presentation space's foreground mix (`DB_AREAMIXMODE`).
fn border_mix(rop: u32, ps_mix: Mix) -> Option<Mix> {
    match rop {
        DB_PATCOPY => Some(Mix::Overpaint),
        DB_PATINVERT => Some(Mix::Xor),
        DB_DESTINVERT => Some(Mix::Invert),
        DB_AREAMIXMODE => Some(ps_mix),
        _ => None,
    }
}

impl WindowManager {
    /// The window that gets `hwnd`'s paint messages and the offset from
    /// `hwnd`'s coordinates to its own: a standard frame paints through its
    /// client (the frame itself is Warpine's chrome).
    fn paint_target(&self, hwnd: u32) -> (u32, i32, i32) {
        match self.frame_to_client.get(&hwnd) {
            Some(&client) => {
                let (x, y) = self.get_window(client).map_or((0, 0), |w| (w.x, w.y));
                (client, -x, -y)
            }
            None => (hwnd, 0, 0),
        }
    }

    /// `(0, 0, cx, cy)` of `hwnd`.
    fn window_rectl(&self, hwnd: u32) -> Rectl {
        self.get_window(hwnd).map_or(EMPTY_RECTL, |w| Rectl::new(0, 0, w.cx, w.cy))
    }

    /// The bounding rectangle of the update region of `hwnd` (empty when it
    /// is valid).
    pub fn update_rect(&self, hwnd: u32) -> Rectl {
        bounds_of(&self.update_region(hwnd))
    }

    /// The update region of `hwnd`, in its coordinates.
    pub fn update_region(&self, hwnd: u32) -> Region {
        let (target, ox, oy) = self.paint_target(hwnd);
        let mut r = self.get_window(target).map_or_else(Region::empty, |w| w.update.clone());
        r.offset(-ox, -oy);
        r
    }

    /// The child windows of `hwnd` that an invalidation or validation with
    /// `include_children` reaches, each with its rectangle in `hwnd`'s
    /// coordinates: none when `hwnd` clips its children and they are not
    /// asked for; only visible ones.
    fn paint_children(&self, hwnd: u32, include_children: bool) -> Vec<(u32, Rectl)> {
        let Some(w) = self.get_window(hwnd) else { return Vec::new() };
        if !include_children && w.style & WS_CLIPCHILDREN != 0 {
            return Vec::new();
        }
        w.children.iter().filter_map(|&c| {
            let cw = self.get_window(c)?;
            cw.visible.then(|| (c, Rectl::new(cw.x, cw.y, cw.x + cw.cx, cw.y + cw.cy)))
        }).collect()
    }

    /// Whether a window of `frame` (the frame or one inside it) still has
    /// something to paint: a non-empty update region, or a paint begun
    /// (`WinBeginPaint`, which empties the region) and not yet ended
    /// (`WinEndPaint`). A live resize waits for this before showing the
    /// frame at its new size (ADR-0052 addendum), so frame and content
    /// change together.
    pub fn paint_pending(&self, frame: u32) -> bool {
        let of_frame = |h: u32| h == frame || self.find_frame_for_hwnd(h) == frame;
        self.windows().any(|w| !w.update.is_empty() && of_frame(w.handle)) || self.paint_in_progress(frame)
    }

    /// Whether a window of `frame` is being painted: a `WinBeginPaint`
    /// not yet ended by `WinEndPaint`. The renderer shows a frame's last
    /// whole picture meanwhile (ADR-0052 addendum), never a half-drawn one.
    pub fn paint_in_progress(&self, frame: u32) -> bool {
        !self.paints_in_progress(Some(frame)).is_empty()
    }

    /// The paints in progress (`WinBeginPaint` not yet ended), each as its
    /// presentation space and when it began: of windows of `frame`, or of
    /// every window (`None`).
    pub fn paints_in_progress(&self, frame: Option<u32>) -> Vec<(u32, std::time::Instant)> {
        self.ps_map.iter()
            .filter(|(_, ps)| frame.is_none_or(|f| ps.hwnd == f || self.find_frame_for_hwnd(ps.hwnd) == f))
            .filter_map(|(&hps, ps)| ps.painting.map(|t| (hps, t)))
            .collect()
    }

    /// WinInvalidateRect: add `rect` (window coordinates; `None` = the whole
    /// window) to the update region of `hwnd` and of the descendants it
    /// reaches, and have each window with something to paint get a
    /// `WM_PAINT`. Marks the frame dirty.
    pub fn invalidate(&mut self, hwnd: u32, rect: Option<Rectl>, include_children: bool) {
        let area = rect.map(|r| region_of_rect(&r));
        self.invalidate_area(hwnd, area.as_ref(), include_children);
    }

    /// WinInvalidateRegion: as [`Self::invalidate`] with a region.
    pub fn invalidate_area(&mut self, hwnd: u32, area: Option<&Region>, include_children: bool) {
        let (target, ox, oy) = self.paint_target(hwnd);
        let frame = self.client_to_frame(target);
        self.mark_dirty(frame);
        let area = area.map(|a| { let mut a = a.clone(); a.offset(ox, oy); a });
        self.invalidate_window(target, area, include_children, 0);
        // The frame itself repaints: its client is asked to erase first
        // (WM_ERASEBACKGROUND, pm_paint_style.rs).
        if target != hwnd {
            self.queue_erase_background(target);
        }
    }

    /// Invalidate the whole of `hwnd` but none of its children: a window
    /// created visible or resized repaints itself (its built-in controls are
    /// repainted with it by `WinEndPaint`).
    pub fn invalidate_window_only(&mut self, hwnd: u32) {
        let (target, ..) = self.paint_target(hwnd);
        let whole = region_of_rect(&self.window_rectl(target));
        if let Some(w) = self.get_window_mut(target) {
            w.update = union(&w.update, &whole);
        }
        // A window of no size yet still gets its first WM_PAINT.
        self.post_paint(target);
        self.queue_sync_paint(target);
    }

    fn invalidate_window(&mut self, hwnd: u32, area: Option<Region>, include_children: bool, depth: usize) {
        if depth > MAX_PAINT_DEPTH { return; }
        let whole = region_of_rect(&self.window_rectl(hwnd));
        let r = match area {
            None => whole,
            Some(a) => match Region::combine(&a, &whole, SetOp::And) {
                Some(r) => r,
                // Too complex to keep: its bounds, inside the window.
                None => region_of_rect(&bounds_of(&a).intersect(&self.window_rectl(hwnd)).unwrap_or(EMPTY_RECTL)),
            },
        };
        if r.is_empty() { return; }
        if let Some(w) = self.get_window_mut(hwnd) {
            w.update = union(&w.update, &r);
        }
        self.post_paint(hwnd);
        self.queue_sync_paint(hwnd);
        for (child, at) in self.paint_children(hwnd, include_children) {
            if let Some(mut part) = Region::combine(&r, &region_of_rect(&at), SetOp::And)
                && !part.is_empty() {
                part.offset(-at.x_left, -at.y_bottom);
                self.invalidate_window(child, Some(part), include_children, depth + 1);
            }
        }
    }

    /// Queue one `WM_PAINT` for `hwnd` unless one is waiting already.
    fn post_paint(&self, hwnd: u32) {
        let Some(mq_arc) = self.find_hmq_for_hwnd(hwnd).and_then(|h| self.get_mq(h)) else { return };
        let mut mq = mq_arc.lock_or_recover();
        if !mq.messages.iter().any(|m| m.hwnd == hwnd && m.msg == WM_PAINT) {
            let _ = mq.post(OS2Message { hwnd, msg: WM_PAINT, mp1: 0, mp2: 0, time: 0, x: 0, y: 0, wide: None });
        }
    }

    /// Withdraw the `WM_PAINT` waiting for `hwnd`, if any.
    fn withdraw_paint(&self, hwnd: u32) {
        if let Some(mq_arc) = self.find_hmq_for_hwnd(hwnd).and_then(|h| self.get_mq(h)) {
            mq_arc.lock_or_recover().messages.retain(|m| !(m.hwnd == hwnd && m.msg == WM_PAINT));
        }
    }

    /// WinValidateRect: remove `rect` (`None` = everything) from the update
    /// region of `hwnd` and of the descendants it reaches.
    pub fn validate(&mut self, hwnd: u32, rect: Option<Rectl>, include_children: bool) {
        let area = rect.map(|r| region_of_rect(&r));
        self.validate_area(hwnd, area.as_ref(), include_children);
    }

    /// WinValidateRegion: as [`Self::validate`] with a region.
    pub fn validate_area(&mut self, hwnd: u32, area: Option<&Region>, include_children: bool) {
        let (target, ox, oy) = self.paint_target(hwnd);
        let area = area.map(|a| { let mut a = a.clone(); a.offset(ox, oy); a });
        self.validate_window(target, area, include_children, 0);
    }

    fn validate_window(&mut self, hwnd: u32, area: Option<Region>, include_children: bool, depth: usize) {
        if depth > MAX_PAINT_DEPTH { return; }
        let Some(w) = self.get_window_mut(hwnd) else { return };
        w.update = match &area {
            None => Region::empty(),
            // Too complex to cut: the update region stays (at worst the
            // window paints more than it must).
            Some(a) => Region::combine(&w.update, a, SetOp::Diff).unwrap_or_else(|| w.update.clone()),
        };
        if w.update.is_empty() {
            self.withdraw_paint(hwnd);
        }
        let whole = region_of_rect(&self.window_rectl(hwnd));
        for (child, at) in self.paint_children(hwnd, include_children) {
            let part = match &area {
                None => None,
                Some(a) => {
                    let inside = Region::combine(a, &whole, SetOp::And)
                        .and_then(|r| Region::combine(&r, &region_of_rect(&at), SetOp::And));
                    match inside {
                        Some(mut p) if !p.is_empty() => { p.offset(-at.x_left, -at.y_bottom); Some(p) }
                        _ => continue,
                    }
                }
            };
            self.validate_window(child, part, include_children, depth + 1);
        }
    }

    /// WinBeginPaint: the update region of `hwnd`, which becomes empty.
    pub fn begin_paint(&mut self, hwnd: u32) -> Region {
        let (target, ox, oy) = self.paint_target(hwnd);
        let Some(w) = self.get_window_mut(target) else { return Region::empty() };
        let mut r = std::mem::replace(&mut w.update, Region::empty());
        self.withdraw_paint(target);
        r.offset(-ox, -oy);
        r
    }

    /// Clip `hps` to update region `r` (window coordinates) for a
    /// `WinBeginPaint`; `None` or an empty region removes the paint clip.
    /// (A `WinBeginPaint` with nothing to update draws unclipped: Warpine's
    /// choice, so painting outside `WM_PAINT` still shows.)
    pub fn set_paint_clip(&mut self, hps: u32, r: Option<Region>) {
        let Some(ps) = self.ps_map.get_mut(&hps) else { return };
        ps.paint_clip = r.filter(|r| !r.is_empty()).map(std::sync::Arc::new);
        self.refresh_clip(hps);
    }

    /// WinUpdateWindow: `hwnd` and its descendants with a window procedure
    /// and something to paint get `WM_PAINT` before the call returns,
    /// parents first (the owner-call queue, as `WS_SYNCPAINT`). Returns the
    /// built-in controls with something to paint, which the caller paints.
    pub fn queue_update_window(&mut self, hwnd: u32) -> Vec<u32> {
        let mut controls = Vec::new();
        let mut stack = vec![hwnd];
        let mut left = MAX_UPDATE_WINDOWS;
        while let Some(h) = stack.pop() {
            if left == 0 { break; }
            left -= 1;
            let Some(w) = self.get_window(h) else { continue };
            if !w.visible { continue; }
            let (paint, kids) = (!w.update.is_empty(), w.children.clone());
            if paint && w.pfn_wp == 0 && w.class_name.starts_with("WC_") { controls.push(h); }
            if paint && w.pfn_wp != 0 {
                self.queue_owner_call(super::pm_owner::OwnerCall {
                    control: h, kind: super::pm_owner::OwnerCallKind::SyncPaint,
                });
            }
            stack.extend(kids.into_iter().rev());
        }
        controls
    }

    /// A paint of `hwnd` begins in `hps`: clipped to `r`, and a presentation
    /// space the program gave (`given`) is of that window until the paint
    /// ends, unless it draws into a bitmap.
    fn paint_begins(&mut self, hps: u32, hwnd: u32, given: bool, r: Region) {
        if let Some(ps) = self.ps_map.get_mut(&hps) {
            ps.painting = Some(std::time::Instant::now());
            if given && ps.paint_outer.len() < MAX_NESTED_PAINTS {
                ps.paint_outer.push(PaintOuter { hwnd: ps.hwnd, paint_clip: ps.paint_clip.clone() });
            }
            if given && ps.bitmap == 0 { ps.hwnd = hwnd; }
        }
        self.set_paint_clip(hps, Some(r));
    }

    /// The paint in `hps` ends: a presentation space `WinBeginPaint` made
    /// goes, one given to it is again what it was before.
    fn paint_ends(&mut self, hps: u32) {
        let Some(ps) = self.ps_map.get_mut(&hps) else { return };
        if ps.origin == PsOrigin::Paint { return self.remove_ps(hps); }
        if let Some(outer) = ps.paint_outer.pop() {
            (ps.hwnd, ps.paint_clip) = (outer.hwnd, outer.paint_clip);
        }
        if ps.paint_outer.is_empty() { ps.painting = None; }
        self.refresh_clip(hps);
    }

    /// The pels of `area` (coordinates of `hwnd`) went `(dx, dy)` further,
    /// to `dest`, and the windows drawn over it stayed (its children with
    /// `children`): they are painted again. Where their picture went, `hwnd`
    /// has something to paint: these rectangles.
    fn repaint_under_scroll(&mut self, hwnd: u32, children: bool, (area, dest): (Rectl, Rectl), (dx, dy): (i32, i32)) -> Vec<Rectl> {
        let mut left = Vec::new();
        for (h, at) in self.drawn_over(hwnd, children) {
            if let Some(hit) = at.intersect(&dest) {
                self.invalidate(h, Some(hit.offset(-at.x_left, -at.y_bottom)), true);
            }
            if let Some(went) = at.intersect(&area).and_then(|r| r.offset(dx, dy).intersect(&dest)) {
                left.push(went);
            }
        }
        left
    }

    /// The windows drawn over `hwnd` in its frame's picture, with their
    /// rectangles in its coordinates: its visible children (`children`) and
    /// the siblings above it.
    fn drawn_over(&self, hwnd: u32, children: bool) -> Vec<(u32, Rectl)> {
        let Some(w) = self.get_window(hwnd) else { return Vec::new() };
        let mut out: Vec<(u32, Rectl)> = Vec::new();
        let mut add = |h: u32, x: i32, y: i32| if let Some(o) = self.get_window(h).filter(|o| o.visible) {
            out.push((h, Rectl::new(o.x, o.y, o.x.saturating_add(o.cx), o.y.saturating_add(o.cy)).offset(-x, -y)));
        };
        if children { for &c in &w.children { add(c, 0, 0); } }
        if let Some(parent) = self.get_window(w.parent)
            && let Some(at) = parent.children.iter().position(|&c| c == hwnd) {
            for &s in &parent.children[at + 1..] { add(s, w.x, w.y); }
        }
        out
    }

    /// The picture of `hwnd` went `(dx, dy)` further in it: so did what of
    /// it is to be painted.
    pub(super) fn shift_update_region(&mut self, hwnd: u32, dx: i32, dy: i32) {
        if let Some(w) = self.get_window_mut(hwnd) { w.update.offset(dx, dy); }
    }

    /// The whole of `hwnd` was painted without `WinBeginPaint` (a built-in
    /// control, `WinDefWindowProc`): it is valid now.
    pub fn painted(&mut self, hwnd: u32) {
        if let Some(w) = self.get_window_mut(hwnd) {
            w.update = Region::empty();
        }
    }
}

impl Loader {
    /// WinInvalidateRect(hwnd, prcl, fIncludeChildren) → BOOL.
    /// `HWND_DESKTOP` invalidates every frame with its children.
    pub(super) fn win_invalidate_rect(&self, tid: u32, hwnd: u32, prcl: GuestPtr, include: u32) -> ApiResult {
        // The rectangle read first, from guest memory, not under the lock;
        // the errors come in the order they did.
        let rect = if prcl.is_null() { Some(None) } else { self.read_rectl_at(prcl).map(Some) };
        let Some(mut wm) = self.checked_hwnd(tid, hwnd, false) else { return ApiResult::Normal(0) };
        // fIncludeChildren is a BOOL: another bit is PMERR_INVALID_FLAG
        // (PM Reference, WinInvalidateRect errors).
        if !self.pm_check_flags(tid, include, 1) { return ApiResult::Normal(0); }
        let Some(rect) = rect else { return ApiResult::Normal(0) };
        if hwnd == HWND_DESKTOP || hwnd == HWND_OBJECT {
            if hwnd == HWND_DESKTOP {
                for frame in wm.z_order.clone() {
                    wm.invalidate(frame, None, true);
                }
            }
            return ApiResult::Normal(1);
        }
        wm.invalidate(hwnd, rect, include != 0);
        ApiResult::Normal(1)
    }

    /// WinValidateRect(hwnd, prcl, fIncludeClippedChildren) → BOOL.
    pub(super) fn win_validate_rect(&self, tid: u32, hwnd: u32, prcl: GuestPtr, include: u32) -> ApiResult {
        let rect = if prcl.is_null() { Some(None) } else { self.read_rectl_at(prcl).map(Some) };
        let Some(mut wm) = self.checked_hwnd(tid, hwnd, false) else { return ApiResult::Normal(0) };
        if !self.pm_check_flags(tid, include, 1) { return ApiResult::Normal(0); }
        let Some(rect) = rect else { return ApiResult::Normal(0) };
        if hwnd == HWND_DESKTOP {
            for frame in wm.z_order.clone() {
                wm.validate(frame, None, true);
            }
        } else if hwnd != HWND_OBJECT {
            wm.validate(hwnd, rect, include != 0);
        }
        ApiResult::Normal(1)
    }

    /// WinQueryUpdateRect(hwnd, prcl) → BOOL: TRUE when `hwnd` has
    /// something to paint; `prcl` (may be NULL) receives the update
    /// rectangle, (0,0,0,0) when there is none.
    pub(super) fn win_query_update_rect(&self, tid: u32, hwnd: u32, prcl: GuestPtr) -> ApiResult {
        let Some(wm) = self.checked_hwnd(tid, hwnd, false) else { return ApiResult::Normal(0) };
        let r = wm.update_rect(hwnd);
        drop(wm);
        let r = if r.is_empty() { EMPTY_RECTL } else { r };
        if !prcl.is_null() && !self.write_rectl_at(prcl, r) { return ApiResult::Normal(0); }
        ApiResult::Normal(!r.is_empty() as u32)
    }

    /// WinBeginPaint's update region, its bounding rectangle written to
    /// `prcl` (if not NULL).
    pub(super) fn begin_paint_region(&self, hwnd: u32, prcl: GuestPtr) -> Region {
        let r = self.shared.window_mgr.lock_or_recover().begin_paint(hwnd);
        if !prcl.is_null() {
            self.write_rectl_at(prcl, bounds_of(&r));
        }
        r
    }

    /// WinScrollWindow(hwnd, dx, dy, prclScroll, prclClip, hrgnUpdate,
    /// prclUpdate, flOptions) → LONG complexity of the uncovered area.
    ///
    /// The pels of the scroll rectangle (NULL = the window) move by
    /// `(dx, dy)`; what lands outside the clip rectangle (NULL = the scroll
    /// rectangle) is dropped. The part of the scroll rectangle no moved pel
    /// covers is "uncovered": its bounding rectangle goes to `prclUpdate`,
    /// and with `SW_INVALIDATERGN` it joins the update region. The part of
    /// the old update region in the scroll rectangle moves with its pels,
    /// and so does the cursor.
    /// `SW_SCROLLCHILDREN` moves the child windows (with a scroll
    /// rectangle, those that intersect it). `hrgnUpdate`, when given, is set
    /// to the uncovered area (window coordinates).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn win_scroll_window(&self, tid: u32, hwnd: u32, dx: i32, dy: i32, prcl_scroll: GuestPtr,
                                    prcl_clip: GuestPtr, hrgn: u32, prcl_update: GuestPtr, fl: u32) -> ApiResult {
        if fl & !(SW_SCROLLCHILDREN | SW_INVALIDATERGN) != 0 {
            self.pm_error(tid, PMERR_INVALID_FLAG);
            return ApiResult::Normal(RGN_ERROR);
        }
        // check only: the rectangles are read and the update region
        // settled (scroll_update_region, its own lock) first; paint_target
        // looks the window up again.
        if !self.pm_check_hwnd(tid, hwnd, false) { return ApiResult::Normal(RGN_ERROR); }
        if hwnd == HWND_DESKTOP || hwnd == HWND_OBJECT { return ApiResult::Normal(RGN_ERROR); }
        let read = |p: GuestPtr| -> Result<Option<Rectl>, ()> {
            if p.is_null() { Ok(None) } else { self.read_rectl_at(p).map(Some).ok_or(()) }
        };
        let (Ok(scroll), Ok(clip)) = (read(prcl_scroll), read(prcl_clip)) else {
            return ApiResult::Normal(RGN_ERROR);
        };
        // Nothing is scrolled when the caller cannot be told what to paint.
        if !prcl_update.is_null() && !self.output_ok_at(prcl_update, RECTL_SIZE as usize) {
            return ApiResult::Normal(RGN_ERROR);
        }
        if self.scroll_update_region(tid, hrgn).is_err() { return ApiResult::Normal(RGN_ERROR); }
        let (dx, dy) = (dx.clamp(-MAX_SCROLL, MAX_SCROLL), dy.clamp(-MAX_SCROLL, MAX_SCROLL));

        let mut wm = self.shared.window_mgr.lock_or_recover();
        let (target, ox, oy) = wm.paint_target(hwnd);
        let whole = wm.window_rectl(target);
        let s = match scroll {
            None => Some(whole),
            Some(r) => r.offset(ox, oy).intersect(&whole),
        };
        let c = match clip {
            None => s,
            Some(r) => r.offset(ox, oy).intersect(&whole),
        };
        let area = s.zip(c).and_then(|(s, c)| s.intersect(&c));
        let dest = s.zip(c).and_then(|(s, c)| s.offset(dx, dy).intersect(&c));
        let mut uncovered = match (area, dest) {
            (Some(a), Some(d)) => rect_difference(&a, &d),
            (Some(a), None) => vec![a],
            (None, _) => Vec::new(),
        };

        // The old update region goes with what it covers (the page), with
        // or without SW_INVALIDATERGN.
        let old = wm.get_window(target).map_or_else(Region::empty, |w| w.update.clone());
        if let Some(a) = area && !old.is_empty() {
            let went = Region::combine(&old, &region_of_rect(&a), SetOp::And).and_then(|mut r| {
                r.offset(dx, dy);
                Region::combine(&r, &region_of_rect(&dest.unwrap_or(EMPTY_RECTL)), SetOp::And)
            });
            // Too complex to keep apart: the old one stays as it is.
            if let Some(went) = went && let Some(rest) = Region::combine(&old, &region_of_rect(&a), SetOp::Diff) {
                let now = union(&rest, &went);
                let none = now.is_empty();
                if let Some(w) = wm.get_window_mut(target) { w.update = now; }
                if none { wm.withdraw_paint(target); }
            }
        }

        // Move the pels on the frame's surface.
        let frame = wm.find_frame_for_hwnd(target);
        if let Some(d) = dest {
            let (ax, ay, _, _) = wm.get_abs_rect_in_frame(target);
            if let Some(surface) = wm.frame_surface(frame) {
                let d = d.offset(ax, ay);
                surface.lock_or_recover().scroll(d.x_left, d.y_bottom, d.x_right, d.y_top, dx, dy);
            }
            // The windows over this one share its frame's picture and stay
            // where they are, but for the children that go with it.
            if let Some(area) = area && (dx, dy) != (0, 0) {
                let left = wm.repaint_under_scroll(target, fl & SW_SCROLLCHILDREN == 0, (area, d), (dx, dy));
                if !left.is_empty() { uncovered = joined(uncovered.into_iter().chain(left)); }
            }
        }
        wm.mark_dirty(frame);
        // The cursor goes with what it stands in.
        if let Some(a) = area {
            for c in wm.cursors.values_mut().filter(|c| c.hwnd == target) {
                let at = Rectl::new(c.x, c.y, c.x.saturating_add(c.cx), c.y.saturating_add(c.cy));
                if at.intersect(&a).is_some() { (c.x, c.y) = (c.x.saturating_add(dx), c.y.saturating_add(dy)); }
            }
        }

        if fl & SW_SCROLLCHILDREN != 0 {
            let children = wm.get_window(target).map(|w| w.children.clone()).unwrap_or_default();
            for child in children {
                let Some(w) = wm.get_window_mut(child) else { continue };
                let at = Rectl::new(w.x, w.y, w.x + w.cx, w.y + w.cy);
                if scroll.is_none() || s.is_some_and(|s| s.intersect(&at).is_some()) {
                    w.x = (w.x + dx).clamp(-MAX_WINDOW_COORD, MAX_WINDOW_COORD);
                    w.y = (w.y + dy).clamp(-MAX_WINDOW_COORD, MAX_WINDOW_COORD);
                }
            }
        }

        if fl & SW_INVALIDATERGN != 0 {
            for r in &uncovered {
                wm.invalidate(target, Some(*r), false);
            }
        }
        drop(wm);

        let (bound, complexity) = region_of(&uncovered);
        let in_window: Vec<Rectl> = uncovered.iter().map(|r| r.offset(-ox, -oy)).collect();
        self.set_region_rects(hrgn, &in_window);
        if !prcl_update.is_null() {
            let out = if bound.is_empty() { EMPTY_RECTL } else { bound.offset(-ox, -oy) };
            self.write_rectl_at(prcl_update, out);
        }
        ApiResult::Normal(complexity)
    }

    /// WinDrawBorder(hps, prcl, cx, cy, clrFore, clrBack, flCmd) → BOOL.
    ///
    /// The border runs inside `prcl` (exclusive at the right and top),
    /// `cx` pels wide at the left and right and `cy` at the bottom and top
    /// (times `SV_CXBORDER` / `SV_CYBORDER` with `DB_STANDARD`); with
    /// `DB_INTERIOR` the rest is filled too. The border is `clrFore` on
    /// `clrBack`, the interior the reverse, or with `DB_AREAATTRS` the
    /// presentation space's area pattern and colours (reversed inside),
    /// combined with the destination by the `DB_ROP` operation.
    /// `DB_DLGBORDER` draws in the active (with `DB_PATCOPY`) or inactive
    /// (with `DB_PATINVERT`) title-bar colour, the interior in `clrBack`.
    /// `DB_RAISED` / `DB_DEPRESSED` (ADR-0218, Warpine's own reading) draw
    /// the left and top sides in `SYSCLR_BUTTONLIGHT` and the right and
    /// bottom ones in `SYSCLR_BUTTONDARK`, or the other way round, over what
    /// was there; the interior is `clrBack` too.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn win_draw_border(&self, tid: u32, hps: u32, prcl: GuestPtr, cx: i32, cy: i32,
                                  fore: u32, back: u32, fl: u32) -> ApiResult {
        if fl & !DB_ALL_FLAGS != 0 {
            return self.pm_fail(tid, PMERR_INVALID_FLAG);
        }
        let rop = fl & DB_ROP;
        if rop > DB_AREAMIXMODE {
            return self.pm_fail(tid, PMERR_INV_DRAW_BORDER_OPTION);
        }
        if (fl & (DB_RELIEF | DB_DLGBORDER)).count_ones() > 1 && fl & DB_RELIEF != 0 {
            return self.pm_fail(tid, PMERR_INV_DRAW_BORDER_OPTION);
        }
        let Some(t) = self.ps_target(hps) else { return self.pm_fail(tid, PMERR_INV_HPS) };
        let Some(rc) = self.read_rectl_at(prcl) else { return ApiResult::Normal(0) };
        let (cx, cy) = if fl & DB_STANDARD != 0 {
            (cx.saturating_mul(super::pm_sysvalue::sys_value(SV_CXBORDER)),
             cy.saturating_mul(super::pm_sysvalue::sys_value(SV_CYBORDER)))
        } else {
            (cx, cy)
        };
        let (fore, back, light, dark) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(ps) = wm.ps_map.get(&hps) else { drop(wm); return self.pm_fail(tid, PMERR_INV_HPS) };
            (ps.resolve_color(fore), ps.resolve_color(back),
             ps.resolve_color(SYSCLR_BUTTONLIGHT as u32), ps.resolve_color(SYSCLR_BUTTONDARK as u32))
        };
        // The sides away from the light, which are drawn first and whole,
        // and those towards it.
        let (shaded, lit) = if fl & DB_DEPRESSED != 0 { (light, dark) } else { (dark, light) };
        let solid = |fg: u32, bg: u32| Pattern { fg, bg, ..Pattern::solid(fg) };
        let (border, interior, mix) = if fl & DB_RELIEF != 0 {
            (Pattern::solid(shaded), Pattern::solid(back), Mix::Overpaint)
        } else if fl & DB_DLGBORDER != 0 {
            let color = if rop == DB_PATINVERT { DLG_BORDER_INACTIVE_COLOR } else { DLG_BORDER_ACTIVE_COLOR };
            (Pattern::solid(color), Pattern::solid(back), Mix::Overpaint)
        } else {
            let Some(mix) = border_mix(rop, t.of(Prim::Area).mix) else { return self.pm_fail(tid, PMERR_INV_DRAW_BORDER_OPTION) };
            if fl & DB_AREAATTRS != 0 {
                let p = t.pattern;
                (p, Pattern { fg: p.bg, bg: p.fg, ..p }, mix)
            } else {
                (solid(fore, back), solid(back, fore), mix)
            }
        };
        let fill = |pattern: Pattern| Some(AreaFill { pattern, mix, back_mix: Some(mix) });
        let shape = |(x1, y1, x2, y2): Corners, pattern: Pattern| DrawOp::Shape {
            points: vec![(x1, y1), (x2, y1), (x2, y2), (x1, y2)], closed: true, fill: fill(pattern), stroke: None,
        };
        let (cx, cy) = if fl & DB_RELIEF != 0 { (cx.min(MAX_RELIEF), cy.min(MAX_RELIEF)) } else { (cx, cy) };
        let (parts, inside) = border_parts(&rc, cx, cy);
        for part in parts {
            self.draw_ps(&t, shape(part, border));
        }
        if fl & DB_RELIEF != 0 {
            for part in relief_parts(&rc, cx, cy) {
                self.draw_ps(&t, shape(part, Pattern::solid(lit)));
            }
        }
        if fl & DB_INTERIOR != 0
            && let Some(inside) = inside
        {
            self.draw_ps(&t, shape(inside, interior));
        }
        ApiResult::Normal(1)
    }
}

impl Loader {
    /// WinBeginPaint: with hps = 0 a presentation space is created for the
    /// paint and freed by WinEndPaint; otherwise the given one is used.
    pub(super) fn win_begin_paint(&self, vcpu_id: u32, hwnd: u32, hps_in: u32, prcl: GuestPtr) -> ApiResult {
        // Checked and the PS made under one lock (ADR-0191 rule 2).
        let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0) };
        // The update region goes with this call: a rectangle nobody can be
        // told is refused before (ADR-0193 rule 6).
        if !prcl.is_null() && !self.output_ok_at(prcl, RECTL_SIZE as usize) {
            drop(wm);
            return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS);
        }
        // A presentation space given must be one (PM Reference:
        // PMERR_INV_HPS, NULLHANDLE returned).
        if hps_in != 0 && !wm.ps_map.contains_key(&hps_in) {
            drop(wm);
            self.pm_error(vcpu_id, PMERR_INV_HPS);
            return ApiResult::Normal(0);
        }
        let hps = if hps_in != 0 {
            hps_in
        } else {
            let h = wm.create_ps(hwnd);
            if h == 0 { drop(wm); return self.pm_fail(vcpu_id, PMERR_INSUFFICIENT_MEMORY); }
            if let Some(ps) = wm.ps_map.get_mut(&h) { ps.origin = PsOrigin::Paint; }
            h
        };
        drop(wm);
        // prclPaint receives the update rectangle, which is emptied
        // (pm_paint.rs); the PS is clipped to it until WinEndPaint.
        let r = self.begin_paint_region(hwnd, prcl);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        // The window destroyed by another thread meanwhile takes its
        // presentation spaces: none is handed back (ADR-0191 rule 2;
        // code review 2026-12-12).
        if !wm.ps_map.contains_key(&hps) {
            drop(wm);
            self.pm_error(vcpu_id, PMERR_INVALID_HWND);
            return ApiResult::Normal(0);
        }
        wm.paint_begins(hps, hwnd, hps_in != 0, r);
        ApiResult::Normal(hps)
    }

    /// WinEndPaint: the end of the paint WinBeginPaint began.
    pub(super) fn win_end_paint(&self, vcpu_id: u32, hps: u32) -> ApiResult {
        // Round three's PMWIN table: a PS that is none fails. What follows
        // is of the window found now, whatever becomes of the PS meanwhile.
        let found = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.ps_map.get(&hps).map(|ps| (ps.hwnd, wm.client_to_frame(ps.hwnd), wm.builtin_control_descendants(ps.hwnd)))
        };
        let Some((ps_hwnd, frame_hwnd, controls)) = found else { return self.pm_fail(vcpu_id, PMERR_INV_HPS) };
        // Child controls share the window's FrameBuffer, so whatever the
        // window just painted (typically a full background fill) has
        // covered them. Repaint them on top before presenting (a
        // subclassed one through its subclass, round eight P3).
        for hwnd_ctl in controls {
            self.repaint_control(hwnd_ctl);
        }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        // Dialogs embedded in the window (ADR-0042) paint over it again.
        for d in wm.embedded_dialogs(ps_hwnd) {
            wm.invalidate_window_only(d);
        }
        wm.mark_dirty(frame_hwnd);
        wm.paint_ends(hps);
        ApiResult::Normal(1)
    }

    /// WinFillRect: a rectangle filled with one colour.
    pub(super) fn win_fill_rect(&self, vcpu_id: u32, hps: u32, prcl: GuestPtr, color_idx: u32) -> ApiResult {
        // The colour as the presentation space's colour table gives it
        // (RGB after GpiCreateLogColorTable(LCOLF_RGB)), as WinDrawText's.
        let resolved = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps)
            .map(|ps| ps.resolve_color(color_idx));
        let color = resolved.unwrap_or_else(|| self.map_color(color_idx));
        self.fill_rectangle(vcpu_id, hps, prcl, color, Mix::Overpaint)
    }

    /// The rectangle at `prcl` filled through `hps`: nothing for an empty
    /// one, FALSE without one.
    pub(super) fn fill_rectangle(&self, vcpu_id: u32, hps: u32, prcl: GuestPtr, color: u32, mix: Mix) -> ApiResult {
        // Into whatever the PS draws into (its window or a bitmap),
        // through its clip region.
        let Some(t) = self.ps_target(hps) else { return self.pm_fail(vcpu_id, PMERR_INV_HPS) };
        let Some(r) = self.read_rectl_at(prcl) else { return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS) };
        // RECTL is exclusive at the top and right; any numbers may be in it.
        if !r.is_empty() {
            self.draw_ps(&t, DrawOp::Box {
                x1: r.x_left, y1: r.y_bottom, x2: r.x_right - 1, y2: r.y_top - 1, color, fill: true, mix,
            });
        }
        ApiResult::Normal(1)
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_attrs::{Attr, Prim, Value};
    use super::super::pm_win::tests::call_pmwin;
    use super::*;
    use crate::loader::vm_backend::mock::MockVcpu;
    use crate::loader::pm_error::error_id;

    fn call(loader: &Loader, ordinal: u32, args: &[u32]) -> u32 {
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        for (i, &a) in args.iter().enumerate() {
            loader.guest_write::<u32>(esp + 4 + i as u32 * 4, a).unwrap();
        }
        match loader.handle_pmwin_call(&mut vcpu, 0, ordinal) {
            ApiResult::Normal(v) => v,
            other => panic!("PMWIN ordinal {} returned {:?}", ordinal, other),
        }
    }

    // PMWIN ordinals (doc/os2_ordinals.md).
    const WIN_DRAW_BORDER: u32 = 731;
    const WIN_QUERY_UPDATE_RECT: u32 = 831;
    const WIN_SCROLL_WINDOW: u32 = 849;
    const WIN_VALIDATE_RECT: u32 = 895;
    const ORD_WIN_BEGIN_PAINT: u32 = 703;
    const ORD_WIN_INVALIDATE_RECT: u32 = 765;
    const ORD_WIN_CREATE_MSG_QUEUE: u32 = 716;
    const ORD_WIN_GET_LAST_ERROR: u32 = 753;
    const RC: u32 = 0x3000;
    const OUT: u32 = 0x3100;

    fn put_rect(loader: &Loader, at: u32, r: Rectl) {
        assert!(loader.write_rectl(at, r));
    }

    fn get_rect(loader: &Loader, at: u32) -> Rectl {
        loader.read_rectl(at).unwrap()
    }

    fn last_error(loader: &Loader) -> u32 {
        call(loader, ORD_WIN_GET_LAST_ERROR, &[0])
    }

    /// A queue, and a 200×100 visible window of it with a 40×20 child at (10, 10).
    fn setup() -> (Loader, u32, u32, u32) {
        let loader = Loader::new_mock();
        let hmq = call(&loader, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]);
        let (win, child) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let win = wm.create_window("App".into(), 0, hmq);
            let w = wm.get_window_mut(win).unwrap();
            (w.cx, w.cy, w.visible) = (200, 100, true);
            let child = wm.create_window("Kid".into(), win, hmq);
            let c = wm.get_window_mut(child).unwrap();
            (c.x, c.y, c.cx, c.cy, c.visible) = (10, 10, 40, 20, true);
            (win, child)
        };
        (loader, hmq, win, child)
    }

    /// What a hidden or destroyed child covered is painted by its parent;
    /// one whose update is disabled leaves its picture, and comes back
    /// painted with WinShowWindow(TRUE).
    #[test]
    fn what_is_hidden_or_destroyed_is_painted_over() {
        const SET_WINDOW_POS: u32 = 875;
        const ENABLE_UPDATE: u32 = 736;
        const IS_VISIBLE: u32 = 775;
        let (loader, _, win, child) = setup();
        let at = Rectl::new(10, 10, 50, 30);
        let valid = || {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.begin_paint(win);
            wm.begin_paint(child);
        };
        for (hide, show) in [
            ((ORD_WIN_SHOW_WINDOW, vec![child, 0]), (ORD_WIN_SHOW_WINDOW, vec![child, 1])),
            ((SET_WINDOW_POS, vec![child, 0, 0, 0, 0, 0, SWP_HIDE]), (SET_WINDOW_POS, vec![child, 0, 0, 0, 0, 0, SWP_SHOW])),
        ] {
            valid();
            assert_eq!(call(&loader, hide.0, &hide.1), 1);
            assert_eq!(update(&loader, win), at, "what it covered");
            valid();
            assert_eq!(call(&loader, show.0, &show.1), 1);
            assert_eq!(update(&loader, child), Rectl::new(0, 0, 40, 20), "shown: painted");
            assert!(update(&loader, win).is_empty());
        }
        valid();
        assert_eq!(call(&loader, SET_WINDOW_POS, &[child, 0, 0, 0, 0, 0, SWP_HIDE | SWP_NOREDRAW]), 1);
        assert!(update(&loader, win).is_empty(), "SWP_NOREDRAW");
        call(&loader, ORD_WIN_SHOW_WINDOW, &[child, 1]);
        // Its update disabled: WS_VISIBLE is clear, the picture stays.
        valid();
        assert_eq!(call(&loader, ENABLE_UPDATE, &[child, 0]), 1);
        assert_eq!(call(&loader, IS_VISIBLE, &[child]), 0);
        assert!(update(&loader, win).is_empty() && update(&loader, child).is_empty(), "no redraw");
        assert_eq!(call(&loader, ORD_WIN_SHOW_WINDOW, &[child, 1]), 1);
        assert_eq!(call(&loader, IS_VISIBLE, &[child]), 1);
        assert_eq!(update(&loader, child), Rectl::new(0, 0, 40, 20), "the page's way to have it redrawn");
        assert!(!loader.shared.window_mgr.lock_or_recover().is_update_disabled(child));
        // Destroyed.
        valid();
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let mut chain = super::super::pm_destroy::DestroyChain::new(child, 1);
        wm.destroy_step(&mut chain);
        assert_eq!(wm.update_rect(win), at);
    }

    /// WS_CLIPCHILDREN keeps a parent's drawing out of its visible children,
    /// and WinGetClipPS does what it is asked instead.
    #[test]
    fn a_parents_drawing_leaves_clipped_children_alone() {
        const GET_CLIP_PS: u32 = 749;
        let (loader, _, win, child) = setup();
        let fill = |hps: u32, color: u32| {
            put_rect(&loader, RC, Rectl::new(0, 0, 200, 100));
            assert_eq!(call(&loader, ORD_WIN_FILL_RECT, &[hps, RC, color]), 1);
        };
        let hps = call(&loader, ORD_WIN_GET_PS, &[win]);
        fill(hps, CLR_RED);
        let red = pel(&loader, win, 100, 50);
        assert_eq!(pel(&loader, win, 20, 20), red, "without the style it is painted over");
        loader.shared.window_mgr.lock_or_recover().get_window_mut(win).unwrap().style |= WS_CLIPCHILDREN;
        fill(hps, CLR_BLUE);
        assert_ne!(pel(&loader, win, 100, 50), red);
        assert_eq!(pel(&loader, win, 20, 20), red, "the child's place");
        assert_ne!(pel(&loader, win, 9, 10), red);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(child).unwrap().visible = false;
        fill(hps, CLR_BLUE);
        assert_ne!(pel(&loader, win, 20, 20), red, "a hidden child clips nothing");
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.get_window_mut(child).unwrap().visible = true;
            wm.get_window_mut(win).unwrap().style &= !WS_CLIPCHILDREN;
        }
        let clipped = call(&loader, GET_CLIP_PS, &[win, 0, PSF_CLIPCHILDREN]);
        assert_ne!(clipped, 0);
        fill(clipped, CLR_RED);
        assert_eq!(pel(&loader, win, 100, 50), red);
        assert_ne!(pel(&loader, win, 20, 20), red);
        assert_eq!(call(&loader, GET_CLIP_PS, &[win, 0, PSF_CLIPUPWARDS | PSF_CLIPDOWNWARDS]), 0);
        assert_eq!(last_error(&loader), error_id(0x8, PMERR_INVALID_FLAG));
    }

    /// An empty rectangle fills and inverts nothing, one that cannot be read
    /// fails the call.
    #[test]
    fn empty_rectangles_draw_nothing() {
        const INVERT: u32 = 767;
        let (loader, _, win, _) = setup();
        let hps = call(&loader, ORD_WIN_GET_PS, &[win]);
        let blank = pel(&loader, win, 5, 5);
        for r in [Rectl::new(5, 5, 5, 20), Rectl::new(5, 5, 20, 5), Rectl::new(5, 5, 5, 5), Rectl::new(9, 9, 5, 5)] {
            put_rect(&loader, RC, r);
            assert_eq!(call(&loader, ORD_WIN_FILL_RECT, &[hps, RC, CLR_RED]), 1);
            assert_eq!(call(&loader, INVERT, &[hps, RC]), 1);
            for (x, y) in [(4, 5), (5, 4), (4, 4), (5, 5), (8, 8)] { assert_eq!(pel(&loader, win, x, y), blank, "{r:?} at {x}, {y}"); }
        }
        for args in [&[hps, 0, 0][..], &[hps, 0xFFFF_FFF0, 0]] {
            assert_eq!(call(&loader, ORD_WIN_FILL_RECT, args), 0);
            assert_eq!(last_error(&loader), error_id(0x8, PMERR_INVALID_PARAMETERS));
            assert_eq!(call(&loader, INVERT, args), 0);
            assert_eq!(last_error(&loader), error_id(0x8, PMERR_INVALID_PARAMETERS));
        }
    }

    /// A presentation space given to WinBeginPaint draws into that window
    /// until WinEndPaint, and is then what it was.
    #[test]
    fn a_given_presentation_space_is_lent_to_the_paint() {
        let (loader, _, win, child) = setup();
        let hps = call(&loader, ORD_WIN_GET_PS, &[win]);
        call(&loader, ORD_WIN_INVALIDATE_RECT, &[win, 0, 1]);
        assert_eq!(call(&loader, ORD_WIN_BEGIN_PAINT, &[win, hps, 0]), hps);
        assert_eq!(call(&loader, ORD_WIN_BEGIN_PAINT, &[child, hps, 0]), hps);
        put_rect(&loader, RC, Rectl::new(0, 0, 5, 5));
        let blank = pel(&loader, win, 1, 1);
        assert_eq!(call(&loader, ORD_WIN_FILL_RECT, &[hps, RC, CLR_RED]), 1);
        assert_eq!(pel(&loader, win, 1, 1), blank);
        assert_ne!(pel(&loader, win, 11, 11), blank, "in the child");
        assert_eq!(call(&loader, ORD_WIN_END_PAINT, &[hps]), 1);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let ps = &wm.ps_map[&hps];
            assert_eq!(ps.hwnd, win);
            assert!(ps.paint_clip.is_some() && ps.painting.is_some(), "the outer paint goes on");
        }
        assert_eq!(call(&loader, ORD_WIN_END_PAINT, &[hps]), 1);
        assert!(loader.shared.window_mgr.lock_or_recover().ps_map[&hps].paint_clip.is_none());
        // The window gone in the middle of its paint: not the program's PS.
        assert_eq!(call(&loader, ORD_WIN_BEGIN_PAINT, &[child, hps, 0]), hps);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        wm.destroy_window(child);
        assert_eq!(wm.ps_map.get(&hps).map(|ps| (ps.hwnd, ps.painting)), Some((win, None)));
    }

    /// Without SW_SCROLLCHILDREN a child stays, and what the moved pels did
    /// to its picture and to the window's is painted again; the update
    /// region and the cursor go with the pels.
    #[test]
    fn scrolling_past_a_child_repaints_it_and_moves_the_update_region() {
        let (loader, _, win, child) = setup();
        let old = Rectl::new(100, 50, 120, 60);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.begin_paint(win);
            wm.begin_paint(child);
            wm.invalidate(win, Some(old), false);
            wm.cursors.insert(1, super::super::pm_cursor::PmCursor {
                hwnd: win, x: 60, y: 60, cx: 2, cy: 8, fs: 0, clip: None, hide_level: 0,
            });
        }
        let r = call(&loader, WIN_SCROLL_WINDOW, &[win, 30, 0, 0, 0, 0, OUT, 0]);
        assert_eq!((r, get_rect(&loader, OUT)), (RGN_COMPLEX, Rectl::new(0, 0, 80, 100)), "with where the child's picture went");
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.cursors[&1].x, 90);
        let u = wm.update_region(win);
        assert!(u.contains(140, 55) && !u.contains(105, 55), "the update region went along");
        assert!(!u.contains(60, 15), "the caller paints what it is told");
        assert_eq!(wm.update_rect(child), Rectl::new(20, 0, 40, 20), "what came over the child");
        drop(wm);
        call(&loader, WIN_SCROLL_WINDOW, &[win, 0, 5, 0, 0, 0, OUT, SW_INVALIDATERGN]);
        let u = loader.shared.window_mgr.lock_or_recover().update_region(win);
        assert!(u.contains(40, 28) && u.contains(100, 2), "or is asked to");
    }

    /// A rectangle the caller cannot be told is refused before the update
    /// region is taken or anything scrolled.
    #[test]
    fn a_bad_rectangle_costs_neither_the_update_region_nor_a_scroll() {
        let (loader, _, win, _) = setup();
        call(&loader, ORD_WIN_INVALIDATE_RECT, &[win, 0, 0]);
        let before = update(&loader, win);
        assert!(!before.is_empty());
        assert_eq!(call(&loader, 703, &[win, 0, 0xFFFF_FFF0]), 0);
        assert_eq!(loader.shared.pm_errors.take(0), error_id(0x8, PMERR_INVALID_PARAMETERS));
        assert_eq!(update(&loader, win), before);
        assert!(loader.shared.window_mgr.lock_or_recover().ps_map.is_empty());
        assert_eq!(call(&loader, 849, &[win, 5, 0, 0, 0, 0, 0xFFFF_FFF0, SW_INVALIDATERGN]), RGN_ERROR);
        assert_eq!(update(&loader, win), before);
    }

    fn paints(loader: &Loader, hmq: u32) -> Vec<u32> {
        let wm = loader.shared.window_mgr.lock_or_recover();
        let mq = wm.get_mq(hmq).unwrap();
        let mq = mq.lock_or_recover();
        mq.messages.iter().filter(|m| m.msg == WM_PAINT).map(|m| m.hwnd).collect()
    }

    fn update(loader: &Loader, hwnd: u32) -> Rectl {
        loader.shared.window_mgr.lock_or_recover().update_rect(hwnd)
    }

    const ORD_WIN_FILL_RECT: u32 = 743;
    const ORD_WIN_GET_PS: u32 = 757;
    const ORD_WIN_GET_CLIP_PS: u32 = 749;
    const ORD_WIN_END_PAINT: u32 = 738;
    const ORD_WIN_SHOW_WINDOW: u32 = 883;
    const ORD_WIN_UPDATE_WINDOW: u32 = 892;
    const ORD_GPI_QUERY_PEL: u32 = 476;
    const RED: u32 = 0x00FF_0000;

    /// A 300×200 frame whose client sits at (5, 10) in the frame's surface,
    /// 280×170, with a 40×30 child of the client at (20, 30).
    fn framed() -> (Loader, u32, u32, u32, u32) {
        let loader = Loader::new_mock();
        let hmq = call(&loader, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]);
        let (frame, client, child) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window("Frame".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            let child = wm.create_window("Kid".into(), client, hmq);
            for (h, geo) in [(frame, (0, 0, 300, 200)), (client, (5, 10, 280, 170)), (child, (20, 30, 40, 30))] {
                let w = wm.get_window_mut(h).unwrap();
                (w.x, w.y, w.cx, w.cy) = geo;
                w.visible = true;
            }
            (frame, client, child)
        };
        (loader, hmq, frame, client, child)
    }

    fn pel(loader: &Loader, frame: u32, x: i32, y: i32) -> Option<u32> {
        let s = loader.shared.window_mgr.lock_or_recover().frame_surface(frame).unwrap();
        let s = s.lock_or_recover();
        s.pel(x, y)
    }

    fn fill(loader: &Loader, hps: u32, r: Rectl, color: u32) {
        put_rect(loader, RC, r);
        assert_eq!(call(loader, ORD_WIN_FILL_RECT, &[hps, RC, color]), 1);
    }

    fn query_pel(loader: &Loader, hps: u32, x: i32, y: i32) -> u32 {
        let mut vcpu = MockVcpu::new();
        vcpu.regs.rsp = 0x1000;
        for (i, v) in [hps, OUT + 0x40].iter().enumerate() { loader.guest_write::<u32>(0x1004 + 4 * i as u32, *v).unwrap(); }
        loader.guest_write::<i32>(OUT + 0x40, x).unwrap();
        loader.guest_write::<i32>(OUT + 0x44, y).unwrap();
        match loader.handle_pmgpi_call(&mut vcpu, 0, ORD_GPI_QUERY_PEL) {
            ApiResult::Normal(v) => v,
            other => panic!("{other:?}"),
        }
    }

    /// A child window's PS draws at the child's place in its frame's
    /// surface, clipped to the child, and reads back from there.
    #[test]
    fn a_child_windows_ps_draws_at_its_place() {
        let (loader, _, frame, _, child) = framed();
        let hps = call(&loader, ORD_WIN_GET_PS, &[child]);
        assert_ne!(hps, 0);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().ps_draw_target(hps),
                   Some(super::super::pm_types::DrawTarget::Child { frame, hwnd: child }));
        let before = pel(&loader, frame, 5, 5);
        fill(&loader, hps, Rectl::new(-10, -10, 100, 100), RED);
        // The child spans the frame surface's (25, 40) .. (65, 70).
        assert_eq!(pel(&loader, frame, 25, 40), Some(RED), "its bottom-left corner");
        assert_eq!(pel(&loader, frame, 64, 69), Some(RED), "its top-right pel");
        assert_eq!(pel(&loader, frame, 65, 50), before, "clipped at its right edge");
        assert_eq!(pel(&loader, frame, 24, 50), before, "and its left");
        assert_eq!(pel(&loader, frame, 5, 5), before, "the rest is left alone");
        // GpiQueryPel reads the child's own coordinates.
        assert_eq!(query_pel(&loader, hps, 0, 0), 2, "red, as its colour-table index (CLR_RED)");
        assert_eq!(query_pel(&loader, hps, 40, 0), GPI_ALTERROR as u32, "outside the child");
    }

    /// A child window's own presentation spaces have its lower-left corner
    /// as their origin wherever it is: a PS associated with its window DC
    /// (`WinOpenWindowDC`, `GpiCreatePS(GPIA_ASSOC)`), and a cached PS
    /// kept while the child moves (the origin follows it).
    #[test]
    fn a_child_windows_ps_has_its_window_origin() {
        let (loader, _, frame, _, child) = framed();
        let hdc = call(&loader, 794, &[child]);
        assert_ne!(hdc, 0);
        let gpi = |ord: u32, args: &[u32]| {
            let mut vcpu = MockVcpu::new();
            vcpu.regs.rsp = 0x1000;
            for (i, &a) in args.iter().enumerate() { loader.guest_write::<u32>(0x1004 + 4 * i as u32, a).unwrap(); }
            match loader.handle_pmgpi_call(&mut vcpu, 0, ord) { ApiResult::Normal(v) => v, other => panic!("{other:?}") }
        };
        let assoc = gpi(369, &[0, hdc, 0, PU_PELS | GPIA_ASSOC]);
        assert_ne!(assoc, 0);
        let before = pel(&loader, frame, 24, 39);
        fill(&loader, assoc, Rectl::new(0, 0, 2, 2), RED);
        // The child's (0, 0) is the frame surface's (25, 40).
        assert_eq!(pel(&loader, frame, 25, 40), Some(RED), "the window DC's PS: the child's corner");
        assert_eq!(pel(&loader, frame, 24, 39), before);
        let cached = call(&loader, ORD_WIN_GET_PS, &[child]);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(child).unwrap();
            (w.x, w.y) = (100, 80);
        }
        fill(&loader, cached, Rectl::new(0, 0, 2, 2), 0x0000_FF00);
        assert_eq!(pel(&loader, frame, 105, 90), Some(0x0000_FF00), "a kept PS follows the moved child");
        fill(&loader, assoc, Rectl::new(1, 1, 2, 2), 0x0000_00FF);
        assert_eq!(pel(&loader, frame, 106, 91), Some(0x0000_00FF), "the window DC's PS too");
    }

    /// The update area is a region: two invalidated rectangles stay two,
    /// a validation cuts a hole, and WinBeginPaint clips to exactly that.
    #[test]
    fn the_update_area_is_a_region() {
        let (loader, _, frame, client, _) = framed();
        let hps = call(&loader, ORD_WIN_GET_PS, &[client]);
        fill(&loader, hps, Rectl::new(0, 0, 280, 170), 0x00FF_FFFF);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        wm.validate(client, None, true);
        wm.invalidate(client, Some(Rectl::new(0, 0, 20, 20)), false);
        wm.invalidate(client, Some(Rectl::new(100, 100, 120, 120)), false);
        assert_eq!(wm.update_rect(client), Rectl::new(0, 0, 120, 120), "bounds");
        let u = wm.update_region(client);
        assert!(!u.contains(50, 50), "the gap between them is not to be painted");
        assert!(u.contains(5, 5) && u.contains(110, 110));
        // A hole in the middle of a rectangle stays a hole.
        wm.invalidate(client, Some(Rectl::new(0, 0, 60, 60)), false);
        wm.validate(client, Some(Rectl::new(20, 20, 40, 40)), false);
        let u = wm.update_region(client);
        assert!(!u.contains(30, 30) && u.contains(10, 30) && u.contains(50, 50));
        drop(wm);
        let ps = call(&loader, ORD_WIN_BEGIN_PAINT, &[client, 0, OUT]);
        assert_eq!(get_rect(&loader, OUT), Rectl::new(0, 0, 120, 120), "prclPaint: the bounds");
        fill(&loader, ps, Rectl::new(0, 0, 280, 170), RED);
        assert_eq!(pel(&loader, frame, 5 + 10, 10 + 10), Some(RED));
        assert_eq!(pel(&loader, frame, 5 + 30, 10 + 30), Some(0x00FF_FFFF), "the hole is clipped");
        assert_eq!(pel(&loader, frame, 5 + 80, 10 + 80), Some(0x00FF_FFFF), "between the parts too");
        assert_eq!(pel(&loader, frame, 5 + 110, 10 + 110), Some(RED));
        call(&loader, ORD_WIN_END_PAINT, &[ps]);
        assert!(loader.shared.window_mgr.lock_or_recover().update_region(client).is_empty());
    }

    /// A child window's PS also stays inside the child's parent.
    #[test]
    fn a_grandchilds_ps_is_clipped_to_its_parent() {
        let (loader, hmq, frame, _, child) = framed();
        // A 40×40 grandchild at (30, 10) in the 40×30 child sticks out of it
        // to the right and the top.
        let grand = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let g = wm.create_window("Kid".into(), child, hmq);
            let w = wm.get_window_mut(g).unwrap();
            (w.x, w.y, w.cx, w.cy, w.visible) = (30, 10, 40, 40, true);
            g
        };
        let before = pel(&loader, frame, 80, 60);
        let hps = call(&loader, ORD_WIN_GET_PS, &[grand]);
        fill(&loader, hps, Rectl::new(0, 0, 40, 40), RED);
        // The child spans the frame surface's (25, 40) .. (65, 70); the
        // grandchild (55, 50) .. (95, 90).
        assert_eq!(pel(&loader, frame, 60, 60), Some(RED), "inside both");
        assert_eq!(pel(&loader, frame, 80, 60), before, "outside its parent: clipped");
        assert_eq!(pel(&loader, frame, 60, 75), before, "above its parent too");
    }

    /// WinBeginPaint clips its PS to the update rectangle until WinEndPaint.
    #[test]
    fn a_begin_paint_ps_is_clipped_to_the_update_rectangle() {
        let (loader, _, frame, client, _) = framed();
        // Paint the client white, validate it, then invalidate (10,10)-(30,30).
        let hps = call(&loader, ORD_WIN_GET_PS, &[client]);
        fill(&loader, hps, Rectl::new(0, 0, 280, 170), 0x00FF_FFFF);
        loader.shared.window_mgr.lock_or_recover().validate(client, None, true);
        put_rect(&loader, RC, Rectl::new(10, 10, 30, 30));
        call(&loader, ORD_WIN_INVALIDATE_RECT, &[client, RC, 0]);
        let ps = call(&loader, ORD_WIN_BEGIN_PAINT, &[client, 0, OUT]);
        assert_eq!(get_rect(&loader, OUT), Rectl::new(10, 10, 30, 30));
        fill(&loader, ps, Rectl::new(0, 0, 280, 170), RED);
        // The client is at (5, 10) in the frame's surface.
        assert_eq!(pel(&loader, frame, 5 + 15, 10 + 15), Some(RED), "inside the update rectangle");
        assert_eq!(pel(&loader, frame, 5 + 50, 10 + 50), Some(0x00FF_FFFF), "outside: clipped");
        assert_eq!(call(&loader, ORD_WIN_END_PAINT, &[ps]), 1);
        // A PS passed in loses the clip at WinEndPaint; nothing to update
        // means no clip at all.
        call(&loader, ORD_WIN_INVALIDATE_RECT, &[client, RC, 0]);
        assert_eq!(call(&loader, ORD_WIN_BEGIN_PAINT, &[client, hps, OUT]), hps);
        assert!(loader.shared.window_mgr.lock_or_recover().ps_map[&hps].paint_clip.is_some());
        call(&loader, ORD_WIN_END_PAINT, &[hps]);
        assert!(loader.shared.window_mgr.lock_or_recover().ps_map[&hps].paint_clip.is_none());
        assert_eq!(call(&loader, ORD_WIN_BEGIN_PAINT, &[client, hps, OUT]), hps);
        assert!(loader.shared.window_mgr.lock_or_recover().ps_map[&hps].paint_clip.is_none());
    }

    /// WinShowWindow invalidates a window it shows; WinUpdateWindow has the
    /// window and its descendants that need painting paint before it returns.
    #[test]
    fn show_invalidates_and_update_window_paints_at_once() {
        let (loader, hmq, _, client, child) = framed();
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            for h in [client, child] {
                let w = wm.get_window_mut(h).unwrap();
                w.pfn_wp = 0x5000;
            }
            wm.validate(client, None, true);
            wm.get_window_mut(child).unwrap().visible = false;
        }
        call(&loader, ORD_WIN_SHOW_WINDOW, &[child, 1]);
        assert!(!update(&loader, child).is_empty(), "shown: to be painted");
        assert!(paints(&loader, hmq).contains(&child));
        call(&loader, ORD_WIN_SHOW_WINDOW, &[child, 1]);
        // WinUpdateWindow on the client: only the child needs painting.
        loader.shared.window_mgr.lock_or_recover().owner_calls.clear();
        assert_eq!(call(&loader, ORD_WIN_UPDATE_WINDOW, &[client]), 1);
        let calls: Vec<u32> = loader.shared.window_mgr.lock_or_recover().owner_calls.iter()
            .filter(|c| c.kind == super::super::pm_owner::OwnerCallKind::SyncPaint).map(|c| c.control).collect();
        assert_eq!(calls, vec![child]);
    }

    #[test]
    fn difference_and_complexity() {
        let a = Rectl::new(0, 0, 10, 10);
        assert!(rect_difference(&a, &a).is_empty());
        assert_eq!(rect_difference(&a, &Rectl::new(20, 20, 30, 30)), vec![a]);
        // Scrolled up by 3: the bottom band is uncovered.
        let d = rect_difference(&a, &Rectl::new(0, 3, 10, 13));
        assert_eq!(d, vec![Rectl::new(0, 0, 10, 3)]);
        assert_eq!(region_of(&d), (Rectl::new(0, 0, 10, 3), RGN_RECT));
        // Diagonal: an L shape.
        let d = rect_difference(&a, &Rectl::new(2, 3, 12, 13));
        assert_eq!(region_of(&d), (a, RGN_COMPLEX));
        assert_eq!(d.iter().map(area).sum::<i64>(), 100 - 8 * 7);
        assert_eq!(region_of(&[]), (EMPTY_RECTL, RGN_NULL));
        // A hole: four pieces.
        assert_eq!(rect_difference(&a, &Rectl::new(2, 2, 8, 8)).len(), 4);
    }

    #[test]
    fn border_parts_follow_the_reference() {
        let rc = Rectl::new(10, 20, 30, 40); // 20 × 20
        let (parts, inside) = border_parts(&rc, 2, 3);
        assert_eq!(parts, vec![(10, 20, 29, 22), (10, 37, 29, 39), (10, 23, 11, 36), (28, 23, 29, 36)]);
        assert_eq!(inside, Some((12, 23, 27, 36)));
        // No border: everything is interior.
        assert_eq!(border_parts(&rc, 0, 0), (vec![], Some((10, 20, 29, 39))));
        // Borders that meet: one rectangle, no interior.
        assert_eq!(border_parts(&rc, 10, 1), (vec![(10, 20, 29, 39)], None));
        // Only horizontal sides.
        assert_eq!(border_parts(&rc, 0, 1).0.len(), 2);
        // The widest rectangle a program can give (code review 2026-12-04).
        let all = Rectl::new(i32::MIN, 0, i32::MAX, 10);
        assert_eq!(border_parts(&all, 1, 1).0.len(), 4);
        assert_eq!(border_parts(&Rectl::new(5, 5, 5, 9), 1, 1), (vec![], None));
    }

    /// A live resize waits for `paint_pending` to clear (ADR-0052
    /// addendum): it is set while a window of the frame has something to
    /// paint, and cleared by validating it (what `WinEndPaint` does).
    #[test]
    fn paint_pending_follows_the_frames_update_regions() {
        let (loader, _hmq, frame, client) = setup();
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        wm.validate(frame, None, true);
        assert!(!wm.paint_pending(frame));
        wm.invalidate(client, None, false);
        assert!(wm.paint_pending(frame), "the client has an update region");
        assert!(!wm.paint_pending(frame + 1000), "another frame is not affected");
        wm.validate(client, None, true);
        assert!(!wm.paint_pending(frame), "painted");
        drop(wm);
        // Between WinBeginPaint and WinEndPaint the update region is empty,
        // yet the paint is in progress: still pending.
        loader.shared.window_mgr.lock_or_recover().invalidate(client, None, false);
        let hps = call(&loader, ORD_WIN_BEGIN_PAINT, &[client, 0, 0]);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            assert!(wm.paint_in_progress(frame) && wm.paint_pending(frame), "being painted");
            let paints = wm.paints_in_progress(Some(frame));
            assert_eq!(paints.len(), 1);
            assert_eq!(paints[0].0, hps);
            assert_eq!(wm.paints_in_progress(None), paints, "every window's paints");
            assert!(wm.paints_in_progress(Some(frame + 1000)).is_empty());
        }
        call(&loader, ORD_WIN_END_PAINT, &[hps]);
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(!wm.paint_in_progress(frame) && !wm.paint_pending(frame), "the paint has ended");
        assert!(wm.paints_in_progress(None).is_empty());
    }

    #[test]
    fn invalidate_accumulates_and_posts_one_paint() {
        let (loader, hmq, win, child) = setup();
        put_rect(&loader, RC, Rectl::new(100, 50, 150, 90));
        // fIncludeChildren FALSE, no WS_CLIPCHILDREN: the child is reached
        // only where the rectangle meets it (here not).
        assert_eq!(call(&loader, ORD_WIN_INVALIDATE_RECT, &[win, RC, 0]), 1);
        assert_eq!(update(&loader, win), Rectl::new(100, 50, 150, 90));
        assert_eq!(update(&loader, child), EMPTY_RECTL);
        put_rect(&loader, RC, Rectl::new(0, 0, 20, 15));
        assert_eq!(call(&loader, ORD_WIN_INVALIDATE_RECT, &[win, RC, 0]), 1);
        assert_eq!(update(&loader, win), Rectl::new(0, 0, 150, 90), "union");
        assert_eq!(update(&loader, child), Rectl::new(0, 0, 10, 5), "child coordinates");
        assert_eq!(paints(&loader, hmq), vec![win, child], "one WM_PAINT per window");
        // Outside the window: clipped, nothing new.
        put_rect(&loader, RC, Rectl::new(500, 500, 600, 600));
        call(&loader, ORD_WIN_INVALIDATE_RECT, &[win, RC, 0]);
        assert_eq!(update(&loader, win), Rectl::new(0, 0, 150, 90));
        // NULL: the whole window.
        call(&loader, ORD_WIN_INVALIDATE_RECT, &[win, 0, 0]);
        assert_eq!(update(&loader, win), Rectl::new(0, 0, 200, 100));
        assert_eq!(update(&loader, child), Rectl::new(0, 0, 40, 20));
    }

    #[test]
    fn clip_children_keeps_children_out_unless_included() {
        let (loader, hmq, win, child) = setup();
        loader.shared.window_mgr.lock_or_recover().get_window_mut(win).unwrap().style |= WS_CLIPCHILDREN;
        call(&loader, ORD_WIN_INVALIDATE_RECT, &[win, 0, 0]);
        assert_eq!(update(&loader, child), EMPTY_RECTL);
        assert_eq!(paints(&loader, hmq), vec![win]);
        call(&loader, ORD_WIN_INVALIDATE_RECT, &[win, 0, 1]);
        assert_eq!(update(&loader, child), Rectl::new(0, 0, 40, 20));
        // An invisible child is not invalidated.
        let (loader, _, win, child) = setup();
        loader.shared.window_mgr.lock_or_recover().get_window_mut(child).unwrap().visible = false;
        call(&loader, ORD_WIN_INVALIDATE_RECT, &[win, 0, 1]);
        assert_eq!(update(&loader, child), EMPTY_RECTL);
    }

    #[test]
    fn validate_query_and_begin_paint() {
        let (loader, hmq, win, child) = setup();
        call(&loader, ORD_WIN_INVALIDATE_RECT, &[win, 0, 0]);
        // A band off the bottom leaves a rectangle.
        put_rect(&loader, RC, Rectl::new(0, 0, 200, 30));
        assert_eq!(call(&loader, WIN_VALIDATE_RECT, &[win, RC, 0]), 1);
        assert_eq!(update(&loader, win), Rectl::new(0, 30, 200, 100));
        assert_eq!(update(&loader, child), EMPTY_RECTL, "the child lies inside the band");
        assert!(!paints(&loader, hmq).contains(&child), "its WM_PAINT is withdrawn");
        // A hole would not leave a rectangle: unchanged.
        put_rect(&loader, RC, Rectl::new(50, 50, 60, 60));
        call(&loader, WIN_VALIDATE_RECT, &[win, RC, 0]);
        assert_eq!(update(&loader, win), Rectl::new(0, 30, 200, 100));
        assert_eq!(call(&loader, WIN_QUERY_UPDATE_RECT, &[win, OUT]), 1);
        assert_eq!(get_rect(&loader, OUT), Rectl::new(0, 30, 200, 100));
        assert_eq!(call(&loader, WIN_QUERY_UPDATE_RECT, &[win, 0]), 1, "NULL rectangle");
        // WinBeginPaint reports it and empties it.
        let hps = call(&loader, ORD_WIN_BEGIN_PAINT, &[win, 0, OUT]);
        assert_ne!(hps, 0);
        assert_eq!(get_rect(&loader, OUT), Rectl::new(0, 30, 200, 100));
        assert_eq!(update(&loader, win), EMPTY_RECTL);
        assert!(paints(&loader, hmq).is_empty());
        assert_eq!(call(&loader, WIN_QUERY_UPDATE_RECT, &[win, OUT]), 0);
        assert_eq!(get_rect(&loader, OUT), EMPTY_RECTL);
        // NULL validates everything.
        call(&loader, ORD_WIN_INVALIDATE_RECT, &[win, 0, 0]);
        call(&loader, WIN_VALIDATE_RECT, &[win, 0, 0]);
        assert_eq!(update(&loader, win), EMPTY_RECTL);
        assert!(paints(&loader, hmq).is_empty(), "no WM_PAINT without an update rectangle");
        // A bad window.
        assert_eq!(call(&loader, WIN_QUERY_UPDATE_RECT, &[0xDEAD, OUT]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
        assert_eq!(call(&loader, WIN_VALIDATE_RECT, &[0xDEAD, 0, 0]), 0);
    }

    #[test]
    fn begin_paint_on_a_frame_reports_the_clients_update() {
        let loader = Loader::new_mock();
        let hmq = call(&loader, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]);
        let (frame, client) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window("Frame".into(), 0, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            for (h, cx, cy) in [(frame, 300, 200), (client, 300, 180)] {
                let w = wm.get_window_mut(h).unwrap();
                (w.cx, w.cy, w.visible) = (cx, cy, true);
            }
            (frame, client)
        };
        put_rect(&loader, RC, Rectl::new(10, 10, 20, 20));
        call(&loader, ORD_WIN_INVALIDATE_RECT, &[frame, RC, 0]);
        assert_eq!(update(&loader, client), Rectl::new(10, 10, 20, 20));
        assert_eq!(paints(&loader, hmq), vec![client], "the frame paints through its client");
        assert_eq!(update(&loader, frame), Rectl::new(10, 10, 20, 20));
    }

    fn surface_of(loader: &Loader, win: u32) -> crate::gui::SharedSurface {
        loader.shared.window_mgr.lock_or_recover().frame_surface(win).unwrap()
    }

    #[test]
    fn scroll_window_moves_pels_and_reports_the_uncovered_area() {
        let (loader, hmq, win, child) = setup();
        let surface = surface_of(&loader, win);
        {
            let mut s = surface.lock_or_recover();
            s.draw(DrawOp::Box { x1: 0, y1: 0, x2: 9, y2: 9, color: 0xFF0000, fill: true, mix: Mix::Overpaint });
            s.take_changes();
        }
        // Scroll up 20 and right 5: the red square moves to (5..14, 20..29).
        let r = call(&loader, WIN_SCROLL_WINDOW, &[win, 5, 20, 0, 0, 0, OUT, SW_INVALIDATERGN | SW_SCROLLCHILDREN]);
        assert_eq!(r, RGN_COMPLEX, "an L-shaped uncovered area");
        assert_eq!(get_rect(&loader, OUT), Rectl::new(0, 0, 200, 100));
        {
            let mut s = surface.lock_or_recover();
            assert_eq!(s.pel(5, 20), Some(0xFF0000));
            assert_eq!(s.pel(14, 29), Some(0xFF0000));
            assert_eq!(s.pel(15, 29), Some(crate::gui::surface::SURFACE_BLANK & 0xFF_FFFF));
            let changed = s.take_changes();
            assert!(!changed.is_empty(), "the move is a change for the layered compositor");
        }
        assert_eq!(update(&loader, win), Rectl::new(0, 0, 200, 100));
        assert!(paints(&loader, hmq).contains(&win));
        let wm = loader.shared.window_mgr.lock_or_recover();
        let c = wm.get_window(child).unwrap();
        assert_eq!((c.x, c.y), (15, 30), "the child moved");
        assert!(wm.dirty.contains(&win));
    }

    #[test]
    fn scroll_window_with_a_scroll_rectangle_and_no_invalidation() {
        let (loader, hmq, win, child) = setup();
        let surface = surface_of(&loader, win);
        surface.lock_or_recover().draw(DrawOp::Box {
            x1: 100, y1: 40, x2: 109, y2: 49, color: 0x00FF00, fill: true, mix: Mix::Overpaint });
        // Scroll the rectangle (100,0)-(200,100) down by 10.
        put_rect(&loader, RC, Rectl::new(100, 0, 200, 100));
        let r = call(&loader, WIN_SCROLL_WINDOW, &[win, 0, (-10i32) as u32, RC, 0, 0, OUT, SW_SCROLLCHILDREN]);
        assert_eq!(r, RGN_RECT);
        assert_eq!(get_rect(&loader, OUT), Rectl::new(100, 90, 200, 100), "the top band");
        let s = surface.lock_or_recover();
        assert_eq!(s.pel(100, 30), Some(0x00FF00));
        assert_eq!(s.pel(100, 39), Some(0x00FF00));
        assert_ne!(s.pel(100, 45), Some(0x00FF00), "blank pels moved over the old square");
        assert_ne!(s.pel(99, 30), Some(0x00FF00), "left of the scroll rectangle: unchanged");
        drop(s);
        assert_eq!(update(&loader, win), EMPTY_RECTL, "no SW_INVALIDATERGN");
        assert!(paints(&loader, hmq).is_empty());
        let wm = loader.shared.window_mgr.lock_or_recover();
        let c = wm.get_window(child).unwrap();
        assert_eq!((c.x, c.y), (10, 10), "the child is outside the scroll rectangle");
    }

    #[test]
    fn scroll_window_null_and_error_cases() {
        let (loader, _, win, _) = setup();
        assert_eq!(call(&loader, WIN_SCROLL_WINDOW, &[win, 0, 0, 0, 0, 0, OUT, 0]), RGN_NULL);
        assert_eq!(get_rect(&loader, OUT), EMPTY_RECTL);
        // Scrolled entirely away: the whole window is uncovered.
        assert_eq!(call(&loader, WIN_SCROLL_WINDOW, &[win, 0, 1_000_000, 0, 0, 0, OUT, 0]), RGN_RECT);
        assert_eq!(get_rect(&loader, OUT), Rectl::new(0, 0, 200, 100));
        assert_eq!(call(&loader, WIN_SCROLL_WINDOW, &[win, 0, i32::MIN as u32, 0, 0, 0, 0, 0]), RGN_RECT);
        assert_eq!(call(&loader, WIN_SCROLL_WINDOW, &[win, 0, 1, 0, 0, 0, 0, 4]), RGN_ERROR);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_FLAG));
        assert_eq!(call(&loader, WIN_SCROLL_WINDOW, &[0xDEAD, 0, 1, 0, 0, 0, 0, 0]), RGN_ERROR);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
        // A clip rectangle limits where pels land and what is uncovered
        // (the child lies outside it).
        put_rect(&loader, RC, Rectl::new(100, 0, 150, 50));
        assert_eq!(call(&loader, WIN_SCROLL_WINDOW, &[win, 0, 10, 0, RC, 0, OUT, 0]), RGN_RECT);
        assert_eq!(get_rect(&loader, OUT), Rectl::new(100, 0, 150, 10));
    }

    fn border_ps(loader: &Loader) -> (u32, crate::gui::SharedSurface) {
        let (hps, win) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let win = wm.create_window("App".into(), 0, 0);
            let w = wm.get_window_mut(win).unwrap();
            (w.cx, w.cy) = (100, 100);
            (wm.create_ps(win), win)
        };
        (hps, surface_of(loader, win))
    }

    const CLR_RED: u32 = 2;
    const CLR_BLUE: u32 = 1;

    #[test]
    fn draw_border_paints_border_and_interior() {
        let loader = Loader::new_mock();
        let (hps, surface) = border_ps(&loader);
        put_rect(&loader, RC, Rectl::new(10, 10, 30, 30));
        assert_eq!(call(&loader, WIN_DRAW_BORDER, &[hps, RC, 2, 3, CLR_RED, CLR_BLUE, DB_PATCOPY | DB_INTERIOR]), 1);
        let s = surface.lock_or_recover();
        assert_eq!(s.pel(10, 10), Some(0xFF0000), "bottom-left corner");
        assert_eq!(s.pel(29, 29), Some(0xFF0000), "the top and right edges are inside the rectangle");
        assert_ne!(s.pel(30, 30), Some(0xFF0000));
        assert_eq!(s.pel(11, 20), Some(0xFF0000), "left side, 2 wide");
        assert_eq!(s.pel(12, 20), Some(0x0000FF), "interior in clrBack");
        assert_eq!(s.pel(20, 12), Some(0xFF0000), "bottom side, 3 high");
        assert_eq!(s.pel(20, 13), Some(0x0000FF));
    }

    #[test]
    fn draw_border_raster_operations() {
        let loader = Loader::new_mock();
        let (hps, surface) = border_ps(&loader);
        let blank = surface.lock_or_recover().pel(0, 0).unwrap();
        put_rect(&loader, RC, Rectl::new(0, 0, 10, 10));
        // Without DB_INTERIOR the inside stays.
        call(&loader, WIN_DRAW_BORDER, &[hps, RC, 1, 1, CLR_RED, CLR_BLUE, DB_PATCOPY]);
        assert_eq!(surface.lock_or_recover().pel(5, 5), Some(blank));
        call(&loader, WIN_DRAW_BORDER, &[hps, RC, 1, 1, CLR_RED, CLR_BLUE, DB_PATINVERT]);
        assert_eq!(surface.lock_or_recover().pel(0, 0), Some(0), "red XOR red");
        call(&loader, WIN_DRAW_BORDER, &[hps, RC, 1, 1, CLR_RED, CLR_BLUE, DB_DESTINVERT | DB_INTERIOR]);
        let s = surface.lock_or_recover();
        assert_eq!(s.pel(0, 0), Some(0xFFFFFF));
        assert_eq!(s.pel(5, 5), Some(!blank & 0xFFFFFF));
        drop(s);
        // DB_STANDARD: one system border wide.
        call(&loader, WIN_DRAW_BORDER, &[hps, RC, 1, 1, CLR_BLUE, CLR_RED, DB_STANDARD | DB_INTERIOR]);
        let s = surface.lock_or_recover();
        assert_eq!((s.pel(0, 5), s.pel(1, 5)), (Some(0x0000FF), Some(0xFF0000)));
        drop(s);
        // DB_DLGBORDER: title-bar colours.
        call(&loader, WIN_DRAW_BORDER, &[hps, RC, 2, 2, CLR_RED, CLR_BLUE, DB_DLGBORDER | DB_INTERIOR]);
        assert_eq!(surface.lock_or_recover().pel(0, 0), Some(DLG_BORDER_ACTIVE_COLOR));
        assert_eq!(surface.lock_or_recover().pel(5, 5), Some(0x0000FF));
        call(&loader, WIN_DRAW_BORDER, &[hps, RC, 2, 2, CLR_RED, CLR_BLUE, DB_DLGBORDER | DB_PATINVERT]);
        assert_eq!(surface.lock_or_recover().pel(0, 0), Some(DLG_BORDER_INACTIVE_COLOR));
    }

    #[test]
    fn draw_border_area_attributes_and_mix() {
        let loader = Loader::new_mock();
        let (hps, surface) = border_ps(&loader);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let ps = wm.ps_map.get_mut(&hps).unwrap();
            for change in [(Attr::Color(Prim::Area), 0x00FF00), (Attr::BackColor(Prim::Area), CLR_BLACK as u32),
                           (Attr::Mix(Prim::Area), FM_XOR)] {
                ps.attrs.change((change.0, Some(Value::One(change.1))));
            }
        }
        put_rect(&loader, RC, Rectl::new(0, 0, 10, 10));
        call(&loader, WIN_DRAW_BORDER, &[hps, RC, 1, 1, CLR_RED, CLR_BLUE, DB_AREAATTRS | DB_INTERIOR]);
        let s = surface.lock_or_recover();
        assert_eq!(s.pel(0, 0), Some(0x00FF00), "PS colour, not clrFore");
        assert_eq!(s.pel(5, 5), Some(0x000000), "colours swapped inside");
        drop(s);
        // DB_AREAMIXMODE: the PS's XOR mix.
        let before = surface.lock_or_recover().pel(0, 0).unwrap();
        call(&loader, WIN_DRAW_BORDER, &[hps, RC, 1, 1, CLR_RED, CLR_BLUE, DB_AREAMIXMODE]);
        assert_eq!(surface.lock_or_recover().pel(0, 0), Some(before ^ 0xFF0000));
    }

    /// ADR-0218: the lit and the shaded sides split the border between them,
    /// at the diagonals of two corners, for any size and widths.
    #[test]
    fn a_relief_splits_the_border_at_the_corners() {
        let pels = |parts: &[Corners]| -> std::collections::BTreeSet<(i32, i32)> {
            let all: Vec<(i32, i32)> = parts.iter()
                .flat_map(|&(x1, y1, x2, y2)| (y1..=y2).flat_map(move |y| (x1..=x2).map(move |x| (x, y)))).collect();
            let set: std::collections::BTreeSet<_> = all.iter().copied().collect();
            assert_eq!(set.len(), all.len(), "no pel twice: {parts:?}");
            set
        };
        for (w, h) in [(1, 1), (1, 7), (2, 2), (9, 5), (20, 20), (21, 13)] {
            for (cx, cy) in [(0, 0), (1, 1), (2, 2), (3, 1), (1, 4), (0, 2), (2, 0), (50, 50), (i32::MAX, i32::MAX)] {
                let rc = Rectl::new(-4, 6, w - 4, h + 6);
                let border = pels(&border_parts(&rc, cx, cy).0);
                let lit = pels(&relief_parts(&rc, cx, cy));
                assert!(lit.is_subset(&border), "{w}x{h}, {cx}x{cy}");
            }
        }
        // Two wide, two high: the corners are cut on the diagonal.
        let lit = pels(&relief_parts(&Rectl::new(0, 0, 10, 8), 2, 2));
        for p in [(0, 7), (8, 7), (7, 6), (0, 4), (1, 4), (0, 1), (0, 2)] { assert!(lit.contains(&p), "{p:?} lit"); }
        for p in [(9, 7), (8, 6), (0, 0), (1, 1), (9, 0), (5, 0), (9, 4)] { assert!(!lit.contains(&p), "{p:?} shaded"); }
        // The largest rectangle there is: bounded, and no overflow.
        let all = Rectl::new(i32::MIN, i32::MIN, i32::MAX, i32::MAX);
        assert!(relief_parts(&all, i32::MAX, i32::MAX).len() <= 2 * MAX_RELIEF as usize + 1);
    }

    #[test]
    fn draw_border_raised_and_depressed() {
        let loader = Loader::new_mock();
        let (hps, surface) = border_ps(&loader);
        let sys = |c: i32| loader.shared.window_mgr.lock_or_recover().ps_map[&hps].resolve_color(c as u32);
        let (light, dark) = (sys(SYSCLR_BUTTONLIGHT), sys(SYSCLR_BUTTONDARK));
        assert_ne!(light, dark);
        put_rect(&loader, RC, Rectl::new(10, 10, 30, 30));
        for (flag, top_left, bottom_right) in [(DB_RAISED, light, dark), (DB_DEPRESSED, dark, light)] {
            assert_eq!(call(&loader, WIN_DRAW_BORDER, &[hps, RC, 2, 2, CLR_RED, CLR_BLUE, flag | DB_INTERIOR]), 1);
            let s = surface.lock_or_recover();
            for (x, y) in [(10, 29), (10, 20), (11, 20), (20, 28)] { assert_eq!(s.pel(x, y), Some(top_left), "{x}, {y}"); }
            for (x, y) in [(29, 10), (28, 20), (20, 11), (10, 10), (29, 29)] { assert_eq!(s.pel(x, y), Some(bottom_right), "{x}, {y}"); }
            assert_eq!(s.pel(12, 12), Some(0x0000FF), "the interior in clrBack");
        }
        // One kind of border at a time.
        for both in [DB_RAISED | DB_DEPRESSED, DB_RAISED | DB_DLGBORDER, DB_DEPRESSED | DB_DLGBORDER] {
            assert_eq!(call(&loader, WIN_DRAW_BORDER, &[hps, RC, 1, 1, 0, 0, both]), 0);
            assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INV_DRAW_BORDER_OPTION));
        }
    }

    #[test]
    fn draw_border_errors() {
        let loader = Loader::new_mock();
        let (hps, _) = border_ps(&loader);
        put_rect(&loader, RC, Rectl::new(0, 0, 10, 10));
        assert_eq!(call(&loader, WIN_DRAW_BORDER, &[hps, RC, 1, 1, 0, 0, 0x1000]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_FLAG));
        assert_eq!(call(&loader, WIN_DRAW_BORDER, &[hps, RC, 1, 1, 0, 0, 0x0005]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INV_DRAW_BORDER_OPTION));
        assert_eq!(call(&loader, WIN_DRAW_BORDER, &[0xBAD, RC, 1, 1, 0, 0, 0]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INV_HPS));
        assert_eq!(call(&loader, WIN_DRAW_BORDER, &[hps, 0, 1, 1, 0, 0, 0]), 0, "NULL rectangle");
        put_rect(&loader, RC, Rectl::new(10, 10, 0, 0));
        assert_eq!(call(&loader, WIN_DRAW_BORDER, &[hps, RC, 1, 1, 0, 0, 0]), 1, "empty: nothing to draw");
    }

    /// WinFillRect on a memory presentation space fills the bitmap selected
    /// into it (it used to look for the PS's window and draw nothing).
    /// Any numbers may be in the rectangle of WinFillRect and WinInvertRect
    /// (api_abuse: the right side less one overflowed).
    #[test]
    fn rectangles_of_any_numbers_are_filled_and_inverted() {
        const ORD_WIN_INVERT_RECT: u32 = 767;
        let (loader, _, win, _) = setup();
        let hps = call(&loader, ORD_WIN_GET_PS, &[win]);
        assert_ne!(hps, 0);
        for a in [i32::MIN, -1, 0, i32::MAX] {
            for b in [i32::MIN, 0, i32::MAX] {
                put_rect(&loader, RC, Rectl::new(a, b, b, a));
                assert_eq!(call(&loader, ORD_WIN_FILL_RECT, &[hps, RC, 2]), 1);
                assert_eq!(call(&loader, ORD_WIN_INVERT_RECT, &[hps, RC]), 1);
            }
        }
    }

    #[test]
    fn test_win_fill_rect_fills_the_bitmap_of_a_memory_ps() {
        use crate::gui::surface::Surface;
        /// `CLR_RED` (`<pmgpi.h>`).
        const CLR_RED: u32 = 2;
        const ORD_WIN_FILL_RECT: u32 = 743;
        let loader = Loader::new_mock();
        let (hps, hbm) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hbm = wm.create_bitmap(Surface::new(8, 8), 24, 1);
            let hps = wm.create_ps(0);
            wm.ps_map.get_mut(&hps).unwrap().bitmap = hbm;
            (hps, hbm)
        };
        let prcl = 0x0008_0000;
        for (i, v) in [1i32, 1, 4, 4].into_iter().enumerate() {
            loader.guest_write::<i32>(prcl + 4 * i as u32, v).unwrap();
        }
        let mut vcpu = MockVcpu::new();
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_FILL_RECT, &[hps, prcl, CLR_RED]), 1);
        let wm = loader.shared.window_mgr.lock_or_recover();
        let s = wm.bitmaps[&hbm].surface.lock_or_recover();
        assert_eq!(s.pel(1, 1), Some(0xFF_0000));
        assert_eq!(s.pel(3, 3), Some(0xFF_0000));
        assert_ne!(s.pel(4, 4), Some(0xFF_0000), "RECTL exclusive at the top and right");
        drop(s);
        drop(wm);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_FILL_RECT, &[0xDEAD, prcl, 0]), 0, "no such PS");
    }

    /// Each presentation space keeps memory of Warpine's: a program with
    /// too many gets no more from any call, and one given back makes room.
    #[test]
    fn presentation_spaces_have_a_bound() {
        let loader = Loader::new_mock();
        call(&loader, ORD_WIN_CREATE_MSG_QUEUE, &[1, 0]);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let hwnd = wm.create_window("C".into(), HWND_DESKTOP, 0);
        let first = wm.create_ps(hwnd);
        while wm.create_ps(hwnd) != 0 {}
        assert_eq!(wm.ps_map.len(), crate::loader::MAX_PRESENTATION_SPACES);
        drop(wm);
        for (ordinal, args) in [(ORD_WIN_GET_PS, vec![hwnd]), (ORD_WIN_GET_CLIP_PS, vec![hwnd, 0, 0]), (ORD_WIN_BEGIN_PAINT, vec![hwnd, 0, 0])] {
            assert_eq!(call(&loader, ordinal, &args), 0, "ordinal {ordinal}");
            assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INSUFFICIENT_MEMORY), "ordinal {ordinal}");
        }
        loader.shared.window_mgr.lock_or_recover().remove_ps(first);
        assert_ne!(call(&loader, ORD_WIN_GET_PS, &[hwnd]), 0);
    }
}
